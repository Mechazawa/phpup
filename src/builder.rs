use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use console::style;

use crate::config::{BuildProfile, GlobalConfig, InstallManifest, SourceInfo};
use crate::ext::{self, ExtInstallOptions};
use crate::ini;
use crate::paths::PhpUpPaths;
use crate::platform::PlatformProbe;
use crate::releases::{self, ResolvedSpec};
use crate::ui::{self, ProgressMode};
use crate::variants::{self, normalize_variant_name};

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub spec: Option<String>,
    pub profile: Option<String>,
    pub from: Option<String>,
    pub name: Option<String>,
    pub with: Vec<String>,
    pub without: Vec<String>,
    pub exts: Vec<String>,
    pub sapis: Option<Vec<String>>,
    pub production: bool,
    pub jobs: Option<usize>,
    pub keep_source: bool,
    pub dry_run: bool,
    pub force: bool,
    pub verbose: bool,
    pub refresh: bool,
    pub extra_configure_args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BuildPlan {
    pub resolved: ResolvedSpec,
    pub install_name: String,
    pub prefix: PathBuf,
    pub profile_name: Option<String>,
    pub sapis: Vec<String>,
    pub enabled_variants: BTreeSet<String>,
    pub disabled_variants: BTreeSet<String>,
    pub extensions: Vec<String>,
    pub ini: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
    pub configure_args: Vec<String>,
    pub extra_user_args: Vec<String>,
    pub production_ini: bool,
    pub jobs: usize,
    pub warnings: Vec<String>,
}

pub fn default_jobs(cfg: &GlobalConfig, explicit: Option<usize>) -> usize {
    explicit
        .or(cfg.jobs)
        .unwrap_or_else(|| {
            thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
        })
        .max(1)
}

pub fn resolve_base_profile(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    profile_flag: Option<&str>,
    from_flag: Option<&str>,
) -> Result<(Option<String>, BuildProfile)> {
    if let Some(from) = from_flag {
        let from_path = Path::new(from);
        if from_path.is_file() {
            let text = fs::read_to_string(from_path)
                .with_context(|| format!("Failed to read {}", from_path.display()))?;
            if let Ok(manifest) = toml::from_str::<InstallManifest>(&text) {
                return Ok((
                    Some(format!("from:{}", manifest.name)),
                    manifest.to_profile(),
                ));
            }
            if let Ok(profile) = toml::from_str::<BuildProfile>(&text) {
                return Ok((Some(from.to_owned()), profile));
            }
            return Err(anyhow!(
                "Could not parse {} as a phpup manifest or profile TOML",
                from_path.display()
            ));
        }

        let resolved = paths
            .resolve_installed_name(from)?
            .ok_or_else(|| anyhow!("Installed version or file '{from}' not found"))?;
        let manifest_path = paths.version_manifest(&resolved);
        if !manifest_path.is_file() {
            return Err(anyhow!(
                "Version '{resolved}' has no manifest.toml at {}",
                manifest_path.display()
            ));
        }
        let manifest = InstallManifest::load(&manifest_path)?;
        return Ok((Some(format!("from:{resolved}")), manifest.to_profile()));
    }

    let name = profile_flag.unwrap_or(cfg.default_profile.as_str());
    let profile = cfg.get_profile(name).cloned().ok_or_else(|| {
        anyhow!(
            "Profile '{name}' not found in {}",
            paths.config_file().display()
        )
    })?;
    Ok((Some(name.to_owned()), profile))
}

pub fn prepare_build_plan(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &InstallOptions,
) -> Result<BuildPlan> {
    let (profile_name, base) =
        resolve_base_profile(paths, cfg, opts.profile.as_deref(), opts.from.as_deref())?;

    let inferred_spec = match (&opts.spec, &opts.from) {
        (Some(s), _) => s.clone(),
        (None, Some(from)) => {
            let from_path = Path::new(from);
            if from_path.is_file() {
                let text = fs::read_to_string(from_path)?;
                let manifest: InstallManifest = toml::from_str(&text).with_context(|| {
                    format!(
                        "Could not infer PHP version from {}; pass a version explicitly",
                        from_path.display()
                    )
                })?;
                manifest.version
            } else {
                let resolved_name = paths
                    .resolve_installed_name(from)?
                    .ok_or_else(|| anyhow!("Installed version or file '{from}' not found"))?;
                InstallManifest::load(&paths.version_manifest(&resolved_name))?.version
            }
        }
        (None, None) => {
            return Err(anyhow!(
                "Please specify a PHP version to install (e.g. `phpup install 8.4`)"
            ));
        }
    };

    let resolved = releases::resolve_install_spec(&inferred_spec, paths, cfg, opts.refresh)?;
    let install_name = opts
        .name
        .clone()
        .unwrap_or_else(|| resolved.default_name.clone());
    let prefix = paths.version_dir(&install_name);

    let sapis = opts
        .sapis
        .clone()
        .unwrap_or_else(|| base.sapis.clone())
        .into_iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    validate_sapis(&sapis)?;

    let mut enabled: BTreeSet<String> = base
        .variants
        .iter()
        .map(|v| normalize_variant_name(v))
        .collect();
    let mut disabled: BTreeSet<String> = base
        .disabled_variants
        .iter()
        .map(|v| normalize_variant_name(v))
        .collect();

    let valid_names: Vec<&str> = variants::VARIANTS.iter().map(|v| v.name).collect();
    for raw in opts.with.iter().chain(opts.without.iter()) {
        let norm = normalize_variant_name(raw);
        if variants::find_variant(&norm).is_none() {
            let hint = ui::suggest_closest(&norm, &valid_names)
                .map(|s| format!(" Did you mean '{s}'?"))
                .unwrap_or_default();
            return Err(anyhow!("Unknown variant '{raw}'.{hint}"));
        }
    }

    for w in &opts.with {
        let norm = normalize_variant_name(w);
        disabled.remove(&norm);
        enabled.insert(norm);
    }
    for wo in &opts.without {
        let norm = normalize_variant_name(wo);
        enabled.remove(&norm);
        disabled.insert(norm);
    }
    for d in &disabled {
        enabled.remove(d);
    }

    // Warn on unknown variants originating from a config/profile file rather than failing hard.
    let mut unknown = Vec::new();
    for v in &enabled {
        if variants::find_variant(v).is_none() {
            unknown.push(v.clone());
        }
    }
    for u in &unknown {
        enabled.remove(u);
    }

    let mut extensions = base.extensions.clone();
    for ext in &opts.exts {
        if !extensions.contains(ext) {
            extensions.push(ext.clone());
        }
    }

    let mut extra_user_args = base.configure_args.clone();
    for arg in &opts.extra_configure_args {
        if !extra_user_args.contains(arg) {
            extra_user_args.push(arg.clone());
        }
    }

    let probe = PlatformProbe::detect();
    let mut warnings = probe.build_warnings(&resolved.version, &enabled);
    for u in unknown {
        warnings.push(format!("Unknown variant '{u}' ignored."));
    }

    let env = probe.build_env_for_php(&resolved.version, &enabled, &base.env);
    let configure_args = variants::build_configure_args(
        &resolved.version,
        &prefix,
        &sapis,
        &enabled,
        &disabled,
        &probe,
        &extra_user_args,
    );

    Ok(BuildPlan {
        resolved,
        install_name,
        prefix,
        profile_name,
        sapis,
        enabled_variants: enabled,
        disabled_variants: disabled,
        extensions,
        ini: base.ini,
        env,
        configure_args,
        extra_user_args,
        production_ini: opts.production || base.production_ini,
        jobs: default_jobs(cfg, opts.jobs),
        warnings,
    })
}

fn validate_sapis(sapis: &[String]) -> Result<()> {
    if sapis.is_empty() {
        return Err(anyhow!("At least one SAPI (cli or fpm) must be specified"));
    }
    for sapi in sapis {
        if sapi != "cli" && sapi != "fpm" {
            return Err(anyhow!(
                "Unsupported SAPI '{sapi}'. phpup v1 supports 'cli' and 'fpm'."
            ));
        }
    }
    Ok(())
}

pub fn print_build_plan(plan: &BuildPlan) {
    println!(
        "{} PHP {} as {}",
        style("Build plan:").bold(),
        style(&plan.resolved.version).cyan(),
        style(&plan.install_name).bold()
    );
    println!("  Prefix:     {}", plan.prefix.display());
    if let Some(ref p) = plan.profile_name {
        println!("  Profile:    {p}");
    }
    println!("  SAPIs:      {}", plan.sapis.join(", "));
    println!("  Jobs:       {}", plan.jobs);
    println!(
        "  Variants:   {}",
        plan.enabled_variants
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    );
    if !plan.disabled_variants.is_empty() {
        println!(
            "  Disabled:   {}",
            plan.disabled_variants
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !plan.extensions.is_empty() {
        println!("  Extensions: {}", plan.extensions.join(", "));
    }
    match &plan.resolved.source {
        SourceInfo::Release { url, sha256, .. } => {
            println!("  Source:     {url}");
            if let Some(h) = sha256 {
                println!("  SHA-256:    {h}");
            }
        }
        SourceInfo::Github { url, .. } | SourceInfo::Url { url } => {
            println!("  Source:     {url}");
        }
    }
    if !plan.env.is_empty() {
        println!("  Env:");
        for (k, v) in &plan.env {
            println!("    {k}={v}");
        }
    }
    println!("  Configure:");
    println!(
        "    ./configure {}",
        plan.configure_args.join(" \\\n      ")
    );
    for w in &plan.warnings {
        eprintln!("{} {w}", style("warning:").yellow().bold());
    }
}

pub fn install_php(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &InstallOptions,
) -> Result<InstallManifest> {
    let plan = prepare_build_plan(paths, cfg, opts)?;

    if opts.dry_run {
        print_build_plan(&plan);
        return Ok(manifest_from_plan(&plan, Vec::new()));
    }

    if plan.prefix.exists() && !opts.force {
        return Err(anyhow!(
            "PHP '{}' is already installed at {}. Pass --force to rebuild.",
            plan.install_name,
            plan.prefix.display()
        ));
    }

    paths.ensure_base_dirs()?;
    for w in &plan.warnings {
        eprintln!("{} {w}", style("warning:").yellow().bold());
    }

    let log_path = paths.logs_dir().join(format!("{}.log", plan.install_name));
    let mut log_file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&log_path)
        .with_context(|| format!("Failed to open build log {}", log_path.display()))?;
    writeln!(
        log_file,
        "=== phpup build log for {} ({}) ===",
        plan.install_name,
        Utc::now().to_rfc3339()
    )?;

    let (source_url, expected_sha256) = match &plan.resolved.source {
        SourceInfo::Release { url, sha256, .. } => (url.clone(), sha256.clone()),
        SourceInfo::Github { url, .. } => (url.clone(), None),
        SourceInfo::Url { url } => (url.clone(), None),
    };

    let total_start = Instant::now();
    let tarball_path = paths.distfiles_dir().join(&plan.resolved.filename);
    let client = releases::http_client()?;
    releases::download_file(
        &client,
        &source_url,
        &tarball_path,
        expected_sha256.as_deref(),
        &plan.resolved.filename,
    )?;

    // Build in a unique temporary staging directory so partial builds never pollute versions/ or build/.
    let stage_dir = paths.tmp_dir().join(format!(
        "build-{}-{}",
        plan.install_name,
        std::process::id()
    ));
    if stage_dir.exists() {
        fs::remove_dir_all(&stage_dir)?;
    }
    fs::create_dir_all(&stage_dir)?;

    let extract_label = format!("Extracting {}", plan.resolved.filename);
    let src_dir = ui::with_spinner(&extract_label, || {
        extract_tarball_into(&tarball_path, &stage_dir)
    })?;

    let backup_dir = paths.tmp_dir().join(format!(
        "backup-{}-{}",
        plan.install_name,
        std::process::id()
    ));
    let had_backup = match run_compile_and_install(
        &plan,
        &src_dir,
        &log_path,
        opts.verbose,
        opts.force,
        &backup_dir,
    ) {
        Ok(b) => b,
        Err(err) => {
            if !opts.keep_source {
                let _ = fs::remove_dir_all(&stage_dir);
            }
            return Err(err.context(format!(
                "Build failed; inspect full log at {}",
                log_path.display()
            )));
        }
    };

    // Seed config files (php.ini, conf.d/99-phpup-user.ini, php-fpm.conf).
    if let Err(err) = seed_ini_and_fpm_configs(paths, &plan, &src_dir)
        .and_then(|()| smoke_test_php(&plan.prefix, &plan.sapis))
    {
        if plan.prefix.exists() {
            let _ = fs::remove_dir_all(&plan.prefix);
        }
        if had_backup && backup_dir.exists() {
            let _ = fs::rename(&backup_dir, &plan.prefix);
            eprintln!(
                "{} Restored previous PHP installation '{}'",
                style("note:").yellow().bold(),
                plan.install_name
            );
        }
        if !opts.keep_source {
            let _ = fs::remove_dir_all(&stage_dir);
        }
        return Err(err);
    }

    if had_backup && backup_dir.exists() {
        let _ = fs::remove_dir_all(&backup_dir);
    }

    // Write initial manifest before installing external extensions so `ext::install_extension` can update it.
    let manifest = manifest_from_plan(&plan, Vec::new());
    manifest.save(&paths.version_manifest(&plan.install_name))?;

    // Cleanup build staging directory and tarball automatically on success.
    if !opts.keep_source && cfg.auto_clean {
        let _ = fs::remove_dir_all(&stage_dir);
    } else if opts.keep_source {
        eprintln!("  Kept source tree at {}", src_dir.display());
    }
    if !cfg.keep_distfiles && cfg.auto_clean {
        let _ = fs::remove_file(&tarball_path);
    }

    // Install requested external extensions against the freshly installed phpize/php-config.
    for ext_spec in &plan.extensions {
        ext::install_extension(
            paths,
            cfg,
            &plan.install_name,
            ext_spec,
            &ExtInstallOptions {
                jobs: Some(plan.jobs),
                verbose: opts.verbose,
                ..Default::default()
            },
        )?;
    }

    let final_manifest = InstallManifest::load(&paths.version_manifest(&plan.install_name))?;
    eprintln!(
        "{} Installed PHP {} as {} ({})",
        style("✓").green().bold(),
        final_manifest.version,
        style(&final_manifest.name).bold(),
        ui::format_duration(total_start.elapsed())
    );
    eprintln!("  Log: {}", log_path.display());
    if paths.default_version().ok().flatten().is_none() {
        eprintln!(
            "  Next: run `phpup default {}` or `phpup use {}`",
            final_manifest.name, final_manifest.name
        );
    }

    Ok(final_manifest)
}

fn manifest_from_plan(
    plan: &BuildPlan,
    extensions: Vec<crate::config::InstalledExtension>,
) -> InstallManifest {
    InstallManifest {
        name: plan.install_name.clone(),
        version: plan.resolved.version.to_string(),
        source: plan.resolved.source.clone(),
        installed_at: Utc::now(),
        profile: plan.profile_name.clone(),
        sapis: plan.sapis.clone(),
        variants: plan.enabled_variants.iter().cloned().collect(),
        disabled_variants: plan.disabled_variants.iter().cloned().collect(),
        configure_args: plan.extra_user_args.clone(),
        env: plan.env.clone(),
        extensions,
        ini: plan.ini.clone(),
        production_ini: plan.production_ini,
    }
}

fn run_compile_and_install(
    plan: &BuildPlan,
    src_dir: &Path,
    log_path: &Path,
    verbose: bool,
    force: bool,
    backup_dir: &Path,
) -> Result<bool> {
    // Generate ./configure when building from a GitHub branch/tag archive.
    if !src_dir.join("configure").is_file() {
        ui::run_command_with_progress(
            Command::new("./buildconf")
                .arg("--force")
                .current_dir(src_dir),
            &plan.env,
            log_path,
            verbose,
            "Generating configure (buildconf)",
            ProgressMode::Spinner,
        )?;
    }

    // Validate variant-generated flags against this PHP version's live `./configure --help`.
    let mut configure_args = plan.configure_args.clone();
    if let Ok(help_out) = Command::new("./configure")
        .arg("--help")
        .current_dir(src_dir)
        .output()
    {
        if help_out.status.success() {
            let supported =
                variants::parse_configure_help(&String::from_utf8_lossy(&help_out.stdout));
            let (kept, dropped) = variants::filter_supported_configure_args(
                configure_args,
                &supported,
                &plan.extra_user_args,
            );
            for flag in dropped {
                eprintln!(
                    "{} skipping unsupported flag for PHP {}: {flag}",
                    style("note:").dim(),
                    plan.resolved.version
                );
            }
            configure_args = kept;
        }
    }

    let mut configure_cmd = Command::new("./configure");
    configure_cmd.args(&configure_args).current_dir(src_dir);
    ui::run_command_with_progress(
        &mut configure_cmd,
        &plan.env,
        log_path,
        verbose,
        &format!("Configuring PHP {}", plan.resolved.version),
        ProgressMode::Configure,
    )?;

    let make_bin = if which::which("gmake").is_ok() {
        "gmake"
    } else {
        "make"
    };
    let total_targets = ui::estimate_make_targets(src_dir);
    let mut make_cmd = Command::new(make_bin);
    make_cmd
        .arg(format!("-j{}", plan.jobs))
        .current_dir(src_dir);
    ui::run_command_with_progress(
        &mut make_cmd,
        &plan.env,
        log_path,
        verbose,
        &format!(
            "Compiling PHP {} ({} jobs)",
            plan.resolved.version, plan.jobs
        ),
        ProgressMode::Make { total_targets },
    )?;

    // Atomic swap for `--force` rebuilds: only move the existing install aside AFTER compile succeeds.
    let had_backup = if force && plan.prefix.exists() {
        if backup_dir.exists() {
            let _ = fs::remove_dir_all(backup_dir);
        }
        fs::rename(&plan.prefix, backup_dir).with_context(|| {
            format!(
                "Failed to back up existing {} before reinstall",
                plan.prefix.display()
            )
        })?;
        true
    } else {
        false
    };

    let mut install_cmd = Command::new(make_bin);
    install_cmd.arg("install").current_dir(src_dir);
    if let Err(err) = ui::run_command_with_progress(
        &mut install_cmd,
        &plan.env,
        log_path,
        verbose,
        &format!("Installing PHP {}", plan.install_name),
        ProgressMode::MakeInstall,
    ) {
        if plan.prefix.exists() {
            let _ = fs::remove_dir_all(&plan.prefix);
        }
        if had_backup && backup_dir.exists() {
            let _ = fs::rename(backup_dir, &plan.prefix);
            eprintln!(
                "{} Restored previous PHP installation '{}'",
                style("note:").yellow().bold(),
                plan.install_name
            );
        }
        return Err(err);
    }

    // macOS quirk: some PHP builds emit bin/php.dSYM instead of bin/php.
    let php_bin = plan.prefix.join("bin").join("php");
    let php_dsym = plan.prefix.join("bin").join("php.dSYM");
    if !php_bin.exists() && php_dsym.is_file() {
        fs::rename(&php_dsym, &php_bin)?;
    }

    Ok(had_backup)
}

fn seed_ini_and_fpm_configs(paths: &PhpUpPaths, plan: &BuildPlan, src_dir: &Path) -> Result<()> {
    let etc_dir = paths.version_etc_dir(&plan.install_name);
    let conf_d = paths.version_conf_d(&plan.install_name);
    fs::create_dir_all(&etc_dir)?;
    fs::create_dir_all(&conf_d)?;

    let src_ini = if plan.production_ini {
        src_dir.join("php.ini-production")
    } else {
        src_dir.join("php.ini-development")
    };
    let dest_ini = paths.version_base_ini(&plan.install_name);
    if src_ini.is_file() && !dest_ini.exists() {
        fs::copy(&src_ini, &dest_ini)?;
    }

    // Write user INI overrides into conf.d/99-phpup-user.ini so upgrades preserve them cleanly.
    if !plan.ini.is_empty() {
        let user_ini = paths.version_user_ini(&plan.install_name);
        for (k, v) in &plan.ini {
            ini::upsert_ini_key(&user_ini, k, v)?;
        }
    }

    // Seed FPM config patched to listen on a per-version Unix socket.
    if plan.sapis.iter().any(|s| s == "fpm") {
        let run_dir = paths.version_run_dir(&plan.install_name);
        let log_dir = paths
            .version_dir(&plan.install_name)
            .join("var")
            .join("log");
        fs::create_dir_all(&run_dir)?;
        fs::create_dir_all(&log_dir)?;

        let fpm_default = etc_dir.join("php-fpm.conf.default");
        let fpm_conf = paths.version_fpm_conf(&plan.install_name);
        if fpm_default.is_file() && !fpm_conf.exists() {
            fs::copy(&fpm_default, &fpm_conf)?;
        }

        let www_default = etc_dir.join("php-fpm.d").join("www.conf.default");
        let www_conf = paths.version_fpm_www_conf(&plan.install_name);
        if www_default.is_file() && !www_conf.exists() {
            let content = fs::read_to_string(&www_default)?;
            let sock = paths.version_fpm_sock(&plan.install_name);
            let patched = patch_fpm_listen(&content, &sock);
            fs::write(&www_conf, patched)?;
        }
    }

    Ok(())
}

pub fn patch_fpm_listen(config_text: &str, socket_path: &Path) -> String {
    let mut out = String::with_capacity(config_text.len() + 64);
    for line in config_text.lines() {
        if line.trim_start().starts_with("listen =") {
            out.push_str(&format!("listen = {}\n", socket_path.display()));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn smoke_test_php(prefix: &Path, sapis: &[String]) -> Result<()> {
    if sapis.iter().any(|s| s == "cli") {
        let php_bin = prefix.join("bin").join("php");
        let out = Command::new(&php_bin)
            .arg("-v")
            .output()
            .with_context(|| format!("Failed to run {}", php_bin.display()))?;
        if !out.status.success() {
            return Err(anyhow!(
                "Smoke test failed for {}: {}",
                php_bin.display(),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    } else if sapis.iter().any(|s| s == "fpm") {
        let fpm_bin = prefix.join("sbin").join("php-fpm");
        let out = Command::new(&fpm_bin)
            .arg("-v")
            .output()
            .with_context(|| format!("Failed to run {}", fpm_bin.display()))?;
        if !out.status.success() {
            return Err(anyhow!("Smoke test failed for {}", fpm_bin.display()));
        }
    }
    Ok(())
}

pub fn extract_tarball_into(tarball: &Path, dest: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dest)?;
    let status = Command::new("tar")
        .arg("-xf")
        .arg(tarball)
        .arg("-C")
        .arg(dest)
        .status()
        .context("Failed to execute `tar`")?;
    if !status.success() {
        return Err(anyhow!("Failed to extract {}", tarball.display()));
    }

    // Find the single top-level extracted directory.
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dest)? {
        let entry = entry?;
        if entry.path().is_dir() {
            dirs.push(entry.path());
        }
    }
    if dirs.len() == 1 {
        Ok(dirs.remove(0))
    } else if !dirs.is_empty() {
        dirs.sort();
        Ok(dirs.remove(0))
    } else {
        Ok(dest.to_path_buf())
    }
}

#[derive(Debug, Clone, Default)]
pub struct UpgradeOptions {
    pub target: Option<String>,
    pub all: bool,
    pub allow_minor: bool,
    pub keep_old: bool,
    pub dry_run: bool,
    pub verbose: bool,
}

pub fn upgrade_versions(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &UpgradeOptions,
) -> Result<()> {
    let installed = paths.list_installed_versions()?;
    if installed.is_empty() {
        return Err(anyhow!("No PHP versions installed."));
    }

    let targets: Vec<String> = if opts.all {
        installed.iter().map(|i| i.name.clone()).collect()
    } else if let Some(ref t) = opts.target {
        let resolved = paths
            .resolve_installed_name(t)?
            .ok_or_else(|| anyhow!("PHP version '{t}' is not installed"))?;
        vec![resolved]
    } else {
        vec![paths.require_active_or_selected(None)?]
    };

    let cache = releases::load_or_fetch_releases(paths, cfg, true)?;

    for name in targets {
        let manifest_path = paths.version_manifest(&name);
        if !manifest_path.is_file() {
            eprintln!(
                "{} Skipping '{name}' (no manifest.toml found)",
                style("warning:").yellow().bold()
            );
            continue;
        }
        let manifest = InstallManifest::load(&manifest_path)?;
        let current_ver: crate::semver::PhpVersion = manifest.version.parse()?;

        let next_release = if opts.allow_minor {
            cache
                .sorted_releases()
                .into_iter()
                .find(|r| r.version.major == current_ver.major && !r.version.is_prerelease())
        } else {
            cache.latest_in_minor(current_ver.major, current_ver.minor)
        };

        let Some(next) = next_release else {
            println!("{name}: no newer release found.");
            continue;
        };

        if next.version <= current_ver {
            let minor_hint = if !opts.allow_minor {
                cache
                    .sorted_releases()
                    .into_iter()
                    .find(|r| {
                        r.version.major == current_ver.major
                            && r.version.minor > current_ver.minor
                            && !r.version.is_prerelease()
                    })
                    .map(|r| {
                        format!(
                            " ({}.{} available with --minor)",
                            r.version.major, r.version.minor
                        )
                    })
                    .unwrap_or_default()
            } else {
                String::new()
            };
            println!("{name}: already up to date ({current_ver}){minor_hint}.");
            continue;
        }

        let is_custom_name = manifest.name != manifest.version;
        let new_name = if is_custom_name {
            manifest.name.clone()
        } else {
            next.version.to_string()
        };

        println!(
            "{} Upgrading {name} ({current_ver} -> {}){}",
            style("==>").cyan().bold(),
            next.version,
            if is_custom_name {
                format!(" [keeping name '{new_name}']")
            } else {
                String::new()
            }
        );

        let install_opts = InstallOptions {
            spec: Some(next.version.to_string()),
            profile: None,
            from: Some(name.clone()),
            name: Some(new_name.clone()),
            with: Vec::new(),
            without: Vec::new(),
            exts: Vec::new(),
            sapis: None,
            production: manifest.production_ini,
            jobs: None,
            keep_source: false,
            dry_run: opts.dry_run,
            force: is_custom_name,
            verbose: opts.verbose,
            refresh: false,
            extra_configure_args: Vec::new(),
        };

        install_php(paths, cfg, &install_opts)?;

        if !opts.dry_run && new_name != name {
            // Update default pointer if upgrading the global default version.
            if paths.default_version()?.as_deref() == Some(name.as_str()) {
                crate::shell::set_default_version(paths, &new_name)?;
            }
            if !opts.keep_old {
                let old_dir = paths.version_dir(&name);
                if old_dir.is_dir() {
                    fs::remove_dir_all(&old_dir)?;
                    println!("  Removed old installation: {name}");
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_fpm_listen_directive() {
        let sample = "[www]\nuser = nobody\nlisten = 127.0.0.1:9000\nlisten.mode = 0660\n";
        let out = patch_fpm_listen(
            sample,
            Path::new("/home/u/.phpup/versions/8.4.5/var/run/php-fpm.sock"),
        );
        assert!(out.contains("listen = /home/u/.phpup/versions/8.4.5/var/run/php-fpm.sock"));
        assert!(!out.contains("127.0.0.1:9000"));
        assert!(out.contains("listen.mode = 0660"));
    }
}
