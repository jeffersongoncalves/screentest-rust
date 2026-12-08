//! The throwaway Laravel + Filament project (`ProjectService`): create it with
//! Composer, install the plugin through a path repository, register plugins in
//! panels, publish, migrate, build assets, and serve it (Herd or `php -S`).

use crate::config::{self, Config, R, fail, php_json};
use crate::proc::{self, escape_arg, php_binary, run_or_fail};
use regex_lite::{NoExpand, Regex};
use serde_json::Value;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

fn is_dir(p: &str) -> bool {
    Path::new(p).is_dir()
}

fn read(p: &str) -> String {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn write(p: &str, content: &str) -> R<()> {
    std::fs::write(p, content).map_err(|e| fail(format!("{p}: {e}")))
}

pub fn create(config: &Config) -> R<String> {
    let temp = resolve_temp_directory()?;
    if is_dir(&temp) {
        remove(&temp);
    }
    // filakit.version (e.g. "dev-main") installs unreleased kit changes instead of the latest tag
    let version = config
        .kit_version
        .as_deref()
        .map_or(String::new(), |v| format!(" {}", escape_arg(v)));
    run_or_fail(
        &format!(
            "{} create-project {} {temp}{version} --no-interaction --prefer-dist",
            proc::composer_binary(),
            config.kit
        ),
        None,
        600,
    )?;
    ensure_environment(&temp, config)?;
    Ok(temp)
}

pub fn install_plugin(config: &Config, project: &str, plugin: &str) -> R<()> {
    let path = format!("{project}/composer.json");
    let mut composer: Value = serde_json::from_str(&read(&path)).unwrap_or(Value::Null);
    if !composer.is_object() {
        composer = Value::Object(Default::default());
    }
    let repos = composer
        .as_object_mut()
        .expect("object")
        .entry("repositories")
        .or_insert_with(|| Value::Array(Vec::new()));
    let entry = serde_json::json!({"type": "path", "url": plugin, "options": {"symlink": true}});
    match repos {
        Value::Array(a) => a.push(entry),
        Value::Object(o) => {
            let next = o
                .keys()
                .filter_map(|k| k.parse::<usize>().ok())
                .max()
                .map_or(0, |n| n + 1);
            o.insert(next.to_string(), entry);
        }
        other => *other = Value::Array(vec![entry]),
    }
    write(&path, &format!("{}\n", php_json(&composer, false)))?;

    run_or_fail(
        &format!(
            "{} require {} @dev --no-interaction",
            proc::composer_binary(),
            config.plugin_package
        ),
        Some(project),
        300,
    )?;
    for package in &config.extra_packages {
        run_or_fail(
            &format!(
                "{} require {package} --no-interaction",
                proc::composer_binary()
            ),
            Some(project),
            300,
        )?;
    }
    Ok(())
}

pub fn register_plugins(config: &Config, project: &str) -> R<()> {
    for (class, panel) in &config.plugins {
        register_plugin(class, panel, project)?;
    }
    Ok(())
}

pub fn publish_assets(config: &Config, project: &str) -> R<()> {
    for tag in &config.publish {
        run_or_fail(
            &format!("{} artisan vendor:publish --tag={tag}", php_binary()),
            Some(project),
            120,
        )?;
    }
    Ok(())
}

pub fn run_post_install_commands(config: &Config, project: &str) -> R<()> {
    for command in &config.post_install_commands {
        run_or_fail(
            &format!("{} artisan {command}", php_binary()),
            Some(project),
            120,
        )?;
    }
    Ok(())
}

pub fn build_assets(project: &str) -> R<()> {
    let pnpm = config::pnpm_binary();
    run_or_fail(&format!("{pnpm} install"), Some(project), 300)?;
    run_or_fail(&format!("{pnpm} build"), Some(project), 300)?;
    Ok(())
}

pub fn needs_server() -> R<bool> {
    Ok(!is_herd_enabled()?)
}

fn server_logs() -> (String, String) {
    let dir = format!("{}/screentest-debug", config::sys_temp());
    let _ = std::fs::create_dir_all(&dir);
    (
        format!("{dir}/server-stdout.log"),
        format!("{dir}/server-stderr.log"),
    )
}

fn log_detail(stdout_log: &str, stderr_log: &str) -> String {
    let mut detail = String::new();
    let stdout = read(stdout_log).trim().to_string();
    let stderr = read(stderr_log).trim().to_string();
    if !stdout.is_empty() {
        detail.push_str(&format!("\nServer stdout: {stdout}"));
    }
    if !stderr.is_empty() {
        detail.push_str(&format!("\nServer stderr: {stderr}"));
    }
    detail
}

pub fn start_server(project: &str) -> R<Child> {
    let host = config::server_host();
    let port = config::server_port();
    let timeout = config::startup_timeout();

    // Kill any leftover process on this port from a previous run
    kill_process_on_port(port);

    let base = project.replace('\\', "/");
    let cmd = format!(
        "{} -S {host}:{port} {base}/server.php -t {base}/public",
        php_binary()
    );
    let (stdout_log, stderr_log) = server_logs();
    let file = |p: &str| {
        std::fs::File::create(p)
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null())
    };
    let mut child = proc::shell(&cmd)
        .current_dir(project)
        .stdin(Stdio::null())
        .stdout(file(&stdout_log))
        .stderr(file(&stderr_log))
        .spawn()
        .map_err(|_| fail(format!("Failed to start server with: {cmd}")))?;

    // Give the process a moment to start or fail
    std::thread::sleep(Duration::from_secs(1));
    if let Ok(Some(status)) = child.try_wait() {
        return Err(fail(format!(
            "Server process exited immediately (exit code: {}).{}\nCommand: {cmd}\nCwd: {project}",
            status.code().unwrap_or(-1),
            log_detail(&stdout_log, &stderr_log)
        )));
    }

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(timeout.max(0) as u64) {
        if connect(&host, port) {
            return Ok(child);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(fail(format!(
        "Server failed to start within {timeout} seconds at http://{host}:{port}{}",
        log_detail(&stdout_log, &stderr_log)
    )))
}

fn connect(host: &str, port: i64) -> bool {
    use std::net::ToSocketAddrs;
    let Ok(addrs) = (host, port as u16).to_socket_addrs() else {
        return false;
    };
    addrs
        .into_iter()
        .any(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(2)).is_ok())
}

/// Any HTTP response (even a 404 at the bare root) means the server answers.
pub fn responds(url: &str, timeout: Duration) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into();
    agent.get(url).call().map(|_| ()).map_err(|e| e.to_string())
}

pub fn wait_for_herd(project: &str) -> R<()> {
    let url = base_url(project)?;
    let timeout = config::startup_timeout();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(timeout.max(0) as u64) {
        if responds(&url, Duration::from_secs(5)).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(fail(format!(
        "Herd site failed to respond within {timeout} seconds at {url}"
    )))
}

pub fn stop_server(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
    // Always kill by port as fallback (killing the shell may not kill php itself)
    kill_process_on_port(config::server_port());
}

/// `rmdir /s /q` / `rm -rf` (symlinked plugin dirs), then a fallback.
fn remove(path: &str) {
    let line = if cfg!(windows) {
        format!("rmdir /s /q \"{}\"", path.replace('/', "\\"))
    } else {
        format!("rm -rf {path}")
    };
    let _ = proc::run(&line, None, 120);
    if is_dir(path) {
        let _ = std::fs::remove_dir_all(path);
    }
}

pub fn cleanup(project: &str) {
    if is_dir(project) {
        remove(project);
    }
}

pub fn base_url(project: &str) -> R<String> {
    if is_herd_enabled()? {
        let (_, tld) = herd_config().unwrap_or_default();
        let dirname = project
            .replace('\\', "/")
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string();
        return Ok(format!("http://{dirname}.{tld}"));
    }
    Ok(format!(
        "http://{}:{}",
        config::server_host(),
        config::server_port()
    ))
}

pub fn is_herd_enabled() -> R<bool> {
    match config::herd_enabled().to_lowercase().as_str() {
        "false" | "(false)" => Ok(false),
        "true" | "(true)" => {
            if herd_config().is_none() {
                return Err(fail(
                    "Herd is configured as enabled but could not be detected. Check your Herd installation or set SCREENTEST_HERD_ENABLED=false.",
                ));
            }
            Ok(true)
        }
        _ => Ok(herd_config().is_some()),
    }
}

/// (directory, tld) of Laravel Herd: SCREENTEST_HERD_DIR/TLD, else Herd's valet config.
pub fn herd_config() -> Option<(String, String)> {
    let tld = config::herd_tld().filter(|t| !t.is_empty());
    if let Some(dir) = config::herd_dir().filter(|d| !d.is_empty() && is_dir(d)) {
        return Some((dir.replace('\\', "/"), tld.unwrap_or_else(|| "test".into())));
    }
    let home = config::home();
    let valet: Value = serde_json::from_str(&read(&format!(
        "{home}/.config/herd/config/valet/config.json"
    )))
    .ok()?;
    let paths: Vec<String> = config::items(config::get(&valet, "paths")?)
        .into_iter()
        .map(|p| config::php_str(p).replace('\\', "/"))
        .collect();
    // Prefer the ~/Herd directory over other parked paths, else the last one
    let dir = paths
        .iter()
        .find(|p| **p == format!("{home}/Herd"))
        .or(paths.last())?
        .clone();
    if !is_dir(&dir) {
        return None;
    }
    let tld = tld
        .unwrap_or_else(|| config::get(&valet, "tld").map_or("test".to_string(), config::php_str));
    Some((dir, tld))
}

pub fn resolve_temp_directory() -> R<String> {
    let temp = config::temp_directory().replace('\\', "/");
    if is_herd_enabled()? {
        let (dir, _) = herd_config().unwrap_or_default();
        let name = temp.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        return Ok(format!("{dir}/{name}"));
    }
    Ok(temp)
}

/// Replace every `^KEY=...$` line, or append `KEY=value`.
fn set_env(content: &str, key: &str, value: &str) -> String {
    let line = Regex::new(&format!("(?m)^{}=.*$", regex_lite::escape(key))).expect("regex");
    let replacement = format!("{key}={value}");
    if line.is_match(content) {
        line.replace_all(content, NoExpand(&replacement))
            .into_owned()
    } else {
        format!("{content}\n{replacement}\n")
    }
}

fn ensure_environment(project: &str, config: &Config) -> R<()> {
    let env_path = format!("{project}/.env");
    let example = format!("{project}/.env.example");
    if !Path::new(&env_path).exists() && Path::new(&example).exists() {
        let _ = std::fs::copy(&example, &env_path);
    }
    if !Path::new(&env_path).exists() {
        return Err(fail(format!(
            "No .env file found at {project}. The project template may be misconfigured."
        )));
    }

    let mut env = read(&env_path);
    env = set_env(&env, "APP_URL", &base_url(project)?);
    // Disable debugbar for clean screenshots
    env = set_env(&env, "DEBUGBAR_ENABLED", "false");
    // Plugin-specific overrides from screentest.json's install.env
    for (key, value) in &config.env {
        env = set_env(&env, key, value);
    }
    write(&env_path, &env)?;

    let empty_key = Regex::new(r"(?m)^APP_KEY=\s*$").expect("regex");
    if empty_key.is_match(&env) || !env.contains("APP_KEY=") {
        run_or_fail(
            &format!("{} artisan key:generate --force", php_binary()),
            Some(project),
            120,
        )?;
    }

    // Theme mode System, so prefers-color-scheme drives the light/dark captures.
    // Every config file is checked: kits rename filakit.php.
    let mut files: Vec<_> = std::fs::read_dir(format!("{project}/config"))
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    for path in files {
        if path.extension().is_some_and(|e| e == "php") {
            let p = path.display().to_string();
            let content = read(&p);
            if content.contains("ThemeMode::Light") || content.contains("ThemeMode::Dark") {
                write(
                    &p,
                    &content
                        .replace("ThemeMode::Light", "ThemeMode::System")
                        .replace("ThemeMode::Dark", "ThemeMode::System"),
                )?;
            }
        }
    }
    Ok(())
}

fn register_plugin(class: &str, panel: &str, project: &str) -> R<()> {
    let Some(provider) = find_panel_provider(panel, project) else {
        return Err(fail(format!("Panel provider not found for panel: {panel}")));
    };
    let mut content = read(&provider);
    let short = config::class_basename(class);
    let use_statement = format!("use {class};");
    if !content.contains(&use_statement) {
        content = Regex::new(r"(namespace\s+[^;]+;\s*\n)")
            .expect("regex")
            .replace_all(&content, |c: &regex_lite::Captures| {
                format!("{}\n{use_statement}\n", &c[1])
            })
            .into_owned();
    }
    let call = format!("->plugin({short}::make())");
    if content.contains(&call) {
        return write(&provider, &content);
    }

    // Insert ->plugin() before a safe anchor of the panel builder chain
    let anchors = [
        "->middleware(",
        "->authMiddleware(",
        "->pages([",
        "->widgets([",
    ];
    if let Some(pos) = anchors.iter().find_map(|a| content.find(a)) {
        let line_start = content[..pos].rfind('\n').map_or(0, |i| i + 1);
        let indent = " ".repeat(pos - line_start);
        content = format!("{}{call}\n{indent}{}", &content[..pos], &content[pos..]);
    } else {
        // Fallback: before the last semicolon of the panel method
        content = Regex::new(r"(?m)(return\s+\$panel[\s\S]*?)(;\s*\})")
            .expect("regex")
            .replacen(&content, 1, |c: &regex_lite::Captures| {
                format!("{}\n            {call}{}", &c[1], &c[2])
            })
            .into_owned();
    }
    write(&provider, &content)
}

fn find_panel_provider(panel: &str, project: &str) -> Option<String> {
    let dir = format!("{project}/app/Providers/Filament/");
    if !is_dir(&dir) {
        return None;
    }
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file() && !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    files.sort();
    let id = format!("->id('{panel}')");
    for path in files {
        let p = path.display().to_string();
        if read(&p).contains(&id) {
            return Some(p);
        }
    }
    let expected = format!("{dir}{}PanelProvider.php", config::ucfirst(panel));
    Path::new(&expected).exists().then_some(expected)
}

fn kill_process_on_port(port: i64) {
    if cfg!(windows) {
        let Ok(res) = proc::run(&format!("netstat -ano | findstr :{port}"), None, 30) else {
            return;
        };
        let listening = Regex::new(r"LISTENING\s+(\d+)").expect("regex");
        let mut pids: Vec<u64> = Vec::new();
        for c in listening.captures_iter(&res.out) {
            let pid: u64 = c[1].parse().unwrap_or(0);
            if pid > 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        for pid in pids {
            let _ = proc::run(&format!("taskkill /F /T /PID {pid} 2>NUL"), None, 30);
        }
    } else {
        let _ = proc::run(
            &format!("lsof -ti:{port} 2>/dev/null | xargs kill -9 2>/dev/null"),
            None,
            30,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_or_appends_env_lines() {
        assert_eq!(
            set_env("APP_URL=http://x\nFOO=1", "APP_URL", "http://y"),
            "APP_URL=http://y\nFOO=1"
        );
        assert_eq!(set_env("FOO=1", "BAR", "$1"), "FOO=1\nBAR=$1\n");
    }

    #[test]
    fn registers_a_plugin_before_the_middleware_anchor() {
        let dir =
            std::env::temp_dir().join(format!("screentest-unit-register-{}", std::process::id()));
        let providers = dir.join("app/Providers/Filament");
        std::fs::create_dir_all(&providers).unwrap();
        std::fs::write(
            providers.join("AdminPanelProvider.php"),
            "<?php\n\nnamespace App\\Providers\\Filament;\n\nclass AdminPanelProvider\n{\n    public function panel($panel)\n    {\n        return $panel\n            ->id('admin')\n            ->middleware([]);\n    }\n}\n",
        )
        .unwrap();
        let project = dir.display().to_string();
        register_plugin("Acme\\Blog\\BlogPlugin", "admin", &project).unwrap();
        let content = read(&format!(
            "{project}/app/Providers/Filament/AdminPanelProvider.php"
        ));
        assert!(
            content
                .contains("namespace App\\Providers\\Filament;\n\n\nuse Acme\\Blog\\BlogPlugin;\n")
        );
        assert!(
            content.contains(
                "            ->plugin(BlogPlugin::make())\n            ->middleware([]);"
            )
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
