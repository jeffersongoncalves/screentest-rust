//! Terminal output shaped like the PHP version: Laravel's `info`/`warn`/`error`
//! lines, Laravel Zero's `task()` (`Title: loading...` → `Title: ✔`), Symfony
//! tables, and the INFO/ERROR components `self-update` used. Colours only on a
//! terminal, and never with NO_COLOR.

use std::cell::Cell;
use std::io::{IsTerminal, Write};

pub struct Out {
    color: bool,
    width: usize,
    /// Trailing newlines written so far (Laravel's newLinesWritten): a
    /// component adds only the blank lines needed for one empty line above it.
    newlines: Cell<usize>,
}

const RESET: &str = "\x1b[0m";
pub const GREEN: &str = "32";
pub const RED: &str = "31";

impl Out {
    pub fn new() -> Self {
        let color = std::io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && enable_ansi();
        let width = std::env::var("COLUMNS")
            .ok()
            .and_then(|c| c.parse().ok())
            .or_else(|| terminal_size::terminal_size().map(|(w, _)| w.0 as usize))
            .unwrap_or(80);
        Self {
            color,
            width,
            newlines: Cell::new(1),
        }
    }

    pub fn paint(&self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}{RESET}")
        } else {
            s.to_string()
        }
    }

    fn styled(&self, code: &str, message: &str) {
        println!("{}", self.paint(code, message));
        self.newlines.set(0);
    }

    /// `$this->line()`.
    pub fn line(&self, message: &str) {
        self.styled("0", message);
    }

    /// `$this->info()`: green.
    pub fn info(&self, message: &str) {
        self.styled(GREEN, message);
    }

    /// `$this->warn()` / `$this->comment()`: yellow.
    pub fn warn(&self, message: &str) {
        self.styled("33", message);
    }

    /// `$this->error()`: white on red.
    pub fn error(&self, message: &str) {
        self.styled("37;41", message);
    }

    /// `$this->newLine()`.
    pub fn newline(&self) {
        println!();
        self.newlines.set(self.newlines.get() + 1);
    }

    /// Laravel Zero's `$this->task($title, $closure)`: prints
    /// `Title: loading...`, runs the step, then rewrites the line as
    /// `Title: ✔` or `Title: failed`. The error is passed through.
    pub fn task<T, E>(&self, title: &str, f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        print!("{title}: {}", self.paint("33", "loading..."));
        let _ = std::io::stdout().flush();
        let result = f();
        if self.color {
            print!("\r\x1b[2K");
        } else {
            println!();
        }
        let mark = if result.is_ok() {
            self.paint(GREEN, "✔")
        } else {
            self.paint("37;41", "failed")
        };
        println!("{title}: {mark}");
        self.newlines.set(0);
        result
    }

    /// Symfony's default table style. A cell is `(text, colour)`.
    pub fn table(&self, headers: &[&str], rows: &[Vec<(String, Option<&str>)>]) {
        let mut widths: Vec<usize> = headers.iter().map(|h| len(h)).collect();
        for row in rows {
            for (i, (cell, _)) in row.iter().enumerate() {
                widths[i] = widths[i].max(len(cell));
            }
        }
        let border = format!(
            "+{}+",
            widths
                .iter()
                .map(|w| "-".repeat(w + 2))
                .collect::<Vec<_>>()
                .join("+")
        );
        let render = |cells: Vec<(String, Option<&str>)>| {
            let cols: Vec<String> = cells
                .iter()
                .enumerate()
                .map(|(i, (text, code))| {
                    let pad = " ".repeat(widths[i] - len(text));
                    let text = code.map_or(text.clone(), |c| self.paint(c, text));
                    format!(" {text}{pad} ")
                })
                .collect();
            format!("|{}|", cols.join("|"))
        };
        println!("{border}");
        println!(
            "{}",
            render(
                headers
                    .iter()
                    .map(|h| (h.to_string(), Some(GREEN)))
                    .collect()
            )
        );
        if !rows.is_empty() {
            println!("{border}");
        }
        for row in rows {
            println!("{}", render(row.clone()));
        }
        println!("{border}");
        self.newlines.set(0);
    }

    // ---- Laravel console components (self-update) ----

    /// Render `<comment>...</comment>` highlights (yellow).
    fn markup(&self, s: &str) -> String {
        let (open, close) = if self.color {
            ("\x1b[33m", RESET)
        } else {
            ("", "")
        };
        s.replace("<comment>", open).replace("</comment>", close)
    }

    fn component(&self, label: &str, code: &str, message: &str) {
        let mut message = message.to_string();
        if !message.ends_with(['.', '?', '!', ':']) {
            message.push('.');
        }
        println!(
            "{}  {} {}\n",
            "\n".repeat(2usize.saturating_sub(self.newlines.get())),
            self.paint(code, &format!(" {label} ")),
            self.markup(&message)
        );
        self.newlines.set(2);
    }

    pub fn component_info(&self, message: &str) {
        self.component("INFO", "44;37", message);
    }

    pub fn component_error(&self, message: &str) {
        self.component("ERROR", "41;37", message);
    }

    /// `$this->components->task()`: `  description ...... 12ms DONE` (or FAIL).
    pub fn component_task<T, E>(
        &self,
        description: &str,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let start = std::time::Instant::now();
        let result = f();
        let time = format!(" {}ms", start.elapsed().as_millis());
        let dots = self
            .width
            .min(150)
            .saturating_sub(len(description) + len(&time) + 10);
        let status = if result.is_ok() {
            self.paint("1;32", "DONE")
        } else {
            self.paint("1;31", "FAIL")
        };
        println!(
            "  {description} {}{} {status}",
            self.paint("90", &".".repeat(dots)),
            self.paint("90", &time)
        );
        self.newlines.set(1);
        result
    }
}

fn len(s: &str) -> usize {
    s.chars().count()
}

/// Colours need virtual-terminal processing on the Windows console.
#[cfg(windows)]
fn enable_ansi() -> bool {
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };
    // SAFETY: plain console API calls on this process's own stdout handle.
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        GetConsoleMode(handle, &mut mode) != 0
            && SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}

#[cfg(not(windows))]
fn enable_ansi() -> bool {
    true
}
