//! `screentest.json` (validation + typed view, same defaults as the PHP DTOs),
//! the `SCREENTEST_*` environment settings, and PHP-compatible JSON output.

use serde_json::{Map, Value};
use std::fmt;

/// An error carrying the PHP exception class it stands for, so uncaught ones
/// render like Laravel Zero's (Collision) output.
#[derive(Debug)]
pub struct Fail {
    pub class: &'static str,
    pub msg: String,
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

pub type R<T> = Result<T, Fail>;

pub fn fail(msg: impl Into<String>) -> Fail {
    Fail {
        class: "RuntimeException",
        msg: msg.into(),
    }
}

pub fn fail_as(class: &'static str, msg: impl Into<String>) -> Fail {
    Fail {
        class,
        msg: msg.into(),
    }
}

// ---- settings (config/screentest.php) ----

/// Laravel's `env()`: unset → None, `null`/`(null)` → None, `empty` → "".
pub fn env(key: &str) -> Option<String> {
    let v = std::env::var(key).ok()?;
    match v.to_lowercase().as_str() {
        "null" | "(null)" => None,
        "empty" | "(empty)" => Some(String::new()),
        _ => Some(v),
    }
}

fn env_or(key: &str, default: &str) -> String {
    env(key).unwrap_or_else(|| default.to_string())
}

/// `(int) env(KEY, default)`: PHP's int cast keeps the leading digits.
fn env_int(key: &str, default: i64) -> i64 {
    env(key).map_or(default, |v| php_int(&v))
}

pub fn php_int(s: &str) -> i64 {
    let s = s.trim_start();
    let (sign, digits) = match s.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, s.strip_prefix('+').unwrap_or(s)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    sign * digits[..end].parse::<i64>().unwrap_or(0)
}

pub fn php_setting() -> String {
    env_or("SCREENTEST_PHP_BINARY", "php")
}
pub fn composer_setting() -> String {
    env_or("SCREENTEST_COMPOSER_BINARY", "composer")
}
pub fn pnpm_binary() -> String {
    env_or("SCREENTEST_PNPM_BINARY", "pnpm")
}
pub fn docker_binary() -> String {
    env_or("SCREENTEST_DOCKER_BINARY", "docker")
}
pub fn docker_image() -> String {
    env_or("SCREENTEST_DOCKER_IMAGE", "screentest-cli-capture:1")
}
pub fn herd_enabled() -> String {
    env_or("SCREENTEST_HERD_ENABLED", "auto")
}
pub fn herd_dir() -> Option<String> {
    env("SCREENTEST_HERD_DIR")
}
pub fn herd_tld() -> Option<String> {
    env("SCREENTEST_HERD_TLD")
}
pub fn server_host() -> String {
    env_or("SCREENTEST_SERVER_HOST", "127.0.0.1")
}
pub fn server_port() -> i64 {
    env_int("SCREENTEST_SERVER_PORT", 8787)
}
pub fn startup_timeout() -> i64 {
    env_int("SCREENTEST_SERVER_TIMEOUT", 30)
}
pub fn navigation_timeout() -> i64 {
    env_int("SCREENTEST_NAV_TIMEOUT", 30000)
}

/// `sys_get_temp_dir()` with forward slashes and no trailing separator.
pub fn sys_temp() -> String {
    std::env::temp_dir()
        .display()
        .to_string()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

pub fn temp_directory() -> String {
    env("SCREENTEST_TEMP_DIR").unwrap_or_else(|| format!("{}/screentest-temp", sys_temp()))
}

/// `getenv('USERPROFILE') ?: getenv('HOME')`, with forward slashes.
pub fn home() -> String {
    std::env::var("USERPROFILE")
        .ok()
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var("HOME").ok())
        .unwrap_or_default()
        .replace('\\', "/")
}

// ---- PHP value helpers ----

/// `isset($v[$key])`: present and not null.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|x| !x.is_null())
}

/// PHP string conversion of a scalar (`(string) $v`).
pub fn php_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) | Value::Null => String::new(),
        Value::Number(n) => php_number(n),
        _ => "Array".into(),
    }
}

pub fn php_number(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if !n.is_i64() && !n.is_u64() && f.fract() == 0.0 && f.abs() < 1e15 => {
            format!("{}", f as i64)
        }
        _ => n.to_string(),
    }
}

/// PHP truthiness.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty() && s != "0",
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Number(n) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Value::Bool(b) => i64::from(*b),
        Value::String(s) => php_int(s),
        _ => 0,
    }
}

fn str_or(v: &Value, key: &str, default: &str) -> String {
    get(v, key).map_or(default.to_string(), php_str)
}

fn opt_str(v: &Value, key: &str) -> Option<String> {
    get(v, key).map(php_str)
}

fn bool_or(v: &Value, key: &str, default: bool) -> bool {
    get(v, key).map_or(default, truthy)
}

/// The values of a JSON array or object (PHP arrays are both).
pub fn items(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o.values().collect(),
        _ => Vec::new(),
    }
}

fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    v.map(|v| items(v).into_iter().map(php_str).collect())
}

/// `class_basename()`.
pub fn class_basename(class: &str) -> String {
    class
        .replace('\\', "/")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

pub fn ucfirst(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// ---- typed config ----

pub struct Config {
    pub plugin_name: String,
    pub plugin_package: String,
    pub kit: String,
    pub kit_version: Option<String>,
    pub extra_packages: Vec<String>,
    pub plugins: Vec<(String, String)>,
    pub publish: Vec<String>,
    pub post_install_commands: Vec<String>,
    pub env: Vec<(String, String)>,
    pub seed: Seed,
    pub screenshots: Vec<Shot>,
    pub output: Output,
    pub readme: Readme,
}

pub struct Seed {
    pub auto_detect: bool,
    pub user: User,
    pub models: Vec<ModelSeed>,
}

pub struct User {
    pub email: String,
    pub password: String,
    pub name: String,
    pub model: String,
}

pub struct ModelSeed {
    pub model: String,
    pub count: i64,
    pub attributes: Option<Vec<(String, Value)>>,
    pub after_resources: bool,
}

pub struct Shot {
    pub name: String,
    pub url: Option<String>,
    pub route: Option<String>,
    pub route_params: Value,
    pub signed: bool,
    pub selector: String,
    pub viewport: Option<(i64, i64, Option<i64>)>,
    pub before: Vec<Before>,
    pub crop: Option<[i64; 4]>,
    pub full_page: bool,
    pub guest: bool,
}

pub struct Before {
    pub action: String,
    pub selector: Option<String>,
    pub value: Option<String>,
    pub delay: Option<i64>,
}

#[derive(Clone)]
pub struct Output {
    pub directory: String,
    pub themes: Vec<String>,
    pub format: String,
    pub scale: i64,
}

pub struct Readme {
    pub update: bool,
    pub section_marker: String,
    pub template: String,
}

const ACTIONS: [&str; 8] = [
    "click",
    "hover",
    "wait",
    "type",
    "select",
    "scroll",
    "scrollToBottom",
    "screenshot",
];

pub fn config_path(plugin_path: &str) -> String {
    format!(
        "{}{}screentest.json",
        plugin_path.trim_end_matches(['/', '\\']),
        std::path::MAIN_SEPARATOR
    )
}

/// `ConfigService::load()`.
pub fn load(plugin_path: &str) -> R<Config> {
    let path = config_path(plugin_path);
    if !std::path::Path::new(&path).exists() {
        return Err(fail_as(
            "App\\Exceptions\\ConfigNotFoundException",
            format!("Configuration file not found at: {path}"),
        ));
    }
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let parsed = serde_json::from_str::<Value>(&raw);
    if !raw.trim().is_empty() && parsed.is_err() {
        return Err(validation(&["Invalid JSON: Syntax error".to_string()]));
    }
    let data = match parsed {
        Ok(v @ Value::Object(_)) => v,
        _ => Value::Object(Map::new()),
    };
    let errors = validate(&data);
    if !errors.is_empty() {
        return Err(validation(&errors));
    }
    from_value(&data)
}

fn validation(errors: &[String]) -> Fail {
    fail_as(
        "App\\Exceptions\\ConfigValidationException",
        format!("Configuration validation failed: {}", errors.join("; ")),
    )
}

pub fn validate(data: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    match get(data, "plugin") {
        None => errors.push("Missing required field: plugin".to_string()),
        Some(p) => {
            if get(p, "name").is_none() || !p.is_object() {
                errors.push("Missing required field: plugin.name".into());
            }
            if get(p, "package").is_none() || !p.is_object() {
                errors.push("Missing required field: plugin.package".into());
            }
        }
    }
    if let Some(shots) = get(data, "screenshots") {
        if !shots.is_array() && !shots.is_object() {
            errors.push("Field \"screenshots\" must be an array".into());
        }
        let entries: Vec<(String, &Value)> = match shots {
            Value::Array(a) => a
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v))
                .collect(),
            Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v)).collect(),
            _ => Vec::new(),
        };
        for (i, shot) in entries {
            let has = |k: &str| shot.is_object() && get(shot, k).is_some();
            if !has("name") {
                errors.push(format!("Missing required field: screenshots[{i}].name"));
            }
            if !has("url") && !has("route") {
                errors.push(format!(
                    "Missing required field: screenshots[{i}].url (or screenshots[{i}].route)"
                ));
            }
        }
    }
    if let Some(themes) = get(data, "output").and_then(|o| get(o, "themes")) {
        for theme in items(themes) {
            if !matches!(theme.as_str(), Some("light" | "dark")) {
                errors.push(format!(
                    "Invalid theme: {}. Must be one of: light, dark",
                    php_str(theme)
                ));
            }
        }
    }
    if let Some(format) = get(data, "output").and_then(|o| get(o, "format")) {
        if !matches!(format.as_str(), Some("png" | "jpg" | "webp")) {
            errors.push(format!(
                "Invalid format: {}. Must be one of: png, jpg, webp",
                php_str(format)
            ));
        }
    }
    errors
}

pub fn from_value(data: &Value) -> R<Config> {
    let null = Value::Null;
    let plugin = get(data, "plugin").unwrap_or(&null);
    let filakit = get(data, "filakit").unwrap_or(&null);
    let install = get(data, "install").unwrap_or(&null);
    let seed = get(data, "seed").unwrap_or(&null);
    let output = get(data, "output").unwrap_or(&null);
    let readme = get(data, "readme").unwrap_or(&null);
    let user = get(seed, "user").unwrap_or(&null);

    let mut screenshots = Vec::new();
    for s in get(data, "screenshots").map(items).unwrap_or_default() {
        let mut before = Vec::new();
        for a in get(s, "before").map(items).unwrap_or_default() {
            let action = str_or(a, "action", "");
            if !ACTIONS.contains(&action.as_str()) {
                return Err(fail_as(
                    "ValueError",
                    format!(
                        "\"{action}\" is not a valid backing value for enum App\\Enums\\BeforeActionType"
                    ),
                ));
            }
            before.push(Before {
                action,
                selector: opt_str(a, "selector"),
                value: opt_str(a, "value"),
                delay: get(a, "delay").map(int),
            });
        }
        screenshots.push(Shot {
            name: str_or(s, "name", ""),
            url: opt_str(s, "url"),
            route: opt_str(s, "route"),
            route_params: get(s, "routeParams")
                .cloned()
                .unwrap_or(Value::Array(Vec::new())),
            signed: bool_or(s, "signed", false),
            selector: str_or(s, "selector", "body"),
            viewport: get(s, "viewport").map(|v| {
                (
                    get(v, "width").map_or(1920, int),
                    get(v, "height").map_or(1080, int),
                    get(v, "deviceScaleFactor").map(int),
                )
            }),
            before,
            crop: get(s, "crop")
                .map(|c| ["x", "y", "width", "height"].map(|k| get(c, k).map_or(0, int))),
            full_page: bool_or(s, "fullPage", false),
            guest: bool_or(s, "guest", false),
        });
    }

    Ok(Config {
        plugin_name: str_or(plugin, "name", ""),
        plugin_package: str_or(plugin, "package", ""),
        kit: str_or(filakit, "kit", "filakitphp/basev5"),
        kit_version: opt_str(filakit, "version"),
        extra_packages: strings(get(install, "extra_packages")).unwrap_or_default(),
        plugins: get(install, "plugins")
            .map(items)
            .unwrap_or_default()
            .into_iter()
            .map(|p| (str_or(p, "class", ""), str_or(p, "panel", "admin")))
            .collect(),
        publish: strings(get(install, "publish")).unwrap_or_default(),
        post_install_commands: strings(get(install, "post_install_commands"))
            .unwrap_or_else(|| vec!["migrate".to_string()]),
        env: match get(install, "env") {
            Some(Value::Object(o)) => o.iter().map(|(k, v)| (k.clone(), php_str(v))).collect(),
            Some(Value::Array(a)) => a
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), php_str(v)))
                .collect(),
            _ => Vec::new(),
        },
        seed: Seed {
            auto_detect: get(seed, "auto_detect")
                .or_else(|| get(seed, "autoDetect"))
                .is_none_or(truthy),
            user: User {
                email: str_or(user, "email", "admin@example.com"),
                password: str_or(user, "password", "password"),
                name: str_or(user, "name", "Admin User"),
                model: str_or(user, "model", "App\\Models\\User"),
            },
            models: get(seed, "models")
                .map(items)
                .unwrap_or_default()
                .into_iter()
                .map(|m| ModelSeed {
                    model: str_or(m, "model", ""),
                    count: get(m, "count").map_or(10, int),
                    attributes: get(m, "attributes").map(|a| match a {
                        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                        Value::Array(l) => l
                            .iter()
                            .enumerate()
                            .map(|(i, v)| (i.to_string(), v.clone()))
                            .collect(),
                        _ => Vec::new(),
                    }),
                    after_resources: bool_or(m, "after_resources", false),
                })
                .collect(),
        },
        screenshots,
        output: Output {
            directory: str_or(output, "directory", "screenshots"),
            themes: strings(get(output, "themes"))
                .unwrap_or_else(|| vec!["light".into(), "dark".into()]),
            format: str_or(output, "format", "png"),
            scale: get(output, "scale").map_or(3, int),
        },
        readme: Readme {
            update: bool_or(readme, "update", false),
            section_marker: str_or(readme, "section_marker", "<!-- SCREENSHOTS -->"),
            template: str_or(readme, "template", "table"),
        },
    })
}

/// `ConfigService::loadRaw()`: the raw JSON object, or None.
pub fn load_raw(plugin_path: &str) -> Option<Value> {
    let raw = std::fs::read_to_string(config_path(plugin_path)).ok()?;
    match serde_json::from_str::<Value>(&raw).ok()? {
        v @ (Value::Object(_) | Value::Array(_)) => Some(v),
        _ => None,
    }
}

// ---- PHP json_encode ----

/// `json_encode($v, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES [| JSON_UNESCAPED_UNICODE])`:
/// 4-space indent, and an empty object comes out as `[]` (PHP decodes `{}`
/// into an empty array).
pub fn php_json(v: &Value, unescaped_unicode: bool) -> String {
    fn phpify(v: &Value) -> Value {
        match v {
            Value::Object(o) if o.is_empty() => Value::Array(Vec::new()),
            Value::Object(o) => {
                Value::Object(o.iter().map(|(k, v)| (k.clone(), phpify(v))).collect())
            }
            Value::Array(a) => Value::Array(a.iter().map(phpify).collect()),
            v => v.clone(),
        }
    }
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(&phpify(v), &mut ser).expect("json");
    let s = String::from_utf8(buf).expect("utf8");
    if unescaped_unicode {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_both_auto_detect_spellings() {
        let cfg = |seed: Value| {
            from_value(&json!({"plugin": {"name": "a", "package": "b"}, "seed": seed})).unwrap()
        };
        assert!(!cfg(json!({"auto_detect": false})).seed.auto_detect);
        assert!(!cfg(json!({"autoDetect": false})).seed.auto_detect);
        assert!(cfg(json!({})).seed.auto_detect);
    }

    #[test]
    fn validates_like_the_php_version() {
        let errors = validate(&json!({
            "plugin": {"name": "x"},
            "screenshots": [{"url": "/a"}, {"name": "b"}],
            "output": {"themes": ["light", "blue"], "format": "gif"}
        }));
        assert_eq!(
            errors,
            [
                "Missing required field: plugin.package",
                "Missing required field: screenshots[0].name",
                "Missing required field: screenshots[1].url (or screenshots[1].route)",
                "Invalid theme: blue. Must be one of: light, dark",
                "Invalid format: gif. Must be one of: png, jpg, webp",
            ]
        );
        assert_eq!(validate(&json!({})), ["Missing required field: plugin"]);
    }

    #[test]
    fn json_like_php() {
        let v = json!({"a": {}, "b": [1, {"c": "d/é"}]});
        assert_eq!(
            php_json(&v, false),
            "{\n    \"a\": [],\n    \"b\": [\n        1,\n        {\n            \"c\": \"d/\\u00e9\"\n        }\n    ]\n}"
        );
        assert!(php_json(&v, true).contains("\"d/é\""));
    }

    #[test]
    fn php_helpers() {
        assert_eq!(php_int("30s"), 30);
        assert_eq!(php_int("abc"), 0);
        assert_eq!(class_basename("App\\Models\\User"), "User");
        assert_eq!(php_str(&json!(1.0)), "1");
        assert_eq!(php_str(&json!(true)), "1");
    }
}
