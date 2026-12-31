# phpup

A fast, declarative PHP version and extension manager written in Rust for **macOS** and **Linux**.

Built from scratch to replace `phpbrew` without its sharpest edges:

- **Zero PHP bootstrap**: written in Rust, so new PHP major/minor releases (8.4, 8.5, 8.6, 9+) never break version switching with deprecation warnings on stdout.
- **Zero manual flag soup on macOS & Linux**: automatically detects Homebrew (Apple Silicon `/opt/homebrew`, Intel `/usr/local`, and versioned keg-only formulas like `icu4c@77`), `openssl@3` (PHP 8.1+) vs `openssl@1.1` (PHP 7.4/8.0), `CXXFLAGS=-std=c++17` for ICU 75+, `jpeg-turbo`, `gettext`, Linux `pkg-config`, and multiarch library paths.
- **Forward-compatible `./configure`**: inspects the extracted PHP version's `./configure --help` and automatically skips removed or always-enabled flags (like `--enable-json` in PHP 8.0+ or `--enable-opcache` in PHP 8.5+) while keeping explicit user flags.
- **Live progress UI (never tail a log file)**: streams `stdout` and `stderr` concurrently to a build log while rendering a determinate `make` progress bar (parsed from generated `Makefile` object lists), live `./configure` and `make install` spinners, error highlights on failure, and clean non-TTY output in CI.
- **Atomic rebuilds & graceful `Ctrl+C` cleanup**: compiles CLI + FPM in a single pass inside `~/.phpup/tmp/` (auto-deleted on success). `--force` rebuilds only swap aside the previous install right before `make install` and restore it if anything fails. Pressing `Ctrl+C` stops the active child process, restores your cursor, and cleans up temp files.
- **Declarative manifests & easy upgrades**: every installation saves `~/.phpup/versions/<name>/manifest.toml` recording variants, SAPIs, configure overrides, external extensions, and user `php.ini` overrides — so `phpup upgrade 8.4` reproduces your full setup cleanly.
- **Smart `phpup auto`**: walks up from the current directory across `.phpup.toml`, `.php-version`, `.phpbrewrc`, `.tool-versions`, `composer.lock`, and `composer.json`, intersects all PHP constraints, prefers a compatible install that already has required extensions, and automatically reverts when you `cd` out of a project.

> **v1 scope**: PHP **7.4+** (dynamically discovers PHP 7, 8, 9+ from `php.net`), **CLI and FPM SAPIs**.

---

## Installation

### Prebuilt Binary (macOS & Linux)

```bash
curl -fsSL https://raw.githubusercontent.com/Mechazawa/phpup/master/install.sh | sh
```

Override defaults with `PHPUP_VERSION=v0.1.0` or `PHPUP_INSTALL_DIR=/usr/local/bin`. Archives and `SHA256SUMS.txt` are published on GitHub Releases for:
- `aarch64-apple-darwin` (Apple Silicon)
- `x86_64-apple-darwin` (Intel macOS)
- `x86_64-unknown-linux-gnu` (Linux x86_64)

### Build from Source

```bash
cargo build --release --locked
cp target/release/phpup ~/.local/bin/phpup
```

---

## Quickstart

```bash
# 1. Verify build tools & system libraries (prints a single brew/apt/dnf/pacman/apk command if anything is missing)
phpup doctor

# 2. Enable shell integration (choose bash, zsh, or fish)
eval "$(phpup init zsh --auto --prompt)"

# 3. Install PHP 8.4 with CLI + FPM and set it as your global default
phpup install 8.4
phpup default 8.4

# 4. Inside any Composer project, detect & activate (or install if missing)
phpup auto --check
phpup auto --install
```

---

## Shell Setup

Add one line to your shell profile:

```bash
# zsh (~/.zshrc)
eval "$(phpup init zsh --auto --prompt)"

# bash (~/.bashrc)
eval "$(phpup init bash --auto --prompt)"

# fish (~/.config/fish/config.fish)
phpup init fish --auto --prompt | source
```

- `--auto` registers an offline directory-change hook calling `phpup auto --quiet` (automatically reverts to your global default when leaving a project; manual `phpup use` overrides it).
- `--prompt` adds a `__phpup_prompt` helper that prints `[php:<version>]` (falls back to reading `$PHPUP_ROOT/default` with zero subprocesses when `PHPUP_ACTIVE` is unset).
- Shell switching uses a `PHPUP_ENV_FILE` temp-file handoff rather than `eval`ing stdout, so build output and warnings can never corrupt your shell.
- `~/.phpup/current` is maintained as an atomic symlink to your global default version for IDEs and scripts.

Tab completions:

```bash
phpup completions zsh > ~/.zfunc/_phpup
phpup completions bash > /etc/bash_completion.d/phpup
phpup completions fish > ~/.config/fish/completions/phpup.fish
```

---

## Directory Layout

```text
~/.phpup/
├── config.toml              # Global settings & reusable build profiles
├── default                  # Global default version name
├── current -> versions/...  # Atomic symlink to default version for IDEs/scripts
├── versions/
│   └── 8.4.5/
│       ├── manifest.toml    # Variants, SAPIs, extensions, configure overrides, user INI
│       ├── bin/             # php, phpize, php-config, ...
│       ├── sbin/            # php-fpm
│       ├── etc/             # php.ini, php-fpm.conf, conf.d/99-phpup-user.ini
│       └── var/             # run/ (pid, sock) and log/
├── cache/
│   ├── releases.json        # Cached php.net metadata (auto-refreshed)
│   └── distfiles/           # Cached tarballs (only kept when keep_distfiles = true)
├── logs/                    # Full build logs for PHP and extensions
└── tmp/                     # Ephemeral staging dirs (auto-cleaned on exit/Ctrl+C)
```

Override the root directory anytime via `PHPUP_ROOT`.

---

## `phpbrew` → `phpup` Cheat Sheet

| `phpbrew` | `phpup` |
|---|---|
| `phpbrew install 8.4 +default +intl -- --with-...` | `phpup install 8.4 --with intl -- --with-...` |
| `phpbrew use 8.4.5` | `phpup use 8.4` |
| `phpbrew switch 8.4.5` | `phpup default 8.4` |
| `phpbrew off` | `phpup off` |
| `phpbrew each php -v` | `phpup exec --all -- php -v` |
| `phpbrew ext install redis` | `phpup ext install redis` (or PIE `xdebug/xdebug`) |
| `phpbrew known --update` | `phpup list-remote --refresh` (auto-refreshes when stale) |
| *(manual rebuild from scratch)* | `phpup upgrade 8.4` |
| *(`.phpbrewrc` only)* | `phpup auto [--install] [--latest] [--check]` |
| `phpbrew clean --all` | `phpup clean --all` |

---

## Command Reference

### Installing, Upgrading & Removing

```bash
phpup install 8.4                                     # latest 8.4.x with default profile
phpup install 8.4 --with intl,gd --without pear       # comma-separated or repeated flags
phpup install 8.4 --ext redis,xdebug/xdebug           # install PECL or PIE extensions right after build
phpup install 8.4 --name 8.4-zts --with zts           # custom install name
phpup install 8.4 --from 8.3                          # clone config, exts & ini from an existing install
phpup install 8.4 --dry-run                           # inspect resolved flags, env & missing deps without building
phpup install 8.4 --no-preflight                      # bypass upfront tool/library dependency check
phpup install github:php/php-src@master --name nightly
phpup install 8.4.5 -- --enable-dtrace                # pass raw flags verbatim to ./configure

phpup variants                                        # list built-in variants and default profile selection

phpup upgrade 8.4                                     # rebuild latest 8.4.x from saved manifest.toml
phpup upgrade --all --keep-old                        # upgrade all installs and keep previous patches
phpup upgrade 8.4 --minor                             # allow minor bump within PHP 8.x

phpup uninstall 8.3.12 --keep-ini                     # remove install, archiving custom user ini
```

### Switching & Project Auto-Detection

```bash
phpup use 8.4                  # activate in current shell (alias/prefix/exact/system)
phpup default 8.4              # set global default & update ~/.phpup/current symlink (alias: switch)
phpup off                      # revert current shell to system PHP

phpup auto                     # walk up & activate newest compatible installed PHP
phpup auto --check             # inspect detected files, constraints, selected version & missing exts
phpup auto --print             # print resolved version name only
phpup auto --no-dev            # ignore require-dev / platform-dev constraints
phpup auto --install           # install PHP only if no local match exists + missing required extensions
phpup auto --install --latest  # force installing newest upstream compatible PHP even if older match exists

phpup exec 8.3 -- php -v       # run a one-off command under 8.3 (alias: run)
phpup exec auto -- composer test
phpup exec --all -- php -v     # run across every installed version
```

### Discovery & Inspection

```bash
phpup list                     # list installed versions (alias: ls)
phpup list --verbose --json
phpup list-remote 8.4 --all    # list available php.net releases >= 7.4 (aliases: ls-remote, available)
phpup info [version]           # inspect manifest, SAPIs, variants, extensions, and ini overrides
phpup path [root|current|bin|sbin|etc|ini|ext|logs|cache]
phpup which [php|php-fpm|phpize|php-config]
```

### Extensions (PECL, PIE, GitHub, Bundled & Local)

```bash
phpup ext list [version]                       # also highlights missing extensions for current project
phpup ext install redis                        # PECL latest stable
phpup ext install xdebug@3.4.0                 # PECL pinned version
phpup ext install xdebug/xdebug                # PIE via Packagist (auto-picks PHP-compatible version)
phpup ext install github:phpredis/phpredis     # defaults to HEAD; or pin @tag/@branch
phpup ext install intl                         # lazily extracts only ext/intl from PHP tarball
phpup ext uninstall redis                      # removes .ini, .so, and manifest entry
phpup ext enable xdebug
phpup ext disable xdebug
phpup ext config xdebug
```

Extensions compile against the installed version's `bin/phpize` and `bin/php-config` in a temporary directory that is deleted immediately afterward — no permanent PHP build tree required. `PHP_NEW_EXTENSION(...)` in `config*.m4` (including `config0.m4`..`config9.m4`) is parsed with balanced parenthesis matching to detect true module names and Zend extensions, Packagist `/p2/` minified metadata is expanded cleanly, and custom directives in extension `.ini` files are preserved on reinstall.

### Configuration, Profiles & `php.ini`

```bash
phpup config show [version]          # show ~/.phpup/config.toml or a version's manifest.toml
phpup config edit                    # edit ~/.phpup/config.toml in $EDITOR
phpup config export [version]        # export a version's manifest as a reusable TOML profile

phpup profile list
phpup profile show default
phpup profile save web --from 8.4    # snapshot an installed version into a named profile

phpup ini list [version]             # run `php --ini`
phpup ini path [--sapi cli|fpm] [--base]
phpup ini edit [--sapi cli|fpm] [--base]
phpup ini set memory_limit 512M      # writes conf.d/99-phpup-user.ini and saves to manifest.toml
```

### FPM, Diagnostics & Cleanup

```bash
phpup fpm start [version]
phpup fpm stop [version] [--force]
phpup fpm restart [version]
phpup fpm status [--all]
phpup fpm config [version] [--pool]
phpup fpm test [version]

phpup doctor [version | --profile <name>]
phpup clean --dry-run
phpup clean --all                    # clean tmp/, cache/distfiles/, logs/, and releases cache
```

---

## Configuration Files

### Global Config (`~/.phpup/config.toml`)

```toml
default_profile = "default"
auto_clean = true
keep_distfiles = false
release_cache_ttl_hours = 24

[profiles.default]
sapis = ["cli", "fpm"]
variants = ["bcmath", "bz2", "calendar", "ctype", "curl", "dom", "exif", "fileinfo", "filter", "gd", "iconv", "intl", "mbstring", "mysql", "opcache", "openssl", "pcntl", "pdo", "pgsql", "phar", "posix", "readline", "session", "simplexml", "sockets", "sodium", "sqlite", "tokenizer", "xml", "xmlreader", "xmlwriter", "zip", "zlib"]
extensions = ["redis", "xdebug/xdebug"]

[profiles.default.ini]
memory_limit = "512M"
```

### Project Config (`.phpup.toml`)

Precedence order for `phpup auto`:
1. `.phpup.toml`
2. `.php-version` / `.phpbrewrc` / `.tool-versions`
3. `composer.lock` (plus sibling `composer.json`)
4. `composer.json`

```toml
php = "^8.3"
profile = "default"
extensions = ["redis"]
```

---

## CI & Releases

- [.github/workflows/ci.yml](.github/workflows/ci.yml): runs on `runs-on: home-k8s` (`ghcr.io/mechazawa/arc-runner-rust:latest`) enforcing `sh -n install.sh`, `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` (with `forbid(unsafe_code)` + `clippy::pedantic`), `cargo test --all-targets --locked`, and `cargo build --release --locked`.
- [.github/workflows/release.yml](.github/workflows/release.yml): triggered on `v*` tags; builds Linux (`x86_64`) on `home-k8s` and macOS (`aarch64`/`x86_64`) on `macos-latest`, packages `phpup`, `README.md`, and `LICENSE` with `SHA256SUMS.txt`, and publishes a GitHub Release.

## License

MIT — see [LICENSE](LICENSE).
