# Changelog

All notable changes to `phpup` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.3.0] - 2027-01-01

### Added
- **`phpup ini unset`**: removes a directive from both user override `.ini` files and `manifest.toml`.
- **GitHub extension commit SHA pinning**: resolves and pins `github:<owner>/<repo>` extensions to their 40-character commit SHA in `manifest.toml` (displayed as a 12-character SHA in `info` and `ext list`) so `phpup upgrade` and `phpup rebuild` stay reproducible, with a note on updating to HEAD.
- **Partial-install resilience and extension failure tracking**: `phpup install` creates minor symlinks as soon as PHP core builds, continues attempting remaining extensions when one fails, records failed extensions in `manifest.toml` (`failed_extensions`, cleared automatically once installed or removed), surfaces incomplete state in `list`, `list --json`, `info`, and `ext list`, and suggests `github:<owner>/<repo>` retry commands first when PECL builds fail.
- **Readable build failure diagnostics**: retries failed parallel `make` invocations with `-j1`, deduplicates repeated compiler errors (`(+N similar)`), strips ANSI escape codes from captured output, omits the redundant `last 30 lines` tail when errors were detected, and skips the `phpup doctor` library hint on unsupported-PHP-version configure errors.
- **Dynamic Fish tab completions**: completes installed PHP versions (`use`, `default`, `info`, `uninstall`, `upgrade`, `rebuild`, `doctor`, `exec`, `fpm`, `config`, `ext`, `ini`, `--php`, `--from`), PHP release branches (`install`), SAPIs (`install --sapi`, `ini ... --sapi`), and build profiles (`install --profile`, `doctor --profile`, `profile show`, `profile save`) without falling back to file names.
- **Live multi-shell CI coverage**: added a GitHub Actions `Shell integration (bash, zsh, fish)` job running the generated wrappers and Fish completions against real `bash`, `zsh`, and `fish`.

### Fixed
- **Zsh wrapper `read-only variable: status` blocker**: renamed `local status=$?` to `local cmd_status=$?` in `init zsh` and `init bash` wrappers so `use`, `auto`, `off`, `default`, `upgrade`, and `uninstall` apply `PATH` updates cleanly without leaking `phpup-env.*` temp files.
- **Nested shell `PATH` preservation, `phpup off`, and manual-choice restoration**: preserves inherited `PHPUP_ACTIVE` across nested shells and `phpup exec`, sets `PHPUP_ACTIVE=system` (clearing `__phpup_prompt` and warning if no system `php` exists) on `phpup off`, and saves/restores manual `phpup use` / `phpup off` picks via `PHPUP_AUTO_PREV` when entering and leaving auto-switched projects.
- **Auto-switch revert on malformed project configs**: reverts an active auto-switch when entering a directory whose `composer.json` / `.phpup.toml` fails to parse.
- **Safe `phpup ini set` quoting**: keeps only simple literals and balanced uppercase PHP bitwise constant expressions (such as `E_ALL & ~E_DEPRECATED`) unquoted and quotes all other values so PHP's INI parser does not reject punctuation or truncate at `;`, and documents `${VAR}` expansion and CLI argument descriptions.
- **Static extension toggle messaging**: `phpup ext disable` / `enable` now reports when an extension is statically compiled into PHP instead of `No ini file found`.
- **Standard Unix exit codes in `phpup exec`**: returns `126` (not executable), `127` (command not found), and `128 + signal` when killed by a signal.
- **Extension list formatting and log hygiene**: aligns `ext list` columns dynamically for SHA versions, truncates extension build logs on fresh installs, and removes duplicate log paths from failure summaries.

## [1.2.1] - 2027-01-01

### Added
- **SHA-256 verification confirmation in `phpup self-update`**: prints `✓ SHA-256 checksum verified (<hash>)` after verifying the downloaded release archive.
- **Notify flag examples and hints**: added `--notify-switch --notify-missing` to `phpup init --help` and the `phpup doctor` `PATH hook` hint.

### Fixed
- **Per-project deduplication for `--notify-missing` and constraint spacing**: tracks `PHPUP_AUTO_MISSING_DIR` across subdirectories of an unmatched project (clearing it on project exit, switch, or `phpup exec`) and removes the double space in grouped constraint formatting (`7.4.* (composer.json)`).
- **Interactive-only auto-hook notices**: gates `--notify-switch` and `--notify-missing` notices behind interactive shell checks (`status is-interactive` in Fish, `[[ -o interactive ]]` in Zsh, `case "$-" in *i*)` in Bash) while preserving silent `PATH` switching in non-interactive shells.
- **Transient `ETXTBSY` retries**: retries `ExecutableFileBusy` errors when probing PHP binaries in health checks and loaded-module lookups.

## [1.2.0] - 2026-12-31

### Changed
- **Switch-only `phpup auto` and project-aware bare `phpup install`**: removed `--install`, `--latest`, `--profile`, and `-v` from `phpup auto`. Running `phpup install` inside a project without a version argument now detects project files and installs the matching PHP version or missing extensions, accepting the full build flags (`-j`, `--dry-run`, `--lib-dir`, `--static`, `--latest`, `--no-dev`, `--profile`, `--with`/`--without`, `--sapi`, `--ext`).
- **Compact `phpup install --dry-run` output**: auto-configured build environment variables are now summarized as a count by default; pass `-v`/`--verbose` to inspect the full environment.
- **README cleanup**: tightened and clarified the intro bullet list.

### Added
- **Optional CGI SAPI support (`--sapi cgi`)**: builds, smoke-tests, and health-checks `bin/php-cgi`, and recognizes CGI-only installs.
- **Optional shell auto-switch notices**: added `--notify-switch` and `--notify-missing` to `phpup init <shell> --auto` and `phpup auto --quiet` (remains silent by default).
- **Stable minor-series symlinks**: maintains relative `versions/<major>.<minor> -> <latest-patch>` symlinks on install, upgrade/rebuild, and uninstall, displayed as `Stable:` in `phpup info`.
- **Additional CLI flags**: added `-j`/`--jobs` to `phpup upgrade` and `--php` to `phpup ext list`.
- **Homebrew `autoremove` protection warning in `phpup doctor`**: inspects `INSTALL_RECEIPT.json` for linked formulae (including `capstone`, `gd`, `libzip`, `openssl@3`, and `imagemagick`) and prints a `brew tab --installed-on-request ...` command for any not marked as installed on request.
- **Git commit hash in non-tag `--version` builds**: `build.rs` embeds the short commit SHA in `--version` and `self-update --check` for non-tag builds while emitting clean semver on exact git tags.

### Fixed
- **Fish `__phpup_prompt` shadowing**: changed `read -l ver` to `read ver` so the default PHP version displays before the first switch.
- **Hyphenated INI values in `phpup ini set`**: enabled `allow_hyphen_values` so commands like `phpup ini set memory_limit -1` work without `--`.
- **`phpup fpm status` visibility**: without `--all`, now always lists running FPM pools for other installed versions alongside the active version.
- **`phpup doctor` labels and optional build tools**: formatted OS and package-manager names (`macOS`, `Homebrew`, etc.) and marked `bison`/`re2c` as optional (`OPT`) for release tarball builds.
- **Lowered MSRV to Rust 1.89**: replaced 14 `map_or_default` calls requiring newer toolchains and declared `rust-version = "1.89"` in `Cargo.toml`.

## [1.1.1] - 2026-12-31

### Added
- **First-class custom library path support (`--lib-dir` and `lib_paths`)** across `phpup install`, `phpup ext install`, `config.toml` (global and per-profile), `.phpup.toml`, `manifest.toml`, `phpup info`, and `phpup doctor`. Wires `<prefix>/bin`, `lib/pkgconfig`, `-L`/`-Wl,-rpath` (omitted for `--static`), and `-I` ahead of system/Homebrew defaults.
- **VHS terminal recording demo** (`assets/demo.gif`, `assets/demo.tape`, `scripts/demo-setup.sh`, `.github/workflows/demo.yml`) embedded in `README.md` showcasing automatic `cd`-hook PHP switching and prompt integration.

### Fixed
- **Fish shell `PATH` isolation**: `phpup init fish` now uses `fish_add_path --path --prepend` (and idiomatic `; and test -s`) so `$PHPUP_ROOT/current/bin` does not persist in universal `$fish_user_paths` and shadow per-shell `phpup use`/`auto`/`off` switches.
- **Auto-switch revert on unmatched projects**: `phpup auto --quiet` now reverts to the global default when moving directly from a matched project into one whose required PHP version is not installed locally.
- **User build environment preservation**: user-supplied `PKG_CONFIG_PATH`, `PATH`, `LDFLAGS`, `CPPFLAGS`, and `CXXFLAGS` now prepend to auto-detected Homebrew/host values instead of overwriting them, `phpup ext install` inherits `manifest.env` and `manifest.lib_paths`, and preflight/`doctor` header checks honor `-I` paths from `CPPFLAGS`.

### Security
- **Resolved all RustSec advisories and unmaintained warnings**: upgraded `quick-xml` to `0.43`, `zip` to `9`, `indicatif` to `0.18`, `console` to `0.16`, `toml` to `1`, `shlex` to `2`, and `sha2` to `0.11`, and replaced `chrono` with `jiff 1` (removing `number_prefix` and `chrono` from `Cargo.lock`).
- **Faster CI security audit**: switched `.github/workflows/ci.yml` from `rustsec/audit-check@v2` to `taiki-e/install-action@v2` (`cargo-audit`) + `cargo-audit audit`, clearing the missing `checks: write` failure and Node 20 deprecation warning.

## [1.1.0] - 2026-12-31

### Added
- **`phpup self-update` (`--check`, `--version`, `--force`, `--verify-attestation`)** to update `phpup` from GitHub Releases with SHA-256 verification, optional/required `gh attestation verify` provenance checks, smoke testing, and atomic replacement.
- **`phpup rebuild` (`[version]`, `--all`, `--broken`)** to recompile installed PHP versions in place against current system/Homebrew libraries after `brew upgrade` or `pacman -Syu`, preserving `manifest.toml` settings, extensions, and restarting running FPM instances.
- **Installed PHP health checks in `phpup doctor`** detecting broken shared-library links and extension startup failures and suggesting `phpup rebuild --broken`.
- **SLSA build provenance attestations** via `actions/attest-build-provenance` in `.github/workflows/release.yml`, **Linux ARM64 (`aarch64-unknown-linux-gnu`)** release builds, and ARM64 support in `install.sh`.
- **Supply-chain security & maintenance**: `rustsec/audit-check` job and weekly schedule in CI, `.github/dependabot.yml`, `SECURITY.md`, Node 24-compatible GitHub Action upgrades, and stripped/thin-LTO release binaries (`[profile.release]`).

## [1.0.0] - 2026-12-31

### Added
- **Static linking support (`phpup install --static`)** passing `--enable-static --disable-shared` (and `EXTRA_LDFLAGS_PROGRAM=-all-static` on Linux) and persisted in `manifest.toml` / profiles.
- **Automatic `10-opcache.ini` enablement** for PHP < 8.5 when `opcache` is built dynamically (PHP 8.5+ compiles OPcache statically into core).
- **Zero-PHP-bootstrap Rust CLI** for managing PHP 7.4+ (dynamically discovering PHP 7, 8, 9+ from `php.net`) on macOS and Linux.
- **Single-pass CLI + FPM compilation** with automatic Homebrew (Apple Silicon `/opt/homebrew`, Intel `/usr/local`, versioned keg-only formulas like `icu4c@77`, `openssl@1.1`/`openssl@3`, `jpeg-turbo`, `gettext`) and Linux `pkg-config`/multiarch probing.
- **Forward-compatible `./configure --help` filtering** that skips removed or always-enabled flags (e.g. `--enable-json` in PHP 8.0+, `--enable-opcache` in PHP 8.5+) while preserving explicit user flags passed after `--`.
- **Live progress UI** with determinate `make` progress bars parsed from generated `Makefile` object lists, live `./configure` and `make install` spinners, error line highlighting, and full build logs.
- **Atomic `--force` rebuilds** that back up an existing installation right before `make install` and restore it automatically if installation or smoke testing fails.
- **Graceful `Ctrl+C` / `SIGTERM` cleanup** that terminates active build subprocesses, restores the terminal cursor, removes incomplete staging files, and preserves existing installs.
- **Declarative per-version manifests (`manifest.toml`)**, reusable profiles (`config.toml`), and `phpup upgrade` preserving variants, SAPIs, extensions, and user `php.ini` overrides.
- **Extension management (`phpup ext`)** supporting PECL, PIE (Packagist `/p2/` with Composer SemVer matching), GitHub (`HEAD` default ref), lazy bundled core extraction, and local directories — compiling in a temporary directory without retaining a PHP build tree.
- **Project auto-detection (`phpup auto`)** walking up directories across `.phpup.toml`, `.php-version`, `.tool-versions`, `composer.lock`, and `composer.json`, with `--check`, `--print`, `--no-dev`, `--install`, `--latest`, and offline `cd` hook auto-revert via `PHPUP_AUTO_ACTIVE`.
- **Safe shell integration (`phpup init bash|zsh|fish`)** using a `PHPUP_ENV_FILE` temp-file handoff and atomic `~/.phpup/current` symlink, plus `phpup completions`.
- **Environment diagnostics (`phpup doctor`)** with copy-pasteable `brew`/`apt`/`dnf`/`pacman`/`apk` install commands, **FPM management (`phpup fpm`)**, **INI override helpers (`phpup ini`)**, and **disk cleanup (`phpup clean`)**.
- **Upfront preflight dependency checks** (with `--no-preflight` escape hatch), `phpup variants`, `phpup doctor --profile`, `phpup fpm config --pool`, `phpup fpm stop --force`, and grouped `phpup auto --check` constraint summaries.
- **Hardened Composer & Packagist parsing**: handles PHP's empty-array JSON encoding (`[]`) in `composer.lock`/`composer.json`, `php-64bit` requirements, and Composer `MetadataMinifier::expand` for Packagist `/p2/` PIE releases.
- **Extension `.ini` preservation & shell polish**: preserves custom extension directives on reinstall, uses balanced-paren `config*.m4` parsing, guards repeated shell `PATH` prepending, and shows `[php:<version>]` in `__phpup_prompt` from `$PHPUP_ROOT/default` with zero subprocesses.
- **FPM & build reliability fixes**: comments out `user`/`group` in generated `www.conf` so `php-fpm --test` and non-root startup succeed cleanly, disables `mysqlnd` compression automatically when `zlib` is disabled, dynamically fits progress lines to terminal width, and removes duplicate error log output.
- **Single-pass Homebrew `/opt` caching** (eliminates per-formula `brew --prefix` calls on macOS), macOS Bison 2.3 detection, active-PID protection in `phpup clean`, and atomic config/manifest/installer writes.
- **POSIX installer (`install.sh`)** with SHA-256 verification, atomic replacement, and GitHub Actions CI + release workflows.
