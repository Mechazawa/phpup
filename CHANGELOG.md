# Changelog

All notable changes to `phpup` are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
