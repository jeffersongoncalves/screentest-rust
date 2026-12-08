mod analyzer;
mod capture;
mod config;
mod out;
mod proc;
mod project;
mod readme;
mod seed;

use analyzer::{Analysis, Route};
use clap::{Parser, Subcommand};
use config::{Config, Fail, R, class_basename, fail, get, items, php_json, php_str};
use out::{GREEN, Out, RED};
use serde_json::{Map, Value, json};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

const REPO_OWNER: &str = "jeffersongoncalves";
const REPO_NAME: &str = "screentest-rust";

/// Automated screenshot generation for Filament plugins.
#[derive(Parser)]
#[command(name = "screentest", version)]
struct Cli {
    /// Do not ask any interactive question
    #[arg(short = 'n', long = "no-interaction", global = true, hide = true)]
    no_interaction: bool,
    /// Increase the verbosity of messages
    #[arg(short = 'v', long = "verbose", action = clap::ArgAction::Count, global = true, hide = true)]
    verbose: u8,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Capture screenshots using Puppeteer
    Capture {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
        /// Temp project path
        #[arg(long)]
        project: Option<String>,
        /// Only capture specific theme
        #[arg(long)]
        theme: Option<String>,
    },
    /// Remove temporary project
    Cleanup {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
        /// Temp project path to clean
        #[arg(long)]
        project: Option<String>,
    },
    /// Initialize screentest.json for a Filament plugin
    Init {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
        /// Overwrite existing config
        #[arg(long)]
        force: bool,
        /// Plugin name (skips prompt)
        #[arg(long)]
        name: Option<String>,
        /// Package name (skips prompt)
        #[arg(long)]
        package: Option<String>,
        /// Comma-separated screenshot keys to include, or "all" (skips prompt)
        #[arg(long)]
        screenshots: Option<String>,
        /// Do not update README.md with screenshots (skips prompt)
        #[arg(long = "no-readme")]
        no_readme: bool,
        /// Comma-separated Composer package names to also scan (under vendor/) for publishes()/env() calls the plugin wraps
        #[arg(long)]
        deps: Option<String>,
    },
    /// Update README.md with screenshot references
    Readme {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
    },
    /// Run the complete screenshot generation pipeline
    Run {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
        /// Keep temporary project after completion
        #[arg(long)]
        keep: bool,
        /// Skip seeding
        #[arg(long = "skip-seed")]
        skip_seed: bool,
        /// Skip screenshot capture
        #[arg(long = "skip-capture")]
        skip_capture: bool,
        /// Skip README update
        #[arg(long = "skip-readme")]
        skip_readme: bool,
    },
    /// Generate and run seeds for the temporary project
    Seed {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
        /// Temp project path
        #[arg(long)]
        project: Option<String>,
    },
    /// Update the screentest CLI to the latest version
    SelfUpdate {
        /// Only check for updates without installing
        #[arg(long)]
        check: bool,
    },
    /// Setup temporary Filament project for screenshots
    Setup {
        /// Plugin directory path
        #[arg(long)]
        path: Option<String>,
        /// Keep temp project on failure
        #[arg(long)]
        keep: bool,
    },
    /// List commands
    #[command(hide = true)]
    List,
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            // Like Symfony Console: usage errors exit 1, help/version exit 0.
            return ExitCode::from(u8::from(e.use_stderr()));
        }
    };
    let out = Out::new();
    let interactive = !cli.no_interaction && std::io::stdin().is_terminal();
    let result = match cli.command {
        None | Some(Command::List) => {
            summary();
            Ok(true)
        }
        Some(Command::Capture {
            path,
            project,
            theme,
        }) => capture_cmd(&out, path, project, theme),
        Some(Command::Cleanup { project, .. }) => cleanup_cmd(&out, project),
        Some(Command::Init {
            path,
            force,
            name,
            package,
            screenshots,
            no_readme,
            deps,
        }) => init(
            &out,
            path,
            force,
            InitAnswers {
                name,
                package,
                screenshots,
                no_readme,
            },
            deps,
            interactive,
        ),
        Some(Command::Readme { path }) => readme_cmd(&out, path),
        Some(Command::Run {
            path,
            keep,
            skip_seed,
            skip_capture,
            skip_readme,
        }) => run_cmd(&out, path, keep, skip_seed, skip_capture, skip_readme),
        Some(Command::Seed { path, project }) => seed_cmd(&out, path, project),
        Some(Command::SelfUpdate { check }) => Ok(self_update(&out, check)),
        Some(Command::Setup { path, keep }) => setup_cmd(&out, path, keep),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            render(&e, cli.verbose > 0);
            ExitCode::FAILURE
        }
    }
}

/// An uncaught exception, the way Laravel Zero (Collision) shows it.
fn render(e: &Fail, _verbose: bool) {
    eprintln!("\n   {} \n\n  {}\n", e.class, e.msg);
}

/// Laravel Zero's command summary.
fn summary() {
    println!(
        "Screentest  {}

  USAGE:  <command> [options] [arguments]

  capture     Capture screenshots using Puppeteer
  cleanup     Remove temporary project
  init        Initialize screentest.json for a Filament plugin
  readme      Update README.md with screenshot references
  run         Run the complete screenshot generation pipeline
  seed        Generate and run seeds for the temporary project
  self-update Update the screentest CLI to the latest version
  setup       Setup temporary Filament project for screenshots",
        env!("CARGO_PKG_VERSION")
    );
}

/// `--path` (or the current directory) as its realpath; it must be a directory.
fn resolve_plugin_path(path: &Option<String>) -> R<String> {
    let raw = path.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| {
        std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default()
    });
    let resolved = realpath(&raw).unwrap_or(raw);
    if !Path::new(&resolved).is_dir() {
        return Err(fail(format!(
            "Plugin path does not exist: {}",
            path.clone().unwrap_or_default()
        )));
    }
    Ok(resolved)
}

fn realpath(path: &str) -> Option<String> {
    let p = std::fs::canonicalize(path).ok()?.display().to_string();
    Some(match p.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => p,
    })
}

fn load_config(path: &Option<String>) -> R<Config> {
    config::load(&resolve_plugin_path(path)?)
}

fn is_dir(p: &str) -> bool {
    !p.is_empty() && Path::new(p).is_dir()
}

// ---- setup / run ----

/// Steps 1-6: create, install, register, publish, post-install, build.
fn setup_steps(
    out: &Out,
    config: &Config,
    plugin: &str,
    project: &mut Option<String>,
    register_title: &str,
) -> R<()> {
    let p = out.task("Creating temporary project", || project::create(config))?;
    *project = Some(p.clone());
    out.task("Installing plugin", || {
        project::install_plugin(config, &p, plugin)
    })?;
    out.task(register_title, || project::register_plugins(config, &p))?;
    out.task("Publishing assets", || project::publish_assets(config, &p))?;
    out.task("Running post-install commands", || {
        project::run_post_install_commands(config, &p)
    })?;
    out.task("Building frontend assets", || project::build_assets(&p))?;
    Ok(())
}

fn setup_cmd(out: &Out, path: Option<String>, keep: bool) -> R<bool> {
    let config = load_config(&path)?;
    let plugin = resolve_plugin_path(&path)?;
    let mut project = None;
    if let Err(e) = setup_steps(out, &config, &plugin, &mut project, "Registering plugins") {
        if let Some(p) = project.filter(|_| !keep) {
            project::cleanup(&p);
        }
        return Err(e);
    }
    out.newline();
    out.info(&format!(
        "Temporary project created at: {}",
        project.unwrap_or_default()
    ));
    Ok(true)
}

fn run_cmd(
    out: &Out,
    path: Option<String>,
    keep: bool,
    skip_seed: bool,
    skip_capture: bool,
    skip_readme: bool,
) -> R<bool> {
    let plugin = resolve_plugin_path(&path)?;
    let config = load_config(&path)?;
    let mut project = None;
    let mut server = None;

    out.info(&format!("Screentest - {}", config.plugin_name));
    out.newline();

    let result = (|| -> R<()> {
        setup_steps(
            out,
            &config,
            &plugin,
            &mut project,
            "Registering plugins in panels",
        )?;
        let p = project.clone().unwrap_or_default();

        if !skip_seed {
            let warnings = out.task("Generating and running seeds", || {
                seed::generate_and_run(&config, &p, &plugin)
            })?;
            for w in warnings {
                out.warn(&w);
            }
        }

        if project::needs_server()? {
            server = Some(out.task("Starting development server", || project::start_server(&p))?);
        } else {
            out.task("Waiting for Herd to serve project", || {
                project::wait_for_herd(&p)
            })?;
        }

        let base = project::base_url(&p)?;
        if !skip_capture {
            let results = out.task("Capturing screenshots", || {
                capture::capture(&config, &p, &plugin, &base)
            })?;
            out.newline();
            let ok: Vec<_> = results.iter().filter(|r| r.success).collect();
            let failed: Vec<_> = results.iter().filter(|r| !r.success).collect();
            out.info(&format!("{} screenshots captured successfully.", ok.len()));
            if !failed.is_empty() {
                out.warn(&format!("{} screenshots failed:", failed.len()));
                for r in &failed {
                    out.line(&format!(
                        "  - {} ({}): {}",
                        r.name,
                        r.theme,
                        r.error.clone().unwrap_or_default()
                    ));
                }
            }
            let warned: Vec<_> = ok.iter().filter(|r| r.warning.is_some()).collect();
            if !warned.is_empty() {
                out.warn(&format!(
                    "{} screenshot(s) may have captured an error page:",
                    warned.len()
                ));
                for r in warned {
                    out.line(&format!(
                        "  - {} ({}): {}",
                        r.name,
                        r.theme,
                        r.warning.clone().unwrap_or_default()
                    ));
                }
            }
            if !skip_readme && config.readme.update {
                out.task("Updating README.md", || {
                    readme::update(&config, &plugin, &results);
                    Ok::<_, Fail>(())
                })?;
            }
        }

        out.newline();
        out.info(&format!(
            "Done! Screenshots saved to: {plugin}/{}",
            config.output.directory
        ));
        Ok(())
    })();

    let ok = match result {
        Ok(()) => true,
        Err(e) => {
            out.newline();
            out.error(&format!("Pipeline failed: {e}"));
            false
        }
    };

    if let Some(s) = server {
        project::stop_server(s);
    }
    if let Some(p) = project {
        if keep {
            out.newline();
            out.warn(&format!("Temporary project kept at: {p}"));
        } else {
            let _ = out.task("Cleaning up temporary project", || {
                project::cleanup(&p);
                Ok::<_, Fail>(())
            });
        }
    }
    Ok(ok)
}

// ---- seed / capture / readme / cleanup ----

fn project_path(option: Option<String>) -> R<String> {
    match option {
        Some(p) => Ok(p),
        None => project::resolve_temp_directory(),
    }
}

fn seed_cmd(out: &Out, path: Option<String>, project: Option<String>) -> R<bool> {
    let config = load_config(&path)?;
    let plugin = resolve_plugin_path(&path)?;
    let project = project_path(project)?;
    if !is_dir(&project) {
        out.error(&format!("Project path does not exist: {project}"));
        return Ok(false);
    }
    let warnings = out.task("Generating and running seeds", || {
        seed::generate_and_run(&config, &project, &plugin)
    })?;
    for w in warnings {
        out.warn(&w);
    }
    if config.seed.auto_detect {
        out.info("Seeds generated and executed with auto-detection enabled.");
    } else {
        out.info(&format!(
            "Seeds generated and executed for {} model(s).",
            1 + config.seed.models.len()
        ));
    }
    Ok(true)
}

fn capture_cmd(
    out: &Out,
    path: Option<String>,
    project: Option<String>,
    theme: Option<String>,
) -> R<bool> {
    let mut config = load_config(&path)?;
    let plugin = resolve_plugin_path(&path)?;
    let project = project_path(project)?;
    if !is_dir(&project) {
        out.error(&format!("Project path does not exist: {project}"));
        return Ok(false);
    }

    if let Some(theme) = theme.filter(|t| !t.is_empty()) {
        let filtered: Vec<String> = config
            .output
            .themes
            .iter()
            .filter(|t| **t == theme)
            .cloned()
            .collect();
        if filtered.is_empty() {
            out.error(&format!(
                "Invalid theme: {theme}. Available themes: {}",
                config.output.themes.join(", ")
            ));
            return Ok(false);
        }
        config.output.themes = filtered;
    }

    let base = project::base_url(&project)?;
    out.info(&format!("Verifying server at {base}..."));
    // Any HTTP response (even a 404 at the bare root) proves the server is reachable.
    if let Err(e) = project::responds(&base, Duration::from_secs(5)) {
        out.error(&format!("Cannot connect to server at {base}: {e}"));
        return Ok(false);
    }
    out.info("Server is running. Starting capture...");
    out.newline();

    let pages = config.screenshots.len();
    let themes = config.output.themes.len();
    out.info(&format!(
        "Capturing {} screenshots ({pages} pages x {themes} themes)...",
        pages * themes
    ));
    out.newline();

    let results = match capture::capture(&config, &project, &plugin, &base) {
        Ok(r) => r,
        Err(e) => {
            out.error(&format!("Capture failed: {e}"));
            return Ok(false);
        }
    };

    let success = results.iter().filter(|r| r.success).count();
    let failed = results.len() - success;
    let rows: Vec<Vec<(String, Option<&str>)>> = results
        .iter()
        .map(|r| {
            vec![
                (r.name.clone(), None),
                (r.theme.clone(), None),
                if r.success {
                    ("OK".to_string(), Some(GREEN))
                } else {
                    ("FAIL".to_string(), Some(RED))
                },
                (
                    if r.success {
                        r.path.clone()
                    } else {
                        r.error.clone().unwrap_or_else(|| "Unknown error".into())
                    },
                    None,
                ),
            ]
        })
        .collect();
    out.table(&["Name", "Theme", "Status", "Path"], &rows);
    for r in &results {
        if let Some(w) = &r.warning {
            out.warn(&format!("{} ({}): {w}", r.name, r.theme));
        }
    }
    out.newline();
    out.info(&format!("Done! {success} captured, {failed} failed."));
    Ok(failed == 0)
}

fn readme_cmd(out: &Out, path: Option<String>) -> R<bool> {
    let plugin = resolve_plugin_path(&path)?;
    let config = load_config(&path)?;
    if !config.readme.update {
        out.info("README update is disabled in config.");
        return Ok(true);
    }
    let readme_path = format!("{plugin}/README.md");
    if !Path::new(&readme_path).exists() {
        out.error(&format!("README.md not found at: {readme_path}"));
        return Ok(false);
    }
    let marker = &config.readme.section_marker;
    if !std::fs::read_to_string(&readme_path)
        .unwrap_or_default()
        .contains(marker.as_str())
    {
        out.warn(&format!(
            "Marker {marker} not found in README.md — nothing written."
        ));
        return Ok(false);
    }

    // Results from the screenshots already on disk
    let dir = &config.output.directory;
    let format = &config.output.format;
    let mut results = Vec::new();
    for theme in &config.output.themes {
        if !Path::new(&format!("{plugin}/{dir}/{theme}")).is_dir() {
            continue;
        }
        for s in &config.screenshots {
            let relative = format!("{dir}/{theme}/{}.{format}", s.name);
            if Path::new(&format!("{plugin}/{relative}")).exists() {
                results.push(capture::Shot {
                    name: s.name.clone(),
                    theme: theme.clone(),
                    path: relative,
                    success: true,
                    error: None,
                    warning: None,
                });
            }
        }
    }
    if results.is_empty() {
        out.warn("No screenshots found. Run \"screentest capture\" first.");
        return Ok(false);
    }
    out.task("Updating README.md", || {
        readme::update(&config, &plugin, &results);
        Ok::<_, Fail>(())
    })?;
    out.newline();
    out.info(&format!(
        "README.md updated with {} screenshot references.",
        results.len()
    ));
    Ok(true)
}

fn cleanup_cmd(out: &Out, project: Option<String>) -> R<bool> {
    let project = match project.filter(|p| !p.is_empty()) {
        Some(p) => p,
        None => project::resolve_temp_directory()?,
    };
    if !is_dir(&project) {
        out.warn(&format!("Directory does not exist: {project}"));
        return Ok(true);
    }
    project::cleanup(&project);
    out.info(&format!("Temporary project removed: {project}"));
    Ok(true)
}

// ---- init ----

struct InitAnswers {
    name: Option<String>,
    package: Option<String>,
    screenshots: Option<String>,
    no_readme: bool,
}

fn init(
    out: &Out,
    path: Option<String>,
    force: bool,
    answers: InitAnswers,
    deps: Option<String>,
    interactive: bool,
) -> R<bool> {
    let plugin = resolve_plugin_path(&path)?;
    let config_path = config::config_path(&plugin);
    if Path::new(&config_path).exists() && !force {
        out.error("screentest.json already exists. Use --force to overwrite.");
        return Ok(false);
    }
    // Re-running init (--force) keeps manually curated entries detection can't reproduce.
    let existing = config::load_raw(&plugin).unwrap_or(Value::Null);

    if !Path::new(&plugin).join("composer.json").exists() {
        out.error("No composer.json found. Are you in a Filament plugin directory?");
        return Ok(false);
    }
    let deps: Vec<String> = deps
        .unwrap_or_default()
        .split(',')
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty() && d != "0")
        .collect();

    let analysis = out.task("Analyzing plugin structure", || {
        analyzer::analyze(&plugin, &deps)
    })?;

    if analysis.plugin_class.is_none() {
        out.warn("No Filament Plugin class detected — this doesn't look like a Filament plugin. \"install.plugins\" will be left empty, the temp project installs plain \"laravel/laravel\" instead of a Filakit base kit, and screenshots are auto-detected from routes/*.php where possible.");
        out.newline();
    }

    let options = screenshot_options(&analysis);
    let all_keys: Vec<String> = options.iter().map(|(k, _)| k.clone()).collect();
    let (plugin_name, package, selected, update_readme) = if interactive {
        let name = prompt_text("Plugin name", &guess_plugin_name(&analysis));
        let package = prompt_text("Package name", &analysis.package);
        let selected = if options.is_empty() {
            Vec::new()
        } else {
            prompt_multiselect("Which screenshots should be generated?", &options)
        };
        let readme = prompt_confirm("Update README.md with screenshots?", true);
        (name, package, selected, readme)
    } else {
        let name = answers
            .name
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| guess_plugin_name(&analysis));
        let package = answers
            .package
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| analysis.package.clone());
        let selected = match answers.screenshots {
            None => all_keys.clone(),
            Some(s) if s.to_lowercase() == "all" => all_keys.clone(),
            Some(s) if s.is_empty() => Vec::new(),
            Some(s) => s.split(',').map(|k| k.trim().to_string()).collect(),
        };
        (name, package, selected, !answers.no_readme)
    };

    // A plain package has no use for a Filakit kit (it scaffolds a Filament panel).
    let kit = match (&analysis.plugin_class, analysis.filament_version) {
        (None, _) => "laravel/laravel",
        (_, Some(3)) => "filakitphp/basev3",
        (_, Some(4)) => "filakitphp/basev4",
        _ => "filakitphp/basev5",
    };

    let null = Value::Null;
    let install = get(&existing, "install").unwrap_or(&null);
    let seed_raw = get(&existing, "seed").unwrap_or(&null);
    let list = |v: Option<&Value>| -> Vec<Value> {
        v.filter(|v| v.is_array() || v.is_object())
            .map(|v| items(v).into_iter().cloned().collect())
            .unwrap_or_default()
    };
    let mut publish: Vec<Value> = Vec::new();
    for tag in list(get(install, "publish"))
        .into_iter()
        .chain(analysis.publish_tags.iter().map(|t| json!(t)))
    {
        if !publish.iter().any(|p| php_str(p) == php_str(&tag)) {
            publish.push(tag);
        }
    }
    let mut env = Map::new();
    match get(install, "env") {
        Some(Value::Object(o)) => env.extend(o.clone()),
        Some(Value::Array(a)) => env.extend(
            a.iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v.clone())),
        ),
        _ => {}
    }
    for (k, v) in &analysis.env_candidates {
        env.insert(k.clone(), json!(v));
    }
    let existing_user = get(seed_raw, "user").filter(|u| u.is_array() || u.is_object());
    let user = existing_user.cloned().or_else(|| {
        analysis.plugin_class.as_ref().map(
            |_| json!({"email": "admin@example.com", "password": "password", "name": "Admin User"}),
        )
    });

    let mut seed = Map::new();
    seed.insert("auto_detect".into(), json!(true));
    if let Some(u) = user {
        seed.insert("user".into(), u);
    }
    seed.insert(
        "models".into(),
        Value::Array(merge_by_key(
            list(get(seed_raw, "models")),
            model_seed_config(&selected, &analysis),
            "model",
        )),
    );

    let data = json!({
        "plugin": {"name": plugin_name, "package": package},
        "filakit": {"kit": kit},
        "install": {
            "extra_packages": [],
            "plugins": analysis.plugin_class.as_ref().map_or(json!([]), |c| json!([{"class": c, "panel": "admin"}])),
            "publish": publish,
            "post_install_commands": ["migrate"],
            "env": env,
        },
        "seed": seed,
        "screenshots": merge_screenshots(list(get(&existing, "screenshots")), screenshots_config(&selected, &analysis)),
        "output": {"directory": "screenshots", "themes": ["light", "dark"], "format": "png"},
        "readme": {"update": update_readme, "section_marker": "<!-- SCREENSHOTS -->", "template": "table"},
    });

    out.task("Saving screentest.json", || save(&config_path, &data))?;

    out.newline();
    out.info(&format!("Configuration saved to: {plugin}/screentest.json"));
    out.newline();

    if !analysis.resources.is_empty() {
        out.info(&format!(
            "Detected {} resource(s):",
            analysis.resources.len()
        ));
        for r in &analysis.resources {
            out.line(&format!(
                "  - {} ({} fields)",
                r.model_short,
                r.fields.len()
            ));
        }
        out.newline();
    }
    if !analysis.pages.is_empty() {
        out.info(&format!(
            "Detected {} custom page(s):",
            analysis.pages.len()
        ));
        for p in &analysis.pages {
            out.line(&format!("  - {} (/admin/{})", p.name, p.slug));
        }
        out.newline();
    }

    let names = |routes: Vec<&Route>| {
        routes
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let auth: Vec<&Route> = analysis.routes.iter().filter(|r| r.auth).collect();
    let unresolved: Vec<&Route> = analysis
        .routes
        .iter()
        .filter(|r| !r.auth && unresolved_params(r))
        .collect();
    let routes: Vec<&Route> = analysis
        .routes
        .iter()
        .filter(|r| !r.auth && !unresolved_params(r))
        .collect();
    if !routes.is_empty() {
        out.info(&format!("Detected {} named route(s):", routes.len()));
        for r in &routes {
            out.line(&format!(
                "  - {}{}",
                r.name,
                if r.signed { " (signed)" } else { "" }
            ));
        }
        out.newline();
    }
    if !auth.is_empty() {
        out.warn(&format!(
            "Skipped {} auth-gated route(s) — can't be auto-screenshotted without knowing how to authenticate: {}",
            auth.len(),
            names(auth.clone())
        ));
        out.newline();
    }
    if !unresolved.is_empty() {
        out.warn(&format!(
            "Skipped {} route(s) with a required param that isn't route-model-bound (no safe default value to guess — add manually with the right routeParams): {}",
            unresolved.len(),
            names(unresolved.clone())
        ));
        out.newline();
    }
    if !analysis.relation_models.is_empty() {
        out.info(&format!(
            "Detected model(s) only reachable via a RelationManager (seeded so their tab isn't empty): {}",
            analysis
                .relation_models
                .iter()
                .map(|(m, _)| class_basename(m))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        out.newline();
    }
    if !analysis.publish_tags.is_empty() {
        out.info(&format!(
            "Detected publish tag(s) from --deps: {}",
            analysis.publish_tags.join(", ")
        ));
        out.newline();
    }
    if !analysis.env_candidates.is_empty() {
        out.info(&format!(
            "Detected env flag(s) from --deps (defaulting to disabled): {}",
            analysis
                .env_candidates
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        out.newline();
    }
    out.info("Run \"screentest capture\" to generate screenshots.");
    Ok(true)
}

/// JsonConfigService::save(): pretty JSON + PHP_EOL, mode 0600.
fn save(path: &str, data: &Value) -> R<()> {
    let eol = if cfg!(windows) { "\r\n" } else { "\n" };
    std::fs::write(path, format!("{}{eol}", php_json(data, true)))
        .map_err(|e| fail(format!("{path}: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn split_case(value: &str, sep: &str) -> String {
    regex_lite::Regex::new("([a-z])([A-Z])")
        .expect("regex")
        .replace_all(value, |c: &regex_lite::Captures| {
            format!("{}{sep}{}", &c[1], &c[2])
        })
        .into_owned()
}

fn guess_plugin_name(analysis: &Analysis) -> String {
    let class = analysis
        .plugin_class
        .as_ref()
        .map_or(String::new(), |c| class_basename(c).replace("Plugin", ""));
    if !class.is_empty() && class != "0" {
        return split_case(&class, " ").trim().to_string();
    }
    let last = analysis.package.rsplit('/').next().unwrap_or("");
    last.replace('-', " ")
        .split(' ')
        .map(config::ucfirst)
        .collect::<Vec<_>>()
        .join(" ")
}

/// A required param only has a safe default (1) when it's route-model-bound.
fn unresolved_params(route: &Route) -> bool {
    route.params.len() > route.param_models.len()
}

fn screenshot_options(analysis: &Analysis) -> Vec<(String, String)> {
    let mut options = Vec::new();
    for r in &analysis.resources {
        let n = &r.model_short;
        analyzer::put(
            &mut options,
            format!("{n}-list"),
            format!("{n} - List Page"),
        );
        analyzer::put(
            &mut options,
            format!("{n}-create"),
            format!("{n} - Create Page"),
        );
        analyzer::put(
            &mut options,
            format!("{n}-edit"),
            format!("{n} - Edit Page"),
        );
    }
    for p in &analysis.pages {
        analyzer::put(
            &mut options,
            format!("page-{}", p.slug),
            format!("{} (custom page)", p.name),
        );
    }
    for r in &analysis.routes {
        if r.auth || unresolved_params(r) {
            continue;
        }
        let label = if r.signed {
            format!("{} (signed route)", r.name)
        } else {
            r.name.clone()
        };
        analyzer::put(&mut options, format!("route-{}", r.name), label);
    }
    options
}

fn screenshots_config(selected: &[String], analysis: &Analysis) -> Vec<Value> {
    let has = |k: String| selected.contains(&k);
    let mut shots = Vec::new();
    for r in &analysis.resources {
        let n = &r.model_short;
        let slug = split_case(n, "-").replace(' ', "-").to_lowercase();
        let plural = format!("{slug}s");
        if has(format!("{n}-list")) {
            shots.push(json!({"name": format!("{slug}-list"), "url": format!("/admin/{plural}")}));
        }
        if has(format!("{n}-create")) {
            shots.push(
                json!({"name": format!("{slug}-create"), "url": format!("/admin/{plural}/create")}),
            );
        }
        if has(format!("{n}-edit")) {
            shots.push(
                json!({"name": format!("{slug}-edit"), "url": format!("/admin/{plural}/1/edit")}),
            );
        }
    }
    for p in &analysis.pages {
        if has(format!("page-{}", p.slug)) {
            shots.push(json!({"name": p.slug, "url": format!("/admin/{}", p.slug)}));
        }
    }
    for r in &analysis.routes {
        if r.auth || unresolved_params(r) || !has(format!("route-{}", r.name)) {
            continue;
        }
        let mut entry = Map::new();
        entry.insert("name".into(), json!(r.name.replace('.', "-")));
        entry.insert("route".into(), json!(r.name));
        if !r.params.is_empty() {
            // id 1 mirrors the /1/edit convention of resource screenshots
            entry.insert(
                "routeParams".into(),
                Value::Object(r.params.iter().map(|p| (p.clone(), json!(1))).collect()),
            );
        }
        if r.signed {
            entry.insert("signed".into(), json!(true));
        }
        shots.push(Value::Object(entry));
    }
    shots
}

/// Keep every existing entry as-is, append incoming ones whose `key` is new.
fn merge_by_key(existing: Vec<Value>, incoming: Vec<Value>, key: &str) -> Vec<Value> {
    let mut seen: Vec<Value> = existing
        .iter()
        .filter_map(|e| e.get(key).cloned())
        .collect();
    let mut merged = existing;
    for item in incoming {
        let k = item.get(key).cloned().unwrap_or(Value::Null);
        if !seen.contains(&k) {
            seen.push(k);
            merged.push(item);
        }
    }
    merged
}

/// Like merge_by_key on `name`, but a screenshot targeting an already
/// covered `route` is a duplicate too.
fn merge_screenshots(existing: Vec<Value>, incoming: Vec<Value>) -> Vec<Value> {
    let mut names: Vec<Value> = existing
        .iter()
        .filter_map(|e| e.get("name").cloned())
        .collect();
    let mut routes: Vec<Value> = existing
        .iter()
        .filter_map(|e| e.get("route").cloned())
        .collect();
    let mut merged = existing;
    for item in incoming {
        let name = item.get("name").cloned().unwrap_or(Value::Null);
        if names.contains(&name) {
            continue;
        }
        let route = get(&item, "route").cloned();
        if route.as_ref().is_some_and(|r| routes.contains(r)) {
            continue;
        }
        names.push(name);
        if let Some(r) = route {
            routes.push(r);
        }
        merged.push(item);
    }
    merged
}

fn model_seed_config(selected: &[String], analysis: &Analysis) -> Vec<Value> {
    let mut models = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for r in &analysis.resources {
        models.push(json!({"model": r.model, "count": 10}));
        seen.push(r.model.clone());
    }
    for r in &analysis.routes {
        if !selected.contains(&format!("route-{}", r.name)) {
            continue;
        }
        for (_, model) in &r.param_models {
            if !seen.contains(model) {
                models.push(json!({"model": model, "count": 1}));
                seen.push(model.clone());
            }
        }
    }
    // RelationManager-only models: always seeded, pinned to the owner's record 1,
    // after the auto-detected resources (SQLite enforces the foreign key).
    for (model, fk) in &analysis.relation_models {
        if seen.contains(model) {
            continue;
        }
        let mut attributes = Map::new();
        attributes.insert(fk.clone(), json!(1));
        models.push(
            json!({"model": model, "count": 3, "attributes": attributes, "after_resources": true}),
        );
        seen.push(model.clone());
    }
    models
}

// ---- prompts ----

fn read_answer() -> String {
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.trim().to_string()
}

fn prompt_text(label: &str, default: &str) -> String {
    loop {
        print!(" {label} [{default}]: ");
        let answer = read_answer();
        let value = if answer.is_empty() {
            default.to_string()
        } else {
            answer
        };
        if !value.is_empty() {
            return value;
        }
        println!(" Required.");
    }
}

fn prompt_multiselect(label: &str, options: &[(String, String)]) -> Vec<String> {
    println!(" {label}");
    for (i, (_, text)) in options.iter().enumerate() {
        println!("  [{}] {text}", i + 1);
    }
    print!(" Numbers separated by commas, Enter for all, \"none\" for none: ");
    let answer = read_answer();
    if answer.is_empty() {
        return options.iter().map(|(k, _)| k.clone()).collect();
    }
    if answer.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    answer
        .split(',')
        .filter_map(|n| n.trim().parse::<usize>().ok())
        .filter_map(|n| options.get(n.wrapping_sub(1)).map(|(k, _)| k.clone()))
        .collect()
}

fn prompt_confirm(label: &str, default: bool) -> bool {
    print!(
        " {label} (yes/no) [{}]: ",
        if default { "yes" } else { "no" }
    );
    match read_answer().to_lowercase().as_str() {
        "" => default,
        a => a.starts_with('y'),
    }
}

// ---- self-update ----

fn self_update(out: &Out, check: bool) -> bool {
    let current = env!("CARGO_PKG_VERSION");
    out.component_info(&format!("Current version: <comment>{current}</comment>"));

    let releases = match self_update::backends::github::Update::configure()
        .repo_owner(REPO_OWNER)
        .repo_name(REPO_NAME)
        .bin_name("screentest")
        .current_version(current)
        .build()
        .and_then(|u| u.get_latest_release())
    {
        Ok(r) => r,
        Err(e) => {
            out.component_error(&format!("Failed to fetch latest release from GitHub: {e}"));
            return false;
        }
    };
    let Some(release) = releases.latest() else {
        out.component_error("Invalid release data from GitHub.");
        return false;
    };
    let latest = release.version().trim_start_matches('v').to_string();

    if !self_update::version::bump_is_greater(current, &latest).unwrap_or(false) {
        out.component_info("You are already using the latest version.");
        return true;
    }
    out.component_info(&format!(
        "A new version is available: <comment>{latest}</comment>"
    ));
    if check {
        return true;
    }

    let target = self_update::get_target();
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    let asset_name = format!("{REPO_NAME}-{latest}-{target}.{ext}");
    let Some(asset) = release.assets().iter().find(|a| a.name() == asset_name) else {
        out.component_error(&format!(
            "Release asset {asset_name} not found in the latest release."
        ));
        return false;
    };

    let result = (|| -> Result<(), String> {
        let tmp = std::env::temp_dir().join(format!("screentest_{}", std::process::id()));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let archive = tmp.join(&asset_name);
        out.component_task("Downloading update", || {
            let mut file = std::fs::File::create(&archive).map_err(|e| e.to_string())?;
            self_update::Download::from_url(asset.download_url())
                .request_header("Accept", "application/octet-stream")
                .download_to(&mut file)
                .map_err(|e| format!("Failed to download the update: {e}"))
        })?;
        let bin = format!("screentest{}", std::env::consts::EXE_SUFFIX);
        let replaced = out.component_task("Replacing binary", || {
            self_update::Extract::from_source(&archive)
                .extract_file(&tmp, &bin)
                .map_err(|e| format!("Failed to extract the update: {e}"))?;
            self_replace::self_replace(tmp.join(&bin))
                .map_err(|e| format!("Failed to replace the binary: {e}"))
        });
        let _ = std::fs::remove_dir_all(&tmp);
        replaced
    })();

    if let Err(e) = result {
        out.component_error(&e);
        return false;
    }
    out.newline();
    out.component_info(&format!(
        "Successfully updated to <comment>{latest}</comment>."
    ));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use analyzer::Resource;

    fn analysis(class: Option<&str>, package: &str) -> Analysis {
        Analysis {
            plugin_class: class.map(Into::into),
            package: package.into(),
            filament_version: None,
            resources: Vec::new(),
            pages: Vec::new(),
            routes: Vec::new(),
            relation_models: Vec::new(),
            publish_tags: Vec::new(),
            env_candidates: Vec::new(),
        }
    }

    fn resource(short: &str) -> Resource {
        Resource {
            model: format!("Acme\\Newsletter\\Models\\{short}"),
            model_short: short.into(),
            fields: Vec::new(),
        }
    }

    #[test]
    fn kebab_cases_multi_word_models() {
        let mut a = analysis(
            Some("Acme\\Newsletter\\NewsletterPlugin"),
            "acme/newsletter",
        );
        a.resources.push(resource("EmailGroup"));
        let keys = ["EmailGroup-list", "EmailGroup-create", "EmailGroup-edit"].map(String::from);
        assert_eq!(
            screenshots_config(&keys, &a),
            vec![
                json!({"name": "email-group-list", "url": "/admin/email-groups"}),
                json!({"name": "email-group-create", "url": "/admin/email-groups/create"}),
                json!({"name": "email-group-edit", "url": "/admin/email-groups/1/edit"}),
            ]
        );
    }

    #[test]
    fn guesses_names() {
        assert_eq!(
            guess_plugin_name(&analysis(None, "acme/laravel-newsletter")),
            "Laravel Newsletter"
        );
        assert_eq!(
            guess_plugin_name(&analysis(Some("Acme\\BlogPostsPlugin"), "acme/x")),
            "Blog Posts"
        );
    }

    #[test]
    fn merges_keep_existing_entries() {
        let existing = vec![
            json!({"name": "subscribe", "url": "/newsletter/subscribe"}),
            json!({"name": "webview", "url": "/newsletter/monthly-update"}),
        ];
        assert_eq!(merge_by_key(existing.clone(), vec![], "name"), existing);
        let merged = merge_by_key(
            existing.clone(),
            vec![
                json!({"name": "webview", "url": "CHANGED"}),
                json!({"name": "thing-list", "url": "/admin/things"}),
            ],
            "name",
        );
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[1]["url"], "/newsletter/monthly-update");

        let existing = vec![json!({"name": "confirmed", "route": "newsletter.confirm"})];
        let merged = merge_screenshots(
            existing,
            vec![
                json!({"name": "newsletter-confirm", "route": "newsletter.confirm"}),
                json!({"name": "newsletter-subscribe-form", "route": "newsletter.subscribe.form"}),
            ],
        );
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[1]["name"], "newsletter-subscribe-form");
    }

    #[test]
    fn routes_become_screenshots_and_seeds() {
        let mut a = analysis(None, "acme/newsletter");
        a.routes = vec![
            Route {
                name: "newsletter.subscribe.form".into(),
                ..Default::default()
            },
            Route {
                name: "newsletter.confirm".into(),
                signed: true,
                params: vec!["emailGroupMember".into()],
                param_models: vec![(
                    "emailGroupMember".into(),
                    "Acme\\Newsletter\\Models\\EmailGroupMember".into(),
                )],
                ..Default::default()
            },
            Route {
                name: "admin.dashboard".into(),
                auth: true,
                ..Default::default()
            },
            Route {
                name: "newsletter.webview".into(),
                params: vec!["route".into()],
                ..Default::default()
            },
        ];
        let selected = [
            "route-newsletter.subscribe.form",
            "route-newsletter.confirm",
        ]
        .map(String::from);
        assert_eq!(
            screenshots_config(&selected, &a),
            vec![
                json!({"name": "newsletter-subscribe-form", "route": "newsletter.subscribe.form"}),
                json!({"name": "newsletter-confirm", "route": "newsletter.confirm", "routeParams": {"emailGroupMember": 1}, "signed": true}),
            ]
        );
        let keys: Vec<String> = screenshot_options(&a).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            keys,
            [
                "route-newsletter.subscribe.form",
                "route-newsletter.confirm"
            ]
        );
        assert_eq!(
            model_seed_config(&selected, &a),
            vec![json!({"model": "Acme\\Newsletter\\Models\\EmailGroupMember", "count": 1})]
        );
        assert!(screenshots_config(&["route-newsletter.webview".into()], &a).is_empty());
    }

    #[test]
    fn relation_models_are_pinned_and_deferred() {
        let mut a = analysis(Some("Acme\\NewsletterPlugin"), "acme/newsletter");
        a.resources.push(resource("EmailGroup"));
        a.relation_models = vec![(
            "Acme\\Newsletter\\Models\\EmailGroupMember".into(),
            "email_group_id".into(),
        )];
        assert_eq!(
            model_seed_config(&[], &a),
            vec![
                json!({"model": "Acme\\Newsletter\\Models\\EmailGroup", "count": 10}),
                json!({"model": "Acme\\Newsletter\\Models\\EmailGroupMember", "count": 3, "attributes": {"email_group_id": 1}, "after_resources": true}),
            ]
        );
    }
}
