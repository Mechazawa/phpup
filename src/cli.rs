use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{self, Command as ProcCommand};

use anyhow::{anyhow, Context, Result};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, Shell};
use console::style;

use crate::auto::{self, AutoOptions};
use crate::builder::{self, InstallOptions};
use crate::clean::{self, CleanOptions};
use crate::config::{GlobalConfig, InstallManifest};
use crate::doctor;
use crate::ext::{self, ExtInstallOptions};
use crate::fpm;
use crate::ini;
use crate::paths::{self, PhpUpPaths};
use crate::releases;
use crate::self_update;
use crate::shell::{self, ShellKind};
use crate::ui;
use crate::variants;

#[derive(Parser, Debug)]
#[command(
    name = "phpup",
    version = env!("PHPUP_LONG_VERSION"),
    about = "A fast, declarative PHP version and extension manager for macOS and Linux",
    after_help = "Examples:\n  phpup doctor\n  phpup install\n  phpup install 8.4 --with intl,gd --ext redis\n  phpup auto\n  phpup upgrade 8.4\n  eval \"$(phpup init zsh --auto --prompt)\""
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Install a PHP version
    #[command(
        alias = "i",
        after_help = "Examples:\n  phpup install\n  phpup install --dry-run\n  phpup install 8.4\n  phpup install 8.4 --with intl,gd --without pear --ext redis,xdebug/xdebug\n  phpup install 8.4 --from 8.3 --dry-run\n  phpup install 8.4.5 -- --enable-dtrace"
    )]
    Install {
        /// Version spec (e.g. 8.4, 8.4.5, latest, 8.4.0RC1, github:php/php-src@master)
        spec: Option<String>,
        /// Base profile from ~/.phpup/config.toml
        #[arg(long)]
        profile: Option<String>,
        /// Copy variants, SAPIs, extensions & ini overrides from an installed version or TOML file
        #[arg(long)]
        from: Option<String>,
        /// Custom installation name (e.g. 8.4-zts)
        #[arg(long)]
        name: Option<String>,
        /// Built-in variants to enable (comma-separated or repeated)
        #[arg(long = "with", value_delimiter = ',')]
        with: Vec<String>,
        /// Built-in variants to disable (comma-separated or repeated)
        #[arg(long = "without", value_delimiter = ',')]
        without: Vec<String>,
        /// External extensions to install after PHP builds (PECL, PIE, GitHub)
        #[arg(long = "ext", value_delimiter = ',')]
        exts: Vec<String>,
        /// SAPIs to compile in one pass (cli, fpm, cgi)
        #[arg(long = "sapi", value_delimiter = ',')]
        sapis: Option<Vec<String>>,
        /// Seed php.ini from php.ini-production instead of php.ini-development
        #[arg(long)]
        production: bool,
        /// Link PHP statically (--enable-static --disable-shared; -all-static on Linux)
        #[arg(long = "static")]
        static_build: bool,
        /// Number of parallel make jobs
        #[arg(short = 'j', long)]
        jobs: Option<usize>,
        /// Keep extracted build source directory after install
        #[arg(long)]
        keep_source: bool,
        /// Print full build plan and ./configure command without compiling
        #[arg(long)]
        dry_run: bool,
        /// Rebuild even if already installed
        #[arg(short = 'f', long)]
        force: bool,
        /// Stream full compiler output instead of writing silently to log file
        #[arg(short = 'v', long)]
        verbose: bool,
        /// Force refresh of the php.net release cache
        #[arg(long)]
        refresh: bool,
        /// Skip upfront tool/library preflight dependency checks
        #[arg(long)]
        no_preflight: bool,
        /// Custom library prefix(es) to wire into `PKG_CONFIG_PATH`, `PATH`, `LDFLAGS`, and `CPPFLAGS`
        #[arg(long = "lib-dir", value_delimiter = ',')]
        lib_dirs: Vec<String>,
        /// When installing from project files (no version arg), install the newest compatible upstream release even if a local match exists
        #[arg(long)]
        latest: bool,
        /// When installing from project files, ignore Composer require-dev constraints
        #[arg(long)]
        no_dev: bool,
        /// Raw arguments passed verbatim to ./configure after `--`
        #[arg(last = true)]
        configure_args: Vec<String>,
    },

    /// Upgrade an installed PHP version using its saved manifest
    #[command(
        alias = "up",
        after_help = "Examples:\n  phpup upgrade 8.4\n  phpup upgrade --all --keep-old\n  phpup upgrade 8.4 --minor --dry-run"
    )]
    Upgrade {
        /// Installed version to upgrade (defaults to active version)
        target: Option<String>,
        /// Upgrade all installed versions
        #[arg(long)]
        all: bool,
        /// Allow bumping to a newer minor version within the same major series
        #[arg(long)]
        minor: bool,
        /// Keep the previous patch installation after upgrading
        #[arg(long)]
        keep_old: bool,
        /// Number of parallel make jobs
        #[arg(short = 'j', long)]
        jobs: Option<usize>,
        /// Show upgrade plan without building
        #[arg(long)]
        dry_run: bool,
        /// Stream full compiler output
        #[arg(short = 'v', long)]
        verbose: bool,
    },

    /// Recompile installed PHP version(s) in place against current system libraries
    #[command(
        after_help = "Examples:\n  phpup rebuild\n  phpup rebuild 8.4\n  phpup rebuild --all\n  phpup rebuild --broken\n  phpup rebuild --all --dry-run"
    )]
    Rebuild {
        /// Installed version to rebuild (defaults to active version)
        #[arg(conflicts_with_all = ["all", "broken"])]
        target: Option<String>,
        /// Rebuild every installed PHP version
        #[arg(long, conflicts_with = "broken")]
        all: bool,
        /// Probe installed versions and rebuild only those with broken libraries or extensions
        #[arg(long, conflicts_with = "all")]
        broken: bool,
        /// Number of parallel make jobs
        #[arg(short = 'j', long)]
        jobs: Option<usize>,
        /// Preview rebuild plan without compiling
        #[arg(long)]
        dry_run: bool,
        /// Skip upfront tool/library preflight dependency checks
        #[arg(long)]
        no_preflight: bool,
        /// Stream full compiler output
        #[arg(short = 'v', long)]
        verbose: bool,
    },

    /// Remove one or more installed PHP versions
    #[command(aliases = ["rm", "remove"])]
    Uninstall {
        /// Installed version names to remove
        #[arg(required = true)]
        versions: Vec<String>,
        /// Archive custom user ini overrides to ~/.phpup/archived-ini/
        #[arg(long)]
        keep_ini: bool,
    },

    /// Activate a PHP version in the current shell (or show the active version)
    Use {
        /// Installed version, partial prefix (e.g. 8.4), alias, or `system`
        version: Option<String>,
    },

    /// Set or show the global default PHP version
    #[command(alias = "switch")]
    Default {
        /// Installed version, partial prefix (e.g. 8.4), alias, or `system`
        version: Option<String>,
    },

    /// Revert the current shell to system PHP
    Off,

    /// Detect and activate a compatible PHP version from the current directory upward
    #[command(after_help = "Examples:\n  phpup auto\n  phpup auto --check\n  phpup auto --print")]
    Auto {
        /// Starting directory (defaults to current working directory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Print detected constraints and resolution without switching
        #[arg(long, alias = "dry-run")]
        check: bool,
        /// Ignore require-dev / platform-dev constraints
        #[arg(long)]
        no_dev: bool,
        /// Print only the resolved version name
        #[arg(long)]
        print: bool,
        /// Quiet mode for shell cd hooks (never makes network calls)
        #[arg(long)]
        quiet: bool,
        /// Print a notice to stderr when --quiet switches or reverts PHP versions
        #[arg(long)]
        notify_switch: bool,
        /// Print a notice to stderr when --quiet finds no matching installed PHP
        #[arg(long)]
        notify_missing: bool,
    },

    /// Run a command under a specific PHP version (or `auto`, or `--all`)
    #[command(alias = "run")]
    Exec {
        /// PHP version name, prefix, or `auto`
        version: Option<String>,
        /// Run the command against every installed PHP version
        #[arg(long, conflicts_with = "version")]
        all: bool,
        /// Command and arguments to execute after `--`
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },

    /// List installed PHP versions
    #[command(alias = "ls")]
    List {
        /// Show install prefixes and manifest summaries
        #[arg(short = 'v', long)]
        verbose: bool,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },

    /// List available PHP releases from php.net (>= 7.4)
    #[command(aliases = ["ls-remote", "available"])]
    ListRemote {
        /// Optional prefix filter (e.g. 8.4)
        filter: Option<String>,
        /// Show all patch releases instead of the latest few per minor
        #[arg(long)]
        all: bool,
        /// Force refresh of cached release metadata
        #[arg(long)]
        refresh: bool,
    },

    /// Show details and manifest for an installed PHP version
    Info {
        /// Version name (defaults to active version)
        version: Option<String>,
    },

    /// Print phpup or active PHP paths
    Path {
        #[arg(value_enum, default_value_t = PathTarget::Current)]
        target: PathTarget,
        /// Version name (defaults to active version)
        #[arg(long)]
        php: Option<String>,
    },

    /// Print path to a binary inside the active PHP installation
    Which {
        /// Binary name (default: php)
        #[arg(default_value = "php")]
        binary: String,
    },

    /// List built-in build variants and show which are enabled by default
    #[command(alias = "list-variants")]
    Variants,

    /// Manage PHP extensions (PECL, PIE, GitHub, bundled, local)
    #[command(
        after_help = "Examples:\n  phpup ext install redis\n  phpup ext install xdebug@3.4.0\n  phpup ext install xdebug/xdebug\n  phpup ext install github:phpredis/phpredis"
    )]
    Ext {
        #[command(subcommand)]
        command: ExtCommands,
    },

    /// View, edit, or export phpup configuration and manifests
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },

    /// Manage reusable build profiles
    Profile {
        #[command(subcommand)]
        command: ProfileCommands,
    },

    /// Inspect and edit php.ini files (user overrides persist across upgrades)
    Ini {
        #[command(subcommand)]
        command: IniCommands,
    },

    /// Manage php-fpm processes for installed versions
    Fpm {
        #[command(subcommand)]
        command: FpmCommands,
    },

    /// Check build tools and system/Homebrew libraries
    Doctor {
        /// Check libraries required by a specific installed version's manifest
        version: Option<String>,
        /// Check libraries required by a specific profile from config.toml
        #[arg(long, conflicts_with = "version")]
        profile: Option<String>,
    },

    /// Clean up staging directories, distfiles, logs, and caches
    Clean {
        /// Remove cached source tarballs
        #[arg(long)]
        distfiles: bool,
        /// Remove build logs
        #[arg(long)]
        logs: bool,
        /// Remove cached release metadata
        #[arg(long)]
        cache: bool,
        /// Clean tmp, distfiles, logs, and cache
        #[arg(long)]
        all: bool,
        /// Show what would be removed without deleting anything
        #[arg(long)]
        dry_run: bool,
    },

    /// Print shell initialization script
    #[command(
        after_help = "Examples:\n  eval \"$(phpup init zsh --auto --prompt)\"\n  eval \"$(phpup init bash --auto --prompt)\"\n  phpup init fish --auto --prompt | source\n  phpup init fish --auto --notify-switch --notify-missing --prompt | source"
    )]
    Init {
        #[arg(value_enum)]
        shell: ShellKind,
        /// Enable automatic `phpup auto --quiet` hook on directory change
        #[arg(long)]
        auto: bool,
        /// Define `__phpup_prompt` helper for shell prompts
        #[arg(long)]
        prompt: bool,
        /// Print a notice when the --auto hook switches or reverts PHP versions
        #[arg(long, requires = "auto")]
        notify_switch: bool,
        /// Print a notice when the --auto hook enters a project with no matching installed PHP
        #[arg(long, requires = "auto")]
        notify_missing: bool,
    },

    /// Update the phpup binary from GitHub Releases (verifies SHA-256 and provenance)
    #[command(
        name = "self-update",
        after_help = "Examples:\n  phpup self-update\n  phpup self-update --check\n  phpup self-update --version v1.3.0\n  phpup self-update --verify-attestation"
    )]
    SelfUpdate {
        /// Check for a newer release without installing it
        #[arg(long)]
        check: bool,
        /// Install a specific release tag (e.g. v1.3.0)
        #[arg(long)]
        version: Option<String>,
        /// Reinstall even if already on the target version
        #[arg(short = 'f', long)]
        force: bool,
        /// Require GitHub build provenance verification via `gh attestation verify`
        #[arg(long)]
        verify_attestation: bool,
    },

    /// Generate shell tab completions
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum PathTarget {
    Root,
    Current,
    Bin,
    Sbin,
    Etc,
    Ini,
    Ext,
    Logs,
    Cache,
}

#[derive(Subcommand, Debug)]
pub enum ExtCommands {
    /// List loaded and managed extensions
    #[command(alias = "ls")]
    List {
        /// Version name (defaults to active version)
        #[arg(conflicts_with = "php")]
        version: Option<String>,
        /// Target PHP version (defaults to active version)
        #[arg(long, conflicts_with = "version")]
        php: Option<String>,
    },
    /// Install one or more extensions (PECL, PIE vendor/pkg, github:owner/repo, or bundled)
    #[command(alias = "i")]
    Install {
        /// Extension specs (e.g. redis, xdebug@3.4.0, xdebug/xdebug)
        #[arg(required = true)]
        specs: Vec<String>,
        /// Target PHP version (defaults to active version)
        #[arg(long)]
        php: Option<String>,
        /// Parallel make jobs
        #[arg(short = 'j', long)]
        jobs: Option<usize>,
        /// Stream full compiler output
        #[arg(short = 'v', long)]
        verbose: bool,
        /// Custom library prefix(es) to wire into `PKG_CONFIG_PATH`, `PATH`, `LDFLAGS`, and `CPPFLAGS`
        #[arg(long = "lib-dir", value_delimiter = ',')]
        lib_dirs: Vec<String>,
        /// Raw flags passed to extension ./configure after `--`
        #[arg(last = true)]
        configure_args: Vec<String>,
    },
    /// Uninstall one or more managed extensions
    #[command(aliases = ["rm", "remove"])]
    Uninstall {
        #[arg(required = true)]
        names: Vec<String>,
        #[arg(long)]
        php: Option<String>,
    },
    /// Enable a disabled extension ini file
    Enable {
        name: String,
        #[arg(long)]
        php: Option<String>,
    },
    /// Disable an extension ini file without uninstalling it
    Disable {
        name: String,
        #[arg(long)]
        php: Option<String>,
    },
    /// Edit an extension's ini file in $EDITOR
    Config {
        name: String,
        #[arg(long)]
        php: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
    /// Print ~/.phpup/config.toml or a specific version's manifest.toml
    Show { version: Option<String> },
    /// Edit ~/.phpup/config.toml in $EDITOR
    Edit,
    /// Export an installed version's manifest as a reusable TOML profile
    Export { version: Option<String> },
}

#[derive(Subcommand, Debug)]
pub enum ProfileCommands {
    /// List available build profiles
    List,
    /// Show a profile's TOML definition
    Show {
        /// Profile name from ~/.phpup/config.toml
        name: String,
    },
    /// Save an installed version's configuration as a reusable profile
    Save {
        /// Name for the saved profile
        name: String,
        /// Installed PHP version to copy configuration from
        #[arg(long)]
        from: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum IniCommands {
    /// List loaded php.ini files
    List {
        /// Version name (defaults to active version)
        version: Option<String>,
    },
    /// Print the path to the target ini file
    Path {
        /// Target PHP version (defaults to active version)
        #[arg(long)]
        php: Option<String>,
        /// Target SAPI (cli, fpm, or cgi)
        #[arg(long)]
        sapi: Option<String>,
        /// Target the base php.ini instead of user overrides
        #[arg(long)]
        base: bool,
    },
    /// Edit user override ini (or base php.ini with --base) in $EDITOR
    Edit {
        /// Target PHP version (defaults to active version)
        #[arg(long)]
        php: Option<String>,
        /// Target SAPI (cli, fpm, or cgi)
        #[arg(long)]
        sapi: Option<String>,
        /// Target the base php.ini instead of user overrides
        #[arg(long)]
        base: bool,
    },
    /// Set a directive cleanly (recorded in manifest.toml for upgrades)
    ///
    /// Values with spaces or punctuation are quoted automatically while simple
    /// literals and PHP bitwise constant expressions (e.g. `E_ALL & ~E_DEPRECATED`)
    /// stay unquoted. Note that PHP still expands `${VAR}` environment references
    /// inside quoted `php.ini` values.
    Set {
        /// INI directive name (e.g. `memory_limit`)
        key: String,
        /// Value to assign (negative values like -1 are accepted directly)
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Target PHP version (defaults to active version)
        #[arg(long)]
        php: Option<String>,
        /// Target SAPI (cli, fpm, or cgi)
        #[arg(long)]
        sapi: Option<String>,
    },
    /// Remove a directive from user overrides and manifest.toml
    Unset {
        /// INI directive name to remove
        key: String,
        /// Target PHP version (defaults to active version)
        #[arg(long)]
        php: Option<String>,
        /// Target SAPI (cli, fpm, or cgi)
        #[arg(long)]
        sapi: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum FpmCommands {
    Start {
        version: Option<String>,
    },
    Stop {
        version: Option<String>,
        /// Send SIGKILL if php-fpm does not exit gracefully within 5s
        #[arg(long)]
        force: bool,
    },
    Restart {
        version: Option<String>,
    },
    Status {
        version: Option<String>,
        #[arg(long)]
        all: bool,
    },
    Config {
        version: Option<String>,
        /// Open pool configuration (php-fpm.d/www.conf) instead of php-fpm.conf
        #[arg(long)]
        pool: bool,
    },
    Test {
        version: Option<String>,
    },
}

pub fn run() -> Result<()> {
    crate::ui::install_signal_handler();
    let cli = Cli::parse();
    let paths = PhpUpPaths::from_env()?;
    let cfg = GlobalConfig::load(&paths)?;

    match cli.command {
        Commands::Install {
            spec,
            profile,
            from,
            name,
            with,
            without,
            exts,
            sapis,
            production,
            static_build,
            jobs,
            keep_source,
            dry_run,
            force,
            verbose,
            refresh,
            no_preflight,
            lib_dirs,
            latest,
            no_dev,
            configure_args,
        } => {
            let opts = InstallOptions {
                spec,
                profile,
                from,
                name,
                with,
                without,
                exts,
                sapis,
                production,
                static_build,
                jobs,
                keep_source,
                dry_run,
                force,
                verbose,
                refresh,
                no_preflight,
                extra_ini: BTreeMap::new(),
                extra_configure_args: configure_args,
                lib_dirs,
                latest,
                no_dev,
            };
            if opts.spec.is_none() && opts.from.is_none() {
                builder::install_for_project(&paths, &cfg, &opts)?;
            } else {
                builder::install_php(&paths, &cfg, &opts)?;
            }
        }

        Commands::Upgrade {
            target,
            all,
            minor,
            keep_old,
            jobs,
            dry_run,
            verbose,
        } => {
            builder::upgrade_versions(
                &paths,
                &cfg,
                &builder::UpgradeOptions {
                    target,
                    all,
                    allow_minor: minor,
                    keep_old,
                    jobs,
                    dry_run,
                    verbose,
                },
            )?;
        }

        Commands::Rebuild {
            target,
            all,
            broken,
            jobs,
            dry_run,
            no_preflight,
            verbose,
        } => {
            builder::rebuild_versions(
                &paths,
                &cfg,
                &builder::RebuildOptions {
                    target,
                    all,
                    broken,
                    jobs,
                    dry_run,
                    no_preflight,
                    verbose,
                },
            )?;
        }

        Commands::Uninstall { versions, keep_ini } => {
            let active_before = paths.active_version()?;
            for spec in versions {
                let resolved = paths
                    .resolve_installed_name(&spec)?
                    .ok_or_else(|| not_installed_err(&paths, &spec))?;
                if resolved == "system" {
                    return Err(anyhow!("Cannot uninstall 'system' PHP"));
                }
                if fpm::is_running(&paths, &resolved) {
                    fpm::stop(&paths, &resolved, false)?;
                }
                if keep_ini {
                    let user_ini = paths.version_user_ini(&resolved);
                    if user_ini.is_file() {
                        let archive_dir = paths.root().join("archived-ini");
                        fs::create_dir_all(&archive_dir)?;
                        let dest = archive_dir.join(format!("{resolved}.ini"));
                        fs::copy(&user_ini, &dest)?;
                        println!("Archived user ini to {}", dest.display());
                    }
                }
                let dir = paths.version_dir(&resolved);
                let reclaimed = clean::path_size(&dir);
                if dir.is_dir() {
                    fs::remove_dir_all(&dir)
                        .with_context(|| format!("Failed to remove {}", dir.display()))?;
                }
                let _ = paths.sync_minor_symlinks();
                if paths.default_version()?.as_deref() == Some(resolved.as_str()) {
                    shell::set_default_version(&paths, "system")?;
                }
                if active_before.as_deref() == Some(resolved.as_str()) {
                    let target = if paths.default_version()?.is_some() {
                        shell::ShellTarget::Default
                    } else {
                        shell::ShellTarget::System
                    };
                    let _ = shell::write_env_file_for_target(
                        &paths,
                        target,
                        shell::AutoEnvState::default(),
                    );
                }
                println!(
                    "Uninstalled PHP {resolved} (reclaimed {}).",
                    clean::format_bytes(reclaimed)
                );
            }
        }

        Commands::Use { version } => match version {
            None => match paths.active_version()? {
                Some(v) => println!("{v}"),
                None => println!("system"),
            },
            Some(spec) => {
                let resolved = paths
                    .resolve_installed_name(&spec)?
                    .ok_or_else(|| not_installed_err(&paths, &spec))?;
                let target = if resolved == "system" {
                    shell::ShellTarget::System
                } else {
                    shell::ShellTarget::Version(&resolved)
                };
                let written = shell::write_env_file_for_target(
                    &paths,
                    target,
                    shell::AutoEnvState::default(),
                )?;
                if written {
                    println!("Using PHP {resolved}");
                } else {
                    println!("Selected PHP {resolved}");
                    eprintln!(
                        "Note: run `eval \"$(phpup init <bash|zsh|fish>)\"` in your shell profile so `phpup use` updates PATH."
                    );
                }
            }
        },

        Commands::Default { version } => match version {
            None => match paths.default_version()? {
                Some(v) => println!("{v}"),
                None => println!("system"),
            },
            Some(spec) => {
                let resolved = paths
                    .resolve_installed_name(&spec)?
                    .ok_or_else(|| not_installed_err(&paths, &spec))?;
                shell::set_default_version(&paths, &resolved)?;
                let target = if resolved == "system" {
                    shell::ShellTarget::System
                } else {
                    shell::ShellTarget::Default
                };
                let _ = shell::write_env_file_for_target(
                    &paths,
                    target,
                    shell::AutoEnvState::default(),
                )?;
                println!("Default PHP set to {resolved}");
            }
        },

        Commands::Off => {
            let written = shell::write_env_file_for_target(
                &paths,
                shell::ShellTarget::System,
                shell::AutoEnvState::default(),
            )?;
            if written {
                if shell::system_php_available(&paths) {
                    println!("Reverted shell to system PHP");
                } else {
                    println!(
                        "Reverted shell to system PHP (warning: no system 'php' binary found in PATH)"
                    );
                }
            } else {
                eprintln!(
                    "Note: run `eval \"$(phpup init <bash|zsh|fish>)\"` in your shell profile so `phpup off` updates PATH."
                );
            }
        }

        Commands::Auto {
            dir,
            check,
            no_dev,
            print,
            quiet,
            notify_switch,
            notify_missing,
        } => {
            auto::run_auto(
                &paths,
                &AutoOptions {
                    dir,
                    check,
                    no_dev,
                    print_only: print,
                    quiet,
                    notify_switch,
                    notify_missing,
                },
            )?;
        }

        Commands::Exec {
            version,
            all,
            command,
        } => {
            let (prog, args) = command
                .split_first()
                .ok_or_else(|| anyhow!("No command provided to execute"))?;

            if all {
                let installed = paths.list_installed_versions()?;
                if installed.is_empty() {
                    return Err(anyhow!("No PHP versions installed."));
                }
                let mut exit_code = 0;
                for v in installed {
                    println!("=== {} ===", style(&v.name).cyan().bold());
                    let code = run_with_version(&paths, &v.name, prog, args)?;
                    if code != 0 {
                        eprintln!(
                            "{} {} exited with status {code}",
                            style("✗").red().bold(),
                            v.name
                        );
                        exit_code = code;
                    }
                }
                if exit_code != 0 {
                    process::exit(exit_code);
                }
            } else {
                let spec = version.as_deref().unwrap_or("auto");
                let target = if spec == "auto" {
                    let cwd = std::env::current_dir()?;
                    let det = auto::detect_project(&cwd, true)?
                        .ok_or_else(|| anyhow!("No project PHP constraint found for `auto`"))?;
                    let installed = paths.list_installed_versions()?;
                    auto::pick_best_installed(&paths, &installed, &det)
                        .map(|m| m.name.clone())
                        .ok_or_else(|| anyhow!("No installed PHP matches project constraints"))?
                } else {
                    paths
                        .resolve_installed_name(spec)?
                        .ok_or_else(|| not_installed_err(&paths, spec))?
                };
                let code = run_with_version(&paths, &target, prog, args)?;
                if code != 0 {
                    process::exit(code);
                }
            }
        }

        Commands::List { verbose, json } => {
            let installed = paths.list_installed_versions()?;
            let active = paths.active_version()?;
            let default_v = paths.default_version()?;

            if json {
                let items: Vec<serde_json::Value> = installed
                    .iter()
                    .map(|v| {
                        let failed_extensions =
                            InstallManifest::load(&paths.version_manifest(&v.name))
                                .ok()
                                .map_or_else(Vec::new, |m| m.failed_extensions);
                        serde_json::json!({
                            "name": v.name,
                            "version": v.version.as_ref().map(ToString::to_string),
                            "prefix": v.prefix,
                            "active": active.as_deref() == Some(v.name.as_str()),
                            "default": default_v.as_deref() == Some(v.name.as_str()),
                            "failed_extensions": failed_extensions,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if installed.is_empty() {
                println!(
                    "No PHP versions installed. Run `phpup install <version>` to get started."
                );
            } else {
                let any_active = active
                    .as_deref()
                    .is_some_and(|a| installed.iter().any(|v| v.name == a));
                if !any_active {
                    println!("* (system)");
                }
                for v in &installed {
                    let is_active = active.as_deref() == Some(v.name.as_str());
                    let is_default = default_v.as_deref() == Some(v.name.as_str());
                    let ver_note = match &v.version {
                        Some(ver) if ver.to_string() != v.name => format!(" ({ver})"),
                        _ => String::new(),
                    };
                    let manifest = InstallManifest::load(&paths.version_manifest(&v.name)).ok();
                    let incomplete = manifest
                        .as_ref()
                        .filter(|m| !m.failed_extensions.is_empty())
                        .map_or_else(String::new, |m| {
                            let n = m.failed_extensions.len();
                            let noun = if n == 1 { "ext" } else { "exts" };
                            format!(
                                " {}",
                                style(format!("[incomplete: {n} failed {noun}]")).yellow()
                            )
                        });
                    let suffix = if is_default {
                        format!(" {}{incomplete}", style("[default]").cyan().dim())
                    } else {
                        incomplete
                    };
                    if is_active {
                        println!(
                            "{} {:<16}{}{suffix}",
                            style("*").green().bold(),
                            style(&v.name).green().bold(),
                            ver_note
                        );
                    } else {
                        println!("  {:<16}{}{suffix}", v.name, ver_note);
                    }
                    if verbose {
                        println!("    prefix: {}", v.prefix.display());
                        if let Some(m) = manifest {
                            println!("    sapis:  {}", m.sapis.join(", "));
                            if !m.extensions.is_empty() {
                                let ext_names: Vec<_> =
                                    m.extensions.iter().map(|e| e.name.as_str()).collect();
                                println!("    exts:   {}", ext_names.join(", "));
                            }
                            if !m.failed_extensions.is_empty() {
                                println!(
                                    "    failed: {}",
                                    style(m.failed_extensions.join(", ")).yellow()
                                );
                            }
                        }
                    }
                }
            }
        }

        Commands::ListRemote {
            filter,
            all,
            refresh,
        } => {
            let cache = releases::load_or_fetch_releases(&paths, &cfg, refresh)?;
            let installed_versions: std::collections::BTreeSet<String> = paths
                .list_installed_versions()?
                .into_iter()
                .filter_map(|v| v.version.map(|pv| pv.to_string()))
                .collect();
            let mut by_minor: std::collections::BTreeMap<(u32, u32), Vec<String>> =
                std::collections::BTreeMap::new();
            for r in cache.sorted_releases() {
                let minor_str = r.version.minor_series();
                let ver_str = r.version.to_string();
                if let Some(ref f) = filter {
                    let f_clean = f.trim().trim_start_matches("php-");
                    let matches_ver = ver_str == f_clean
                        || ver_str
                            .strip_prefix(f_clean)
                            .is_some_and(|rest| rest.starts_with('.'));
                    let matches_minor = minor_str == f_clean
                        || minor_str
                            .strip_prefix(f_clean)
                            .is_some_and(|rest| rest.starts_with('.'));
                    if !matches_ver && !matches_minor {
                        continue;
                    }
                }
                let label = if installed_versions.contains(&ver_str) {
                    format!("{ver_str} {}", style("[installed]").green())
                } else {
                    ver_str
                };
                by_minor
                    .entry((r.version.major, r.version.minor))
                    .or_default()
                    .push(label);
            }
            if by_minor.is_empty() {
                println!("No matching PHP releases found (>= 7.4).");
            } else {
                println!(
                    "{}",
                    style(format!(
                        "Release cache updated: {} UTC",
                        cache.fetched_at.strftime("%Y-%m-%d %H:%M")
                    ))
                    .dim()
                );
                for ((maj, min), mut vers) in by_minor.into_iter().rev() {
                    let total = vers.len();
                    if !all && total > 8 {
                        vers.truncate(8);
                    }
                    let tail = if !all && total > 8 {
                        format!(" ... (+{} more; use --all)", total - 8)
                    } else {
                        String::new()
                    };
                    println!(
                        "{}: {}{tail}",
                        style(format!("{maj}.{min}")).yellow().bold(),
                        vers.join(", ")
                    );
                }
            }
        }

        Commands::Info { version } => {
            let name = paths.require_active_or_selected(version.as_deref())?;
            let mp = paths.version_manifest(&name);
            let active = paths.active_version()?;
            let default_v = paths.default_version()?;
            let mut badges = Vec::new();
            if active.as_deref() == Some(name.as_str()) {
                badges.push(style("[active]").green().to_string());
            }
            if default_v.as_deref() == Some(name.as_str()) {
                badges.push(style("[default]").cyan().to_string());
            }
            let badge_str = if badges.is_empty() {
                String::new()
            } else {
                format!(" {}", badges.join(" "))
            };
            println!(
                "{} {}{badge_str}",
                style("PHP").bold(),
                style(&name).cyan().bold()
            );
            let prefix = paths.version_dir(&name);
            println!("  Prefix:   {}", prefix.display());
            println!("  Binary:   {}", paths.version_php_bin(&name).display());
            println!(
                "  Size:     {}",
                clean::format_bytes(clean::path_size(&prefix))
            );
            if paths.version_fpm_bin(&name).is_file() {
                let state = if fpm::is_running(&paths, &name) {
                    style("running").green()
                } else {
                    style("stopped").dim()
                };
                println!(
                    "  FPM:      {state} ({})",
                    paths.version_fpm_sock(&name).display()
                );
            }
            let log_path = paths.logs_dir().join(format!("{name}.log"));
            if log_path.is_file() {
                println!("  Log:      {}", log_path.display());
            }
            if mp.is_file() {
                let m = InstallManifest::load(&mp)?;
                println!("  Version:  {}", m.version);
                if let Ok(pv) = m.version.parse::<crate::semver::PhpVersion>() {
                    let minor_link = paths.versions_dir().join(pv.minor_series());
                    if fs::symlink_metadata(&minor_link)
                        .is_ok_and(|meta| meta.file_type().is_symlink())
                    {
                        println!("  Stable:   {}", minor_link.join("bin/php").display());
                    }
                }
                println!(
                    "  Built:    {}",
                    m.installed_at.strftime("%Y-%m-%d %H:%M UTC")
                );
                if let Some(ref p) = m.profile {
                    println!("  Profile:  {p}");
                }
                println!("  SAPIs:    {}", m.sapis.join(", "));
                if m.static_build {
                    println!("  Linking:  static");
                }
                println!("  Variants: {}", m.variants.join(", "));
                if !m.disabled_variants.is_empty() {
                    println!("  Disabled: {}", m.disabled_variants.join(", "));
                }
                if !m.lib_paths.is_empty() {
                    println!("  Lib dirs: {}", m.lib_paths.join(", "));
                }
                if !m.extensions.is_empty() {
                    let list: Vec<String> = m
                        .extensions
                        .iter()
                        .map(|e| {
                            let base = match &e.version {
                                Some(v) => format!("{}@{v}", e.name),
                                None => e.name.clone(),
                            };
                            if e.enabled {
                                base
                            } else {
                                format!("{base} [disabled]")
                            }
                        })
                        .collect();
                    println!("  Exts:     {}", list.join(", "));
                }
                if !m.failed_extensions.is_empty() {
                    let (primary, _) =
                        ext::failed_extension_retry_commands(&m.failed_extensions, &name);
                    println!(
                        "  Failed:   {} (try: `{primary}`)",
                        style(m.failed_extensions.join(", ")).yellow()
                    );
                }
                if !m.ini.is_empty() {
                    println!("  User INI:");
                    for (k, v) in &m.ini {
                        println!("    {k} = {v}");
                    }
                }
            } else {
                println!("  Manifest: (none)");
            }
        }

        Commands::Path { target, php } => {
            let out = match target {
                PathTarget::Root => paths.root().to_path_buf(),
                PathTarget::Logs => paths.logs_dir(),
                PathTarget::Cache => paths.cache_dir(),
                PathTarget::Current => {
                    if let Some(active) = paths.active_version()? {
                        paths.version_dir(&active)
                    } else {
                        paths.current_symlink()
                    }
                }
                PathTarget::Bin => {
                    let name = paths.require_active_or_selected(php.as_deref())?;
                    paths.version_bin_dir(&name)
                }
                PathTarget::Sbin => {
                    let name = paths.require_active_or_selected(php.as_deref())?;
                    paths.version_sbin_dir(&name)
                }
                PathTarget::Etc => {
                    let name = paths.require_active_or_selected(php.as_deref())?;
                    paths.version_etc_dir(&name)
                }
                PathTarget::Ini => {
                    let name = paths.require_active_or_selected(php.as_deref())?;
                    paths.version_user_ini(&name)
                }
                PathTarget::Ext => {
                    let name = paths.require_active_or_selected(php.as_deref())?;
                    let php_config = paths.version_php_config_bin(&name);
                    if php_config.is_file() {
                        let out = ProcCommand::new(&php_config)
                            .arg("--extension-dir")
                            .output()
                            .with_context(|| format!("Failed to run {}", php_config.display()))?;
                        if out.status.success() {
                            let dir = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                            if !dir.is_empty() {
                                println!("{dir}");
                                return Ok(());
                            }
                        }
                    }
                    let php_bin = paths.version_php_bin(&name);
                    let out = ProcCommand::new(&php_bin)
                        .args(["-r", "echo ini_get('extension_dir');"])
                        .output()
                        .with_context(|| format!("Failed to run {}", php_bin.display()))?;
                    if !out.status.success() {
                        return Err(anyhow!(
                            "Failed to determine extension_dir from {}",
                            php_bin.display()
                        ));
                    }
                    println!("{}", String::from_utf8_lossy(&out.stdout).trim());
                    return Ok(());
                }
            };
            println!("{}", out.display());
        }

        Commands::Which { binary } => {
            let name = paths.require_active_or_selected(None)?;
            let bin = paths.version_bin_dir(&name).join(&binary);
            let sbin = paths.version_sbin_dir(&name).join(&binary);
            if bin.is_file() {
                println!("{}", bin.display());
            } else if sbin.is_file() {
                println!("{}", sbin.display());
            } else {
                return Err(anyhow!(
                    "Binary '{binary}' not found in PHP '{name}' ({} or {})",
                    paths.version_bin_dir(&name).display(),
                    paths.version_sbin_dir(&name).display()
                ));
            }
        }

        Commands::Variants => {
            let default_set: std::collections::BTreeSet<String> = cfg
                .get_profile(&cfg.default_profile)
                .map_or_else(Default::default, |p| p.variants.iter().cloned().collect());
            println!(
                "{} (* = enabled in default profile '{}')",
                style("Available variants").bold(),
                cfg.default_profile
            );
            for v in variants::VARIANTS {
                let mark = if default_set.contains(v.name) {
                    style("*").green().bold().to_string()
                } else {
                    " ".to_owned()
                };
                println!("  {mark} {:<12} {}", v.name, v.description);
            }
        }

        Commands::Ext { command } => match command {
            ExtCommands::List { version, php } => {
                let target = version.or(php);
                let name = paths.require_active_or_selected(target.as_deref())?;
                ext::list_extensions(&paths, &name)?;
            }
            ExtCommands::Install {
                specs,
                php,
                jobs,
                verbose,
                lib_dirs,
                configure_args,
            } => {
                let name = paths.require_active_or_selected(php.as_deref())?;
                if specs.len() == 1 {
                    ext::install_extension(
                        &paths,
                        &cfg,
                        &name,
                        &specs[0],
                        &ExtInstallOptions {
                            jobs,
                            verbose,
                            configure_args,
                            sapi: None,
                            lib_paths: lib_dirs,
                        },
                    )?;
                } else {
                    let mut succeeded = Vec::new();
                    let mut failed = Vec::new();
                    for spec in &specs {
                        match ext::install_extension(
                            &paths,
                            &cfg,
                            &name,
                            spec,
                            &ExtInstallOptions {
                                jobs,
                                verbose,
                                configure_args: configure_args.clone(),
                                sapi: None,
                                lib_paths: lib_dirs.clone(),
                            },
                        ) {
                            Ok(inst) => succeeded.push(inst.name),
                            Err(err) => {
                                eprintln!(
                                    "{} Failed to install extension '{spec}': {err:#}",
                                    style("✗").red().bold()
                                );
                                failed.push(spec.clone());
                            }
                        }
                    }
                    if !failed.is_empty() {
                        if !succeeded.is_empty() {
                            eprintln!("  Installed extensions: {}", succeeded.join(", "));
                        }
                        let (primary, pecl_fallback) =
                            ext::failed_extension_retry_commands(&failed, &name);
                        eprintln!("  Failed extensions:    {}", failed.join(", "));
                        eprintln!("  Try: {primary}");
                        if let Some(fallback) = pecl_fallback {
                            eprintln!("  # or retry PECL release: {fallback}");
                        }
                        return Err(anyhow!(
                            "Failed to install {} extension(s) on PHP {name}: {}",
                            failed.len(),
                            failed.join(", ")
                        ));
                    }
                }
            }
            ExtCommands::Uninstall { names, php } => {
                let version_name = paths.require_active_or_selected(php.as_deref())?;
                for n in names {
                    ext::uninstall_extension(&paths, &version_name, &n)?;
                }
            }
            ExtCommands::Enable { name, php } => {
                let version_name = paths.require_active_or_selected(php.as_deref())?;
                ext::set_extension_enabled(&paths, &version_name, &name, true)?;
            }
            ExtCommands::Disable { name, php } => {
                let version_name = paths.require_active_or_selected(php.as_deref())?;
                ext::set_extension_enabled(&paths, &version_name, &name, false)?;
            }
            ExtCommands::Config { name, php } => {
                let version_name = paths.require_active_or_selected(php.as_deref())?;
                let conf_d = paths.version_conf_d(&version_name);
                let found = fs::read_dir(&conf_d)
                    .ok()
                    .and_then(|rd| {
                        rd.flatten()
                            .find(|e| ext::matches_ext_ini(&e.file_name().to_string_lossy(), &name))
                    })
                    .map(|e| e.path())
                    .ok_or_else(|| anyhow!("No ini file found for extension '{name}'"))?;
                ini::open_in_editor(&found)?;
            }
        },

        Commands::Config { command } => match command {
            ConfigCommands::Show { version } => {
                if let Some(spec) = version {
                    let name = paths.require_active_or_selected(Some(&spec))?;
                    let mp = paths.version_manifest(&name);
                    let raw = fs::read_to_string(&mp)
                        .with_context(|| format!("Failed to read {}", mp.display()))?;
                    print!("{raw}");
                } else {
                    print!("{}", toml::to_string_pretty(&cfg)?);
                }
            }
            ConfigCommands::Edit => {
                if !paths.config_file().is_file() {
                    cfg.save(&paths)?;
                }
                ini::open_in_editor(&paths.config_file())?;
            }
            ConfigCommands::Export { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                let mp = paths.version_manifest(&name);
                let manifest = InstallManifest::load(&mp)?;
                print!("{}", toml::to_string_pretty(&manifest.to_profile())?);
            }
        },

        Commands::Profile { command } => match command {
            ProfileCommands::List => {
                for (name, prof) in &cfg.profiles {
                    let mark = if name == &cfg.default_profile {
                        "*"
                    } else {
                        " "
                    };
                    println!(
                        "{mark} {name:<14} sapis=[{}] variants={} exts={}",
                        prof.sapis.join(","),
                        prof.variants.len(),
                        prof.extensions.len()
                    );
                }
            }
            ProfileCommands::Show { name } => {
                let prof = cfg.get_profile(&name).ok_or_else(|| {
                    let candidates: Vec<&str> = cfg.profiles.keys().map(String::as_str).collect();
                    let hint = ui::suggest_closest(&name, &candidates)
                        .map_or_else(String::new, |s| format!(" Did you mean '{s}'?"));
                    anyhow!("Profile '{name}' not found.{hint}")
                })?;
                print!("{}", toml::to_string_pretty(prof)?);
            }
            ProfileCommands::Save { name, from } => {
                paths::validate_version_name(&name)?;
                let src = paths.require_active_or_selected(Some(&from))?;
                let manifest = InstallManifest::load(&paths.version_manifest(&src))?;
                let mut updated = cfg;
                updated.profiles.insert(name.clone(), manifest.to_profile());
                updated.save(&paths)?;
                println!("Saved profile '{name}' from PHP {src}.");
            }
        },

        Commands::Ini { command } => match command {
            IniCommands::List { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                ini::list_ini_files(&paths, &name)?;
            }
            IniCommands::Path { php, sapi, base } => {
                let name = paths.require_active_or_selected(php.as_deref())?;
                println!(
                    "{}",
                    ini::target_ini_path(&paths, &name, sapi.as_deref(), base).display()
                );
            }
            IniCommands::Edit { php, sapi, base } => {
                let name = paths.require_active_or_selected(php.as_deref())?;
                let path = ini::target_ini_path(&paths, &name, sapi.as_deref(), base);
                ini::open_in_editor(&path)?;
            }
            IniCommands::Set {
                key,
                value,
                php,
                sapi,
            } => {
                let name = paths.require_active_or_selected(php.as_deref())?;
                let path = ini::set_ini_value(&paths, &name, &key, &value, sapi.as_deref())?;
                let formatted = ini::format_ini_value(&value);
                println!("Set {key} = {formatted} in {}", path.display());
            }
            IniCommands::Unset { key, php, sapi } => {
                let name = paths.require_active_or_selected(php.as_deref())?;
                let (path, removed) = ini::unset_ini_value(&paths, &name, &key, sapi.as_deref())?;
                if removed {
                    println!("Unset {key} in {}", path.display());
                } else {
                    println!("{key} was not set in {}", path.display());
                }
            }
        },

        Commands::Fpm { command } => match command {
            FpmCommands::Start { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::start(&paths, &name)?;
            }
            FpmCommands::Stop { version, force } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::stop(&paths, &name, force)?;
            }
            FpmCommands::Restart { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::restart(&paths, &name)?;
            }
            FpmCommands::Status { version, all } => {
                fpm::status(&paths, version.as_deref(), all)?;
            }
            FpmCommands::Config { version, pool } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::config(&paths, &name, pool)?;
            }
            FpmCommands::Test { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::test(&paths, &name)?;
            }
        },

        Commands::Doctor { version, profile } => {
            doctor::run_doctor(&paths, &cfg, version.as_deref(), profile.as_deref())?;
        }

        Commands::Clean {
            distfiles,
            logs,
            cache,
            all,
            dry_run,
        } => {
            clean::clean(
                &paths,
                &CleanOptions {
                    distfiles,
                    logs,
                    cache,
                    all,
                    dry_run,
                },
            )?;
        }

        Commands::Init {
            shell,
            auto,
            prompt,
            notify_switch,
            notify_missing,
        } => {
            print!(
                "{}",
                shell::render_init_script(
                    &paths,
                    shell,
                    shell::InitOptions {
                        auto_hook: auto,
                        prompt,
                        notify_switch,
                        notify_missing,
                    },
                )
            );
        }

        Commands::SelfUpdate {
            check,
            version,
            force,
            verify_attestation,
        } => {
            self_update::run_self_update(
                &paths,
                &self_update::SelfUpdateOptions {
                    version,
                    check,
                    force,
                    verify_attestation,
                },
            )?;
        }

        Commands::Completions { shell } => {
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "phpup", &mut io::stdout());
            if shell == Shell::Fish {
                print!(
                    r#"
# Dynamic completions for installed PHP versions
function __phpup_installed_versions
    set -l root "$HOME/.phpup"
    if set -q PHPUP_ROOT; and test -n "$PHPUP_ROOT"
        set root "$PHPUP_ROOT"
    end
    if test -d "$root/versions"
        for entry in "$root/versions"/*
            if test -d "$entry"; and not test -L "$entry"
                basename "$entry"
            end
        end
    end
end

function __phpup_install_specs
    set -l root "$HOME/.phpup"
    if set -q PHPUP_ROOT; and test -n "$PHPUP_ROOT"
        set root "$PHPUP_ROOT"
    end
    echo latest
    set -l cached
    if test -r "$root/cache/releases.json"
        set cached (string match -ra -- '"php-([0-9]+\.[0-9]+)\.[0-9]+\.tar' < "$root/cache/releases.json" | string match -rv -- '^"' | sort -u -t. -k1,1nr -k2,2nr)
    end
    if test (count $cached) -gt 0
        printf '%s\n' $cached
    else
        printf '%s\n' 8.6 8.5 8.4 8.3 8.2 8.1 8.0 7.4
    end
end

function __phpup_profiles
    set -l root "$HOME/.phpup"
    if set -q PHPUP_ROOT; and test -n "$PHPUP_ROOT"
        set root "$PHPUP_ROOT"
    end
    begin
        printf '%s\n' default minimal
        if test -r "$root/config.toml"
            string match -r -- '^\s*\[profiles\.([A-Za-z0-9_-]+)\]\s*(?:#.*)?$' < "$root/config.toml" | string match -rv -- '^\s*\['
            string match -r -- '^\s*\[profiles\."([^"\\\\]+)"\]\s*(?:#.*)?$' < "$root/config.toml" | string match -rv -- '^\s*\['
        end
    end | sort -u
end

complete -c phpup -n "__fish_phpup_using_subcommand install" -f -a '(__phpup_install_specs)'
complete -c phpup -n "__fish_phpup_using_subcommand install" -l from -r -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand install" -l sapi -r -f -a 'cli fpm cgi cli,fpm cli,fpm,cgi'
complete -c phpup -n "__fish_phpup_using_subcommand install doctor" -l profile -r -f -a '(__phpup_profiles)'
complete -c phpup -n "__fish_phpup_using_subcommand profile; and __fish_seen_subcommand_from show save" -f -a '(__phpup_profiles)'
complete -c phpup -n "__fish_phpup_using_subcommand profile; and __fish_seen_subcommand_from save" -l from -r -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand ini; and __fish_seen_subcommand_from path edit set unset" -l sapi -r -f -a 'cli fpm cgi'
complete -c phpup -n "__fish_phpup_using_subcommand use default switch" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand use default switch" -f -a 'system'
complete -c phpup -n "__fish_phpup_using_subcommand info uninstall rm remove upgrade up rebuild doctor" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand exec; and not contains -- -- (commandline -opc)" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand exec; and not contains -- -- (commandline -opc)" -f -a 'auto system'
complete -c phpup -n "__fish_phpup_using_subcommand fpm; and __fish_seen_subcommand_from start stop restart status config test" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand config; and __fish_seen_subcommand_from show export" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand ext; and __fish_seen_subcommand_from list" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand ini; and __fish_seen_subcommand_from list" -f -a '(__phpup_installed_versions)'
complete -c phpup -n "__fish_phpup_using_subcommand ext ini path" -l php -r -f -a '(__phpup_installed_versions)'
"#
                );
            }
        }
    }

    Ok(())
}

fn run_with_version(
    paths: &PhpUpPaths,
    version_name: &str,
    prog: &str,
    args: &[String],
) -> Result<i32> {
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let new_path = if version_name == "system" {
        shell::rewrite_path(paths.root(), &existing, None)
    } else {
        shell::rewrite_path(paths.root(), &existing, Some(version_name))
    };

    let mut cmd = ProcCommand::new(prog);
    cmd.args(args)
        .env("PATH", new_path)
        .env_remove("PHPUP_AUTO_ACTIVE")
        .env_remove("PHPUP_AUTO_PREV")
        .env_remove("PHPUP_AUTO_MISSING_DIR");
    cmd.env("PHPUP_ACTIVE", version_name);
    match cmd.status() {
        Ok(status) => {
            if let Some(code) = status.code() {
                return Ok(code);
            }
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(sig) = status.signal() {
                    return Ok(128 + sig);
                }
            }
            Ok(1)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            eprintln!("phpup: '{prog}': command not found");
            Ok(127)
        }
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!("phpup: '{prog}': permission denied");
            Ok(126)
        }
        Err(err) => Err(err).with_context(|| format!("Failed to execute '{prog}'")),
    }
}

fn not_installed_err(paths: &PhpUpPaths, spec: &str) -> anyhow::Error {
    if let Ok(installed) = paths.list_installed_versions() {
        let names: Vec<&str> = installed.iter().map(|v| v.name.as_str()).collect();
        if let Some(closest) = ui::suggest_closest(spec, &names) {
            return anyhow!("PHP version '{spec}' is not installed. Did you mean '{closest}'?");
        }
    }
    anyhow!("PHP version '{spec}' is not installed. Run `phpup install {spec}` to install it.")
}
