//! External commands (`ProcessService`). Every command is a shell line, like
//! Laravel's `Process::run($string)`: `cmd /D /S /C` on Windows (composer,
//! php and pnpm are `.bat`/`.cmd` shims there, and the binaries may be quoted
//! paths), `sh -c` elsewhere.

use crate::config::{self, R, fail_as};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Res {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Res {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

pub fn shell(line: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut p = Command::new("cmd");
        p.arg("/D")
            .arg("/S")
            .arg("/C")
            .raw_arg(format!("\"{line}\""));
        p
    }
    #[cfg(not(windows))]
    {
        let mut p = Command::new("sh");
        p.arg("-c").arg(line);
        p
    }
}

/// Run a shell line, capturing its output; past `timeout` seconds the process
/// is killed and the run fails like Symfony's ProcessTimedOutException.
pub fn run(line: &str, cwd: Option<&str>, timeout: u64) -> R<Res> {
    let mut p = shell(line);
    if let Some(dir) = cwd.filter(|d| !d.is_empty()) {
        p.current_dir(dir);
    }
    let mut child = p
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| config::fail(format!("{line}: {e}")))?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let status = wait(&mut child, timeout);
    let Some(status) = status else {
        // ponytail: kills the shell only; a grandchild may outlive it (the PHP version had the same ceiling)
        let _ = child.kill();
        let _ = child.wait();
        return Err(fail_as(
            "Symfony\\Component\\Process\\Exception\\ProcessTimedOutException",
            format!("The process \"{line}\" exceeded the timeout of {timeout} seconds."),
        ));
    };
    Ok(Res {
        code: status.code().unwrap_or(-1),
        out: out.join().unwrap_or_default(),
        err: err.join().unwrap_or_default(),
    })
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

fn wait(child: &mut Child, timeout: u64) -> Option<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if start.elapsed() >= Duration::from_secs(timeout) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `runOrFail()`.
pub fn run_or_fail(line: &str, cwd: Option<&str>, timeout: u64) -> R<Res> {
    let res = run(line, cwd, timeout)?;
    if !res.ok() {
        return Err(fail_as(
            "App\\Exceptions\\ProjectSetupException",
            format!(
                "Project setup failed while running '{line}' (exit code: {}): {}{}",
                res.code, res.out, res.err
            ),
        ));
    }
    Ok(res)
}

pub fn php_binary() -> String {
    let configured = config::php_setting();
    if configured != "php" {
        return configured;
    }
    detect_binary("php", &["php.bat"]).unwrap_or(configured)
}

pub fn composer_binary() -> String {
    let configured = config::composer_setting();
    if configured != "composer" {
        return configured;
    }
    detect_binary("composer", &["composer.bat"]).unwrap_or(configured)
}

/// Laravel Herd's `.bat` shims (and Composer's global bin) on Windows.
fn detect_binary(name: &str, windows_names: &[&str]) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let quote = |p: String| format!("\"{}\"", p.replace('/', "\\"));
    let herd_bin = format!("{}/.config/herd/bin", config::home());
    if std::path::Path::new(&herd_bin).is_dir() {
        for win in windows_names {
            let path = format!("{herd_bin}/{win}");
            if std::path::Path::new(&path).exists() {
                return Some(quote(path));
            }
        }
    }
    if name == "composer" {
        let global = format!(
            "{}/AppData/Roaming/Composer/vendor/bin/composer",
            config::home()
        );
        if std::path::Path::new(&global).exists() {
            return Some(quote(global));
        }
    }
    None
}

/// `escapeshellarg()`.
pub fn escape_arg(s: &str) -> String {
    if cfg!(windows) {
        format!("\"{}\"", s.replace(['"', '%', '!'], " "))
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}
