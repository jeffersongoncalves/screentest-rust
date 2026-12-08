//! Screenshot capture (`CaptureService`): Puppeteer + sharp inside the same
//! Docker image the PHP version built (`screentest-cli-capture:1`, Chrome baked
//! in), driven by the same `capture.mjs`. Named/signed routes are resolved by a
//! throwaway artisan command inside the temp project first.

use crate::config::{self, Config, R, fail_as, php_json, php_str};
use crate::proc::{self, php_binary};
use serde_json::{Map, Value, json};
use std::path::Path;

const CAPTURE_STUB: &str = include_str!("../stubs/capture.mjs.stub");
const RESOLVE_STUB: &str = include_str!("../stubs/resolve_urls.php.stub");
const DOCKERFILE: &str = include_str!("../stubs/docker/Dockerfile");
const DOCKER_PACKAGE: &str = include_str!("../stubs/docker/package.json");
const CONTAINER_OUTPUT_DIR: &str = "/app/screenshots";
const CONTAINER_SCRIPT_PATH: &str = "/app/capture.mjs";

#[derive(Clone)]
pub struct Shot {
    pub name: String,
    pub theme: String,
    pub path: String,
    pub success: bool,
    pub error: Option<String>,
    pub warning: Option<String>,
}

fn capture_fail(msg: String) -> config::Fail {
    fail_as("App\\Exceptions\\CaptureException", msg)
}

pub fn capture(config: &Config, project: &str, plugin: &str, base_url: &str) -> R<Vec<Shot>> {
    ensure_docker_image()?;
    let (url, extra_host) = docker_base_url(base_url);
    let (overrides, mut results) = resolve_route_urls(config, project)?;
    generate_capture_script(config, project, &url, &overrides)?;
    results.extend(execute_capture_script(project, extra_host.as_deref())?);
    Ok(copy_to_plugin(results, config, project, plugin))
}

/// Run the temp project's `screentest:resolve-urls` command for every
/// `route` screenshot: (name → url overrides, one failed result per theme for
/// a route that did not resolve).
type Overrides = Vec<(String, String)>;

pub fn resolve_route_urls(config: &Config, project: &str) -> R<(Overrides, Vec<Shot>)> {
    let shots: Vec<_> = config
        .screenshots
        .iter()
        .filter(|s| s.route.is_some())
        .collect();
    if shots.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let entries: Vec<Value> = shots
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "route": s.route,
                "params": s.route_params,
                "signed": s.signed,
            })
        })
        .collect();
    let script = RESOLVE_STUB.replace(
        "{{ENTRIES_B64}}",
        &base64(
            serde_json::to_string(&entries)
                .unwrap_or_default()
                .as_bytes(),
        ),
    );
    let command = format!("{project}/app/Console/Commands/ScreentestResolveUrls.php");
    if let Some(dir) = Path::new(&command).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&command, script).map_err(|e| config::fail(format!("{command}: {e}")))?;

    let res = proc::run(
        &format!("{} artisan screentest:resolve-urls", php_binary()),
        Some(project),
        120,
    )?;
    let resolved: Value = if res.ok() {
        serde_json::from_str(res.out.trim()).unwrap_or(Value::Null)
    } else {
        Value::Null
    };

    let mut overrides = Vec::new();
    let mut failures = Vec::new();
    for s in shots {
        let entry = config::get(&resolved, &s.name);
        if let Some(url) = entry.and_then(|e| config::get(e, "url")) {
            overrides.push((s.name.clone(), php_str(url)));
            continue;
        }
        let error = entry.and_then(|e| config::get(e, "error")).map_or_else(
            || format!("route resolver command did not run: {}{}", res.err, res.out),
            php_str,
        );
        for theme in &config.output.themes {
            failures.push(Shot {
                name: s.name.clone(),
                theme: theme.clone(),
                path: String::new(),
                success: false,
                error: Some(format!(
                    "could not resolve route '{}': {error}",
                    s.route.as_deref().unwrap_or_default()
                )),
                warning: None,
            });
        }
    }
    Ok((overrides, failures))
}

/// The container can't reach the host via 127.0.0.1/localhost: swap those for
/// `host.docker.internal`. A named host (Herd's *.test) stays, and the
/// container learns it via `--add-host <host>:host-gateway`.
pub fn docker_base_url(base_url: &str) -> (String, Option<String>) {
    let host = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = if host.starts_with('[') {
        host.split(']')
            .next()
            .map_or(host, |h| &host[..h.len() + 1])
    } else {
        host.split(':').next().unwrap_or(host)
    };
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    let ip = host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .is_ok();
    if host == "localhost" || ip {
        return (base_url.replace(host, "host.docker.internal"), None);
    }
    (base_url.to_string(), Some(host.to_string()))
}

fn ensure_docker_image() -> R<()> {
    let image = config::docker_image();
    let docker = config::docker_binary();
    if proc::run(&format!("{docker} image inspect {image}"), None, 30)?.ok() {
        return Ok(());
    }
    let context = docker_build_context()?;
    let build = proc::run(
        &format!("{docker} build -t {image} \"{context}\""),
        None,
        600,
    )?;
    if !build.ok() {
        return Err(capture_fail(format!(
            "Docker image build failed: {}{}",
            build.err, build.out
        )));
    }
    Ok(())
}

/// The Dockerfile ships inside the binary: write it to a cached temp folder
/// for `docker build` (the PHP version extracted it from its PHAR the same way).
fn docker_build_context() -> R<String> {
    let dir = format!(
        "{}/screentest-docker-build-{}/stubs/docker",
        config::sys_temp(),
        env!("CARGO_PKG_VERSION")
    );
    std::fs::create_dir_all(&dir).map_err(|e| config::fail(format!("{dir}: {e}")))?;
    for (name, content) in [("Dockerfile", DOCKERFILE), ("package.json", DOCKER_PACKAGE)] {
        std::fs::write(format!("{dir}/{name}"), content)
            .map_err(|e| config::fail(format!("{dir}/{name}: {e}")))?;
    }
    Ok(dir)
}

fn generate_capture_script(
    config: &Config,
    project: &str,
    base_url: &str,
    overrides: &[(String, String)],
) -> R<()> {
    let scale = config.output.scale;
    let lookup = |name: &str| overrides.iter().find(|(n, _)| n == name).map(|(_, u)| u);
    // A route that failed to resolve was already reported; it never reaches the browser.
    let shots: Vec<Value> = config
        .screenshots
        .iter()
        .filter(|s| s.route.is_none() || lookup(&s.name).is_some())
        .map(|s| {
            let before: Vec<Value> = s
                .before
                .iter()
                .map(|a| {
                    let mut m = Map::new();
                    m.insert("action".into(), json!(a.action));
                    if let Some(v) = &a.selector {
                        m.insert("selector".into(), json!(v));
                    }
                    if let Some(v) = &a.value {
                        m.insert("value".into(), json!(v));
                    }
                    if let Some(v) = a.delay {
                        m.insert("delay".into(), json!(v));
                    }
                    Value::Object(m)
                })
                .collect();
            json!({
                "name": s.name,
                "url": lookup(&s.name).cloned().or_else(|| s.url.clone()),
                "selector": s.selector,
                "before": before,
                "crop": s.crop.map(|[x, y, w, h]| json!({"x": x, "y": y, "width": w, "height": h})),
                "viewport": s.viewport.map(|(w, h, dsf)| json!({
                    "width": w,
                    "height": h,
                    "deviceScaleFactor": dsf.unwrap_or(scale),
                })),
                "fullPage": s.full_page,
                "guest": s.guest,
            })
        })
        .collect();
    let data = json!({
        "baseUrl": base_url,
        "user": {
            "email": config.seed.user.email,
            "password": config.seed.user.password,
            "model": config.seed.user.model,
        },
        "screenshots": shots,
        "themes": config.output.themes,
        "viewport": {"width": 1920, "height": 1080, "deviceScaleFactor": scale},
        "format": config.output.format,
        "outputDir": CONTAINER_OUTPUT_DIR,
        "navigationTimeout": config::navigation_timeout(),
    });
    let script = CAPTURE_STUB.replace("{{CONFIG_JSON}}", &php_json(&data, false));
    let path = format!("{project}/capture.mjs");
    std::fs::write(&path, script).map_err(|e| config::fail(format!("{path}: {e}")))
}

fn execute_capture_script(project: &str, extra_host: Option<&str>) -> R<Vec<Shot>> {
    let script = format!("{project}/capture.mjs");
    let screenshots = format!("{project}/screenshots");
    let _ = std::fs::create_dir_all(&screenshots);
    let add_host = extra_host.map_or(String::new(), |h| format!(" --add-host {h}:host-gateway"));
    let res = proc::run(
        &format!(
            "{} run --rm{add_host} -v \"{script}:{CONTAINER_SCRIPT_PATH}\" -v \"{screenshots}:{CONTAINER_OUTPUT_DIR}\" {}",
            config::docker_binary(),
            config::docker_image()
        ),
        None,
        300,
    )?;
    if !res.ok() {
        return Err(capture_fail(format!(
            "Capture script failed: {}{}",
            res.err, res.out
        )));
    }
    Ok(parse_progress(&res.out))
}

/// The capture script's JSON progress lines.
pub fn parse_progress(stdout: &str) -> Vec<Shot> {
    let mut results = Vec::new();
    for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(data) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if !data.is_object() || data.get("type").and_then(Value::as_str) != Some("progress") {
            continue;
        }
        let field = |k: &str| config::get(&data, k).map(php_str);
        match data.get("status").and_then(Value::as_str) {
            Some("done") => results.push(Shot {
                name: field("name").unwrap_or_default(),
                theme: field("theme").unwrap_or_default(),
                path: field("path").unwrap_or_default(),
                success: true,
                error: None,
                warning: field("warning"),
            }),
            Some("error") => results.push(Shot {
                name: field("name").unwrap_or_default(),
                theme: field("theme").unwrap_or_default(),
                path: String::new(),
                success: false,
                error: Some(field("error").unwrap_or_else(|| "Unknown error".into())),
                warning: None,
            }),
            _ => {}
        }
    }
    results
}

fn copy_to_plugin(results: Vec<Shot>, config: &Config, project: &str, plugin: &str) -> Vec<Shot> {
    let dir = &config.output.directory;
    let format = &config.output.format;
    results
        .into_iter()
        .map(|r| {
            if !r.success {
                return r;
            }
            let file = format!("{}.{format}", r.name);
            let source = format!("{project}/screenshots/{}/{file}", r.theme);
            let target_dir = format!("{plugin}/{dir}/{}", r.theme);
            let _ = std::fs::create_dir_all(&target_dir);
            if Path::new(&source).exists() {
                let _ = std::fs::copy(&source, format!("{target_dir}/{file}"));
            }
            Shot {
                path: format!("{dir}/{}/{file}", r.theme),
                ..r
            }
        })
        .collect()
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_php() {
        assert_eq!(base64(b"[{\"a\":1}]"), "W3siYSI6MX1d");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"a"), "YQ==");
    }

    #[test]
    fn docker_base_url_swaps_loopback_hosts_only() {
        assert_eq!(
            docker_base_url("http://127.0.0.1:8787"),
            ("http://host.docker.internal:8787".into(), None)
        );
        assert_eq!(
            docker_base_url("http://localhost:8000"),
            ("http://host.docker.internal:8000".into(), None)
        );
        assert_eq!(
            docker_base_url("http://screentest-temp.test"),
            (
                "http://screentest-temp.test".into(),
                Some("screentest-temp.test".into())
            )
        );
    }

    #[test]
    fn the_resolver_signs_absolute_urls() {
        assert!(!RESOLVE_STUB.contains("null, false"));
        assert!(RESOLVE_STUB.contains("URL::signedRoute($entry['route'], $entry['params'])"));
        assert!(RESOLVE_STUB.contains("config('app.url')"));
    }
}
