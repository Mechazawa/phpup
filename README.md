# phpup

Install, switch, and upgrade PHP versions and extensions on macOS and Linux.

- **Standalone binary** — written in Rust with no runtime PHP dependency.
- **Automatic library discovery** — locates Homebrew, system libraries, and matching OpenSSL versions automatically.
- **Live build progress** — shows progress bars and surfaced compiler errors while writing full build logs.
- **Declarative installs** — saves each version's variants, extensions, library paths, and `php.ini` overrides for upgrades and rebuilds.
- **Project-aware switching** — `phpup auto` reads `.phpup.toml`, `.php-version`, `.tool-versions`, `composer.lock`, and `composer.json`.

Supports PHP **7.4+** (CLI, FPM, and optional CGI).

![phpup demo](assets/demo.gif)

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Mechazawa/phpup/master/install.sh | sh
```

Prebuilt binaries include SHA-256 checksums and GitHub build provenance attestations for Apple Silicon, Intel macOS, Linux x86_64, and Linux ARM64. Override the version or install path with `PHPUP_VERSION=v1.3.0` or `PHPUP_INSTALL_DIR=/usr/local/bin` (set `PHPUP_VERIFY_ATTESTATION=1` to require `gh attestation verify`).

Update an existing install anytime:

```bash
phpup self-update --check
phpup self-update
phpup self-update --verify-attestation
```

Verify a downloaded release archive manually:

```bash
sha256sum -c SHA256SUMS.txt --ignore-missing
gh attestation verify phpup-v1.3.0-<target>.tar.gz --repo Mechazawa/phpup
```

From source (Rust 1.89+):

```bash
cargo build --release --locked
cp target/release/phpup ~/.local/bin/phpup
```

## Quickstart

```bash
# 1. Check required build tools and libraries
phpup doctor

# 2. Add shell integration (bash, zsh, or fish)
eval "$(phpup init zsh --auto --prompt)"

# 3. Install PHP 8.4 and set it as default
phpup install 8.4
phpup default 8.4

# 4. Inside any project, install and activate a compatible PHP
phpup install
phpup auto
```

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

- `--auto` switches PHP automatically when you `cd` into a project and reverts when you leave.
- `--notify-switch` prints a short notice when the `--auto` hook switches or reverts PHP versions.
- `--notify-missing` prints a notice when the `--auto` hook enters a project with no matching installed PHP.
- `--prompt` adds a `__phpup_prompt` helper printing `[php:<version>]`.

Tab completions:

```bash
phpup completions zsh > ~/.zfunc/_phpup
phpup completions bash > /etc/bash_completion.d/phpup
phpup completions fish > ~/.config/fish/completions/phpup.fish
```

## Installing & Upgrading

```bash
phpup install                                      # install PHP + extensions for current project
phpup install --latest                             # prefer newest upstream match for project
phpup install 8.4                                  # latest 8.4.x (CLI + FPM)
phpup install 8.4 -j 4                             # limit parallel make jobs
phpup install 8.4 --with intl,gd --without pear    # customize variants
phpup install 8.4 --ext redis,xdebug/xdebug        # install extensions after build
phpup install 8.4 --name 8.4-zts --with zts        # custom install name
phpup install 8.4 --from 8.3                       # copy setup from another install
phpup install 8.4 --static --sapi cli              # static build
phpup install 8.4 --sapi cli,fpm,cgi               # include php-cgi SAPI
phpup install 7.4 --lib-dir /opt/openssl-1.1       # custom library prefix
phpup install 8.4 --dry-run                        # preview flags and missing deps
phpup install 8.4 --no-preflight                   # skip dependency check
phpup install github:php/php-src@master --name nightly
phpup install 8.4.5 -- --enable-dtrace             # pass raw ./configure flags

phpup variants                                     # list available variants
phpup upgrade 8.4                                  # rebuild latest 8.4.x from manifest
phpup upgrade 8.4 -j 4                             # limit parallel make jobs
phpup upgrade --all --keep-old                     # upgrade all, keep old patches
phpup upgrade 8.4 --minor                          # allow minor bump within 8.x
phpup rebuild                                      # recompile active version in place
phpup rebuild -j 4                                 # limit parallel make jobs
phpup rebuild --broken                             # recompile only broken installs (e.g. after brew/pacman upgrade)
phpup rebuild --all                                # recompile every installed version
phpup uninstall 8.3.12 --keep-ini                  # remove and archive user ini
```

`--static` passes `--enable-static --disable-shared` (and `-all-static` on Linux). On Linux, shared OPcache and external `.so` extensions cannot be loaded by a fully static binary on PHP < 8.5; PHP 8.5+ includes OPcache statically. On macOS, `libSystem` stays dynamically linked.

## Switching & Auto-Detection

```bash
phpup use 8.4                  # switch current shell (or `system`)
phpup default 8.4              # set global default (alias: switch)
phpup off                      # revert shell to system PHP

phpup list [--verbose|--json]  # list installed versions
phpup list-remote [8.4]        # list available php.net releases
phpup info [version]           # show paths, manifest, and status
phpup path [bin|ini|ext|...]   # print phpup or active PHP paths
phpup which [php|php-fpm|...]  # print path to an active binary

phpup auto                     # activate newest compatible installed PHP
phpup auto --check             # show detected files, constraints, and missing exts
phpup auto --print             # print matching version name only
phpup auto --no-dev            # ignore require-dev / platform-dev constraints

phpup exec 8.3 -- php -v       # run a command under one version
phpup exec auto -- composer test
phpup exec --all -- php -v     # run across every installed version
```

`phpup auto` is offline and switch-only — if a compatible PHP version or required extension is missing, it suggests running `phpup install`.

Project files checked in order: `.phpup.toml`, `.php-version`, `.tool-versions`, `composer.lock`, `composer.json`.

## Extensions

```bash
phpup ext list [version | --php 8.3]         # list loaded, managed, and missing project exts
phpup ext install redis                      # PECL latest stable (active PHP)
phpup ext install redis --php 8.3            # target a specific installed PHP version
phpup ext install xdebug@3.4.0               # PECL pinned version
phpup ext install xdebug/xdebug              # PIE (Packagist)
phpup ext install github:phpredis/phpredis   # GitHub (defaults to HEAD)
phpup ext install bcmath                     # bundled core extension
phpup ext install imagick --lib-dir /opt/imagemagick
phpup ext uninstall redis
phpup ext enable xdebug
phpup ext disable xdebug
phpup ext config xdebug                      # open extension ini in $EDITOR
```

Custom directives inside extension `.ini` files are preserved when reinstalling. GitHub extensions are pinned to their resolved commit SHA in `manifest.toml` so `phpup upgrade` and `phpup rebuild` stay reproducible; re-run `phpup ext install github:<owner>/<repo>` to move to the newest commit.

## Profiles & `php.ini`

```bash
phpup config show [version]          # global config or a version's manifest
phpup config edit
phpup config export [version]        # export manifest as a TOML profile

phpup profile list
phpup profile show default
phpup profile save web --from 8.4

phpup ini list [version]
phpup ini path [--sapi cli|fpm|cgi] [--base]
phpup ini edit [--sapi cli|fpm|cgi] [--base]
phpup ini set memory_limit 512M      # saved in conf.d and manifest.toml
phpup ini unset memory_limit         # remove from conf.d and manifest.toml
```

`phpup ini set` quotes values containing spaces or punctuation automatically while leaving simple literals and PHP bitwise constant expressions (such as `E_ALL & ~E_DEPRECATED`) unquoted. Note that PHP's `php.ini` parser still expands `${VAR}` environment variable references inside quoted values.

### `~/.phpup/config.toml`

```toml
default_profile = "default"
auto_clean = true
keep_distfiles = false
release_cache_ttl_hours = 24
# jobs = 8
# lib_paths = ["/opt/openssl-1.1"]

[profiles.default]
sapis = ["cli", "fpm"]
variants = ["curl", "dom", "gd", "intl", "mbstring", "mysql", "opcache", "openssl", "pdo", "pgsql", "sqlite", "zip", "zlib"]
extensions = ["redis", "xdebug/xdebug"]
# lib_paths = ["/opt/custom-icu"]

[profiles.default.ini]
memory_limit = "512M"
```

`--lib-dir` (repeatable or comma-separated) and `lib_paths` (in global config, profiles, or `.phpup.toml`) automatically wire `<prefix>/bin`, `lib/pkgconfig`, `-L`/`-Wl,-rpath`, and `-I` ahead of system/Homebrew defaults, skip `-Wl,-rpath` on `--static` builds, persist in `manifest.toml`, and apply to `upgrade`, `rebuild`, `ext install`, and `doctor`.

### `.phpup.toml`

```toml
php = "^8.3"
profile = "default"
extensions = ["redis"]
```

## PHP-FPM, Doctor & Cleanup

```bash
phpup fpm start [version]
phpup fpm stop [version] [--force]
phpup fpm restart [version]
phpup fpm status [--all]
phpup fpm config [version] [--pool]
phpup fpm test [version]

phpup doctor [version | --profile <name>]
phpup clean --dry-run
phpup clean --all
```

## Directory Layout

Override the root directory anytime with `PHPUP_ROOT`.

```text
~/.phpup/
├── config.toml              # settings and build profiles
├── default                  # global default version
├── current -> versions/...  # symlink to default version
├── versions/<minor>         # stable symlink to latest patch (e.g. 8.4 -> 8.4.29) for IDEs
├── versions/<name>/
│   ├── manifest.toml        # saved build config, extensions, and user ini
│   ├── bin/                 # php, phpize, php-config, php-cgi (optional)
│   ├── sbin/                # php-fpm
│   ├── etc/                 # php.ini, php-fpm.conf, conf.d/
│   └── var/                 # run/ (pid, sock) and log/
├── cache/                   # release metadata and optional distfiles
├── logs/                    # build logs
└── tmp/                     # ephemeral build dirs (auto-cleaned)
```

## License

MIT — see [LICENSE](LICENSE).
