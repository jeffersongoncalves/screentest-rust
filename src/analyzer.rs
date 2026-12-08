//! Static analysis of a Filament plugin's source (`PluginAnalyzerService`):
//! plugin class, Filament version, Resources and their form fields, custom
//! pages, named routes, RelationManager-only models, and publish tags / env
//! flags of wrapped `--deps` packages. Regex based, exactly like the PHP one.

use crate::config::{R, class_basename, fail, get, php_str, ucfirst};
use regex_lite::{Captures, Regex, escape};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct Analysis {
    pub plugin_class: Option<String>,
    pub package: String,
    pub filament_version: Option<u8>,
    pub resources: Vec<Resource>,
    pub pages: Vec<Page>,
    pub routes: Vec<Route>,
    /// model FQCN → foreign key pointing back at the owner
    pub relation_models: Vec<(String, String)>,
    pub publish_tags: Vec<String>,
    pub env_candidates: Vec<(String, String)>,
}

pub struct Resource {
    pub model: String,
    pub model_short: String,
    pub fields: Vec<Field>,
}

#[derive(Clone)]
pub struct Field {
    pub name: String,
    pub component: String,
    pub is_numeric: bool,
    pub relation_model: Option<String>,
    pub options: Option<Vec<(String, String)>>,
    pub options_unresolved: bool,
}

pub struct Page {
    pub name: String,
    pub slug: String,
}

#[derive(Default)]
pub struct Route {
    pub name: String,
    pub signed: bool,
    pub auth: bool,
    pub params: Vec<String>,
    /// param → model FQCN it is route-model-bound to
    pub param_models: Vec<(String, String)>,
}

type Psr4 = Vec<(String, String)>;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid regex")
}

/// Insert or overwrite, keeping the first position (a PHP array assignment).
pub fn put<V>(list: &mut Vec<(String, V)>, key: String, value: V) {
    match list.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => list.push((key, value)),
    }
}

fn unique(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in list {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// `substr($s, $start, $len)`, cut back to a char boundary.
fn chunk(s: &str, start: usize, len: usize) -> &str {
    if start >= s.len() {
        return "";
    }
    let mut end = (start + len).min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[start..end]
}

fn read(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Symfony Finder: files under `dir` (recursive, dot files skipped) whose name
/// ends with `suffix`, skipping directories named in `exclude`, sorted by path.
/// Returns (path, path relative to `dir` with `/`).
fn find(dir: &Path, suffix: &str, exclude: &[&str]) -> Vec<(PathBuf, String)> {
    fn walk(
        dir: &Path,
        rel: &str,
        suffix: &str,
        exclude: &[&str],
        out: &mut Vec<(PathBuf, String)>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !exclude.contains(&name.as_str()) {
                    walk(&path, &rel, suffix, exclude, out);
                }
            } else if path.is_file() && name.ends_with(suffix) {
                out.push((path, rel));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", suffix, exclude, &mut out);
    out.sort_by(|a, b| a.0.as_os_str().cmp(b.0.as_os_str()));
    out
}

fn trim_slashes(s: &str) -> &str {
    s.trim_matches('/')
}

fn vendor(plugin_path: &str, package: &str) -> PathBuf {
    PathBuf::from(format!(
        "{}/vendor/{}",
        plugin_path.trim_end_matches('/'),
        trim_slashes(package)
    ))
}

pub fn analyze(plugin_path: &str, deps: &[String]) -> R<Analysis> {
    let composer_path = Path::new(plugin_path).join("composer.json");
    if !composer_path.exists() {
        return Err(fail(format!("No composer.json found at: {plugin_path}")));
    }
    let composer: Value = serde_json::from_str(&read(&composer_path).unwrap_or_default())
        .map_err(|_| fail("Invalid composer.json: Syntax error"))?;

    let plugin_class = detect_plugin_class(plugin_path);
    let package = get(&composer, "name").map_or_else(|| "unknown/unknown".to_string(), php_str);
    let filament_version = detect_filament_version(&composer);
    let psr4: Psr4 = match get(&composer, "autoload").and_then(|a| get(a, "psr-4")) {
        Some(Value::Object(o)) => o.iter().map(|(k, v)| (k.clone(), php_str(v))).collect(),
        _ => Vec::new(),
    };
    let resources = detect_resources(plugin_path, &psr4);
    let pages = detect_pages(plugin_path);
    let routes = detect_routes(plugin_path, &psr4);
    let expanded = expand_transitive_deps(plugin_path, deps, 3);
    let relation_models = detect_relation_manager_models(&resources, plugin_path, &psr4, &expanded);
    let publish_tags = detect_dependency_publish_tags(plugin_path, &expanded);
    let env_candidates = detect_dependency_env_flags(plugin_path, &expanded);

    Ok(Analysis {
        plugin_class,
        package,
        filament_version,
        resources,
        pages,
        routes,
        relation_models,
        publish_tags,
        env_candidates,
    })
}

fn expand_transitive_deps(plugin_path: &str, deps: &[String], max_depth: usize) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut queue: std::collections::VecDeque<(String, usize)> = deps
        .iter()
        .map(|p| (trim_slashes(p).to_string(), 0))
        .collect();
    while let Some((package, depth)) = queue.pop_front() {
        if package.is_empty() || seen.contains(&package) {
            continue;
        }
        seen.push(package.clone());
        if depth >= max_depth {
            continue;
        }
        let path = vendor(plugin_path, &package).join("composer.json");
        let Some(data) = read(&path).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
            continue;
        };
        if let Some(Value::Object(require)) = get(&data, "require") {
            for name in require.keys() {
                if name.contains('/') && !name.starts_with("ext-") {
                    queue.push_back((name.clone(), depth + 1));
                }
            }
        }
    }
    seen
}

fn find_dependency_files(plugin_path: &str, deps: &[String]) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    for dep in deps {
        let dir = vendor(plugin_path, dep);
        if dir.is_dir() {
            files.extend(find(&dir, ".php", &["tests", "Tests", "vendor"]));
        }
    }
    files
}

fn detect_dependency_publish_tags(plugin_path: &str, deps: &[String]) -> Vec<String> {
    let calls = re(r"publishes(?:Migrations)?\s*\(");
    let tag = re(r#",\s*['"]([A-Za-z0-9_\-]+)['"]\s*,?\s*$"#);
    let has_migrations = re(r"hasMigrations?\s*\(");
    let name = re(r"->name\s*\(\s*([^)]+?)\s*\)");
    let mut tags = Vec::new();
    for (path, _) in find_dependency_files(plugin_path, deps) {
        let content = read(&path).unwrap_or_default();
        for m in calls.find_iter(&content) {
            let args = extract_body(&content, m.end() - 1, b'(', b')');
            if let Some(c) = tag.captures(args.trim_end()) {
                tags.push(c[1].to_string());
            }
        }
        if has_migrations.is_match(&content) {
            if let Some(c) = name.captures(&content) {
                if let Some(package) = resolve_package_name_expression(&c[1], &content) {
                    let short = match package.find("laravel-") {
                        Some(i) => package[i + "laravel-".len()..].to_string(),
                        None => package,
                    };
                    tags.push(format!("{short}-migrations"));
                }
            }
        }
    }
    unique(tags)
}

fn resolve_package_name_expression(expr: &str, content: &str) -> Option<String> {
    let expr = expr.trim();
    if let Some(c) = re(r#"^['"]([^'"]+)['"]$"#).captures(expr) {
        return Some(c[1].to_string());
    }
    if re(r"^(?:static|self)::\$name$").is_match(expr) {
        return re(r#"\$name\s*=\s*['"]([^'"]+)['"]\s*;"#)
            .captures(content)
            .map(|c| c[1].to_string());
    }
    None
}

fn detect_dependency_env_flags(plugin_path: &str, deps: &[String]) -> Vec<(String, String)> {
    if deps.is_empty() {
        return Vec::new();
    }
    let mut flags = Vec::new();
    for key in detect_config_gate_keys(plugin_path) {
        let mut segments: Vec<&str> = key.split('.').collect();
        if segments.len() < 2 {
            continue;
        }
        let file = segments.remove(0);
        let leaf = segments.pop().unwrap_or_default();
        let env_call = re(&format!(
            r#"['"]{}['"]\s*=>\s*env\s*\(\s*['"]([A-Z][A-Z0-9_]*)['"]\s*(?:,\s*(true|false|null|\d+))?\s*\)"#,
            escape(leaf)
        ));
        'deps: for dep in deps {
            let path = vendor(plugin_path, dep)
                .join("config")
                .join(format!("{file}.php"));
            if !path.is_file() {
                continue;
            }
            let Some(content) = read(&path) else {
                continue;
            };
            let mut scope = content;
            for parent in &segments {
                match extract_array_value_scope(&scope, parent) {
                    Some(s) => scope = s,
                    None => continue 'deps,
                }
            }
            let Some(c) = env_call.captures(&scope) else {
                continue;
            };
            let default = c.get(2).map_or("null", |m| m.as_str()).to_lowercase();
            let digits = !default.is_empty() && default.bytes().all(|b| b.is_ascii_digit());
            if default == "true" || (digits && default.parse::<u64>().unwrap_or(0) != 0) {
                continue;
            }
            put(&mut flags, c[1].to_string(), "true".to_string());
        }
    }
    flags
}

fn detect_config_gate_keys(plugin_path: &str) -> Vec<String> {
    let src = Path::new(plugin_path).join("src");
    if !src.is_dir() {
        return Vec::new();
    }
    let gate = re(
        r#"(?i)config\s*\(\s*['"]([a-zA-Z0-9_\-]+(?:\.[a-zA-Z0-9_\-]+)+)['"]\s*,\s*(true|false|null)\s*\)"#,
    );
    let mut keys = Vec::new();
    for (path, _) in find(&src, ".php", &[]) {
        let content = read(&path).unwrap_or_default();
        keys.extend(gate.captures_iter(&content).map(|c| c[1].to_string()));
    }
    unique(keys)
}

fn extract_array_value_scope(content: &str, key: &str) -> Option<String> {
    let m = re(&format!(r#"['"]{}['"]\s*=>\s*\["#, escape(key))).find(content)?;
    Some(extract_body(content, m.end() - 1, b'[', b']').to_string())
}

/// Given the offset of an opening delimiter, the content up to its matching
/// closing one (depth aware), or the rest of the content.
fn extract_body(content: &str, open: usize, o: u8, c: u8) -> &str {
    let bytes = content.as_bytes();
    let mut depth = 0i64;
    for (i, &b) in bytes.iter().enumerate().skip(open) {
        if b == o {
            depth += 1;
        } else if b == c {
            depth -= 1;
            if depth == 0 {
                return &content[open + 1..i];
            }
        }
    }
    content.get(open + 1..).unwrap_or("")
}

fn namespace(content: &str) -> Option<String> {
    re(r"namespace\s+([A-Za-z0-9\\]+)\s*;")
        .captures(content)
        .map(|c| c[1].to_string())
}

fn class_name(content: &str) -> Option<String> {
    re(r"class\s+([A-Za-z0-9_]+)\s+")
        .captures(content)
        .map(|c| c[1].to_string())
}

fn qualify(ns: Option<String>, class: &str) -> String {
    match ns {
        Some(ns) if !ns.is_empty() => format!("{ns}\\{class}"),
        _ => class.to_string(),
    }
}

fn detect_plugin_class(plugin_path: &str) -> Option<String> {
    let src = Path::new(plugin_path).join("src");
    if !src.is_dir() {
        return None;
    }
    let extends = re(r"extends\s+\\?Filament\\[A-Za-z\\]*Plugin\b");
    let implements = re(r"implements\s+[A-Za-z\\]*Plugin\b");
    for (path, _) in find(&src, ".php", &[]) {
        let content = read(&path).unwrap_or_default();
        if extends.is_match(&content) || implements.is_match(&content) {
            if let Some(class) = class_name(&content) {
                return Some(qualify(namespace(&content), &class));
            }
        }
    }
    None
}

fn detect_resources(plugin_path: &str, psr4: &Psr4) -> Vec<Resource> {
    let src = Path::new(plugin_path).join("src");
    if !src.is_dir() {
        return Vec::new();
    }
    let extends = re(r"extends\s+[A-Za-z\\]*Resource\b");
    let relation_manager = re(r"extends\s+[A-Za-z\\]*RelationManager\b");
    let mut resources = Vec::new();
    for (path, _) in find(&src, "Resource.php", &[]) {
        let content = read(&path).unwrap_or_default();
        if !extends.is_match(&content) || relation_manager.is_match(&content) {
            continue;
        }
        let Some(class) = class_name(&content) else {
            continue;
        };
        let model = extract_model(&content);
        let model_short = match &model {
            Some(m) => class_basename(m),
            None => class.replace("Resource", ""),
        };
        let mut fields: Vec<(String, Field)> = Vec::new();
        for f in parse_resource_fields(&path, plugin_path, psr4)
            .into_iter()
            .chain(resolve_delegated_form_fields(&content, plugin_path, psr4))
        {
            put(&mut fields, f.name.clone(), f);
        }
        resources.push(Resource {
            model: model.unwrap_or_else(|| format!("App\\Models\\{model_short}")),
            model_short,
            fields: fields.into_iter().map(|(_, f)| f).collect(),
        });
    }
    resources
}

fn detect_relation_manager_models(
    resources: &[Resource],
    plugin_path: &str,
    psr4: &Psr4,
    deps: &[String],
) -> Vec<(String, String)> {
    let src = Path::new(plugin_path).join("src");
    if !src.is_dir() {
        return Vec::new();
    }
    let get_relations = re(r"function\s+getRelations\s*\([^)]*\)[^{]*\{");
    let class_refs = re(r"([A-Za-z0-9_\\]+)::class");
    let relationship = re(r#"\$relationship\s*=\s*['"]([A-Za-z0-9_]+)['"]"#);
    let mut names = Vec::new();
    for (path, _) in find(&src, "Resource.php", &[]) {
        let content = read(&path).unwrap_or_default();
        let Some(m) = get_relations.find(&content) else {
            continue;
        };
        let body = extract_body(&content, m.end() - 1, b'{', b'}');
        for c in class_refs.captures_iter(body) {
            let fqcn = resolve_class_reference(&c[1], &content)
                .unwrap_or_else(|| c[1].trim_start_matches('\\').to_string());
            let Some(rm) = fqcn_to_path(&fqcn, plugin_path, psr4).and_then(|p| read(&p)) else {
                continue;
            };
            if let Some(r) = relationship.captures(&rm) {
                names.push(r[1].to_string());
            }
        }
    }
    let names = unique(names);
    if names.is_empty() {
        return Vec::new();
    }

    let resource_models: Vec<&str> = resources.iter().map(|r| r.model.as_str()).collect();
    let class_re = re(r"class\s+([A-Za-z0-9_]+)");
    let ns_re = re(r"namespace\s+([A-Za-z0-9_\\]+)\s*;");
    let rel_call = re(
        r#"->(?:hasMany|hasOne|belongsTo|belongsToMany|hasManyThrough|morphMany|morphOne|morphToMany)\s*\(\s*([A-Za-z0-9_\\]+)::class\s*(?:,\s*['"]([A-Za-z0-9_]+)['"])?"#,
    );
    let mut models: Vec<(String, (String, String))> = Vec::new();
    for (path, _) in find(&src, ".php", &[])
        .into_iter()
        .chain(find_dependency_files(plugin_path, deps))
    {
        let content = read(&path).unwrap_or_default();
        let Some(class) = class_re.captures(&content) else {
            continue;
        };
        let ns = ns_re.captures(&content).map(|c| c[1].to_string());
        let owner = qualify(ns, &class[1]);
        if !resource_models.contains(&owner.as_str()) {
            continue;
        }
        for name in &names {
            if models.iter().any(|(n, _)| n == name) {
                continue;
            }
            let method = re(&format!(
                r"function\s+{}\s*\([^)]*\)[^{{]*\{{",
                escape(name)
            ));
            let Some(m) = method.find(&content) else {
                continue;
            };
            let body = extract_body(&content, m.end() - 1, b'{', b'}');
            let Some(call) = rel_call.captures(body) else {
                continue;
            };
            let model = resolve_class_reference_or_same_namespace(&call[1], &content);
            let foreign_key = call.get(2).map_or_else(
                || format!("{}_id", snake_case(&class_basename(&owner))),
                |m| m.as_str().to_string(),
            );
            models.push((name.clone(), (model, foreign_key)));
        }
    }
    let mut result = Vec::new();
    for (_, (model, fk)) in models {
        if !resource_models.contains(&model.as_str()) {
            put(&mut result, model, fk);
        }
    }
    result
}

fn split_case(value: &str, sep: &str) -> String {
    re("([a-z0-9])([A-Z])")
        .replace_all(value, |c: &Captures| format!("{}{sep}{}", &c[1], &c[2]))
        .to_lowercase()
}

fn snake_case(value: &str) -> String {
    split_case(value, "_")
}

fn detect_pages(plugin_path: &str) -> Vec<Page> {
    let src = Path::new(plugin_path).join("src");
    if !src.is_dir() {
        return Vec::new();
    }
    let extends = re(r"extends\s+[A-Za-z0-9\\]*Page\b");
    let slug_re = re(r#"protected\s+static\s+\??\s*string\s+\$slug\s*=\s*['"]([^'"]+)['"]\s*;"#);
    let mut pages = Vec::new();
    for (path, rel) in find(&src, ".php", &[]) {
        if rel.contains("Resources/") {
            continue;
        }
        let content = read(&path).unwrap_or_default();
        if !extends.is_match(&content) {
            continue;
        }
        let Some(class) = class_name(&content) else {
            continue;
        };
        let slug = slug_re
            .captures(&content)
            .map_or_else(|| split_case(&class, "-"), |c| c[1].to_string());
        pages.push(Page { name: class, slug });
    }
    pages
}

fn detect_routes(plugin_path: &str, psr4: &Psr4) -> Vec<Route> {
    let dir = Path::new(plugin_path).join("routes");
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut routes = Vec::new();
    for (path, _) in find(&dir, ".php", &[]) {
        routes.extend(parse_routes_file(
            &read(&path).unwrap_or_default(),
            plugin_path,
            psr4,
        ));
    }
    routes
}

struct Group {
    start: usize,
    end: usize,
    name_prefix: String,
    signed: bool,
    auth: bool,
}

fn parse_routes_file(content: &str, plugin_path: &str, psr4: &Psr4) -> Vec<Route> {
    let groups = detect_route_groups(content);
    let route_re = re(r#"Route::(get|post|put|patch|delete)\s*\(\s*['"]([^'"]*)['"]\s*,"#);
    let name_re = re(r#"->name\s*\(\s*['"]([^'"]+)['"]\s*\)"#);
    let param_re = re(r"\{([A-Za-z_][A-Za-z0-9_]*)\??\}");
    let mut routes = Vec::new();
    for c in route_re.captures_iter(content) {
        if &c[1] != "get" {
            continue;
        }
        let uri = &c[2];
        let offset = c.get(0).map_or(0, |m| m.start());
        let chain = extract_statement_chain(content, offset, 2000);
        let Some(name) = name_re.captures(chain) else {
            continue;
        };
        let group = enclosing_group(&groups, offset);
        let params: Vec<String> = param_re
            .captures_iter(uri)
            .filter(|p| !p[0].ends_with("?}"))
            .map(|p| p[1].to_string())
            .collect();
        let param_models = if params.is_empty() {
            Vec::new()
        } else {
            resolve_route_model_bindings(chain, content, &params, plugin_path, psr4)
        };
        routes.push(Route {
            name: format!("{}{}", group.map_or("", |g| &g.name_prefix), &name[1]),
            signed: group.is_some_and(|g| g.signed) || middleware_includes(chain, "signed"),
            auth: group.is_some_and(|g| g.auth) || middleware_includes(chain, "auth"),
            params,
            param_models,
        });
    }
    routes
}

fn detect_route_groups(content: &str) -> Vec<Group> {
    let starts = re(r"Route::(?:prefix|group|name|middleware|domain)\s*\(");
    let header_re = re(r"(?s)^Route::[A-Za-z]+\s*\([^;{]*?->group\s*\(\s*(?:function|fn)[^{]*\{");
    let name_re = re(r#"->name\s*\(\s*['"]([^'"]*)['"]\s*\)"#);
    let mut groups: Vec<Group> = Vec::new();
    for m in starts.find_iter(content) {
        let offset = m.start();
        if enclosing_group(&groups, offset).is_some() {
            continue;
        }
        let window = chunk(content, offset, 1000);
        let Some(header) = header_re.find(window) else {
            continue;
        };
        let header = header.as_str();
        let brace = offset + header.len() - 1;
        let body = extract_body(content, brace, b'{', b'}');
        groups.push(Group {
            start: offset,
            end: brace + body.len() + 1,
            name_prefix: name_re
                .captures(header)
                .map_or(String::new(), |c| c[1].to_string()),
            signed: middleware_includes(header, "signed"),
            auth: middleware_includes(header, "auth"),
        });
    }
    groups
}

fn enclosing_group(groups: &[Group], offset: usize) -> Option<&Group> {
    groups.iter().find(|g| offset >= g.start && offset < g.end)
}

fn middleware_includes(chain: &str, middleware: &str) -> bool {
    re(&format!(
        r#"->middleware\s*\([^)]*['"]{}(?::[^'"]*)?['"][^)]*\)"#,
        escape(middleware)
    ))
    .is_match(chain)
}

fn resolve_route_model_bindings(
    chain: &str,
    file_content: &str,
    params: &[String],
    plugin_path: &str,
    psr4: &Psr4,
) -> Vec<(String, String)> {
    let Some(action) =
        re(r#"\[\s*([A-Za-z0-9_\\]+)::class\s*,\s*['"]([A-Za-z0-9_]+)['"]\s*\]"#).captures(chain)
    else {
        return Vec::new();
    };
    let fqcn = resolve_class_reference(&action[1], file_content)
        .unwrap_or_else(|| action[1].trim_start_matches('\\').to_string());
    let Some(controller) = fqcn_to_path(&fqcn, plugin_path, psr4).and_then(|p| read(&p)) else {
        return Vec::new();
    };
    let Some(sig) =
        re(&format!(r"function\s+{}\s*\(([^)]*)\)", escape(&action[2]))).captures(&controller)
    else {
        return Vec::new();
    };
    let scalars = ["int", "string", "bool", "float", "array", "mixed"];
    let mut models = Vec::new();
    for param in params {
        let Some(t) = re(&format!(r"([A-Za-z0-9_\\]+)\s+\${}\b", escape(param))).captures(&sig[1])
        else {
            continue;
        };
        let ty = t[1].trim_start_matches(['\\', '?']);
        if scalars.contains(&ty.to_lowercase().as_str()) {
            continue;
        }
        put(
            &mut models,
            param.clone(),
            resolve_class_reference_or_same_namespace(ty, &controller),
        );
    }
    models
}

fn extract_statement_chain(content: &str, offset: usize, max: usize) -> &str {
    let chunk = chunk(content, offset, max);
    let mut depth = 0i64;
    for (i, b) in chunk.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => return &chunk[..i],
            _ => {}
        }
    }
    chunk
}

fn resolve_delegated_form_fields(content: &str, plugin_path: &str, psr4: &Psr4) -> Vec<Field> {
    if psr4.is_empty() {
        return Vec::new();
    }
    let Some(m) = re(r"function\s+form\s*\([^)]*\)[^{]*\{").find(content) else {
        return Vec::new();
    };
    let body = extract_body(content, m.end() - 1, b'{', b'}');
    let Some(call) = re(r"([A-Za-z0-9_\\]+)::(?:configure|form)\s*\(").captures(body) else {
        return Vec::new();
    };
    let Some(fqcn) = resolve_class_reference(&call[1], content) else {
        return Vec::new();
    };
    match fqcn_to_path(&fqcn, plugin_path, psr4) {
        Some(path) if path.is_file() => parse_resource_fields(&path, plugin_path, psr4),
        _ => Vec::new(),
    }
}

fn resolve_class_reference(reference: &str, content: &str) -> Option<String> {
    let reference = reference.trim_start_matches('\\');
    if reference.contains('\\') {
        return Some(reference.to_string());
    }
    re(&format!(
        r"use\s+([A-Za-z0-9_\\]+\\{})\s*;",
        escape(reference)
    ))
    .captures(content)
    .map(|c| c[1].to_string())
}

fn resolve_class_reference_or_same_namespace(reference: &str, content: &str) -> String {
    if let Some(r) = resolve_class_reference(reference, content) {
        return r;
    }
    let reference = reference.trim_start_matches('\\');
    match re(r"namespace\s+([A-Za-z0-9_\\]+)\s*;").captures(content) {
        Some(ns) => format!("{}\\{reference}", &ns[1]),
        None => reference.to_string(),
    }
}

fn fqcn_to_path(fqcn: &str, plugin_path: &str, psr4: &Psr4) -> Option<PathBuf> {
    let fqcn = fqcn.trim_start_matches('\\');
    let (prefix, dir) = psr4
        .iter()
        .filter(|(p, _)| fqcn.starts_with(p.as_str()))
        .fold(None::<&(String, String)>, |best, e| match best {
            Some(b) if b.0.len() >= e.0.len() => Some(b),
            _ => Some(e),
        })?;
    let relative = fqcn[prefix.len()..].replace('\\', "/");
    Some(PathBuf::from(format!(
        "{}/{}/{relative}.php",
        plugin_path.trim_end_matches('/'),
        trim_slashes(dir)
    )))
}

fn parse_resource_fields(path: &Path, plugin_path: &str, psr4: &Psr4) -> Vec<Field> {
    let Some(content) = read(path) else {
        return Vec::new();
    };
    let component_re = re(
        r#"(?<component>TextInput|Textarea|RichEditor|Toggle|Checkbox|Select|DatePicker|DateTimePicker|ColorPicker|FileUpload|KeyValue|Repeater|Hidden|MarkdownEditor|TagsInput)::make\(\s*['"](?<name>[A-Za-z0-9_.]+)['"]\s*\)"#,
    );
    let numeric = re(r"->numeric\s*\(");
    let options_re = re(r"->options\s*\(\s*\[([^\]]*)\]\s*\)");
    let mut fields = Vec::new();
    for c in component_re.captures_iter(&content) {
        let component = c["component"].to_string();
        let name = c["name"].to_string();
        let chain = extract_method_chain(&content, c.get(0).map_or(0, |m| m.start()));
        let relation_model = (component == "Select" && name.ends_with("_id"))
            .then(|| format!("App\\Models\\{}", ucfirst(&name.replace("_id", ""))));
        let mut options = None;
        let mut options_unresolved = false;
        if component == "Select" {
            if let Some(o) = options_re.captures(chain) {
                let parsed = parse_options_array(&o[1], &content, plugin_path, psr4);
                options_unresolved =
                    parsed.is_empty() && o[1].contains("::") && o[1].contains("->value");
                options = Some(parsed);
            }
        }
        fields.push(Field {
            name,
            component,
            is_numeric: numeric.is_match(chain),
            relation_model,
            options,
            options_unresolved,
        });
    }
    fields
}

fn extract_model(content: &str) -> Option<String> {
    let c = re(r"protected\s+static\s+\??\s*string\s+\$model\s*=\s*([A-Za-z0-9\\]+)::class\s*;")
        .captures(content)?;
    let model = c[1].trim_start_matches('\\').to_string();
    if !model.contains('\\') {
        if let Some(u) =
            re(&format!(r"use\s+([A-Za-z0-9\\]+\\{})\s*;", escape(&model))).captures(content)
        {
            return Some(u[1].to_string());
        }
    }
    Some(model)
}

fn detect_filament_version(composer: &Value) -> Option<u8> {
    let packages = [
        "filament/filament",
        "filament/support",
        "filament/forms",
        "filament/tables",
        "filament/panels",
    ];
    for section in ["require", "require-dev"] {
        let Some(section) = get(composer, section) else {
            continue;
        };
        for package in packages {
            let Some(constraint) = get(section, package).and_then(Value::as_str) else {
                continue;
            };
            for v in [3u8, 4, 5] {
                if constraint.starts_with(&format!("^{v}"))
                    || constraint.starts_with(&format!("{v}."))
                {
                    return Some(v);
                }
            }
        }
    }
    None
}

fn extract_method_chain(content: &str, offset: usize) -> &str {
    let chunk = chunk(content, offset, 2000);
    let bytes = chunk.as_bytes();
    let mut depth = 0i64;
    let mut end = chunk.len();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth <= 0 {
                let rest = chunk[i + 1..].trim_start_matches([' ', '\t', '\n', '\r', '\0', '\x0B']);
                if !rest.starts_with("->") {
                    end = i + 1;
                    break;
                }
            }
        } else if depth == 0 && (b == b',' || b == b']') {
            end = i;
            break;
        }
    }
    &chunk[..end]
}

fn parse_options_array(
    s: &str,
    file_content: &str,
    plugin_path: &str,
    psr4: &Psr4,
) -> Vec<(String, String)> {
    let pair = re(concat!(
        r#"(?:['"](?<keyLiteral>[^'"]+)['"]|(?<keyEnumClass>\\?[A-Za-z_][A-Za-z0-9_\\]*)::(?<keyEnumCase>[A-Za-z_][A-Za-z0-9_]*)->value)"#,
        r"\s*=>\s*",
        r#"(?:['"](?<value>[^'"]*)['"]|[A-Za-z_][A-Za-z0-9_]*\s*\([^()]*\))"#,
    ));
    let mut options = Vec::new();
    for c in pair.captures_iter(s) {
        let key = match c.name("keyLiteral") {
            Some(k) if !k.as_str().is_empty() => k.as_str().to_string(),
            _ => {
                let case = c.name("keyEnumCase").map_or("", |m| m.as_str());
                resolve_enum_case_value(
                    c.name("keyEnumClass").map_or("", |m| m.as_str()),
                    case,
                    file_content,
                    plugin_path,
                    psr4,
                )
                .unwrap_or_else(|| case.to_string())
            }
        };
        let value = match c.name("value") {
            Some(v) if !v.as_str().is_empty() => v.as_str().to_string(),
            _ => key.clone(),
        };
        put(&mut options, key, value);
    }
    options
}

fn resolve_enum_case_value(
    class_ref: &str,
    case: &str,
    file_content: &str,
    plugin_path: &str,
    psr4: &Psr4,
) -> Option<String> {
    if psr4.is_empty() || plugin_path.is_empty() {
        return None;
    }
    let fqcn = resolve_class_reference(class_ref, file_content)
        .unwrap_or_else(|| class_ref.trim_start_matches('\\').to_string());
    let content = read(&fqcn_to_path(&fqcn, plugin_path, psr4)?)?;
    re(&format!(
        r#"case\s+{}\s*=\s*['"]([^'"]+)['"]"#,
        escape(case)
    ))
    .captures(&content)
    .map(|c| c[1].to_string())
}
