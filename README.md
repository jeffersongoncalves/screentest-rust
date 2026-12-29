![screentest-rust](banners/screentest-rust.png)

# screentest-rust

Automated documentation screenshots for Filament plugins, in light and dark themes. `screentest` spins up a throwaway Laravel + Filament project, installs your plugin into it, seeds it from a static analysis of your Resources, captures every configured page with headless Chrome and drops the images (and optionally a README table) into your plugin. One native `screentest` binary.

```console
> screentest run
Screentest - My Plugin

Creating temporary project: ✔
Installing plugin: ✔
Registering plugins in panels: ✔
Publishing assets: ✔
Running post-install commands: ✔
Building frontend assets: ✔
Generating and running seeds: ✔
Waiting for Herd to serve project: ✔
Capturing screenshots: ✔

8 screenshots captured successfully.
Updating README.md: ✔

Done! Screenshots saved to: D:\plugins\my-plugin/screenshots
Cleaning up temporary project: ✔
```

It replaces [screentest-cli](https://github.com/jeffersongoncalves/screentest-cli), the PHP version: same `screentest` command, same `screentest.json`, same `SCREENTEST_*` settings, no PHP runtime needed to run the CLI itself.

## Install

**Scoop**

```console
scoop bucket add screentest-rust https://github.com/jeffersongoncalves/screentest-rust
scoop install screentest-rust
```

**winget**

```console
winget install JeffersonGoncalves.ScreentestRust
```

**Cargo**

```console
cargo install jeffersongoncalves-screentest-rust
```

**Download**: grab the archive for your machine from [Releases](https://github.com/jeffersongoncalves/screentest-rust/releases) (`x86_64-pc-windows-msvc` for most PCs, `aarch64-pc-windows-msvc` for ARM) and put `screentest.exe` in a folder on your `PATH`. Linux (static musl) and macOS builds are there too.

Coming from screentest-cli? Run `composer global remove jeffersongoncalves/screentest-cli` first so the two `screentest` commands don't clash. Your `screentest.json` files keep working.

### What the pipeline still needs

The CLI is a single binary, but the project it builds is a Laravel app, so these must be on `PATH`:

- `composer` and `php` (the temp project, seeding, signed-route URLs). [Laravel Herd](https://herd.laravel.com) is detected automatically: its `php.bat`/`composer.bat` are used and the project is served by Herd; without Herd, `php -S` serves it.
- `pnpm` (frontend assets of the temp project).
- `docker`: screenshots are taken by Puppeteer + Chrome inside a Docker image (`screentest-cli-capture:1`, built on first use from the Dockerfile embedded in the binary), the same image the PHP version used, so the output is identical and nothing browser-related is installed on the host.

## Commands

| Command | Description |
|---------|-------------|
| `screentest init` | Analyze the plugin and generate `screentest.json` |
| `screentest run` | Run the complete pipeline (setup → seed → capture → readme → cleanup) |
| `screentest setup` | Create the temporary Filament project and install the plugin |
| `screentest seed` | Generate and run seeds for the temporary project |
| `screentest capture` | Capture screenshots using Puppeteer |
| `screentest readme` | Update README.md with screenshot references |
| `screentest cleanup` | Remove the temporary project |
| `screentest self-update` | Update the screentest CLI to the latest version |

```console
screentest init                                   # interactive: name, package, screenshots, README
screentest init -n --name="My Plugin" --package=vendor/my-plugin --screenshots=all --no-readme
screentest init --deps=vendor/laravel-short-url   # also scan a wrapped package under vendor/ for publish tags / env flags
screentest init --force                           # re-run, keeping manually curated entries
screentest run                                    # whole pipeline in the current plugin
screentest run --path=../my-plugin --keep         # keep the temp project afterwards
screentest run --skip-seed --skip-capture --skip-readme
screentest setup --keep                           # keep the temp project even if a step fails
screentest seed --project=/path/to/temp-project
screentest capture --theme=dark                   # one theme only
screentest readme
screentest cleanup --project=/path/to/temp-project
screentest self-update --check
```

`init` runs without prompts when there is no terminal or with `-n`: `--name`/`--package` default to the detected values, `--screenshots` takes comma-separated keys (`Post-list,page-settings`), `all` (the default) or `""` for none.

## Configuration

`screentest.json` lives in the plugin root:

```json
{
  "plugin": { "name": "My Filament Plugin", "package": "vendor/my-plugin" },
  "filakit": { "kit": "filakitphp/basev5" },
  "install": {
    "extra_packages": [],
    "plugins": [{ "class": "Vendor\\MyPlugin\\MyPluginPlugin", "panel": "admin" }],
    "publish": [],
    "post_install_commands": ["migrate"],
    "env": {}
  },
  "seed": {
    "auto_detect": true,
    "user": { "email": "admin@example.com", "password": "password", "name": "Admin User" },
    "models": []
  },
  "screenshots": [
    {
      "name": "resource-list",
      "url": "admin/resources",
      "selector": "body",
      "viewport": { "width": 1920, "height": 1080 },
      "fullPage": false,
      "before": [{ "action": "wait", "delay": 500 }]
    },
    { "name": "confirm", "route": "newsletter.confirm", "routeParams": { "emailGroupMember": 1 }, "signed": true }
  ],
  "output": { "directory": "screenshots", "themes": ["light", "dark"], "format": "png" },
  "readme": { "update": true, "section_marker": "<!-- SCREENSHOTS -->", "template": "table" }
}
```

Optional keys:

| Key | Default | Purpose |
|---|---|---|
| `filakit.version` | latest tag | Version constraint for `create-project`, e.g. `"dev-main"` |
| `install.env` | `{}` | `KEY=value` lines written into the temp project's `.env` (feature flags gating resources) |
| `seed.user.model` | `App\Models\User` | Model the login user is created with (another guard, e.g. `App\Models\Admin`) |
| `seed.models[].attributes` / `after_resources` | | Fixed attributes; seed after the auto-detected resources (foreign keys) |
| `screenshots[].route` / `routeParams` / `signed` | | Named (optionally signed) route instead of a literal `url`, resolved inside the temp project |
| `screenshots[].guest` | `false` | Capture in a fresh, logged-out browser context (login/register pages) |
| `screenshots[].crop` | | `{ "x", "y", "width", "height" }` |
| `before[].action` | | `click`, `hover`, `wait`, `type`, `select`, `scroll`, `scrollToBottom` |
| `output.format` | `png` | `png`, `jpg` or `webp` |
| `output.scale` | `3` | Device scale factor; `1` gives 1920px-wide images. A screenshot's `viewport.deviceScaleFactor` overrides it |
| `readme.template` | `table` | `table` or `gallery` |

A single `<!-- SCREENSHOTS -->` marker is enough: the section is inserted after it and the closing marker is added.

### Environment

| Variable | Default |
|---|---|
| `SCREENTEST_PHP_BINARY` / `SCREENTEST_COMPOSER_BINARY` / `SCREENTEST_PNPM_BINARY` / `SCREENTEST_DOCKER_BINARY` | `php` / `composer` / `pnpm` / `docker` (Herd's shims when found) |
| `SCREENTEST_DOCKER_IMAGE` | `screentest-cli-capture:1` |
| `SCREENTEST_HERD_ENABLED` | `auto` (`true` forces Herd, `false` uses `php -S`) |
| `SCREENTEST_HERD_DIR` / `SCREENTEST_HERD_TLD` | from Herd's `~/.config/herd/config/valet/config.json` |
| `SCREENTEST_SERVER_HOST` / `SCREENTEST_SERVER_PORT` / `SCREENTEST_SERVER_TIMEOUT` | `127.0.0.1` / `8787` / `30` |
| `SCREENTEST_TEMP_DIR` | `<system temp>/screentest-temp` |
| `SCREENTEST_NAV_TIMEOUT` | `30000` (ms) |

## Auto-seed field mapping

| Filament component | Faker |
|---|---|
| `TextInput('name')` / `('email')` / `('title')` / `('phone')` / `('url')` | `name()` / `safeEmail()` / `sentence(4)` / `phoneNumber()` / `url()` |
| `TextInput()->numeric()` | `numberBetween(0, 100)` |
| `Textarea` / `RichEditor` | `paragraph()` (wrapped in `<p>` for RichEditor) |
| `Toggle` / `Checkbox` | `boolean()` |
| `Select('..._id')` | the related model's factory |
| `Select->options([...])` | a random option key (enum-backed `Enum::Case->value` keys resolved) |
| `DatePicker` / `DateTimePicker` / `ColorPicker` | `date()` / `dateTime()` / `hexColor()` |
| `FileUpload` | skipped |

## Exit codes

| Code | |
|------|--|
| 0 | success |
| 1 | a failed step or capture, invalid/missing config, missing paths, or a usage error |

Colours are on in a terminal; `NO_COLOR=1` turns them off.

## Development

```console
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release      # target/release/screentest(.exe)
```

Releases: bump `version` in `Cargo.toml`, commit, then push a tag with the same version (`git tag 0.2.0 && git push origin 0.2.0`). The workflow builds every target, publishes the release with all archives, and updates the Scoop manifest.

## License

MIT. See [LICENSE.md](LICENSE.md).
