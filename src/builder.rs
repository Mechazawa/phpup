use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use console::style;
use jiff::Timestamp;

use crate::config::{BuildProfile, GlobalConfig, InstallManifest, SourceInfo};
use crate::ext::{self, ExtInstallOptions};
use crate::fpm;
use crate::ini;
use crate::paths::{self, PhpUpPaths};
use crate::platform::{OsKind, PackageManager, PlatformProbe};
use crate::releases::{self, ResolvedSpec};
use crate::shell;
use crate::ui::{self, ProgressMode};
use crate::variants::{self, normalize_variant_name};

#[derive(Debug, Clone, Default)]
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
    pub static_build: bool,
    pub jobs: Option<usize>,
    pub keep_source: bool,
    pub dry_run: bool,
    pub force: bool,
    pub verbose: bool,
    pub refresh: bool,
    pub no_preflight: bool,
    pub extra_ini: BTreeMap<String, String>,
    pub extra_configure_args: Vec<String>,
    pub lib_dirs: Vec<String>,
    pub latest: bool,
    pub no_dev: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedExtension {
    pub spec: String,
    pub configure_args: Vec<String>,
    pub enabled: bool,
    pub lib_paths: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PreflightReport {
    pub missing_tools: Vec<String>,
    pub missing_variants: Vec<(String, Vec<String>)>,
    pub install_packages: Vec<String>,
}

impl PreflightReport {
    pub fn is_ok(&self) -> bool {
        self.missing_tools.is_empty() && self.missing_variants.is_empty()
    }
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
    pub extensions: Vec<PlannedExtension>,
    pub ini: BTreeMap<String, String>,
    /// User-declared env overrides persisted to `manifest.toml`.
    pub user_env: BTreeMap<String, String>,
    /// User-declared library prefixes persisted to `manifest.toml`.
    pub lib_paths: Vec<String>,
    /// Computed host/Homebrew build env passed to configure/make (never persisted to manifest).
    pub build_env: BTreeMap<String, String>,
    pub configure_args: Vec<String>,
    pub extra_user_args: Vec<String>,
    pub production_ini: bool,
    pub static_build: bool,
    pub jobs: usize,
    pub warnings: Vec<String>,
}

pub fn default_jobs(cfg: &GlobalConfig, explicit: Option<usize>) -> usize {
    explicit
        .or(cfg.jobs)
        .unwrap_or_else(|| thread::available_parallelism().map_or(2, std::num::NonZero::get))
        .max(1)
}

pub fn resolve_base_profile(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    profile_flag: Option<&str>,
    from_flag: Option<&str>,
) -> Result<(Option<String>, BuildProfile, Vec<PlannedExtension>)> {
    if let Some(from) = from_flag {
        let from_path = Path::new(from);
        if from_path.is_file() {
            let text = fs::read_to_string(from_path)
                .with_context(|| format!("Failed to read {}", from_path.display()))?;
            if let Ok(manifest) = toml::from_str::<InstallManifest>(&text) {
                let planned_exts = planned_exts_from_manifest(&manifest);
                return Ok((
                    Some(format!("from:{}", manifest.name)),
                    manifest.to_profile(),
                    planned_exts,
                ));
            }
            if let Ok(profile) = toml::from_str::<BuildProfile>(&text) {
                let planned_exts = profile
                    .extensions
                    .iter()
                    .map(|s| PlannedExtension {
                        spec: s.clone(),
                        configure_args: Vec::new(),
                        enabled: true,
                        lib_paths: Vec::new(),
                    })
                    .collect();
                return Ok((Some(from.to_owned()), profile, planned_exts));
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
        let planned_exts = planned_exts_from_manifest(&manifest);
        return Ok((
            Some(format!("from:{resolved}")),
            manifest.to_profile(),
            planned_exts,
        ));
    }

    let name = profile_flag.unwrap_or(cfg.default_profile.as_str());
    let profile = cfg.get_profile(name).cloned().ok_or_else(|| {
        let candidates: Vec<&str> = cfg.profiles.keys().map(String::as_str).collect();
        let hint = ui::suggest_closest(name, &candidates)
            .map_or_else(String::new, |s| format!(" Did you mean '{s}'?"));
        anyhow!(
            "Profile '{name}' not found in {}.{hint}",
            paths.config_file().display()
        )
    })?;
    let planned_exts = profile
        .extensions
        .iter()
        .map(|s| PlannedExtension {
            spec: s.clone(),
            configure_args: Vec::new(),
            enabled: true,
            lib_paths: Vec::new(),
        })
        .collect();
    Ok((Some(name.to_owned()), profile, planned_exts))
}

fn planned_exts_from_manifest(manifest: &InstallManifest) -> Vec<PlannedExtension> {
    let mut planned: Vec<PlannedExtension> = manifest
        .extensions
        .iter()
        .map(|e| PlannedExtension {
            spec: e.spec.clone(),
            configure_args: e.configure_args.clone(),
            enabled: e.enabled,
            lib_paths: e.lib_paths.clone(),
        })
        .collect();
    for failed in &manifest.failed_extensions {
        let failed_name = ext::ExtSpec::parse(failed)
            .ok()
            .map_or_else(|| failed.clone(), |s| s.display_name());
        let already = manifest
            .extensions
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&failed_name))
            || planned.iter().any(|e| e.spec.eq_ignore_ascii_case(failed));
        if !already {
            planned.push(PlannedExtension {
                spec: failed.clone(),
                configure_args: Vec::new(),
                enabled: true,
                lib_paths: Vec::new(),
            });
        }
    }
    planned
}

pub fn prepare_build_plan(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &InstallOptions,
) -> Result<BuildPlan> {
    let (mut profile_name, mut base, mut extensions) =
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
    paths::validate_version_name(&install_name)?;
    // Preserve the original profile label when rebuilding an existing installation in place.
    if let Some(ref from) = opts.from {
        if !Path::new(from).is_file() {
            if let Ok(Some(resolved_from)) = paths.resolve_installed_name(from) {
                if resolved_from == install_name {
                    if let Ok(m) = InstallManifest::load(&paths.version_manifest(&resolved_from)) {
                        profile_name = m.profile;
                    }
                }
            }
        }
    }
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
                .map_or_else(String::new, |s| format!(" Did you mean '{s}'?"));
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

    for ext in &opts.exts {
        if !extensions.iter().any(|e| &e.spec == ext) {
            extensions.push(PlannedExtension {
                spec: ext.clone(),
                configure_args: Vec::new(),
                enabled: true,
                lib_paths: Vec::new(),
            });
        }
    }

    for (k, v) in &opts.extra_ini {
        base.ini.insert(k.clone(), v.clone());
    }

    let mut extra_user_args = base.configure_args.clone();
    for arg in &opts.extra_configure_args {
        if !extra_user_args.contains(arg) {
            extra_user_args.push(arg.clone());
        }
    }

    let static_build = opts.static_build || base.static_build;
    let probe = PlatformProbe::detect();
    let mut warnings = probe.build_warnings(&resolved.version, &enabled);
    for u in unknown {
        warnings.push(format!("Unknown variant '{u}' ignored."));
    }
    if static_build {
        if probe.os == OsKind::MacOs {
            warnings.push(
                "macOS does not support fully static executables (libSystem remains dynamically linked); --static builds PHP internal libraries and extensions statically."
                    .to_owned(),
            );
        } else if probe.os == OsKind::Linux {
            if resolved.version < crate::semver::PhpVersion::new(8, 5, 0)
                && enabled.contains("opcache")
                && !disabled.contains("opcache")
            {
                warnings.push(
                    "--static disables shared OPcache on PHP < 8.5 (OPcache is statically built into PHP 8.5+)."
                        .to_owned(),
                );
            }
            if !extensions.is_empty() {
                warnings.push(
                    "External .so extensions cannot be loaded by a fully static Linux binary."
                        .to_owned(),
                );
            }
        }
    }

    let user_env = base.env;
    let lib_paths =
        crate::platform::merge_lib_paths([base.lib_paths.as_slice(), opts.lib_dirs.as_slice()]);
    let effective_lib_paths: Vec<PathBuf> =
        crate::platform::merge_lib_paths([lib_paths.as_slice(), cfg.lib_paths.as_slice()])
            .iter()
            .map(|s| crate::platform::expand_lib_path(s))
            .collect();
    let build_env = probe.build_env_for_php(
        &resolved.version,
        &enabled,
        &effective_lib_paths,
        &user_env,
        !static_build,
    );
    let configure_args = variants::build_configure_args(&variants::ConfigureRequest {
        version: &resolved.version,
        prefix: &prefix,
        sapis: &sapis,
        enabled: &enabled,
        disabled: &disabled,
        probe: &probe,
        extra_user_args: &extra_user_args,
        static_build,
    });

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
        user_env,
        lib_paths,
        build_env,
        configure_args,
        extra_user_args,
        production_ini: opts.production || base.production_ini,
        static_build,
        jobs: default_jobs(cfg, opts.jobs),
        warnings,
    })
}

pub fn preflight_check(plan: &BuildPlan, probe: &PlatformProbe) -> PreflightReport {
    let mut report = PreflightReport::default();
    let mut pkgs: BTreeSet<String> = BTreeSet::new();

    let need_buildconf = matches!(plan.resolved.source, SourceInfo::Github { .. });
    let mut tools: Vec<(&str, &str, &str, &str, &str, &str)> = vec![
        (
            "cc",
            "",
            "build-essential",
            "gcc",
            "base-devel",
            "build-base",
        ),
        ("make", "", "make", "make", "make", "make"),
        (
            "pkg-config",
            "pkg-config",
            "pkg-config",
            "pkgconf-pkg-config",
            "pkgconf",
            "pkgconf",
        ),
        ("tar", "", "tar", "tar", "tar", "tar"),
    ];
    if plan.enabled_variants.contains("intl") {
        tools.push((
            "c++",
            "",
            "build-essential",
            "gcc-c++",
            "base-devel",
            "build-base",
        ));
    }
    if need_buildconf {
        tools.push((
            "autoconf", "autoconf", "autoconf", "autoconf", "autoconf", "autoconf",
        ));
        tools.push(("bison", "bison", "bison", "bison", "bison", "bison"));
        tools.push(("re2c", "re2c", "re2c", "re2c", "re2c", "re2c"));
    }

    for (bin, brew, apt, dnf, pacman, apk) in tools {
        let ok = match bin {
            "make" => which::which("make").is_ok() || which::which("gmake").is_ok(),
            "c++" => {
                which::which("c++").is_ok()
                    || which::which("g++").is_ok()
                    || which::which("clang++").is_ok()
            }
            "bison" => probe.check_bison_ok(),
            "re2c" if probe.os == OsKind::MacOs => {
                which::which("re2c").is_ok() || probe.brew_formula_prefix("re2c").is_some()
            }
            other => which::which(other).is_ok(),
        };
        if !ok {
            report.missing_tools.push(bin.to_owned());
            let pkg = match probe.pkg_manager {
                PackageManager::Brew => brew,
                PackageManager::Apt => apt,
                PackageManager::Dnf => dnf,
                PackageManager::Pacman => pacman,
                PackageManager::Apk => apk,
                PackageManager::Unknown => "",
            };
            if !pkg.is_empty() {
                pkgs.insert(pkg.to_owned());
            }
        }
    }

    let extra_pc_paths: Vec<PathBuf> = plan
        .build_env
        .get("PKG_CONFIG_PATH")
        .map_or_else(Default::default, |s| std::env::split_paths(s).collect());
    let extra_include_dirs =
        crate::platform::extract_include_dirs(plan.build_env.get("CPPFLAGS").map(String::as_str));

    let missing_variants =
        probe.missing_variant_deps(&plan.enabled_variants, &extra_pc_paths, &extra_include_dirs);
    for (_, vp) in &missing_variants {
        for p in vp {
            pkgs.insert(p.clone());
        }
    }
    report.missing_variants = missing_variants;
    report.install_packages = pkgs.into_iter().collect();
    report
}

fn validate_sapis(sapis: &[String]) -> Result<()> {
    if sapis.is_empty() {
        return Err(anyhow!(
            "At least one SAPI (cli, fpm, or cgi) must be specified"
        ));
    }
    for sapi in sapis {
        if sapi != "cli" && sapi != "fpm" && sapi != "cgi" {
            return Err(anyhow!(
                "Unsupported SAPI '{sapi}'. Supported SAPIs: 'cli', 'fpm', 'cgi'."
            ));
        }
    }
    Ok(())
}

pub fn print_build_plan(plan: &BuildPlan, verbose: bool) {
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
    if plan.static_build {
        println!("  Linking:    static");
    }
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
        let ext_labels: Vec<String> = plan
            .extensions
            .iter()
            .map(|e| {
                if e.enabled {
                    e.spec.clone()
                } else {
                    format!("{} [disabled]", e.spec)
                }
            })
            .collect();
        println!("  Extensions: {}", ext_labels.join(", "));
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
    if !plan.lib_paths.is_empty() {
        println!("  Lib dirs:   {}", plan.lib_paths.join(", "));
    }
    if verbose {
        if !plan.build_env.is_empty() {
            println!("  Env:");
            for (k, v) in &plan.build_env {
                println!("    {k}={v}");
            }
        }
    } else {
        if !plan.user_env.is_empty() {
            println!("  User env:");
            for (k, v) in &plan.user_env {
                println!("    {k}={v}");
            }
        }
        if !plan.build_env.is_empty() {
            println!(
                "  Env:        {} variable(s) auto-configured (pass -v to inspect)",
                plan.build_env.len()
            );
        }
    }
    println!("  Configure:");
    println!(
        "    ./configure {}",
        plan.configure_args.join(" \\\n      ")
    );
    let probe = PlatformProbe::detect();
    let preflight = preflight_check(plan, &probe);
    if !preflight.is_ok() {
        println!(
            "\n{} Missing dependencies detected:",
            style("warning:").yellow().bold()
        );
        if !preflight.missing_tools.is_empty() {
            println!("  Tools:    {}", preflight.missing_tools.join(", "));
        }
        for (var, pkgs) in &preflight.missing_variants {
            println!("  Variant:  {var} (missing: {})", pkgs.join(", "));
        }
        if !preflight.install_packages.is_empty() {
            println!(
                "  Install:  {}",
                probe.pkg_manager.install_cmd(&preflight.install_packages)
            );
        }
    }
    for w in &plan.warnings {
        eprintln!("{} {w}", style("warning:").yellow().bold());
    }
}

pub fn install_for_project(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &InstallOptions,
) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let Some(det) = crate::auto::detect_project(&cwd, !opts.no_dev)? else {
        return Err(anyhow!(
            "No project PHP constraint found walking up from {}. Specify a PHP version to install (e.g. `phpup install 8.4`).",
            cwd.display()
        ));
    };

    let installed = paths.list_installed_versions()?;
    let local_match = crate::auto::pick_best_installed(paths, &installed, &det);
    let detected_label = det.detected_files.join(", ");

    let install_missing_exts = |name: &str| -> Result<()> {
        let (mut missing, missing_ext) = crate::auto::find_missing_extensions(paths, name, &det);
        missing.extend(missing_ext);
        if missing.is_empty() {
            println!(
                "{} PHP {} already satisfies project ({detected_label}).",
                style("✓").green().bold(),
                style(name).cyan()
            );
            return Ok(());
        }
        if opts.dry_run {
            println!(
                "PHP {name} already satisfies project ({detected_label}); would install missing extensions: {}",
                missing.join(", ")
            );
            return Ok(());
        }
        let mut succeeded_exts = Vec::new();
        let mut failed_exts: Vec<(String, String)> = Vec::new();
        for ext_name in &missing {
            eprintln!(
                "{} Installing missing required extension '{ext_name}' on PHP {name}...",
                style("==>").cyan().bold(),
            );
            match ext::install_extension(
                paths,
                cfg,
                name,
                ext_name,
                &ExtInstallOptions {
                    jobs: opts.jobs,
                    verbose: opts.verbose,
                    configure_args: Vec::new(),
                    sapi: None,
                    lib_paths: opts.lib_dirs.clone(),
                },
            ) {
                Ok(_) => succeeded_exts.push(ext_name.clone()),
                Err(err) => {
                    eprintln!(
                        "{} Failed to install extension '{ext_name}': {err:#}",
                        style("✗").red().bold()
                    );
                    failed_exts.push((ext_name.clone(), err.to_string()));
                }
            }
        }
        if !failed_exts.is_empty() {
            let failed_specs: Vec<String> = failed_exts.iter().map(|(s, _)| s.clone()).collect();
            let (primary, pecl_fallback) =
                ext::failed_extension_retry_commands(&failed_specs, name);
            if !succeeded_exts.is_empty() {
                eprintln!("  Installed extensions: {}", succeeded_exts.join(", "));
            }
            eprintln!("  Failed extensions:    {}", failed_specs.join(", "));
            eprintln!("  Try: {primary}");
            if let Some(fallback) = pecl_fallback {
                eprintln!("  # or retry PECL release: {fallback}");
            }
            return Err(anyhow!(
                "Failed to install {} extension(s) on PHP {name}: {}",
                failed_specs.len(),
                failed_specs.join(", ")
            ));
        }
        println!(
            "{} PHP {} is ready for project ({detected_label}).",
            style("✓").green().bold(),
            style(name).cyan()
        );
        Ok(())
    };

    if let Some(local) = local_match {
        if !opts.force && !opts.latest {
            return install_missing_exts(&local.name);
        }
    }

    let cache = releases::load_or_fetch_releases(paths, cfg, opts.refresh)?;
    let sorted = cache.sorted_releases();
    let upstream = sorted
        .iter()
        .copied()
        .find(|r| !r.version.is_prerelease() && det.constraints.matches(&r.version))
        .or_else(|| {
            sorted
                .iter()
                .copied()
                .find(|r| det.constraints.matches(&r.version))
        });

    let Some(target_rel) = upstream else {
        return Err(anyhow!(
            "No PHP release (>= 7.4) matches project constraints from {detected_label}"
        ));
    };

    if let Some(local) = local_match {
        if !opts.force
            && local
                .version
                .as_ref()
                .is_some_and(|lv| target_rel.version <= *lv)
        {
            return install_missing_exts(&local.name);
        }
    }

    let mut with_variants: Vec<String> = det.required_variants.iter().cloned().collect();
    let mut without_variants: Vec<String> = Vec::new();
    let mut extra_ini = BTreeMap::new();
    let mut project_lib_paths: Vec<String> = Vec::new();
    if let Some(ref pcfg) = det.project_config {
        with_variants.extend(pcfg.variants.iter().cloned());
        without_variants.extend(pcfg.disabled_variants.iter().cloned());
        extra_ini.clone_from(&pcfg.ini);
        project_lib_paths.clone_from(&pcfg.lib_paths);
    }
    for v in &opts.with {
        if !with_variants.contains(v) {
            with_variants.push(v.clone());
        }
    }
    for v in &opts.without {
        if !without_variants.contains(v) {
            without_variants.push(v.clone());
        }
    }
    let mut exts: Vec<String> = det.required_external_exts.iter().cloned().collect();
    for e in &opts.exts {
        if !exts.contains(e) {
            exts.push(e.clone());
        }
    }
    for (k, v) in &opts.extra_ini {
        extra_ini.insert(k.clone(), v.clone());
    }
    let lib_dirs =
        crate::platform::merge_lib_paths([project_lib_paths.as_slice(), opts.lib_dirs.as_slice()]);

    let merged = InstallOptions {
        spec: Some(target_rel.version.to_string()),
        profile: opts.profile.clone().or_else(|| det.profile_hint.clone()),
        from: None,
        name: opts.name.clone(),
        with: with_variants,
        without: without_variants,
        exts,
        sapis: opts
            .sapis
            .clone()
            .or_else(|| det.project_config.as_ref().and_then(|c| c.sapis.clone())),
        production: opts.production,
        static_build: opts.static_build,
        jobs: opts.jobs,
        keep_source: opts.keep_source,
        dry_run: opts.dry_run,
        force: opts.force,
        verbose: opts.verbose,
        refresh: opts.refresh,
        no_preflight: opts.no_preflight,
        extra_ini,
        extra_configure_args: opts.extra_configure_args.clone(),
        lib_dirs,
        latest: opts.latest,
        no_dev: opts.no_dev,
    };

    install_php(paths, cfg, &merged)?;
    Ok(())
}

pub fn install_php(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &InstallOptions,
) -> Result<InstallManifest> {
    let plan = prepare_build_plan(paths, cfg, opts)?;

    if opts.dry_run {
        print_build_plan(&plan, opts.verbose);
        return Ok(manifest_from_plan(&plan, Vec::new()));
    }

    if plan.prefix.exists() && !opts.force {
        return Err(anyhow!(
            "PHP '{}' is already installed at {}. Pass --force to rebuild.",
            plan.install_name,
            plan.prefix.display()
        ));
    }

    if !opts.no_preflight {
        let probe = PlatformProbe::detect();
        let preflight = preflight_check(&plan, &probe);
        if !preflight.is_ok() && probe.pkg_manager != PackageManager::Unknown {
            let mut msg = String::from("Missing build dependencies before download:\n");
            if !preflight.missing_tools.is_empty() {
                let _ = writeln!(msg, "  Tools:    {}", preflight.missing_tools.join(", "));
            }
            let missing_var_names: Vec<&str> = preflight
                .missing_variants
                .iter()
                .map(|(v, _)| v.as_str())
                .collect();
            for (var, pkgs) in &preflight.missing_variants {
                let _ = writeln!(msg, "  Variant:  {var} (missing: {})", pkgs.join(", "));
            }
            if !preflight.install_packages.is_empty() {
                let _ = writeln!(
                    msg,
                    "\nInstall them with:\n  {}",
                    probe.pkg_manager.install_cmd(&preflight.install_packages)
                );
            }
            if missing_var_names.is_empty() {
                msg.push_str("\nOr bypass this check with `--no-preflight`.");
            } else {
                let _ = writeln!(
                    msg,
                    "\nOr skip those variants with `--without {}`, or bypass this check with `--no-preflight`.",
                    missing_var_names.join(",")
                );
            }
            return Err(anyhow!("{msg}"));
        }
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
        Timestamp::now()
    )?;

    let (source_url, expected_sha256) = match &plan.resolved.source {
        SourceInfo::Release { url, sha256, .. } => (url.clone(), sha256.clone()),
        SourceInfo::Github { url, .. } | SourceInfo::Url { url } => (url.clone(), None),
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
        paths,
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
            return Err(anyhow!("Build failed for PHP {}: {err}", plan.install_name));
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

    // Write initial manifest and sync minor-series symlinks right after core PHP succeeds so
    // the version is immediately usable and discoverable even if an optional extension fails.
    let manifest = manifest_from_plan(&plan, Vec::new());
    manifest.save(&paths.version_manifest(&plan.install_name))?;
    let _ = paths.sync_minor_symlinks();

    // Cleanup build staging directory and tarball automatically on success.
    if !opts.keep_source && cfg.auto_clean {
        let _ = fs::remove_dir_all(&stage_dir);
    } else if opts.keep_source {
        eprintln!("  Kept source tree at {}", src_dir.display());
    }
    if !cfg.keep_distfiles && cfg.auto_clean {
        let _ = fs::remove_file(&tarball_path);
    }

    // Install every requested external extension even if one fails, then report a summary.
    let mut succeeded_exts = Vec::new();
    let mut failed_exts: Vec<(String, String)> = Vec::new();
    for ext_plan in &plan.extensions {
        match ext::install_extension(
            paths,
            cfg,
            &plan.install_name,
            &ext_plan.spec,
            &ExtInstallOptions {
                jobs: Some(plan.jobs),
                verbose: opts.verbose,
                configure_args: ext_plan.configure_args.clone(),
                sapi: None,
                lib_paths: ext_plan.lib_paths.clone(),
            },
        ) {
            Ok(installed) => {
                if !ext_plan.enabled {
                    let _ = ext::set_extension_enabled(
                        paths,
                        &plan.install_name,
                        &installed.name,
                        false,
                    );
                }
                succeeded_exts.push(installed.name);
            }
            Err(err) => {
                eprintln!(
                    "{} Failed to install extension '{}': {err:#}",
                    style("✗").red().bold(),
                    ext_plan.spec
                );
                failed_exts.push((ext_plan.spec.clone(), err.to_string()));
            }
        }
    }

    let mut final_manifest = InstallManifest::load(&paths.version_manifest(&plan.install_name))?;
    let _ = paths.sync_minor_symlinks();

    if !failed_exts.is_empty() {
        let failed_specs: Vec<String> = failed_exts.iter().map(|(s, _)| s.clone()).collect();
        final_manifest.failed_extensions.clone_from(&failed_specs);
        final_manifest.save(&paths.version_manifest(&plan.install_name))?;
        eprintln!(
            "{} Installed PHP {} as {} ({}), but {} of {} extension(s) failed:",
            style("⚠").yellow().bold(),
            final_manifest.version,
            style(&final_manifest.name).bold(),
            ui::format_duration(total_start.elapsed()),
            failed_specs.len(),
            plan.extensions.len()
        );
        if !succeeded_exts.is_empty() {
            eprintln!("  Installed extensions: {}", succeeded_exts.join(", "));
        }
        eprintln!("  Failed extensions:    {}", failed_specs.join(", "));
        eprintln!("  Log: {}", log_path.display());
        let (primary, pecl_fallback) =
            ext::failed_extension_retry_commands(&failed_specs, &final_manifest.name);
        eprintln!("  To finish installing failed extensions:");
        eprintln!("    {primary}");
        if let Some(fallback) = pecl_fallback {
            eprintln!("    # or retry PECL release:");
            eprintln!("    {fallback}");
        }
        return Err(anyhow!(
            "Installed PHP {}, but {} extension(s) failed: {}",
            final_manifest.name,
            failed_specs.len(),
            failed_specs.join(", ")
        ));
    }

    if !final_manifest.failed_extensions.is_empty() {
        final_manifest.failed_extensions.clear();
        final_manifest.save(&paths.version_manifest(&plan.install_name))?;
    }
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
        installed_at: Timestamp::now(),
        profile: plan.profile_name.clone(),
        sapis: plan.sapis.clone(),
        variants: plan.enabled_variants.iter().cloned().collect(),
        disabled_variants: plan.disabled_variants.iter().cloned().collect(),
        configure_args: plan.extra_user_args.clone(),
        env: plan.user_env.clone(),
        lib_paths: plan.lib_paths.clone(),
        extensions,
        failed_extensions: Vec::new(),
        ini: plan.ini.clone(),
        production_ini: plan.production_ini,
        static_build: plan.static_build,
    }
}

fn run_compile_and_install(
    paths: &PhpUpPaths,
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
            &plan.build_env,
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
        &plan.build_env,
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
    let extra_make_args: &[&str] = if plan.static_build && cfg!(target_os = "linux") {
        &["EXTRA_LDFLAGS_PROGRAM=-all-static"]
    } else {
        &[]
    };
    ui::run_make_with_progress(
        make_bin,
        extra_make_args,
        plan.jobs,
        src_dir,
        &plan.build_env,
        log_path,
        verbose,
        &format!(
            "Compiling PHP {} ({} jobs)",
            plan.resolved.version, plan.jobs
        ),
        total_targets,
    )?;

    // Stop running FPM gracefully before swapping out an existing installation.
    if force && plan.prefix.exists() && fpm::is_running(paths, &plan.install_name) {
        fpm::stop(paths, &plan.install_name, false)?;
    }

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
    install_cmd.arg("install");
    if plan.static_build && cfg!(target_os = "linux") {
        install_cmd.arg("EXTRA_LDFLAGS_PROGRAM=-all-static");
    }
    install_cmd.current_dir(src_dir);
    if let Err(err) = ui::run_command_with_progress(
        &mut install_cmd,
        &plan.build_env,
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

    // Auto-enable shared OPcache on PHP < 8.5 when built and not in static mode.
    if plan.enabled_variants.contains("opcache")
        && !plan.disabled_variants.contains("opcache")
        && !plan.static_build
        && plan.resolved.version < crate::semver::PhpVersion::new(8, 5, 0)
    {
        let php_config = paths.version_php_config_bin(&plan.install_name);
        if php_config.is_file() {
            if let Ok(out) = Command::new(&php_config).arg("--extension-dir").output() {
                if out.status.success() {
                    let ext_dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
                    if ext_dir.join("opcache.so").is_file() {
                        let _ =
                            ext::write_or_update_ext_ini(&conf_d, "opcache", "zend_extension", 10);
                    }
                }
            }
        }
    }

    // Seed FPM config patched to listen on a per-version Unix socket with commented user/group.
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
            let patched = patch_fpm_www_conf(&content, &sock);
            fs::write(&www_conf, patched)?;
        }
    }

    Ok(())
}

pub fn patch_fpm_www_conf(config_text: &str, socket_path: &Path) -> String {
    let mut out = String::with_capacity(config_text.len() + 64);
    for line in config_text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("listen =") {
            let _ = writeln!(out, "listen = {}", socket_path.display());
        } else if trimmed.starts_with("user =") || trimmed.starts_with("group =") {
            let _ = writeln!(out, ";{trimmed}");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn smoke_test_php(prefix: &Path, sapis: &[String]) -> Result<()> {
    for sapi in sapis {
        let bin = match sapi.as_str() {
            "cli" => prefix.join("bin").join("php"),
            "fpm" => prefix.join("sbin").join("php-fpm"),
            "cgi" => prefix.join("bin").join("php-cgi"),
            _ => continue,
        };
        let out = Command::new(&bin)
            .arg("-v")
            .output()
            .with_context(|| format!("Failed to run {}", bin.display()))?;
        if !out.status.success() {
            return Err(anyhow!(
                "Smoke test failed for {}: {}",
                bin.display(),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
    }
    Ok(())
}

pub fn extract_tarball_into(tarball: &Path, dest: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dest)?;
    let out = Command::new("tar")
        .arg("-xf")
        .arg(tarball)
        .arg("-C")
        .arg(dest)
        .output()
        .context("Failed to execute `tar`")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let detail = if stderr.trim().is_empty() {
            String::new()
        } else {
            format!(": {}", stderr.trim())
        };
        return Err(anyhow!("Failed to extract {}{detail}", tarball.display()));
    }

    // Find the single top-level extracted directory (ignoring __MACOSX and hidden metadata dirs).
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dest)? {
        let entry = entry?;
        let fname = entry.file_name();
        let name = fname.to_string_lossy();
        if entry.path().is_dir() && name != "__MACOSX" && !name.starts_with('.') {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallHealth {
    Healthy,
    Broken { reasons: Vec<String> },
}

#[derive(Debug, Clone, Default)]
pub struct RebuildOptions {
    pub target: Option<String>,
    pub all: bool,
    pub broken: bool,
    pub jobs: Option<usize>,
    pub dry_run: bool,
    pub no_preflight: bool,
    pub verbose: bool,
}

fn spec_from_source(source: &SourceInfo) -> String {
    match source {
        SourceInfo::Release { version, .. } => version.clone(),
        SourceInfo::Github {
            repo, reference, ..
        } => format!("github:{repo}@{reference}"),
        SourceInfo::Url { url } => url.clone(),
    }
}

fn is_library_load_error(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("unable to load dynamic library")
        || lower.contains("failed loading ")
        || lower.contains("library not loaded:")
        || lower.contains("cannot open shared object file")
        || lower.contains("symbol not found:")
        || lower.contains("undefined symbol:")
}

/// Probe an installed PHP version's `cli` and `fpm` binaries for missing shared libraries
/// or extension startup failures (common after `brew upgrade` or `pacman -Syu`).
fn run_version_probe(bin: &Path) -> std::io::Result<std::process::Output> {
    let mut attempt = 0;
    loop {
        match Command::new(bin).arg("-v").output() {
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 5 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            res => return res,
        }
    }
}

pub fn check_install_health(paths: &PhpUpPaths, version_name: &str) -> InstallHealth {
    let bins = [
        ("php", paths.version_php_bin(version_name)),
        ("php-fpm", paths.version_fpm_bin(version_name)),
        ("php-cgi", paths.version_cgi_bin(version_name)),
    ];
    let mut checked_any = false;
    let mut reasons: Vec<String> = Vec::new();

    for (label, bin) in bins {
        if !bin.is_file() {
            continue;
        }
        checked_any = true;
        match run_version_probe(&bin) {
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                if !out.status.success() {
                    let detail = stderr
                        .lines()
                        .chain(stdout.lines())
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("unknown error");
                    let msg = format!("{label} failed ({}): {detail}", out.status);
                    if !reasons.contains(&msg) {
                        reasons.push(msg);
                    }
                }
                for line in stderr.lines().chain(stdout.lines()) {
                    let trimmed = line.trim();
                    if is_library_load_error(trimmed) {
                        let msg = format!("{label}: {trimmed}");
                        if !reasons.contains(&msg) {
                            reasons.push(msg);
                        }
                    }
                }
            }
            Err(err) => {
                reasons.push(format!("{label} failed to execute: {err}"));
            }
        }
    }

    if !checked_any {
        return InstallHealth::Broken {
            reasons: vec!["neither bin/php, sbin/php-fpm, nor bin/php-cgi exists".to_owned()],
        };
    }

    if reasons.is_empty() {
        InstallHealth::Healthy
    } else {
        InstallHealth::Broken { reasons }
    }
}

pub fn rebuild_versions(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    opts: &RebuildOptions,
) -> Result<()> {
    let installed = paths.list_installed_versions()?;
    if installed.is_empty() {
        return Err(anyhow!("No PHP versions installed."));
    }

    let targets: Vec<String> = if opts.all {
        installed.iter().map(|i| i.name.clone()).collect()
    } else if opts.broken {
        let mut broken = Vec::new();
        for entry in &installed {
            match check_install_health(paths, &entry.name) {
                InstallHealth::Healthy => {}
                InstallHealth::Broken { reasons } => {
                    println!(
                        "{} {} is broken:",
                        style("!").yellow().bold(),
                        style(&entry.name).bold()
                    );
                    for r in reasons {
                        println!("    {r}");
                    }
                    broken.push(entry.name.clone());
                }
            }
        }
        if broken.is_empty() {
            println!(
                "{} All {} installed PHP version(s) are healthy — nothing to rebuild.",
                style("✓").green().bold(),
                installed.len()
            );
            return Ok(());
        }
        broken
    } else if let Some(ref t) = opts.target {
        let resolved = paths
            .resolve_installed_name(t)?
            .ok_or_else(|| anyhow!("PHP version '{t}' is not installed"))?;
        if resolved == "system" {
            return Err(anyhow!("Cannot rebuild 'system' PHP"));
        }
        vec![resolved]
    } else {
        vec![paths.require_active_or_selected(None)?]
    };

    let multi = targets.len() > 1;
    if multi {
        println!(
            "{} Rebuilding {} PHP installation(s): {}",
            style("==>").cyan().bold(),
            targets.len(),
            targets.join(", ")
        );
    }

    let mut succeeded = 0usize;
    let mut failed: Vec<String> = Vec::new();

    for name in &targets {
        let manifest_path = paths.version_manifest(name);
        if !manifest_path.is_file() {
            let msg = format!("Skipping '{name}' (no manifest.toml found)");
            if multi {
                eprintln!("{} {msg}", style("warning:").yellow().bold());
                failed.push(name.clone());
                continue;
            }
            return Err(anyhow!("{msg}"));
        }
        let manifest = InstallManifest::load(&manifest_path)?;
        let was_fpm_running = !opts.dry_run && fpm::is_running(paths, name);

        println!(
            "{} Rebuilding {name} ({})...",
            style("==>").cyan().bold(),
            manifest.version
        );

        let install_opts = InstallOptions {
            spec: Some(spec_from_source(&manifest.source)),
            profile: None,
            from: Some(name.clone()),
            name: Some(manifest.name.clone()),
            with: Vec::new(),
            without: Vec::new(),
            exts: Vec::new(),
            sapis: None,
            production: manifest.production_ini,
            static_build: manifest.static_build,
            jobs: opts.jobs,
            keep_source: false,
            dry_run: opts.dry_run,
            force: true,
            verbose: opts.verbose,
            refresh: false,
            no_preflight: opts.no_preflight,
            extra_ini: BTreeMap::new(),
            extra_configure_args: Vec::new(),
            lib_dirs: Vec::new(),
            latest: false,
            no_dev: false,
        };

        match install_php(paths, cfg, &install_opts) {
            Ok(_) => {
                succeeded += 1;
                if was_fpm_running {
                    if let Err(err) = fpm::start(paths, name) {
                        eprintln!(
                            "{} Rebuilt {name}, but failed to restart php-fpm: {err:#}",
                            style("warning:").yellow().bold()
                        );
                    }
                }
            }
            Err(err) => {
                if !multi {
                    return Err(err);
                }
                eprintln!(
                    "{} Failed to rebuild {name}: {err:#}",
                    style("✗").red().bold()
                );
                failed.push(name.clone());
            }
        }
    }

    if multi && !opts.dry_run {
        println!("Rebuilt {succeeded}/{} PHP installation(s).", targets.len());
        if !failed.is_empty() {
            return Err(anyhow!("Failed to rebuild: {}", failed.join(", ")));
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct UpgradeOptions {
    pub target: Option<String>,
    pub all: bool,
    pub allow_minor: bool,
    pub keep_old: bool,
    pub jobs: Option<usize>,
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
            let minor_hint = if opts.allow_minor {
                String::new()
            } else {
                cache
                    .sorted_releases()
                    .into_iter()
                    .find(|r| {
                        r.version.major == current_ver.major
                            && r.version.minor > current_ver.minor
                            && !r.version.is_prerelease()
                    })
                    .map_or_else(String::new, |r| {
                        format!(
                            " ({}.{} available with --minor)",
                            r.version.major, r.version.minor
                        )
                    })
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
            static_build: manifest.static_build,
            jobs: opts.jobs,
            keep_source: false,
            dry_run: opts.dry_run,
            force: is_custom_name,
            verbose: opts.verbose,
            refresh: false,
            no_preflight: false,
            extra_ini: BTreeMap::new(),
            extra_configure_args: Vec::new(),
            lib_dirs: Vec::new(),
            latest: false,
            no_dev: false,
        };

        install_php(paths, cfg, &install_opts)?;

        if !opts.dry_run && new_name != name {
            // Update default pointer if upgrading the global default version.
            if paths.default_version()?.as_deref() == Some(name.as_str()) {
                shell::set_default_version(paths, &new_name)?;
            }
            // Update the live shell if upgrading the currently active version.
            if std::env::var("PHPUP_ACTIVE").ok().as_deref() == Some(name.as_str()) {
                let _ = shell::write_env_file_if_requested(paths, Some(&new_name));
            }
            if !opts.keep_old {
                if fpm::is_running(paths, &name) {
                    fpm::stop(paths, &name, false)?;
                }
                let old_dir = paths.version_dir(&name);
                if old_dir.is_dir() {
                    fs::remove_dir_all(&old_dir)?;
                    println!("  Removed old installation: {name}");
                }
            }
            let _ = paths.sync_minor_symlinks();
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_fpm_www_conf_socket_and_user_group() {
        let sample =
            "[www]\nuser = nobody\ngroup = nobody\nlisten = 127.0.0.1:9000\nlisten.mode = 0660\n";
        let out = patch_fpm_www_conf(
            sample,
            Path::new("/home/u/.phpup/versions/8.4.5/var/run/php-fpm.sock"),
        );
        assert!(out.contains("listen = /home/u/.phpup/versions/8.4.5/var/run/php-fpm.sock"));
        assert!(!out.contains("127.0.0.1:9000"));
        assert!(out.contains(";user = nobody"));
        assert!(out.contains(";group = nobody"));
        assert!(out.contains("listen.mode = 0660"));
    }

    #[test]
    fn manifest_only_persists_user_env_and_preserves_ext_plan() {
        let mut user_env = BTreeMap::new();
        user_env.insert("CUSTOM_FLAG".to_owned(), "1".to_owned());
        let mut build_env = user_env.clone();
        build_env.insert("LDFLAGS".to_owned(), "-L/opt/homebrew/lib".to_owned());

        let plan = BuildPlan {
            resolved: ResolvedSpec {
                version: crate::semver::PhpVersion::new(8, 4, 5),
                default_name: "8.4.5".to_owned(),
                source: SourceInfo::Url {
                    url: "https://example.invalid/php-8.4.5.tar.xz".to_owned(),
                },
                filename: "php-8.4.5.tar.xz".to_owned(),
            },
            install_name: "8.4.5".to_owned(),
            prefix: PathBuf::from("/tmp/php/8.4.5"),
            profile_name: Some("default".to_owned()),
            sapis: vec!["cli".to_owned()],
            enabled_variants: BTreeSet::new(),
            disabled_variants: BTreeSet::new(),
            extensions: Vec::new(),
            ini: BTreeMap::new(),
            user_env,
            lib_paths: Vec::new(),
            build_env,
            configure_args: Vec::new(),
            extra_user_args: Vec::new(),
            production_ini: false,
            static_build: false,
            jobs: 4,
            warnings: Vec::new(),
        };

        let manifest = manifest_from_plan(&plan, Vec::new());
        assert_eq!(
            manifest.env.get("CUSTOM_FLAG").map(String::as_str),
            Some("1")
        );
        assert!(!manifest.env.contains_key("LDFLAGS"));

        let mut with_ext = manifest;
        with_ext.upsert_extension(crate::config::InstalledExtension {
            name: "xdebug".to_owned(),
            spec: "xdebug@3.4.0".to_owned(),
            version: Some("3.4.0".to_owned()),
            source: "pecl".to_owned(),
            zend: true,
            enabled: false,
            ini_file: Some("90-xdebug.ini".to_owned()),
            configure_args: vec!["--enable-xdebug-dev".to_owned()],
            lib_paths: Vec::new(),
        });
        let planned = planned_exts_from_manifest(&with_ext);
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].spec, "xdebug@3.4.0");
        assert!(!planned[0].enabled);
        assert_eq!(planned[0].configure_args, vec!["--enable-xdebug-dev"]);
    }

    #[test]
    fn spec_from_source_round_trips_all_variants() {
        assert_eq!(
            spec_from_source(&SourceInfo::Release {
                version: "8.4.5".to_owned(),
                url: "https://www.php.net/distributions/php-8.4.5.tar.xz".to_owned(),
                sha256: None,
            }),
            "8.4.5"
        );
        assert_eq!(
            spec_from_source(&SourceInfo::Github {
                repo: "php/php-src".to_owned(),
                reference: "master".to_owned(),
                url: "https://github.com/php/php-src/archive/master.tar.gz".to_owned(),
            }),
            "github:php/php-src@master"
        );
        assert_eq!(
            spec_from_source(&SourceInfo::Url {
                url: "https://example.invalid/php-8.4.5.tar.xz".to_owned(),
            }),
            "https://example.invalid/php-8.4.5.tar.xz"
        );
    }

    #[test]
    fn check_install_health_detects_missing_libs_and_ext_warnings() {
        use std::os::unix::fs::PermissionsExt;

        let write_exec = |path: &Path, body: &str| {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, body).unwrap();
            let mut perms = fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        };

        let tmp = tempfile::TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());

        write_exec(
            &paths.version_php_bin("healthy"),
            "#!/bin/sh\necho 'PHP 8.4.5 (cli)'\n",
        );
        write_exec(
            &paths.version_fpm_bin("healthy"),
            "#!/bin/sh\necho 'PHP 8.4.5 (fpm-fcgi)'\n",
        );
        assert_eq!(
            check_install_health(&paths, "healthy"),
            InstallHealth::Healthy
        );

        write_exec(
            &paths.version_php_bin("bad-lib"),
            "#!/bin/sh\necho 'error while loading shared libraries: libicui18n.so.75: cannot open shared object file' >&2\nexit 127\n",
        );
        let bad_lib = check_install_health(&paths, "bad-lib");
        assert!(
            matches!(
                &bad_lib,
                InstallHealth::Broken { reasons } if reasons.iter().any(|r| r.contains("libicui18n.so.75"))
            ),
            "expected missing lib reason, got: {bad_lib:?}"
        );

        write_exec(
            &paths.version_php_bin("bad-ext"),
            "#!/bin/sh\necho \"PHP Warning: PHP Startup: Unable to load dynamic library 'imagick.so'\" >&2\necho 'PHP 8.4.5 (cli)'\n",
        );
        let bad_ext = check_install_health(&paths, "bad-ext");
        assert!(
            matches!(
                &bad_ext,
                InstallHealth::Broken { reasons } if reasons.iter().any(|r| r.contains("imagick.so"))
            ),
            "expected missing ext reason, got: {bad_ext:?}"
        );

        write_exec(
            &paths.version_php_bin("bad-fpm"),
            "#!/bin/sh\necho 'PHP 8.4.5 (cli)'\n",
        );
        write_exec(
            &paths.version_fpm_bin("bad-fpm"),
            "#!/bin/sh\necho 'dyld: Library not loaded: /opt/homebrew/opt/icu4c/lib/libicui18n.75.dylib' >&2\nexit 134\n",
        );
        let bad_fpm = check_install_health(&paths, "bad-fpm");
        assert!(
            matches!(
                &bad_fpm,
                InstallHealth::Broken { reasons } if reasons.iter().any(|r| r.contains("php-fpm"))
            ),
            "expected php-fpm failure reason, got: {bad_fpm:?}"
        );
    }
}
