//! README.md screenshot section (`ReadmeService`): a table or a gallery
//! between two section markers (a single marker gets the closing one added).

use crate::capture::Shot;
use crate::config::{Config, ucfirst};

pub fn update(config: &Config, plugin: &str, results: &[Shot]) {
    if !config.readme.update {
        return;
    }
    let path = format!("{plugin}/README.md");
    let Ok(content) = std::fs::read_to_string(&path) else {
        return;
    };
    let marker = &config.readme.section_marker;
    if !content.contains(marker.as_str()) {
        return;
    }
    let section = generate_section(config, results);
    let _ = std::fs::write(&path, replace_section(&content, marker, &section));
}

fn generate_section(config: &Config, results: &[Shot]) -> String {
    let ok: Vec<&Shot> = results.iter().filter(|r| r.success).collect();
    if ok.is_empty() {
        return String::new();
    }
    let grouped = group_by_name(&ok);
    let dir = &config.output.directory;
    let format = &config.output.format;
    let mut lines = Vec::new();
    if config.readme.template == "gallery" {
        for (name, themes) in grouped {
            lines.push(format!("### {}", humanize(name)));
            lines.push(String::new());
            for theme in themes {
                lines.push(format!("**{}**", ucfirst(theme)));
                lines.push(String::new());
                lines.push(format!(
                    "![{name} - {theme}]({dir}/{theme}/{name}.{format})"
                ));
                lines.push(String::new());
            }
        }
    } else {
        let themes = &config.output.themes;
        let titles: Vec<String> = themes.iter().map(|t| ucfirst(t)).collect();
        lines.push(format!("| Screenshot | {} |", titles.join(" | ")));
        lines.push(format!("|{}", "---|".repeat(themes.len() + 1)));
        for (name, done) in grouped {
            let mut cols = vec![humanize(name)];
            for theme in themes {
                cols.push(if done.contains(&theme.as_str()) {
                    format!("![{name}]({dir}/{theme}/{name}.{format})")
                } else {
                    "-".into()
                });
            }
            lines.push(format!("| {} |", cols.join(" | ")));
        }
    }
    lines.join("\n")
}

fn replace_section(content: &str, marker: &str, section: &str) -> String {
    let replacement = format!("{marker}\n{section}\n{marker}");
    let Some(start) = content.find(marker) else {
        return content.to_string();
    };
    let after = start + marker.len();
    // A single marker gets the section inserted after it, plus the closing marker.
    let end = match content[after..].find(marker) {
        Some(i) => after + i + marker.len(),
        None => after,
    };
    format!("{}{replacement}{}", &content[..start], &content[end..])
}

/// name → themes, in first-seen order.
fn group_by_name<'a>(results: &[&'a Shot]) -> Vec<(&'a str, Vec<&'a str>)> {
    let mut grouped: Vec<(&str, Vec<&str>)> = Vec::new();
    for r in results {
        match grouped.iter_mut().find(|(n, _)| *n == r.name) {
            Some((_, themes)) => {
                if !themes.contains(&r.theme.as_str()) {
                    themes.push(&r.theme);
                }
            }
            None => grouped.push((&r.name, vec![&r.theme])),
        }
    }
    grouped
}

fn humanize(name: &str) -> String {
    ucfirst(&name.replace(['-', '_'], " "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_a_single_marker_and_replaces_a_pair() {
        let m = "<!-- SCREENSHOTS -->";
        assert_eq!(
            replace_section("# Pkg\n\n<!-- SCREENSHOTS -->\n\n## Usage\n", m, "X"),
            "# Pkg\n\n<!-- SCREENSHOTS -->\nX\n<!-- SCREENSHOTS -->\n\n## Usage\n"
        );
        assert_eq!(
            replace_section(
                "a <!-- SCREENSHOTS -->old\n<!-- SCREENSHOTS --> b",
                m,
                "new"
            ),
            "a <!-- SCREENSHOTS -->\nnew\n<!-- SCREENSHOTS --> b"
        );
    }
}
