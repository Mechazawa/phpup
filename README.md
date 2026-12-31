<img src="assets/icon.svg" width="64" height="64" alt="">

# phpup

A fast, declarative PHP version and extension manager written in Rust for **macOS** and **Linux**.

Built from scratch to solve the pain points of `phpbrew`:

- **Zero PHP bootstrap**: written in Rust, so new PHP major/minor releases (8.4, 8.5, 8.6, 9+) never break version switching with deprecation warnings on stdout.
- **Zero manual flag soup on macOS & Linux**: automatically detects Homebrew (Apple Silicon `/opt/homebrew` and Intel `/usr/local`), keg-only formulas (`openssl@3` / `openssl@1.1`, `icu4c`, `libiconv`, `bzip2`, `zlib`, `libxml2`, `curl`, `libpq`, `readline`, etc.), `CXXFLAGS=-std=c++17` for ICU 75+, Linux `pkg-config`, and multiarch library paths.
- **Forward-compatible `./configure`**: probes the extracted PHP version's `./configure --help` and automatically skips removed/always-enabled flags (like `--enable-json` in PHP 8.0+ or `--enable-opcache` in PHP 8.5+) while keeping explicit user flags.
- **Declarative manifests & easy upgrades**: every installation saves `~/.phpup/versions/<name>/manifest.toml` recording its variants, SAPIs, configure overrides, external extensions, and user `php.ini` overrides — so `phpup upgrade 8.4` reproduces your entire setup cleanly.
- **Smart `phpup auto`**: walks up from the current directory looking for `.phpup.toml`, `.php-version`, `.phpbrewrc`, `.tool-versions`, `composer.lock`, and `composer.json`, intersects all PHP constraints, picks the newest compatible installed version, and checks required `ext-*` extensions.
- **Automatic cleanup & single-pass builds**: compiles CLI + FPM in a single pass inside a staging directory (`~/.phpup/tmp/`) that is automatically deleted once the install passes its smoke test.

> **v1 scope**: PHP **7.4+** (dynamically discovers PHP 7, 8, 9+ from `php.net`), **CLI and FPM SAPIs**.

---

## Build from Source

```bash
cargo build --release
cp target/release/phpup ~/.local/bin/phpup
```

Verify required system build tools & libraries for the default profile:

```bash
phpup doctor
```

`phpup doctor` detects your package manager (`brew`, `apt`, `dnf`, `pacman`, `apk`) and prints a single install command for any missing packages.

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

- `--auto` enables an offline directory-change hook calling `phpup auto --quiet`.
- `--prompt` adds a `__phpup_prompt` helper that prints `[php:<version>]`.
- Shell switching uses a `PHPUP_ENV_FILE` temp-file handoff rather than `eval`ing command stdout, so progress output and warnings never break your shell.
- `~/.phpup/current` is maintained as an atomic symlink to your global default version for IDEs and scripts.

Tab completions:

```bash
phpup completions zsh > ~/.zfunc/_phpup
phpup completions bash > /etc/bash_completion.d/phpup
phpup completions fish > ~/.config/fish/completions/phpup.fish
```

---

## Command Reference

### Installing, Upgrading & Removing

```bash
phpup install 8.4                                     # latest 8.4.x with default profile
phpup install 8.4 --with intl,gd --without pear       # comma-separated or repeated flags
phpup install 8.4 --ext redis,xdebug/xdebug           # install PECL or PIE extensions right after build
phpup install 8.4 --name 8.4-zts --with zts           # custom install name
phpup install 8.4 --from 8.3                          # clone config, exts & ini from an existing install
phpup install 8.4 --dry-run                           # inspect resolved flags & env without building
phpup install github:php/php-src@master --name nightly
phpup install 8.4.5 -- --enable-dtrace                # pass raw flags verbatim to ./configure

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
phpup ext list [version]
phpup ext install redis                        # PECL latest stable
phpup ext install xdebug@3.4.0                 # PECL pinned version
phpup ext install xdebug/xdebug                # PIE via Packagist (auto-picks PHP-compatible version)
phpup ext install github:phpredis/phpredis@6.1.0
phpup ext install intl                         # lazily extracts only ext/intl from PHP tarball
phpup ext uninstall redis
phpup ext enable xdebug
phpup ext disable xdebug
phpup ext config xdebug
```

Extensions compile against the installed version's `bin/phpize` and `bin/php-config` in a temporary directory that is deleted immediately afterward — no permanent PHP build tree required. Every install/uninstall/toggle updates `manifest.toml`.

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
phpup fpm stop [version]
phpup fpm restart [version]
phpup fpm status [--all]
phpup fpm config [version]
phpup fpm test [version]

phpup doctor [version]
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

## CI / Self-Hosted Runners

This repository is configured for Mechazawa's private homelab ARC self-hosted runners (`runs-on: home-k8s`, image `ghcr.io/mechazawa/arc-runner-rust:latest`):

- [.github/workflows/ci.yml](.github/workflows/ci.yml): runs `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --all-targets --locked`, and `cargo build --release --locked` on `home-k8s` (with `/cache/cargo` and `/cache/target` caching when mounted).
- [.github/workflows/release.yml](.github/workflows/release.yml): builds Linux release archives on `home-k8s` and macOS (`aarch64` / `x86_64`) archives on `macos-latest` when a `v*` tag is pushed.

## License

MIT
