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
use crate::paths::PhpUpPaths;
use crate::releases;
use crate::shell::{self, ShellKind};

#[derive(Parser, Debug)]
#[command(
    name = "phpup",
    version,
    about = "A fast, declarative PHP version and extension manager for macOS and Linux"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Install a PHP version
    #[command(alias = "i")]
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
        /// SAPIs to compile in one pass (cli, fpm)
        #[arg(long = "sapi", value_delimiter = ',')]
        sapis: Option<Vec<String>>,
        /// Seed php.ini from php.ini-production instead of php.ini-development
        #[arg(long)]
        production: bool,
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
        /// Raw arguments passed verbatim to ./configure after `--`
        #[arg(last = true)]
        configure_args: Vec<String>,
    },

    /// Upgrade an installed PHP version using its saved manifest
    #[command(alias = "up")]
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
        /// Show upgrade plan without building
        #[arg(long)]
        dry_run: bool,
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
    Auto {
        /// Starting directory (defaults to current working directory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Install a compatible PHP version (only if none exists locally) and missing extensions
        #[arg(short = 'i', long)]
        install: bool,
        /// With --install, install the newest upstream compatible release even if an older local match exists
        #[arg(long)]
        latest: bool,
        /// Print detected constraints and resolution without switching or installing
        #[arg(long, alias = "dry-run")]
        check: bool,
        /// Ignore require-dev / platform-dev constraints
        #[arg(long)]
        no_dev: bool,
        /// Base profile to use when --install compiles a new PHP version
        #[arg(long)]
        profile: Option<String>,
        /// Print only the resolved version name
        #[arg(long)]
        print: bool,
        /// Quiet mode for shell cd hooks (never makes network calls)
        #[arg(long)]
        quiet: bool,
        /// Stream compiler output when installing
        #[arg(short = 'v', long)]
        verbose: bool,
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

    /// Manage PHP extensions (PECL, PIE, GitHub, bundled, local)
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
    Init {
        #[arg(value_enum)]
        shell: ShellKind,
        /// Enable automatic `phpup auto --quiet` hook on directory change
        #[arg(long)]
        auto: bool,
        /// Define `__phpup_prompt` helper for shell prompts
        #[arg(long)]
        prompt: bool,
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
        version: Option<String>,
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
    Show { name: String },
    /// Save an installed version's configuration as a reusable profile
    Save {
        name: String,
        #[arg(long)]
        from: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum IniCommands {
    /// List loaded php.ini files
    List { version: Option<String> },
    /// Print the path to the target ini file
    Path {
        #[arg(long)]
        php: Option<String>,
        #[arg(long)]
        sapi: Option<String>,
        #[arg(long)]
        base: bool,
    },
    /// Edit user override ini (or base php.ini with --base) in $EDITOR
    Edit {
        #[arg(long)]
        php: Option<String>,
        #[arg(long)]
        sapi: Option<String>,
        #[arg(long)]
        base: bool,
    },
    /// Set a directive cleanly (recorded in manifest.toml for upgrades)
    Set {
        key: String,
        value: String,
        #[arg(long)]
        php: Option<String>,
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
    },
    Test {
        version: Option<String>,
    },
}

pub fn run() -> Result<()> {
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
            jobs,
            keep_source,
            dry_run,
            force,
            verbose,
            refresh,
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
                jobs,
                keep_source,
                dry_run,
                force,
                verbose,
                refresh,
                extra_configure_args: configure_args,
            };
            builder::install_php(&paths, &cfg, &opts)?;
        }

        Commands::Upgrade {
            target,
            all,
            minor,
            keep_old,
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
                    dry_run,
                    verbose,
                },
            )?;
        }

        Commands::Uninstall { versions, keep_ini } => {
            for spec in versions {
                let resolved = paths
                    .resolve_installed_name(&spec)?
                    .ok_or_else(|| anyhow!("PHP version '{spec}' is not installed"))?;
                if resolved == "system" {
                    return Err(anyhow!("Cannot uninstall 'system' PHP"));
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
                if dir.is_dir() {
                    fs::remove_dir_all(&dir)
                        .with_context(|| format!("Failed to remove {}", dir.display()))?;
                }
                if paths.default_version()?.as_deref() == Some(resolved.as_str()) {
                    shell::set_default_version(&paths, "system")?;
                }
                println!("Uninstalled PHP {resolved}.");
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
                    .ok_or_else(|| anyhow!("PHP version '{spec}' is not installed"))?;
                let target = (resolved != "system").then_some(resolved.as_str());
                let written = shell::write_env_file_if_requested(&paths, target)?;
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
                    .ok_or_else(|| anyhow!("PHP version '{spec}' is not installed"))?;
                shell::set_default_version(&paths, &resolved)?;
                let target = (resolved != "system").then_some(resolved.as_str());
                let _ = shell::write_env_file_if_requested(&paths, target)?;
                println!("Default PHP set to {resolved}");
            }
        },

        Commands::Off => {
            let written = shell::write_env_file_if_requested(&paths, None)?;
            if written {
                println!("Reverted shell to system PHP");
            } else {
                eprintln!(
                    "Note: run `eval \"$(phpup init <bash|zsh|fish>)\"` in your shell profile so `phpup off` updates PATH."
                );
            }
        }

        Commands::Auto {
            dir,
            install,
            latest,
            check,
            no_dev,
            profile,
            print,
            quiet,
            verbose,
        } => {
            auto::run_auto(
                &paths,
                &cfg,
                &AutoOptions {
                    dir,
                    install,
                    latest,
                    check,
                    no_dev,
                    profile,
                    print_only: print,
                    quiet,
                    verbose,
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
                        .ok_or_else(|| anyhow!("PHP version '{spec}' is not installed"))?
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
                        serde_json::json!({
                            "name": v.name,
                            "version": v.version.as_ref().map(ToString::to_string),
                            "prefix": v.prefix,
                            "active": active.as_deref() == Some(v.name.as_str()),
                            "default": default_v.as_deref() == Some(v.name.as_str()),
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
                    let marker = if is_active { "*" } else { " " };
                    let ver_note = match &v.version {
                        Some(ver) if ver.to_string() != v.name => format!(" ({ver})"),
                        _ => String::new(),
                    };
                    let suffix = if is_default { " [default]" } else { "" };
                    println!("{marker} {:<16}{}{suffix}", v.name, ver_note);
                    if verbose {
                        println!("    prefix: {}", v.prefix.display());
                        let mp = paths.version_manifest(&v.name);
                        if let Ok(m) = InstallManifest::load(&mp) {
                            println!("    sapis:  {}", m.sapis.join(", "));
                            if !m.extensions.is_empty() {
                                let ext_names: Vec<_> =
                                    m.extensions.iter().map(|e| e.name.as_str()).collect();
                                println!("    exts:   {}", ext_names.join(", "));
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
                    if !ver_str.starts_with(f_clean) && !minor_str.starts_with(f_clean) {
                        continue;
                    }
                }
                let label = if installed_versions.contains(&ver_str) {
                    format!("{ver_str} [installed]")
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
                        cache.fetched_at.format("%Y-%m-%d %H:%M")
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
            println!("{} {}", style("PHP").bold(), style(&name).cyan().bold());
            println!("  Prefix: {}", paths.version_dir(&name).display());
            println!("  Binary: {}", paths.version_php_bin(&name).display());
            if mp.is_file() {
                let m = InstallManifest::load(&mp)?;
                println!("  Version:  {}", m.version);
                if let Some(ref p) = m.profile {
                    println!("  Profile:  {p}");
                }
                println!("  SAPIs:    {}", m.sapis.join(", "));
                println!("  Variants: {}", m.variants.join(", "));
                if !m.disabled_variants.is_empty() {
                    println!("  Disabled: {}", m.disabled_variants.join(", "));
                }
                if !m.extensions.is_empty() {
                    let list: Vec<String> = m
                        .extensions
                        .iter()
                        .map(|e| match &e.version {
                            Some(v) => format!("{}@{v}", e.name),
                            None => e.name.clone(),
                        })
                        .collect();
                    println!("  Exts:     {}", list.join(", "));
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
                    let php_bin = paths.version_php_bin(&name);
                    let out = ProcCommand::new(&php_bin)
                        .args(["-r", "echo ini_get('extension_dir');"])
                        .output()
                        .with_context(|| format!("Failed to run {}", php_bin.display()))?;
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

        Commands::Ext { command } => match command {
            ExtCommands::List { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                ext::list_extensions(&paths, &name)?;
            }
            ExtCommands::Install {
                specs,
                php,
                jobs,
                verbose,
                configure_args,
            } => {
                let name = paths.require_active_or_selected(php.as_deref())?;
                for spec in specs {
                    ext::install_extension(
                        &paths,
                        &cfg,
                        &name,
                        &spec,
                        &ExtInstallOptions {
                            jobs,
                            verbose,
                            configure_args: configure_args.clone(),
                            sapi: None,
                        },
                    )?;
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
                let prof = cfg
                    .get_profile(&name)
                    .ok_or_else(|| anyhow!("Profile '{name}' not found"))?;
                print!("{}", toml::to_string_pretty(prof)?);
            }
            ProfileCommands::Save { name, from } => {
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
                println!("Set {key} = {value} in {}", path.display());
            }
        },

        Commands::Fpm { command } => match command {
            FpmCommands::Start { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::start(&paths, &name)?;
            }
            FpmCommands::Stop { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::stop(&paths, &name)?;
            }
            FpmCommands::Restart { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::restart(&paths, &name)?;
            }
            FpmCommands::Status { version, all } => {
                fpm::status(&paths, version.as_deref(), all)?;
            }
            FpmCommands::Config { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::config(&paths, &name)?;
            }
            FpmCommands::Test { version } => {
                let name = paths.require_active_or_selected(version.as_deref())?;
                fpm::test(&paths, &name)?;
            }
        },

        Commands::Doctor { version } => {
            doctor::run_doctor(&paths, &cfg, version.as_deref())?;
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
        } => {
            print!("{}", shell::render_init_script(&paths, shell, auto, prompt));
        }

        Commands::Completions { shell } => {
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "phpup", &mut io::stdout());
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
    cmd.args(args).env("PATH", new_path);
    if version_name == "system" {
        cmd.env_remove("PHPUP_ACTIVE");
    } else {
        cmd.env("PHPUP_ACTIVE", version_name);
    }
    let status = cmd
        .status()
        .with_context(|| format!("Failed to execute '{prog}'"))?;
    Ok(status.code().unwrap_or(1))
}
