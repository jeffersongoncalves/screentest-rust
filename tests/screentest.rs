use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A fresh directory per call (a counter, unique across parallel tests).
fn tmp() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "screentest-rust-test-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn put(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn screentest(cwd: &Path, args: &[&str], env: &[(&str, String)]) -> Run {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_screentest"));
    cmd.args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env("SCREENTEST_HERD_ENABLED", "false")
        .stdin(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    Run {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn config(root: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(root.join("screentest.json")).unwrap()).unwrap()
}

/// A fake executable (a `.cmd` on Windows, a shell script elsewhere), quoted for the shell line.
fn fake(root: &Path, name: &str, windows: &str, unix: &str) -> String {
    let path = if cfg!(windows) {
        let p = root.join(format!("{name}.cmd"));
        std::fs::write(
            &p,
            format!("@echo off\r\n{}\r\n", windows.replace('\n', "\r\n")),
        )
        .unwrap();
        p
    } else {
        let p = root.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{unix}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    };
    format!("\"{}\"", path.display())
}

fn composer(root: &Path, json: Value) {
    put(root, "composer.json", &json.to_string());
}

fn blog_plugin(root: &Path) {
    composer(
        root,
        json!({"name": "acme/blog", "autoload": {"psr-4": {"Acme\\Blog\\": "src/"}}, "require": {"filament/filament": "^4.0"}}),
    );
    put(
        root,
        "src/BlogPlugin.php",
        "<?php\n\nnamespace Acme\\Blog;\n\nuse Filament\\Contracts\\Plugin;\n\nclass BlogPlugin implements Plugin\n{\n}\n",
    );
    put(
        root,
        "src/PostResource.php",
        r"<?php

namespace Acme\Blog;

use Filament\Resources\Resource;
use Acme\Blog\PostResource\Schemas\PostForm;

class PostResource extends Resource
{
    protected static ?string $model = Post::class;

    public static function form(Schema $schema): Schema
    {
        return PostForm::configure($schema);
    }
}
",
    );
    put(
        root,
        "src/PostResource/Schemas/PostForm.php",
        r"<?php

namespace Acme\Blog\PostResource\Schemas;

use Filament\Forms\Components\TextInput;
use Filament\Forms\Components\Select;

class PostForm
{
    public static function configure(Schema $schema): Schema
    {
        return $schema->schema([
            TextInput::make('title')->required(),
            Select::make('category_id')->options(['news' => 'News', 'blog' => 'Blog']),
        ]);
    }
}
",
    );
    put(
        root,
        "src/Pages/SettingsPage.php",
        "<?php\n\nnamespace Acme\\Blog\\Pages;\n\nuse Filament\\Pages\\Page;\n\nclass SettingsPage extends Page\n{\n}\n",
    );
}

#[test]
fn lists_every_command() {
    let run = screentest(&tmp(), &[], &[]);
    assert_eq!(run.code, 0);
    for cmd in [
        "capture",
        "cleanup",
        "init",
        "readme",
        "run",
        "seed",
        "self-update",
        "setup",
    ] {
        assert!(run.stdout.contains(&format!("  {cmd} ")), "{}", run.stdout);
    }
    assert_eq!(screentest(&tmp(), &["list"], &[]).code, 0);
    assert_eq!(screentest(&tmp(), &["nope"], &[]).code, 1);
}

#[test]
fn init_analyzes_a_filament_plugin() {
    let root = tmp();
    blog_plugin(&root);
    let run = screentest(&root, &["init", "-n"], &[]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .contains("Analyzing plugin structure: loading...\nAnalyzing plugin structure: ✔\n")
    );
    assert!(
        run.stdout
            .contains("Detected 1 resource(s):\n  - Post (2 fields)\n")
    );
    assert!(
        run.stdout
            .contains("Detected 1 custom page(s):\n  - SettingsPage (/admin/settings-page)\n")
    );
    assert!(
        run.stdout
            .ends_with("Run \"screentest capture\" to generate screenshots.\n")
    );

    let c = config(&root);
    assert_eq!(c["plugin"], json!({"name": "Blog", "package": "acme/blog"}));
    assert_eq!(c["filakit"]["kit"], "filakitphp/basev4");
    assert_eq!(
        c["install"]["plugins"],
        json!([{"class": "Acme\\Blog\\BlogPlugin", "panel": "admin"}])
    );
    assert_eq!(c["install"]["env"], json!([]));
    assert_eq!(c["seed"]["user"]["email"], "admin@example.com");
    // Like the PHP analyzer: a short `Post::class` with no `use` stays unqualified.
    assert_eq!(c["seed"]["models"], json!([{"model": "Post", "count": 10}]));
    assert_eq!(
        c["screenshots"],
        json!([
            {"name": "post-list", "url": "/admin/posts"},
            {"name": "post-create", "url": "/admin/posts/create"},
            {"name": "post-edit", "url": "/admin/posts/1/edit"},
            {"name": "settings-page", "url": "/admin/settings-page"},
        ])
    );
    let raw = std::fs::read_to_string(root.join("screentest.json")).unwrap();
    assert!(
        raw.starts_with("{\n    \"plugin\": {\n        \"name\": \"Blog\","),
        "{raw}"
    );

    // Existing config: refused without --force, kept entries with it.
    let run = screentest(&root, &["init", "-n"], &[]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains("screentest.json already exists. Use --force to overwrite.")
    );
    let mut c = config(&root);
    c["screenshots"] = json!([{"name": "post-list", "url": "/admin/posts?custom=1"}]);
    c["install"]["publish"] = json!(["kept-tag"]);
    put(&root, "screentest.json", &c.to_string());
    let run = screentest(
        &root,
        &[
            "init",
            "-n",
            "--force",
            "--screenshots=Post-list",
            "--no-readme",
            "--name=My Blog",
        ],
        &[],
    );
    assert_eq!(run.code, 0, "{}", run.stdout);
    let c = config(&root);
    assert_eq!(c["plugin"]["name"], "My Blog");
    assert_eq!(
        c["screenshots"],
        json!([{"name": "post-list", "url": "/admin/posts?custom=1"}])
    );
    assert_eq!(c["install"]["publish"], json!(["kept-tag"]));
    assert_eq!(c["readme"]["update"], false);
}

#[test]
fn init_needs_composer_json_and_a_directory() {
    let root = tmp();
    let run = screentest(&root, &["init", "-n"], &[]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains("No composer.json found. Are you in a Filament plugin directory?")
    );

    let run = screentest(&root, &["init", "-n", "--path=ghost-dir"], &[]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Plugin path does not exist: ghost-dir"),
        "{}",
        run.stderr
    );
}

fn short_url_plugin(root: &Path) {
    composer(
        root,
        json!({"name": "acme/filament-short-url", "autoload": {"psr-4": {"Acme\\FilamentShortUrl\\": "src/"}}, "require": {"filament/filament": "^3.0"}}),
    );
    put(
        root,
        "src/ShortUrlPlugin.php",
        "<?php\nnamespace Acme\\FilamentShortUrl;\nclass ShortUrlPlugin\n{\n    public function panel($panel)\n    {\n        return (bool) config('short-url.domains.enabled', false);\n    }\n}\n",
    );
    put(
        root,
        "src/Widgets/UsageOverview.php",
        "<?php\nclass UsageOverview\n{\n    public static function canView(): bool\n    {\n        return (bool) config('short-url.tenancy.enabled', false);\n    }\n}\n",
    );
    put(
        root,
        "src/Tables/CustomDomainsTable.php",
        "<?php\nclass CustomDomainsTable\n{\n    public static function fallbackDomain(): ?string\n    {\n        return config('short-url.route.domain') ?? parse_url(config('app.url'), PHP_URL_HOST);\n    }\n}\n",
    );
    put(
        root,
        "vendor/acme/laravel-short-url/src/LaravelShortUrlServiceProvider.php",
        r"<?php
namespace Acme\LaravelShortUrl;
class LaravelShortUrlServiceProvider extends PackageServiceProvider
{
    public static string $name = 'laravel-short-url';
    public function configurePackage(Package $package): void
    {
        $package
            ->name(static::$name)
            ->hasConfigFile('short-url')
            ->hasMigrations(['create_short_urls_table']);
    }
}
",
    );
    put(
        root,
        "vendor/acme/laravel-short-url/config/short-url.php",
        r"<?php
return [
    'domains' => [
        'enabled' => env('SHORT_URL_DOMAINS_ENABLED', false),
        'max_verification_failures' => env('SHORT_URL_DOMAIN_MAX_FAILURES', 10),
    ],
    'security' => [
        'maxmind_db_path' => env('SHORT_URL_MAXMIND_DB_PATH'),
    ],
    'api' => [
        'enabled' => env('SHORT_URL_API_ENABLED', true),
    ],
    'tenancy' => [
        'enabled' => env('SHORT_URL_TENANCY_ENABLED', false),
    ],
    'route' => [
        'domain' => env('SHORT_URL_ROUTE_DOMAIN'),
    ],
];
",
    );
}

#[test]
fn init_follows_publish_tags_and_env_gates_into_deps() {
    let root = tmp();
    short_url_plugin(&root);
    let run = screentest(&root, &["init", "-n", "--deps=acme/laravel-short-url"], &[]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    let c = config(&root);
    assert_eq!(c["filakit"]["kit"], "laravel/laravel");
    assert_eq!(c["install"]["publish"], json!(["short-url-migrations"]));
    assert_eq!(
        c["install"]["env"],
        json!({"SHORT_URL_DOMAINS_ENABLED": "true", "SHORT_URL_TENANCY_ENABLED": "true"})
    );
    assert!(
        run.stdout
            .contains("Detected publish tag(s) from --deps: short-url-migrations\n")
    );
    assert!(run.stdout.contains(
        "Detected env flag(s) from --deps (defaulting to disabled): SHORT_URL_DOMAINS_ENABLED, SHORT_URL_TENANCY_ENABLED\n"
    ));

    // Without --deps, the dependency is never scanned.
    let run = screentest(&root, &["init", "-n", "--force"], &[]);
    assert_eq!(run.code, 0);
    let c = config(&root);
    assert_eq!(
        c["install"]["publish"],
        json!(["short-url-migrations"]),
        "kept from the previous run"
    );
    assert_eq!(c["install"]["env"]["SHORT_URL_DOMAINS_ENABLED"], "true");
    std::fs::remove_file(root.join("screentest.json")).unwrap();
    screentest(&root, &["init", "-n"], &[]);
    let c = config(&root);
    assert_eq!(c["install"]["publish"], json!([]));
    assert_eq!(c["install"]["env"], json!([]));
}

#[test]
fn init_walks_transitive_deps_and_singular_has_migration() {
    let root = tmp();
    composer(
        &root,
        json!({"name": "acme/filament-newsletter", "require": {"filament/filament": "^3.0"}}),
    );
    put(
        &root,
        "vendor/acme/filament-kit/composer.json",
        r#"{"name":"acme/filament-kit","require":{"acme/laravel-media":"^1.0","php":"^8.2","ext-json":"*"}}"#,
    );
    put(
        &root,
        "vendor/acme/filament-kit/src/KitServiceProvider.php",
        "<?php\nclass KitServiceProvider {}\n",
    );
    put(
        &root,
        "vendor/acme/laravel-media/composer.json",
        r#"{"name":"acme/laravel-media","require":[]}"#,
    );
    put(
        &root,
        "vendor/acme/laravel-media/src/MediaServiceProvider.php",
        "<?php\nclass MediaServiceProvider\n{\n    public static string $name = 'laravel-media';\n    public function configurePackage($package): void\n    {\n        $package->name(static::$name)->hasMigrations(['create_media_table']);\n    }\n}\n",
    );
    put(
        &root,
        "vendor/spatie/laravel-medialibrary/src/MediaLibraryServiceProvider.php",
        "<?php\nclass MediaLibraryServiceProvider\n{\n    public function configurePackage($package): void\n    {\n        $package->name('laravel-medialibrary')->hasMigration('create_media_table');\n    }\n}\n",
    );
    put(
        &root,
        "vendor/spatie/laravel-medialibrary/tests/Ignored.php",
        "<?php $this->publishes([], 'ignored-tag');\n",
    );
    let run = screentest(
        &root,
        &[
            "init",
            "-n",
            "--deps=acme/filament-kit, spatie/laravel-medialibrary",
        ],
        &[],
    );
    assert_eq!(run.code, 0, "{}", run.stdout);
    let c = config(&root);
    assert_eq!(
        c["install"]["publish"],
        json!(["medialibrary-migrations", "media-migrations"])
    );
}

#[test]
fn init_handles_a_plain_laravel_package_with_routes() {
    let root = tmp();
    composer(
        &root,
        json!({"name": "acme/laravel-newsletter", "autoload": {"psr-4": {"Acme\\Newsletter\\": "src/"}}, "require": {}}),
    );
    put(
        &root,
        "routes/web.php",
        r"<?php

use Illuminate\Support\Facades\Route;
use Acme\Newsletter\Http\Controllers\SubscriptionController;

Route::prefix('newsletter')
    ->name('newsletter.')
    ->middleware('web')
    ->group(function (): void {
        Route::get('subscribe', [SubscriptionController::class, 'showForm'])
            ->name('subscribe.form');

        Route::get('confirm/{emailGroupMember}', [SubscriptionController::class, 'confirm'])
            ->middleware('signed')
            ->name('confirm');

        Route::get('{route}', [SubscriptionController::class, 'webview'])
            ->name('webview');
    });

Route::get('admin/dashboard', [SubscriptionController::class, 'dashboard'])
    ->middleware('auth')
    ->name('admin.dashboard');
",
    );
    put(
        &root,
        "src/Http/Controllers/SubscriptionController.php",
        r"<?php

namespace Acme\Newsletter\Http\Controllers;

use Acme\Newsletter\Models\EmailGroupMember;

class SubscriptionController
{
    public function showForm() {}
    public function confirm(EmailGroupMember $emailGroupMember) {}
    public function webview(string $route) {}
    public function dashboard() {}
}
",
    );
    let run = screentest(&root, &["init", "-n"], &[]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stdout.contains("No Filament Plugin class detected"));
    assert!(run.stdout.contains(
        "Detected 2 named route(s):\n  - newsletter.subscribe.form\n  - newsletter.confirm (signed)\n"
    ));
    assert!(run.stdout.contains("Skipped 1 auth-gated route(s) — can't be auto-screenshotted without knowing how to authenticate: admin.dashboard\n"));
    assert!(run.stdout.contains("(no safe default value to guess — add manually with the right routeParams): newsletter.webview\n"));
    let c = config(&root);
    assert_eq!(c["plugin"]["name"], "Laravel Newsletter");
    assert_eq!(c["filakit"]["kit"], "laravel/laravel");
    assert_eq!(c["install"]["plugins"], json!([]));
    assert!(c["seed"].get("user").is_none());
    assert_eq!(
        c["seed"]["models"],
        json!([{"model": "Acme\\Newsletter\\Models\\EmailGroupMember", "count": 1}])
    );
    assert_eq!(
        c["screenshots"],
        json!([
            {"name": "newsletter-subscribe-form", "route": "newsletter.subscribe.form"},
            {"name": "newsletter-confirm", "route": "newsletter.confirm", "routeParams": {"emailGroupMember": 1}, "signed": true},
        ])
    );
}

#[test]
fn init_seeds_relation_manager_only_models() {
    let root = tmp();
    composer(
        &root,
        json!({"name": "acme/filament-newsletter", "autoload": {"psr-4": {"Acme\\FilamentNewsletter\\": "src/"}}, "require": {"filament/filament": "^3.0"}}),
    );
    put(
        &root,
        "src/Resources/EmailGroupResource.php",
        r"<?php

namespace Acme\FilamentNewsletter\Resources;

use Filament\Resources\Resource;
use Acme\FilamentNewsletter\Resources\EmailGroupResource\RelationManagers\MembersRelationManager;

class EmailGroupResource extends Resource
{
    protected static ?string $model = \Acme\LaravelNewsletter\Models\EmailGroup::class;

    public static function getRelations(): array
    {
        return [
            MembersRelationManager::class,
        ];
    }
}
",
    );
    put(
        &root,
        "src/Resources/EmailGroupResource/RelationManagers/MembersRelationManager.php",
        "<?php\n\nnamespace Acme\\FilamentNewsletter\\Resources\\EmailGroupResource\\RelationManagers;\n\nclass MembersRelationManager extends RelationManager\n{\n    protected static string $relationship = 'members';\n}\n",
    );
    put(
        &root,
        "vendor/acme/laravel-newsletter/src/Models/EmailGroup.php",
        "<?php\n\nnamespace Acme\\LaravelNewsletter\\Models;\n\nclass EmailGroup extends Model\n{\n    public function members(): HasMany\n    {\n        return $this->hasMany(EmailGroupMember::class);\n    }\n}\n",
    );
    let run = screentest(
        &root,
        &["init", "-n", "--deps=acme/laravel-newsletter"],
        &[],
    );
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stdout.contains("Detected model(s) only reachable via a RelationManager (seeded so their tab isn't empty): EmailGroupMember\n"));
    assert_eq!(
        config(&root)["seed"]["models"],
        json!([
            {"model": "Acme\\LaravelNewsletter\\Models\\EmailGroup", "count": 10},
            {"model": "Acme\\LaravelNewsletter\\Models\\EmailGroupMember", "count": 3, "attributes": {"email_group_id": 1}, "after_resources": true},
        ])
    );
}

#[test]
fn reports_config_errors_like_collision() {
    let root = tmp();
    let run = screentest(&root, &["readme"], &[]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr
            .contains("App\\Exceptions\\ConfigNotFoundException")
    );
    assert!(run.stderr.contains("Configuration file not found at: "));

    put(
        &root,
        "screentest.json",
        r#"{"plugin": {"name": "x"}, "output": {"format": "gif"}}"#,
    );
    let run = screentest(&root, &["readme"], &[]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(
        "Configuration validation failed: Missing required field: plugin.package; Invalid format: gif. Must be one of: png, jpg, webp"
    ), "{}", run.stderr);

    put(&root, "screentest.json", "{nope");
    let run = screentest(&root, &["readme"], &[]);
    assert!(
        run.stderr
            .contains("Configuration validation failed: Invalid JSON: Syntax error")
    );
}

#[test]
fn readme_lists_existing_screenshots() {
    let root = tmp();
    put(
        &root,
        "screentest.json",
        r#"{"plugin": {"name": "Pkg", "package": "vendor/pkg"}, "readme": {"update": true},
            "screenshots": [{"name": "post-list", "url": "/a"}, {"name": "post_edit", "url": "/b"}, {"name": "missing", "url": "/c"}]}"#,
    );
    put(
        &root,
        "README.md",
        "# Pkg\n\n<!-- SCREENSHOTS -->\n\n## Usage\n",
    );
    let run = screentest(&root, &["readme"], &[]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains("No screenshots found. Run \"screentest capture\" first.")
    );

    for f in [
        "light/post-list.png",
        "dark/post-list.png",
        "light/post_edit.png",
    ] {
        put(&root, &format!("screenshots/{f}"), "png");
    }
    let run = screentest(&root, &["readme"], &[]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(
        run.stdout
            .contains("README.md updated with 3 screenshot references.")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("README.md")).unwrap(),
        "# Pkg\n\n<!-- SCREENSHOTS -->\n| Screenshot | Light | Dark |\n|---|---|---|\n| Post list | ![post-list](screenshots/light/post-list.png) | ![post-list](screenshots/dark/post-list.png) |\n| Post edit | ![post_edit](screenshots/light/post_edit.png) | - |\n<!-- SCREENSHOTS -->\n\n## Usage\n"
    );

    put(&root, "README.md", "# no marker\n");
    let run = screentest(&root, &["readme"], &[]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains("Marker <!-- SCREENSHOTS --> not found in README.md — nothing written.")
    );
}

#[test]
fn cleanup_removes_the_temp_project() {
    let root = tmp();
    let project = root.join("temp-project");
    let p = project.display().to_string();
    let run = screentest(&root, &["cleanup", &format!("--project={p}")], &[]);
    assert_eq!(run.code, 0);
    assert!(
        run.stdout
            .contains(&format!("Directory does not exist: {p}"))
    );

    put(&project, "vendor/x.txt", "x");
    let run = screentest(&root, &["cleanup"], &[("SCREENTEST_TEMP_DIR", p.clone())]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stdout.contains(&format!(
        "Temporary project removed: {}",
        p.replace('\\', "/")
    )));
    assert!(!project.exists());
}

#[test]
fn seed_generates_seeders_and_factories() {
    let root = tmp();
    let plugin = root.join("plugin");
    composer(
        &plugin,
        json!({"name": "acme/newsletter", "autoload": {"psr-4": {"Acme\\Newsletter\\": "src/"}}, "require": {"filament/filament": "^3.0"}}),
    );
    put(
        &plugin,
        "src/Enums/ContentType.php",
        "<?php\n\nnamespace Acme\\Newsletter\\Enums;\n\nenum ContentType: string\n{\n    case RichText = 'rich_text';\n    case Markdown = 'markdown';\n}\n",
    );
    put(
        &plugin,
        "src/NewsletterResource.php",
        r"<?php

namespace Acme\Newsletter;

use Filament\Resources\Resource;
use Acme\Newsletter\Enums\ContentType;

class NewsletterResource extends Resource
{
    protected static ?string $model = Newsletter::class;

    public static function form(Form $form): Form
    {
        return $form->schema([
            Select::make('content_type')
                ->options([
                    ContentType::RichText->value => __('acme.content_types.rich_text'),
                    ContentType::Markdown->value => __('acme.content_types.markdown'),
                ]),
            Select::make('status')
                ->options([
                    \Acme\Newsletter\Enums\MissingEnum::Draft->value => __('acme.statuses.draft'),
                ]),
            TextInput::make('subject')->required(),
            Toggle::make('is_sent'),
            FileUpload::make('cover'),
        ]);
    }
}
",
    );
    put(
        &plugin,
        "screentest.json",
        r#"{"plugin": {"name": "N", "package": "acme/newsletter"},
            "seed": {"models": [{"model": "App\\Models\\Tag", "count": 2, "attributes": {"active": true, "name": "x", "rank": 1.5}},
                                {"model": "App\\Models\\Member", "count": 3, "after_resources": true}]}}"#,
    );
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let log = root.join("php.log");
    let php = fake(
        &root,
        "php",
        &format!("echo %*>> \"{}\"", log.display()),
        &format!("echo \"$@\" >> '{}'", log.display()),
    );
    let run = screentest(
        &plugin,
        &["seed", &format!("--project={}", project.display())],
        &[("SCREENTEST_PHP_BINARY", php)],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("Generating and running seeds: ✔\n"));
    assert!(
        run.stdout
            .contains("Seeds generated and executed with auto-detection enabled.\n")
    );
    assert!(
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("artisan db:seed --class=ScreentestSeeder --force")
    );

    let read = |p: &str| std::fs::read_to_string(project.join(p)).unwrap();
    assert_eq!(
        read("database/seeders/ScreentestSeeder.php"),
        "<?php\n\nnamespace Database\\Seeders;\n\nuse Illuminate\\Database\\Seeder;\n\nclass ScreentestSeeder extends Seeder\n{\n    public function run(): void\n    {\n        $this->call([\n            ScreentestLoginUserSeeder::class,\n            ScreentestTagSeeder::class,\n            ScreentestNewsletterSeeder::class,\n            ScreentestMemberSeeder::class,\n        ]);\n    }\n}"
    );
    assert!(read("database/seeders/ScreentestTagSeeder.php").contains(
        "Tag::factory()->count(2)->create(['active' => true, 'name' => 'x', 'rank' => 1.5]);"
    ));
    assert!(
        read("database/seeders/ScreentestLoginUserSeeder.php")
            .contains("\\App\\Models\\User::create([")
    );
    let factory = read("database/factories/NewsletterFactory.php");
    assert!(factory.contains("use Newsletter;\n\nclass NewsletterFactory extends Factory"));
    assert!(factory.contains(
        "            'content_type' => $this->faker->randomElement(['rich_text', 'markdown']),\n            'status' => $this->faker->randomElement(['Draft']),\n            'subject' => $this->faker->word(),\n            'is_sent' => $this->faker->boolean(),\n        ];"
    ), "{factory}");
}

#[test]
fn capture_runs_puppeteer_in_docker_and_copies_the_screenshots() {
    let root = tmp();
    let plugin = root.join("plugin");
    put(
        &plugin,
        "screentest.json",
        r#"{"plugin": {"name": "N", "package": "acme/newsletter"},
            "screenshots": [{"name": "list", "url": "/admin/list", "before": [{"action": "wait", "delay": 200}]},
                            {"name": "confirm", "route": "newsletter.confirm", "routeParams": {"m": 1}, "signed": true},
                            {"name": "broken", "route": "newsletter.broken"}],
            "output": {"scale": 1}}"#,
    );
    let project = root.join("project");
    put(&project, "screenshots/light/list.png", "png-bytes");
    let php = fake(
        &root,
        "php",
        r#"if "%2"=="screentest:resolve-urls" echo {"confirm":{"url":"/newsletter/confirm/1?signature=abc"},"broken":{"error":"Route [newsletter.broken] not defined."}}"#,
        r#"[ "$2" = "screentest:resolve-urls" ] && echo '{"confirm":{"url":"/newsletter/confirm/1?signature=abc"},"broken":{"error":"Route [newsletter.broken] not defined."}}'
exit 0"#,
    );
    let docker_log = root.join("docker.log");
    let docker = fake(
        &root,
        "docker",
        &format!(
            "echo %*>> \"{}\"\nif \"%1\"==\"image\" exit /b 0\necho {{\"type\":\"progress\",\"name\":\"list\",\"theme\":\"light\",\"status\":\"done\",\"path\":\"/app/screenshots/light/list.png\",\"warning\":\"page responded with HTTP 500\"}}\necho {{\"type\":\"progress\",\"name\":\"confirm\",\"theme\":\"light\",\"status\":\"error\",\"error\":\"timeout\"}}\necho {{\"type\":\"complete\"}}",
            docker_log.display()
        ),
        &format!(
            "echo \"$@\" >> '{}'\n[ \"$1\" = image ] && exit 0\necho '{{\"type\":\"progress\",\"name\":\"list\",\"theme\":\"light\",\"status\":\"done\",\"path\":\"/app/screenshots/light/list.png\",\"warning\":\"page responded with HTTP 500\"}}'\necho '{{\"type\":\"progress\",\"name\":\"confirm\",\"theme\":\"light\",\"status\":\"error\",\"error\":\"timeout\"}}'\necho '{{\"type\":\"complete\"}}'",
            docker_log.display()
        ),
    );
    let server = mockito::Server::new();
    let (host, port) = server
        .host_with_port()
        .split_once(':')
        .map(|(h, p)| (h.to_string(), p.to_string()))
        .unwrap();
    let env = [
        ("SCREENTEST_PHP_BINARY", php),
        ("SCREENTEST_DOCKER_BINARY", docker),
        ("SCREENTEST_SERVER_HOST", host.clone()),
        ("SCREENTEST_SERVER_PORT", port.clone()),
    ];
    let run = screentest(
        &plugin,
        &[
            "capture",
            &format!("--project={}", project.display()),
            "--theme=light",
        ],
        &env,
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    let s = &run.stdout;
    assert!(
        s.contains(&format!(
            "Verifying server at http://{host}:{port}...\nServer is running. Starting capture...\n"
        )),
        "{s}"
    );
    assert!(s.contains("Capturing 3 screenshots (3 pages x 1 themes)..."));
    assert!(s.contains("| Name    | Theme | Status | Path "), "{s}");
    assert!(s.contains("| broken  | light | FAIL   | could not resolve route 'newsletter.broken': Route [newsletter.broken] not defined. |"), "{s}");
    assert!(
        s.contains("| list    | light | OK     | screenshots/light/list.png"),
        "{s}"
    );
    assert!(s.contains("| confirm | light | FAIL   | timeout"), "{s}");
    assert!(s.contains("list (light): page responded with HTTP 500\n"));
    assert!(s.ends_with("Done! 1 captured, 2 failed.\n"), "{s}");
    assert_eq!(
        std::fs::read_to_string(plugin.join("screenshots/light/list.png")).unwrap(),
        "png-bytes"
    );

    let script = std::fs::read_to_string(project.join("capture.mjs")).unwrap();
    assert!(
        script.contains(&format!(
            "\"baseUrl\": \"http://host.docker.internal:{port}\""
        )),
        "{script}"
    );
    assert!(script.contains("\"url\": \"/newsletter/confirm/1?signature=abc\""));
    assert!(!script.contains("\"name\": \"broken\""));
    assert!(script.contains("\"before\": [\n                {\n                    \"action\": \"wait\",\n                    \"delay\": 200\n                }\n            ]"), "{script}");
    assert!(script.contains("\"deviceScaleFactor\": 1"));
    assert!(script.contains("\"themes\": [\n        \"light\"\n    ]"));
    let resolver =
        std::fs::read_to_string(project.join("app/Console/Commands/ScreentestResolveUrls.php"))
            .unwrap();
    assert!(!resolver.contains("{{ENTRIES_B64}}"));
    let docker_calls = std::fs::read_to_string(&docker_log).unwrap();
    assert!(docker_calls.contains("image inspect screentest-cli-capture:1"));
    assert!(docker_calls.contains("run --rm -v "));
    assert!(docker_calls.contains(":/app/capture.mjs"));

    let run = screentest(
        &plugin,
        &[
            "capture",
            &format!("--project={}", project.display()),
            "--theme=blue",
        ],
        &env,
    );
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains("Invalid theme: blue. Available themes: light, dark")
    );
}

#[test]
fn capture_fails_without_a_server_or_project() {
    let root = tmp();
    put(
        &root,
        "screentest.json",
        r#"{"plugin": {"name": "N", "package": "a/b"}}"#,
    );
    let run = screentest(&root, &["capture", "--project=nowhere"], &[]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.contains("Project path does not exist: nowhere"));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    let run = screentest(
        &root,
        &["capture", &format!("--project={}", root.display())],
        &[("SCREENTEST_SERVER_PORT", port.clone())],
    );
    assert_eq!(run.code, 1);
    assert!(
        run.stdout.contains(&format!(
            "Cannot connect to server at http://127.0.0.1:{port}: "
        )),
        "{}",
        run.stdout
    );
}

#[test]
fn run_reports_a_failing_step_and_cleans_up() {
    let root = tmp();
    let plugin = root.join("plugin");
    put(
        &plugin,
        "screentest.json",
        r#"{"plugin": {"name": "Blog", "package": "acme/blog"}}"#,
    );
    let composer = fake(
        &root,
        "composer",
        "echo create failed\nexit /b 3",
        "echo create failed\nexit 3",
    );
    let temp = root.join("temp").display().to_string().replace('\\', "/");
    let run = screentest(
        &plugin,
        &["run"],
        &[
            ("SCREENTEST_COMPOSER_BINARY", composer.clone()),
            ("SCREENTEST_TEMP_DIR", temp.clone()),
        ],
    );
    assert_eq!(run.code, 1);
    assert!(run.stdout.starts_with("Screentest - Blog\n\nCreating temporary project: loading...\nCreating temporary project: failed\n"), "{}", run.stdout);
    assert!(run.stdout.contains(&format!(
        "Pipeline failed: Project setup failed while running '{composer} create-project filakitphp/basev5 {temp} --no-interaction --prefer-dist' (exit code: 3): create failed"
    )), "{}", run.stdout);
}
