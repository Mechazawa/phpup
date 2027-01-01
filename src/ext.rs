use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;

use anyhow::{anyhow, Context, Result};
use console::style;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::Deserialize;

use crate::auto;
use crate::builder::extract_tarball_into;
use crate::config::{GlobalConfig, InstallManifest, InstalledExtension};
use crate::paths::PhpUpPaths;
use crate::platform::{OsKind, PlatformProbe};
use crate::releases;
use crate::semver::{Constraint, PhpVersion};
use crate::ui::{self, ProgressMode};
use crate::variants;

#[derive(Debug, Clone, Default)]
pub struct ExtInstallOptions {
    pub jobs: Option<usize>,
    pub verbose: bool,
    pub configure_args: Vec<String>,
    pub sapi: Option<String>,
    pub lib_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtSpec {
    Pecl {
        name: String,
        version: Option<String>,
    },
    Pie {
        package: String,
        constraint: Option<String>,
    },
    Github {
        repo: String,
        reference: String,
    },
    LocalPath(PathBuf),
}

impl ExtSpec {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("Extension spec cannot be empty"));
        }

        if trimmed.starts_with("./") || trimmed.starts_with("../") || trimmed.starts_with('/') {
            return Ok(Self::LocalPath(PathBuf::from(trimmed)));
        }

        if let Some(gh) = trimmed.strip_prefix("github:") {
            let (repo, reference) = match gh.split_once('@') {
                Some((r, rf)) => (r.trim(), rf.trim()),
                None => (gh.trim(), "HEAD"),
            };
            return Ok(Self::Github {
                repo: repo.to_owned(),
                reference: reference.to_owned(),
            });
        }

        if trimmed.contains('/') {
            let (pkg, constraint) = match trimmed.split_once('@') {
                Some((p, c)) => (p.trim(), Some(c.trim().to_owned())),
                None => (trimmed, None),
            };
            return Ok(Self::Pie {
                package: pkg.to_owned(),
                constraint,
            });
        }

        let (name, version) = match trimmed.split_once('@') {
            Some((n, v)) => (n.trim(), Some(v.trim().to_owned())),
            None => (trimmed, None),
        };
        let cleaned = name.strip_prefix("ext-").unwrap_or(name);
        Ok(Self::Pecl {
            name: cleaned.to_owned(),
            version,
        })
    }

    pub fn display_name(&self) -> String {
        match self {
            Self::Pecl { name, .. } => name.clone(),
            Self::Pie { package, .. } => package.split('/').nth(1).unwrap_or(package).to_owned(),
            Self::Github { repo, .. } => repo
                .split('/')
                .nth(1)
                .unwrap_or(repo)
                .trim_start_matches("php-")
                .to_owned(),
            Self::LocalPath(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("ext")
                .to_owned(),
        }
    }
}

pub fn list_loaded_modules(paths: &PhpUpPaths, version_name: &str) -> Result<BTreeSet<String>> {
    let php_bin = paths.version_php_bin(version_name);
    let mut attempt = 0;
    let out = loop {
        match Command::new(&php_bin).arg("-m").output() {
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 5 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            res => break res,
        }
    }
    .with_context(|| format!("Failed to run {} -m", php_bin.display()))?;
    if !out.status.success() {
        return Err(anyhow!(
            "{} -m failed: {}",
            php_bin.display(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let mut modules = BTreeSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('[') {
            continue;
        }
        modules.insert(t.to_ascii_lowercase());
    }
    Ok(modules)
}

pub fn list_extensions(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let loaded = list_loaded_modules(paths, version_name)?;
    let manifest_path = paths.version_manifest(version_name);
    let manifest = manifest_path
        .is_file()
        .then(|| InstallManifest::load(&manifest_path).ok())
        .flatten();

    println!(
        "{} ({})",
        style("Loaded extensions").bold(),
        style(version_name).cyan()
    );
    let mut names: Vec<_> = loaded.into_iter().collect();
    names.sort();
    for chunk in names.chunks(6) {
        println!("  {}", chunk.join(", "));
    }

    if let Some(m) = manifest {
        if !m.extensions.is_empty() {
            println!("\n{}", style("Managed external extensions").bold());
            let name_w = m
                .extensions
                .iter()
                .map(|e| e.name.len())
                .max()
                .unwrap_or(12)
                .max(12);
            let ver_w = m
                .extensions
                .iter()
                .map(|e| e.version.as_deref().unwrap_or("unknown").len())
                .max()
                .unwrap_or(12)
                .max(12);
            for ext in &m.extensions {
                let state = if ext.enabled {
                    style("enabled").green()
                } else {
                    style("disabled").yellow()
                };
                let ver = ext.version.as_deref().unwrap_or("unknown");
                let kind = if ext.zend { " (zend)" } else { "" };
                let ext_name = &ext.name;
                println!(
                    "  {ext_name:<name_w$}  {ver:<ver_w$}  [{state}] {}{kind}",
                    ext.source
                );
            }
            if m.extensions.iter().any(|e| e.source == "github") {
                println!(
                    "  {}",
                    style("(GitHub extensions stay pinned to their commit SHA on upgrade/rebuild; re-run `phpup ext install github:<owner>/<repo>` to update)")
                        .dim()
                );
            }
        }
        if !m.failed_extensions.is_empty() {
            let (primary, _) = failed_extension_retry_commands(&m.failed_extensions, version_name);
            println!(
                "\n{} {} (try: `{primary}`)",
                style("Failed during install:").yellow().bold(),
                m.failed_extensions.join(", "),
            );
        }
    }

    // Surface missing extensions for the current project directory (offline check).
    if let Ok(cwd) = std::env::current_dir() {
        if let Ok(Some(det)) = auto::detect_project(&cwd, true) {
            let (missing_bundled, missing_external) =
                auto::find_missing_extensions(paths, version_name, &det);
            let mut all_missing = missing_bundled;
            all_missing.extend(missing_external);
            if !all_missing.is_empty() {
                println!(
                    "\n{} {} ({})",
                    style("Missing for current project:").yellow().bold(),
                    all_missing.join(", "),
                    det.detected_files.join(", ")
                );
            }
        }
    }
    Ok(())
}

pub fn install_extension(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    version_name: &str,
    raw_spec: &str,
    opts: &ExtInstallOptions,
) -> Result<InstalledExtension> {
    let spec = ExtSpec::parse(raw_spec)?;
    let manifest_path = paths.version_manifest(version_name);
    let mut manifest = if manifest_path.is_file() {
        Some(InstallManifest::load(&manifest_path)?)
    } else {
        None
    };

    let target_php_ver = manifest
        .as_ref()
        .and_then(|m| PhpVersion::from_str(&m.version).ok())
        .unwrap_or_else(|| PhpVersion::new(8, 3, 0));

    // Short-circuit extensions that are permanently compiled into this PHP version.
    if let ExtSpec::Pecl { name, .. } = &spec {
        let lower = name.to_ascii_lowercase();
        if (lower == "json" && target_php_ver >= PhpVersion::new(8, 0, 0))
            || (matches!(
                lower.as_str(),
                "opcache" | "zend opcache" | "zend-opcache" | "zend_opcache"
            ) && target_php_ver >= PhpVersion::new(8, 5, 0))
        {
            eprintln!(
                "{} Extension '{lower}' is built into PHP {target_php_ver}; nothing to install.",
                style("✓").green().bold()
            );
            let installed = InstalledExtension {
                name: lower,
                spec: raw_spec.to_owned(),
                version: Some(target_php_ver.to_string()),
                source: "builtin".to_owned(),
                zend: false,
                enabled: true,
                ini_file: None,
                configure_args: Vec::new(),
                lib_paths: Vec::new(),
            };
            return Ok(installed);
        }
    }

    let work_dir = paths.tmp_dir().join(format!(
        "ext-{}-{}-{}",
        spec.display_name(),
        version_name,
        std::process::id()
    ));
    if work_dir.exists() {
        let _ = fs::remove_dir_all(&work_dir);
    }
    fs::create_dir_all(&work_dir)?;

    let log_path =
        paths
            .logs_dir()
            .join(format!("{}-ext-{}.log", version_name, spec.display_name()));
    fs::create_dir_all(paths.logs_dir())?;
    let _ = fs::File::create(&log_path);

    let client = releases::http_client()?;

    let fetched = fetch_extension_source(&client, paths, cfg, &spec, &target_php_ver, &work_dir);
    let mut fetched = match fetched {
        Ok(f) => f,
        Err(e) => {
            let _ = fs::remove_dir_all(&work_dir);
            return Err(e);
        }
    };

    let (ext_src_dir, m4_filename) = find_config_m4_dir(&fetched.src_dir).ok_or_else(|| {
        let _ = fs::remove_dir_all(&work_dir);
        anyhow!(
            "Could not locate config.m4 (or config0..9.m4) in {}",
            fetched.src_dir.display()
        )
    })?;

    // Derive true module name & zend flag from PHP_NEW_EXTENSION(...) in config*.m4.
    if let Some(meta) = parse_config_m4_metadata(&ext_src_dir.join(&m4_filename)) {
        fetched.ext_name = meta.ext_name;
        if meta.is_zend {
            fetched.zend = true;
            fetched.priority = if fetched.ext_name == "opcache" {
                10
            } else {
                90
            };
        }
    }

    // Symlink configN.m4 -> config.m4 if phpize needs it.
    if m4_filename != "config.m4" && !ext_src_dir.join("config.m4").exists() {
        let _ = std::os::unix::fs::symlink(&m4_filename, ext_src_dir.join("config.m4"));
    }

    // Build using phpize + ./configure + make + make install
    let phpize = paths.version_phpize_bin(version_name);
    let php_config = paths.version_php_config_bin(version_name);
    if !phpize.is_file() || !php_config.is_file() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err(anyhow!(
            "phpize/php-config missing for PHP '{version_name}' under {}",
            paths.version_bin_dir(version_name).display()
        ));
    }

    let probe = PlatformProbe::detect();
    let mut env_variants = BTreeSet::new();
    env_variants.insert(fetched.ext_name.to_ascii_lowercase());
    let empty_env = BTreeMap::new();
    let manifest_env = manifest.as_ref().map_or(&empty_env, |m| &m.env);
    let manifest_lib_paths = manifest
        .as_ref()
        .map_or(&[][..], |m| m.lib_paths.as_slice());
    let effective_lib_paths: Vec<PathBuf> = crate::platform::merge_lib_paths([
        opts.lib_paths.as_slice(),
        manifest_lib_paths,
        cfg.lib_paths.as_slice(),
    ])
    .iter()
    .map(|s| crate::platform::expand_lib_path(s))
    .collect();
    let env = probe.build_env_for_php(
        &target_php_ver,
        &env_variants,
        &effective_lib_paths,
        manifest_env,
        true,
    );

    let jobs = opts
        .jobs
        .or(cfg.jobs)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(2, std::num::NonZero::get))
        .max(1);

    let compile_res = (|| -> Result<()> {
        ui::run_command_with_progress(
            Command::new(&phpize).current_dir(&ext_src_dir),
            &env,
            &log_path,
            opts.verbose,
            &format!("Running phpize for {}", fetched.ext_name),
            ProgressMode::Spinner,
        )?;

        let mut cfg_args = vec![format!("--with-php-config={}", php_config.display())];
        for flag in default_ext_configure_flags(&fetched.ext_name, &probe) {
            let key = flag.split('=').next().unwrap_or(&flag);
            if !opts
                .configure_args
                .iter()
                .any(|u| u.split('=').next().unwrap_or(u) == key)
            {
                cfg_args.push(flag);
            }
        }
        cfg_args.extend(opts.configure_args.iter().cloned());
        ui::run_command_with_progress(
            Command::new("./configure")
                .args(&cfg_args)
                .current_dir(&ext_src_dir),
            &env,
            &log_path,
            opts.verbose,
            &format!("Configuring extension {}", fetched.ext_name),
            ProgressMode::Configure,
        )?;

        let make_bin = if which::which("gmake").is_ok() {
            "gmake"
        } else {
            "make"
        };
        let total_targets = ui::estimate_make_targets(&ext_src_dir);
        ui::run_make_with_progress(
            make_bin,
            &[],
            jobs,
            &ext_src_dir,
            &env,
            &log_path,
            opts.verbose,
            &format!("Compiling extension {}", fetched.ext_name),
            total_targets,
        )?;
        ui::run_command_with_progress(
            Command::new(make_bin)
                .arg("install")
                .current_dir(&ext_src_dir),
            &env,
            &log_path,
            opts.verbose,
            &format!("Installing extension {}", fetched.ext_name),
            ProgressMode::MakeInstall,
        )?;
        Ok(())
    })();

    if compile_res.is_err() && fetched.source_kind == "pecl" {
        if let Some(repo) = suggest_github_repo_for_pecl(&fetched.ext_name, Some(&ext_src_dir)) {
            eprintln!(
                "{} PECL release failed to build; try upstream git source:\n  phpup ext install github:{repo} --php {version_name}",
                style("hint:").yellow().bold()
            );
        } else {
            eprintln!(
                "{} PECL release failed to build; if upstream has a fix on git, try:\n  phpup ext install github:<owner>/<repo> --php {version_name}",
                style("hint:").yellow().bold()
            );
        }
    }

    let _ = fs::remove_dir_all(&work_dir);
    compile_res.with_context(|| format!("Failed to build extension '{}'", fetched.ext_name))?;

    // Verify shared object exists in extension_dir when php-config reports it.
    if let Some(ext_dir) = get_extension_dir(&php_config) {
        let so_path = ext_dir.join(format!("{}.so", fetched.ext_name));
        if !so_path.is_file() {
            eprintln!(
                "{} expected shared library not found at {} (continuing)",
                style("warning:").yellow().bold(),
                so_path.display()
            );
        }
    }

    // Write or update conf.d ini file, preserving any custom directives on reinstall.
    let conf_d = paths.version_conf_d(version_name);
    fs::create_dir_all(&conf_d)?;
    let directive = if fetched.zend {
        "zend_extension"
    } else {
        "extension"
    };
    let ini_filename =
        write_or_update_ext_ini(&conf_d, &fetched.ext_name, directive, fetched.priority)?;

    // Verify PHP actually loads the freshly enabled module.
    if let Ok(modules) = list_loaded_modules(paths, version_name) {
        let lower_ext = fetched.ext_name.to_ascii_lowercase();
        let present = modules.contains(&lower_ext)
            || (lower_ext == "opcache" && modules.contains("zend opcache"));
        if !present {
            eprintln!(
                "{} extension '{}' was installed, but `php -m` does not list it yet (check {})",
                style("warning:").yellow().bold(),
                fetched.ext_name,
                log_path.display()
            );
        }
    }

    let installed = InstalledExtension {
        name: fetched.ext_name.clone(),
        spec: fetched.resolved_spec.unwrap_or_else(|| raw_spec.to_owned()),
        version: fetched.version.clone(),
        source: fetched.source_kind,
        zend: fetched.zend,
        enabled: true,
        ini_file: Some(ini_filename),
        configure_args: opts.configure_args.clone(),
        lib_paths: opts.lib_paths.clone(),
    };

    if let Some(ref mut m) = manifest {
        m.upsert_extension(installed.clone());
        m.save(&manifest_path)?;
    }

    eprintln!(
        "{} Enabled extension {} ({})",
        style("✓").green().bold(),
        installed.name,
        installed.ini_file.as_deref().unwrap_or("")
    );
    Ok(installed)
}

pub fn uninstall_extension(paths: &PhpUpPaths, version_name: &str, name: &str) -> Result<()> {
    let conf_d = paths.version_conf_d(version_name);
    let mut removed_any = false;
    if conf_d.is_dir() {
        for entry in fs::read_dir(&conf_d)? {
            let entry = entry?;
            let fname = entry.file_name().to_string_lossy().into_owned();
            if matches_ext_ini(&fname, name) {
                fs::remove_file(entry.path())?;
                removed_any = true;
            }
        }
    }

    // Also remove the compiled shared object (<extension_dir>/<name>.so) when present.
    let php_config = paths.version_php_config_bin(version_name);
    if php_config.is_file() {
        if let Some(ext_dir) = get_extension_dir(&php_config) {
            let so_path = ext_dir.join(format!("{}.so", name.to_ascii_lowercase()));
            if so_path.is_file() {
                let _ = fs::remove_file(&so_path);
                removed_any = true;
            }
        }
    }

    let manifest_path = paths.version_manifest(version_name);
    if manifest_path.is_file() {
        let mut manifest = InstallManifest::load(&manifest_path)?;
        if manifest.remove_extension(name) {
            manifest.save(&manifest_path)?;
            removed_any = true;
        }
    }

    if removed_any {
        println!("Uninstalled extension '{name}' from PHP {version_name}.");
        Ok(())
    } else {
        Err(anyhow!(
            "Extension '{name}' is not managed on PHP {version_name}."
        ))
    }
}

pub fn set_extension_enabled(
    paths: &PhpUpPaths,
    version_name: &str,
    name: &str,
    enable: bool,
) -> Result<()> {
    let conf_d = paths.version_conf_d(version_name);
    let mut toggled = false;
    if conf_d.is_dir() {
        for entry in fs::read_dir(&conf_d)? {
            let entry = entry?;
            let fname = entry.file_name().to_string_lossy().into_owned();
            if !matches_ext_ini(&fname, name) {
                continue;
            }
            let path = entry.path();
            if enable && fname.ends_with(".ini.disabled") {
                let target = path.with_file_name(fname.trim_end_matches(".disabled"));
                fs::rename(&path, &target)?;
                toggled = true;
            } else if !enable
                && Path::new(&fname)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("ini"))
            {
                let target = path.with_file_name(format!("{fname}.disabled"));
                fs::rename(&path, &target)?;
                toggled = true;
            } else if (enable
                && Path::new(&fname)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("ini")))
                || (!enable && fname.ends_with(".ini.disabled"))
            {
                toggled = true;
            }
        }
    }

    if !toggled {
        if let Ok(loaded) = list_loaded_modules(paths, version_name) {
            if loaded.contains(&name.to_ascii_lowercase()) {
                return if enable {
                    Err(anyhow!(
                        "Extension '{name}' is compiled into PHP {version_name} and is already enabled."
                    ))
                } else {
                    Err(anyhow!(
                        "Extension '{name}' is compiled into PHP {version_name} and cannot be disabled."
                    ))
                };
            }
        }
        return Err(anyhow!(
            "No ini file found for extension '{name}' in {}",
            conf_d.display()
        ));
    }

    let manifest_path = paths.version_manifest(version_name);
    if manifest_path.is_file() {
        let mut manifest = InstallManifest::load(&manifest_path)?;
        if let Some(ext) = manifest
            .extensions
            .iter_mut()
            .find(|e| e.name.eq_ignore_ascii_case(name))
        {
            ext.enabled = enable;
            manifest.save(&manifest_path)?;
        }
    }

    let state_word = if enable { "Enabled" } else { "Disabled" };
    println!("{state_word} extension '{name}' on PHP {version_name}.");
    Ok(())
}

pub fn matches_ext_ini(filename: &str, ext_name: &str) -> bool {
    let stripped = filename
        .trim_end_matches(".disabled")
        .trim_end_matches(".ini");
    let lower_ext = ext_name.to_ascii_lowercase();
    let base = stripped
        .split_once('-')
        .filter(|(prefix, _)| prefix.chars().all(|c| c.is_ascii_digit()))
        .map_or(stripped, |(_, rest)| rest);
    base.eq_ignore_ascii_case(&lower_ext)
}

struct FetchedExtension {
    ext_name: String,
    version: Option<String>,
    resolved_spec: Option<String>,
    source_kind: String,
    zend: bool,
    priority: u8,
    src_dir: PathBuf,
}

fn fetch_extension_source(
    client: &reqwest::blocking::Client,
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    spec: &ExtSpec,
    target_php: &PhpVersion,
    work_dir: &Path,
) -> Result<FetchedExtension> {
    match spec {
        ExtSpec::LocalPath(p) => {
            if !p.is_dir() {
                return Err(anyhow!(
                    "Local extension directory {} does not exist",
                    p.display()
                ));
            }
            let ext_name = spec.display_name().to_ascii_lowercase();
            Ok(FetchedExtension {
                ext_name,
                version: None,
                resolved_spec: None,
                source_kind: "local".to_owned(),
                zend: false,
                priority: 20,
                src_dir: p.clone(),
            })
        }
        ExtSpec::Github { repo, reference } => {
            let url = format!("https://github.com/{repo}/archive/{reference}.tar.gz");
            let archive = work_dir.join("ext-github.tar.gz");
            releases::download_file(client, &url, &archive, None, repo)?;
            let resolved_sha = extract_github_tarball_commit_sha(&archive)
                .or_else(|| resolve_github_commit_sha_api(client, repo, reference));
            let src_dir = extract_tarball_into(&archive, &work_dir.join("src"))?;
            let ext_name = spec.display_name().to_ascii_lowercase();
            let zend = ext_name == "xdebug" || ext_name == "ddtrace";
            let (version, resolved_spec) = match resolved_sha {
                Some(sha) => (
                    Some(format_github_ext_version(reference, &sha)),
                    Some(format!("github:{repo}@{sha}")),
                ),
                None => (Some(reference.clone()), None),
            };
            Ok(FetchedExtension {
                ext_name,
                version,
                resolved_spec,
                source_kind: "github".to_owned(),
                zend,
                priority: if zend { 90 } else { 20 },
                src_dir,
            })
        }
        ExtSpec::Pie {
            package,
            constraint,
        } => fetch_pie_extension(client, package, constraint.as_deref(), target_php, work_dir),
        ExtSpec::Pecl { name, version } => {
            // If it's a bundled PHP core extension and no version is requested, extract only ext/<name>.
            if version.is_none() && variants::is_bundled_core_ext(name) {
                return fetch_bundled_extension(client, paths, cfg, target_php, name, work_dir);
            }
            fetch_pecl_extension(client, name, version.as_deref(), work_dir)
        }
    }
}

fn fetch_bundled_extension(
    client: &reqwest::blocking::Client,
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    target_php: &PhpVersion,
    name: &str,
    work_dir: &Path,
) -> Result<FetchedExtension> {
    let resolved = releases::resolve_install_spec(&target_php.to_string(), paths, cfg, false)?;
    let (url, sha256) = match resolved.source {
        crate::config::SourceInfo::Release { url, sha256, .. } => (url, sha256),
        crate::config::SourceInfo::Github { url, .. } | crate::config::SourceInfo::Url { url } => {
            (url, None)
        }
    };
    let tarball = paths.distfiles_dir().join(&resolved.filename);
    releases::download_file(
        client,
        &url,
        &tarball,
        sha256.as_deref(),
        &resolved.filename,
    )?;

    let extract_root = work_dir.join("bundled");
    fs::create_dir_all(&extract_root)?;
    let ext_member = format!("php-{target_php}/ext/{name}");
    let out = Command::new("tar")
        .arg("-xf")
        .arg(&tarball)
        .arg("-C")
        .arg(&extract_root)
        .arg(&ext_member)
        .output()
        .context("Failed to execute tar for bundled extension")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!(
            "Could not extract bundled extension '{name}' from {}: {}",
            tarball.display(),
            stderr.trim()
        ));
    }

    let src_dir = extract_root.join(&ext_member);
    if !src_dir.is_dir() {
        return Err(anyhow!(
            "Bundled extension directory '{}' was not found after extraction",
            src_dir.display()
        ));
    }
    if !cfg.keep_distfiles && cfg.auto_clean {
        let _ = fs::remove_file(&tarball);
    }

    let is_opcache = name.eq_ignore_ascii_case("opcache");
    Ok(FetchedExtension {
        ext_name: name.to_ascii_lowercase(),
        version: Some(target_php.to_string()),
        resolved_spec: None,
        source_kind: "bundled".to_owned(),
        zend: is_opcache,
        priority: if is_opcache { 10 } else { 20 },
        src_dir,
    })
}

fn fetch_pecl_extension(
    client: &reqwest::blocking::Client,
    name: &str,
    requested_version: Option<&str>,
    work_dir: &Path,
) -> Result<FetchedExtension> {
    let lower = name.to_ascii_lowercase();
    let version = match requested_version {
        Some(v) if !matches!(v, "stable" | "latest") => v.to_owned(),
        _ => {
            let stable_url = format!("https://pecl.php.net/rest/r/{lower}/stable.txt");
            let resp = client.get(&stable_url).send()?;
            if resp.status().is_success() {
                resp.text()?.trim().to_owned()
            } else {
                let latest_url = format!("https://pecl.php.net/rest/r/{lower}/latest.txt");
                let latest_resp = client.get(&latest_url).send()?;
                if !latest_resp.status().is_success() {
                    return Err(anyhow!(
                        "PECL extension '{name}' not found (HTTP {} at {stable_url})",
                        resp.status()
                    ));
                }
                let ver = latest_resp.text()?.trim().to_owned();
                eprintln!(
                    "{} No stable PECL release for '{name}'; using latest release {ver}",
                    style("note:").yellow().bold()
                );
                ver
            }
        }
    };

    let release_xml_url = format!("https://pecl.php.net/rest/r/{lower}/{version}.xml");
    let xml_resp = client.get(&release_xml_url).send()?;
    if !xml_resp.status().is_success() {
        return Err(anyhow!(
            "PECL release metadata missing for {name}@{version} (HTTP {})",
            xml_resp.status()
        ));
    }
    let xml_text = xml_resp.text()?;
    let download_base = extract_xml_tag(&xml_text, "g")
        .ok_or_else(|| anyhow!("Missing <g> download URL in PECL metadata for {name}@{version}"))?;
    let tgz_url = if Path::new(&download_base)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tgz"))
    {
        download_base
    } else {
        format!("{download_base}.tgz")
    };

    let archive = work_dir.join(format!("{lower}-{version}.tgz"));
    releases::download_file(
        client,
        &tgz_url,
        &archive,
        None,
        &format!("{name}@{version}"),
    )?;

    let extract_root = work_dir.join("src");
    let src_dir = extract_tarball_into(&archive, &extract_root)?;

    let pkg_xml = if src_dir.join("package.xml").is_file() {
        fs::read_to_string(src_dir.join("package.xml")).ok()
    } else if extract_root.join("package.xml").is_file() {
        fs::read_to_string(extract_root.join("package.xml")).ok()
    } else {
        None
    };

    let zend = pkg_xml
        .as_deref()
        .is_some_and(|x| x.contains("<zendextsrcrelease") || x.contains("<zendextbinrelease"))
        || lower == "xdebug";
    let ext_name = pkg_xml
        .as_deref()
        .and_then(|x| extract_xml_tag(x, "providesextension"))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or(lower);

    Ok(FetchedExtension {
        ext_name,
        version: Some(version),
        resolved_spec: None,
        source_kind: "pecl".to_owned(),
        zend,
        priority: if zend { 90 } else { 20 },
        src_dir,
    })
}

#[derive(Debug, Deserialize)]
struct PackagistResponse {
    packages: std::collections::HashMap<String, Vec<serde_json::Value>>,
}

/// Expand Composer/Packagist v2 minified package metadata (`MetadataMinifier::expand`).
/// Each entry inherits missing fields from the previous entry; `"__unset"` removes a field.
pub fn expand_packagist_minified_releases(raw: &[serde_json::Value]) -> Vec<serde_json::Value> {
    let mut expanded = Vec::with_capacity(raw.len());
    let mut state = serde_json::Map::new();
    for item in raw {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if state.is_empty() {
            state.clone_from(obj);
        } else {
            for (k, v) in obj {
                if v.as_str() == Some("__unset") {
                    state.remove(k);
                } else {
                    state.insert(k.clone(), v.clone());
                }
            }
        }
        expanded.push(serde_json::Value::Object(state.clone()));
    }
    expanded
}

/// Write or update an extension's `.ini` file inside `conf_d`, preserving any custom user
/// directives when reinstalling/upgrading an extension.
pub fn write_or_update_ext_ini(
    conf_d: &Path,
    ext_name: &str,
    directive: &str,
    priority: u8,
) -> Result<String> {
    let expected_line = format!("{directive}={ext_name}.so");
    if let Ok(entries) = fs::read_dir(conf_d) {
        for entry in entries.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            if !matches_ext_ini(&fname, ext_name) {
                continue;
            }
            let src_path = entry.path();
            let active_name = fname.trim_end_matches(".disabled").to_owned();
            let dest_path = conf_d.join(&active_name);
            let raw = fs::read_to_string(&src_path).unwrap_or_default();
            let mut replaced = false;
            let mut lines: Vec<String> = raw
                .lines()
                .map(|line| {
                    let trimmed = line.trim_start();
                    if (trimmed.starts_with("extension=")
                        || trimmed.starts_with("extension ")
                        || trimmed.starts_with("zend_extension=")
                        || trimmed.starts_with("zend_extension "))
                        && !trimmed.starts_with(';')
                    {
                        replaced = true;
                        expected_line.clone()
                    } else {
                        line.to_owned()
                    }
                })
                .collect();
            if !replaced {
                lines.insert(0, expected_line.clone());
            }
            let mut content = lines.join("\n");
            content.push('\n');
            fs::write(&dest_path, content)?;
            if src_path != dest_path {
                let _ = fs::remove_file(&src_path);
            }
            return Ok(active_name);
        }
    }

    let ini_filename = format!("{priority:02}-{ext_name}.ini");
    let ini_path = conf_d.join(&ini_filename);
    fs::write(&ini_path, format!("{expected_line}\n"))?;
    Ok(ini_filename)
}

#[derive(Debug, Deserialize)]
struct PackagistRelease {
    #[serde(default)]
    version: String,
    #[serde(default, rename = "type")]
    pkg_type: String,
    #[serde(default)]
    dist: Option<PackagistDist>,
    #[serde(default)]
    require: Option<std::collections::HashMap<String, String>>,
    #[serde(default, rename = "php-ext")]
    php_ext: Option<PackagistPhpExt>,
}

#[derive(Debug, Deserialize)]
struct PackagistDist {
    url: String,
}

#[derive(Debug, Deserialize)]
struct PackagistPhpExt {
    #[serde(default, rename = "extension-name")]
    extension_name: Option<String>,
    #[serde(default)]
    priority: Option<u8>,
}

fn fetch_pie_extension(
    client: &reqwest::blocking::Client,
    package: &str,
    user_constraint: Option<&str>,
    target_php: &PhpVersion,
    work_dir: &Path,
) -> Result<FetchedExtension> {
    let url = format!("https://repo.packagist.org/p2/{package}.json");
    let resp = client.get(&url).send()?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "PIE package '{package}' not found on Packagist (HTTP {})",
            resp.status()
        ));
    }
    let body: PackagistResponse = resp.json()?;
    let raw_releases = body
        .packages
        .get(package)
        .ok_or_else(|| anyhow!("Packagist response missing entry for '{package}'"))?;
    let releases: Vec<PackagistRelease> = expand_packagist_minified_releases(raw_releases)
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();

    let req_constraint = match user_constraint {
        Some(c) => Some(Constraint::parse(c)?),
        None => None,
    };

    // Pick newest stable release matching target PHP (and optional user constraint).
    let mut candidates: Vec<(PhpVersion, &PackagistRelease)> = Vec::new();
    for rel in &releases {
        if rel.pkg_type != "php-ext" && rel.pkg_type != "php-ext-zend" {
            continue;
        }
        let Ok(ver) = PhpVersion::from_str(&rel.version) else {
            continue;
        };
        if ver.is_prerelease() && user_constraint.is_none() {
            continue;
        }
        if let Some(ref c) = req_constraint {
            if !c.matches(&ver) {
                continue;
            }
        }
        if let Some(php_req) = rel.require.as_ref().and_then(|r| r.get("php")) {
            if let Ok(c) = Constraint::parse(php_req) {
                if !c.matches(target_php) {
                    continue;
                }
            }
        }
        candidates.push((ver, rel));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    let (chosen_ver, chosen) = candidates.into_iter().next().ok_or_else(|| {
        anyhow!("No compatible PIE release of '{package}' found for PHP {target_php}")
    })?;

    let dist_url = chosen
        .dist
        .as_ref()
        .ok_or_else(|| anyhow!("PIE package '{package}' {chosen_ver} has no dist archive URL"))?
        .url
        .clone();

    let zip_path = work_dir.join("pie.zip");
    releases::download_file(
        client,
        &dist_url,
        &zip_path,
        None,
        &format!("{package}@{chosen_ver}"),
    )?;
    let src_dir = extract_zip_into(&zip_path, &work_dir.join("src"))?;

    let zend = chosen.pkg_type == "php-ext-zend";
    let ext_name = chosen
        .php_ext
        .as_ref()
        .and_then(|p| p.extension_name.clone())
        .unwrap_or_else(|| package.split('/').nth(1).unwrap_or(package).to_owned())
        .to_ascii_lowercase();
    let priority = chosen
        .php_ext
        .as_ref()
        .and_then(|p| p.priority)
        .unwrap_or(if zend { 90 } else { 20 });

    Ok(FetchedExtension {
        ext_name,
        version: Some(chosen_ver.to_string()),
        resolved_spec: None,
        source_kind: "pie".to_owned(),
        zend,
        priority,
        src_dir,
    })
}

fn extract_zip_into(zip_path: &Path, dest: &Path) -> Result<PathBuf> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    fs::create_dir_all(dest)?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        let out_path = dest.join(enclosed);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }

    let mut dirs = Vec::new();
    for entry in fs::read_dir(dest)? {
        let entry = entry?;
        if entry.path().is_dir() {
            dirs.push(entry.path());
        }
    }
    if dirs.len() == 1 {
        Ok(dirs.remove(0))
    } else {
        Ok(dest.to_path_buf())
    }
}

fn get_extension_dir(php_config: &Path) -> Option<PathBuf> {
    let out = Command::new(php_config)
        .arg("--extension-dir")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

fn default_ext_configure_flags(ext_name: &str, probe: &PlatformProbe) -> Vec<String> {
    if probe.os != OsKind::MacOs {
        return Vec::new();
    }
    let mut flags = Vec::new();
    match ext_name.to_ascii_lowercase().as_str() {
        "imagick" => {
            if let Some(p) = probe.brew_formula_prefix("imagemagick") {
                flags.push(format!("--with-imagick={}", p.display()));
            }
        }
        "yaml" => {
            if let Some(p) = probe.brew_formula_prefix("libyaml") {
                flags.push(format!("--with-yaml={}", p.display()));
            }
        }
        "amqp" => {
            if let Some(p) = probe.brew_formula_prefix("librabbitmq") {
                flags.push(format!("--with-librabbitmq-dir={}", p.display()));
            }
        }
        "bz2" => {
            if let Some(p) = probe.brew_formula_prefix("bzip2") {
                flags.push(format!("--with-bz2={}", p.display()));
            }
        }
        "gmp" => {
            if let Some(p) = probe.brew_formula_prefix("gmp") {
                flags.push(format!("--with-gmp={}", p.display()));
            }
        }
        "gettext" => {
            if let Some(p) = probe.brew_formula_prefix("gettext") {
                flags.push(format!("--with-gettext={}", p.display()));
            }
        }
        "iconv" => {
            if let Some(p) = probe.brew_formula_prefix("libiconv") {
                flags.push(format!("--with-iconv={}", p.display()));
            }
        }
        "ldap" => {
            if let Some(p) = probe.brew_formula_prefix("openldap") {
                flags.push(format!("--with-ldap={}", p.display()));
            }
        }
        "pgsql" => {
            if let Some(p) = probe.brew_formula_prefix("libpq") {
                flags.push(format!("--with-pgsql={}", p.display()));
            }
        }
        "pdo_pgsql" => {
            if let Some(p) = probe.brew_formula_prefix("libpq") {
                flags.push(format!("--with-pdo-pgsql={}", p.display()));
            }
        }
        "memcached" => {
            if let Some(p) = probe.brew_formula_prefix("libmemcached") {
                flags.push(format!("--with-libmemcached-dir={}", p.display()));
            }
        }
        "rdkafka" => {
            if let Some(p) = probe.brew_formula_prefix("librdkafka") {
                flags.push(format!("--with-rdkafka={}", p.display()));
            }
        }
        _ => {}
    }
    flags
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M4Metadata {
    pub ext_name: String,
    pub is_zend: bool,
}

pub fn parse_config_m4_metadata(m4_path: &Path) -> Option<M4Metadata> {
    let raw = fs::read_to_string(m4_path).ok()?;
    parse_config_m4_text(&raw)
}

pub fn parse_config_m4_text(raw: &str) -> Option<M4Metadata> {
    // Strip `dnl` and `#` comment lines before scanning for PHP_NEW_EXTENSION(...)
    let cleaned: String = raw
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !t.starts_with("dnl") && !t.starts_with('#')
        })
        .collect::<Vec<_>>()
        .join("\n");
    let start = cleaned.find("PHP_NEW_EXTENSION(")?;
    let rest = &cleaned[start + "PHP_NEW_EXTENSION(".len()..];
    // Balanced parenthesis scan so nested subshells/macros do not truncate args early.
    let mut depth = 1usize;
    let mut end = None;
    for (idx, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let call_args: Vec<&str> = rest[..end?].split(',').collect();
    let raw_name = call_args
        .first()?
        .trim()
        .trim_matches(['[', ']', ' ', '\t', '\n', '\r']);
    if raw_name.is_empty()
        || !raw_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let is_zend = call_args
        .get(6)
        .is_some_and(|arg| arg.to_ascii_lowercase().contains("yes"));
    Some(M4Metadata {
        ext_name: raw_name.to_ascii_lowercase(),
        is_zend,
    })
}

fn find_config_m4_dir(root: &Path) -> Option<(PathBuf, String)> {
    if root.join("config.m4").is_file() {
        return Some((root.to_path_buf(), "config.m4".to_owned()));
    }
    for i in 0..10 {
        let name = format!("config{i}.m4");
        if root.join(&name).is_file() {
            return Some((root.to_path_buf(), name));
        }
    }
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(found) = find_config_m4_dir(&p) {
                return Some(found);
            }
        }
    }
    None
}

pub fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let mut reader = Reader::from_str(xml);
    let mut in_target = false;
    let mut buf = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.name().as_ref() == tag => {
                in_target = true;
                buf.clear();
            }
            Ok(Event::Text(e)) if in_target => {
                buf.push_str(&e.xml10_content());
            }
            Ok(Event::CData(e)) if in_target => {
                buf.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(e)) if in_target => {
                if let Ok(Some(ch)) = e.resolve_char_ref() {
                    buf.push(ch);
                } else {
                    match e.xml10_content().as_ref() {
                        "amp" => buf.push('&'),
                        "lt" => buf.push('<'),
                        "gt" => buf.push('>'),
                        "quot" => buf.push('"'),
                        "apos" => buf.push('\''),
                        other => {
                            buf.push('&');
                            buf.push_str(other);
                            buf.push(';');
                        }
                    }
                }
            }
            Ok(Event::End(e)) if e.name().as_ref() == tag => {
                if in_target {
                    let trimmed = buf.trim();
                    return (!trimmed.is_empty()).then(|| trimmed.to_owned());
                }
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

fn extract_tar_pax_commit_sha(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 1024 || bytes[156] != b'g' {
        return None;
    }
    let payload = std::str::from_utf8(&bytes[512..1024]).ok()?;
    let idx = payload.find("comment=")?;
    let rest = &payload[idx + "comment=".len()..];
    let candidate = rest.split(['\n', '\0']).next().unwrap_or("").trim();
    if candidate.len() == 40 && candidate.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(candidate.to_ascii_lowercase())
    } else {
        None
    }
}

fn extract_github_tarball_commit_sha(archive: &Path) -> Option<String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut child = Command::new("gzip")
        .arg("-dc")
        .arg(archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut buf = [0u8; 2048];
    let mut total = 0usize;
    if let Some(mut stdout) = child.stdout.take() {
        while total < buf.len() {
            match stdout.read(&mut buf[total..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    extract_tar_pax_commit_sha(&buf[..total])
}

fn resolve_github_commit_sha_api(
    client: &reqwest::blocking::Client,
    repo: &str,
    reference: &str,
) -> Option<String> {
    let url = format!("https://api.github.com/repos/{repo}/commits/{reference}");
    let mut req = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/vnd.github.sha");
    if let Ok(tok) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN")) {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            req = req.bearer_auth(trimmed);
        }
    }
    let resp = req.send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().ok()?;
    let sha = text.trim();
    if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(sha.to_ascii_lowercase())
    } else {
        None
    }
}

fn format_github_ext_version(reference: &str, sha: &str) -> String {
    let short = &sha[..12.min(sha.len())];
    if reference.eq_ignore_ascii_case("HEAD") || sha.starts_with(&reference.to_ascii_lowercase()) {
        short.to_owned()
    } else {
        format!("{reference}@{short}")
    }
}

fn known_pecl_github_repo(ext_name: &str) -> Option<&'static str> {
    match ext_name.to_ascii_lowercase().as_str() {
        "imagick" => Some("Imagick/imagick"),
        "redis" => Some("phpredis/phpredis"),
        "xdebug" => Some("xdebug/xdebug"),
        "apcu" => Some("krakjoe/apcu"),
        "memcached" => Some("php-memcached-dev/php-memcached"),
        "mongodb" => Some("mongodb/mongo-php-driver"),
        "igbinary" => Some("igbinary/igbinary"),
        "msgpack" => Some("msgpack/msgpack-php"),
        "yaml" => Some("php/pecl-file_formats-yaml"),
        "amqp" => Some("php-amqp/php-amqp"),
        "pcov" => Some("krakjoe/pcov"),
        "swoole" => Some("swoole/swoole-src"),
        "openswoole" => Some("openswoole/ext-openswoole"),
        "rdkafka" => Some("arnaud-lb/php-rdkafka"),
        "ast" => Some("nikic/php-ast"),
        "ds" => Some("php-ds/ext-ds"),
        "uv" => Some("amphp/ext-uv"),
        "ssh2" => Some("php/pecl-networking-ssh2"),
        "mailparse" => Some("php/pecl-mail-mailparse"),
        "excimer" => Some("wikimedia/php-excimer"),
        "opentelemetry" => Some("open-telemetry/opentelemetry-php-instrumentation"),
        "zstd" => Some("kjdev/php-ext-zstd"),
        "lz4" => Some("kjdev/php-ext-lz4"),
        "brotli" => Some("kjdev/php-ext-brotli"),
        "vips" => Some("libvips/php-vips-ext"),
        "oauth" => Some("php/pecl-web_services-oauth"),
        "gnupg" => Some("php-gnupg/php-gnupg"),
        "maxminddb" => Some("maxmind/MaxMind-DB-Reader-php"),
        "uuid" => Some("php/pecl-networking-uuid"),
        "inotify" => Some("arnaud-lb/php-inotify"),
        "ev" => Some("osmanov/pecl-ev"),
        "event" => Some("osmanov/pecl-event"),
        "decimal" => Some("php-decimal/ext-decimal"),
        "xlswriter" => Some("viest/php-ext-xlswriter"),
        "protobuf" => Some("protocolbuffers/protobuf"),
        "grpc" => Some("grpc/grpc"),
        "sqlsrv" | "pdo_sqlsrv" => Some("microsoft/msphpsql"),
        _ => None,
    }
}

fn is_valid_github_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn extract_github_repo_from_text(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(idx) = rest.find("github.com/") {
        let before = &rest[..idx];
        let after_host = &rest[idx + "github.com/".len()..];
        rest = after_host;
        if !(before.ends_with("https://") || before.ends_with("http://")) {
            continue;
        }
        let mut parts = after_host.split('/');
        let Some(owner) = parts.next() else {
            continue;
        };
        let Some(raw_repo) = parts.next() else {
            continue;
        };
        let repo = raw_repo
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '_' | '-'))
            .next()
            .unwrap_or("")
            .trim_end_matches(".git")
            .trim_end_matches(['.', ',', ';', ')', '>', '"', '\'']);
        if is_valid_github_segment(owner) && is_valid_github_segment(repo) {
            return Some(format!("{owner}/{repo}"));
        }
    }
    None
}

pub fn suggest_github_repo_for_pecl(ext_name: &str, src_dir: Option<&Path>) -> Option<String> {
    if let Some(known) = known_pecl_github_repo(ext_name) {
        return Some(known.to_owned());
    }
    let dir = src_dir?;
    for candidate in [
        Some(dir.join("composer.json")),
        Some(dir.join("package.xml")),
        dir.parent().map(|p| p.join("package.xml")),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(content) = fs::read_to_string(&candidate) {
            if let Some(repo) = extract_github_repo_from_text(&content) {
                return Some(repo);
            }
        }
    }
    None
}

pub fn failed_extension_retry_commands(
    failed_specs: &[String],
    version_name: &str,
) -> (String, Option<String>) {
    let mut upgraded_any = false;
    let upgraded_tokens: Vec<String> = failed_specs
        .iter()
        .map(|spec| {
            if let Ok(ExtSpec::Pecl { name, .. }) = ExtSpec::parse(spec) {
                if let Some(repo) = suggest_github_repo_for_pecl(&name, None) {
                    upgraded_any = true;
                    return format!("github:{repo}");
                }
            }
            spec.clone()
        })
        .collect();
    let primary = format!(
        "phpup ext install {} --php {version_name}",
        upgraded_tokens.join(" ")
    );
    let fallback = upgraded_any.then(|| {
        format!(
            "phpup ext install {} --php {version_name}",
            failed_specs.join(" ")
        )
    });
    (primary, fallback)
}

pub fn pecl_failure_hint(
    raw_spec: &str,
    version_name: &str,
    src_dir: Option<&Path>,
) -> Option<String> {
    let ExtSpec::Pecl { name, .. } = ExtSpec::parse(raw_spec).ok()? else {
        return None;
    };
    let repo = suggest_github_repo_for_pecl(&name, src_dir)?;
    Some(format!(
        "phpup ext install github:{repo} --php {version_name}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extension_specs() {
        assert_eq!(
            ExtSpec::parse("redis").unwrap(),
            ExtSpec::Pecl {
                name: "redis".to_owned(),
                version: None
            }
        );
        assert_eq!(
            ExtSpec::parse("xdebug@3.4.0").unwrap(),
            ExtSpec::Pecl {
                name: "xdebug".to_owned(),
                version: Some("3.4.0".to_owned())
            }
        );
        assert_eq!(
            ExtSpec::parse("xdebug/xdebug@^3.4").unwrap(),
            ExtSpec::Pie {
                package: "xdebug/xdebug".to_owned(),
                constraint: Some("^3.4".to_owned())
            }
        );
        assert_eq!(
            ExtSpec::parse("github:phpredis/phpredis@6.1.0").unwrap(),
            ExtSpec::Github {
                repo: "phpredis/phpredis".to_owned(),
                reference: "6.1.0".to_owned()
            }
        );
    }

    #[test]
    fn matches_ini_filenames() {
        assert!(matches_ext_ini("20-redis.ini", "redis"));
        assert!(matches_ext_ini("90-xdebug.ini.disabled", "xdebug"));
        assert!(matches_ext_ini("imagick.ini", "imagick"));
        assert!(!matches_ext_ini("20-redis.ini", "apcu"));
    }

    #[test]
    fn extracts_pecl_xml_tags() {
        let xml = r"<r><p>redis</p><g>https://pecl.php.net/get/redis-6.4.0?a=1&amp;b=2</g></r>";
        assert_eq!(
            extract_xml_tag(xml, "g").as_deref(),
            Some("https://pecl.php.net/get/redis-6.4.0?a=1&b=2")
        );
    }

    #[test]
    fn parses_config_m4_extension_name_and_zend_flag() {
        let redis_m4 =
            "dnl comment\nPHP_NEW_EXTENSION(redis, redis.c redis_commands.c, $ext_shared)\n";
        assert_eq!(
            parse_config_m4_text(redis_m4),
            Some(M4Metadata {
                ext_name: "redis".to_owned(),
                is_zend: false
            })
        );

        let xdebug_m4 = "PHP_NEW_EXTENSION([xdebug], [xdebug.c], $ext_shared,, -DZEND_ENABLE_STATIC_TSRMLS_CACHE=1,, yes)\n";
        assert_eq!(
            parse_config_m4_text(xdebug_m4),
            Some(M4Metadata {
                ext_name: "xdebug".to_owned(),
                is_zend: true
            })
        );
    }

    #[test]
    fn finds_numbered_config_m4_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let nested = tmp.path().join("sub");
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            nested.join("config9.m4"),
            "PHP_NEW_EXTENSION(foo, foo.c, $ext_shared)\n",
        )
        .unwrap();
        let (dir, fname) = find_config_m4_dir(tmp.path()).unwrap();
        assert_eq!(dir, nested);
        assert_eq!(fname, "config9.m4");
    }

    #[test]
    fn expands_packagist_minified_metadata() {
        let raw = vec![
            serde_json::json!({
                "name": "xdebug/xdebug",
                "version": "3.4.0",
                "type": "php-ext-zend",
                "require": { "php": ">=8.0" },
                "dist": { "url": "https://example.invalid/3.4.0.zip" }
            }),
            serde_json::json!({
                "version": "3.3.2",
                "require": "__unset",
                "dist": { "url": "https://example.invalid/3.3.2.zip" }
            }),
        ];
        let expanded = expand_packagist_minified_releases(&raw);
        assert_eq!(expanded.len(), 2);
        let second: PackagistRelease = serde_json::from_value(expanded[1].clone()).unwrap();
        assert_eq!(second.version, "3.3.2");
        assert_eq!(second.pkg_type, "php-ext-zend");
        assert!(second.require.is_none());
        assert_eq!(
            second.dist.unwrap().url,
            "https://example.invalid/3.3.2.zip"
        );
    }

    #[test]
    fn preserves_custom_ini_directives_and_strips_ext_prefix() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ini_path = tmp.path().join("90-xdebug.ini.disabled");
        fs::write(
            &ini_path,
            "zend_extension=xdebug.so\nxdebug.mode=debug\nxdebug.start_with_request=yes\n",
        )
        .unwrap();

        let written = write_or_update_ext_ini(tmp.path(), "xdebug", "zend_extension", 90).unwrap();
        assert_eq!(written, "90-xdebug.ini");
        assert!(!ini_path.exists());
        let body = fs::read_to_string(tmp.path().join(&written)).unwrap();
        assert!(body.contains("zend_extension=xdebug.so"));
        assert!(body.contains("xdebug.mode=debug"));
        assert!(body.contains("xdebug.start_with_request=yes"));

        assert_eq!(
            ExtSpec::parse("ext-redis@6.1.0").unwrap(),
            ExtSpec::Pecl {
                name: "redis".to_owned(),
                version: Some("6.1.0".to_owned())
            }
        );

        let nested_m4 =
            "# comment\nPHP_NEW_EXTENSION(foo, foo.c $(echo bar.c), $ext_shared,, -DFOO=1,, yes)\n";
        assert_eq!(
            parse_config_m4_text(nested_m4),
            Some(M4Metadata {
                ext_name: "foo".to_owned(),
                is_zend: true
            })
        );
    }

    #[test]
    fn suggests_github_repo_and_hint_for_pecl_extensions() {
        assert_eq!(known_pecl_github_repo("imagick"), Some("Imagick/imagick"));
        assert_eq!(known_pecl_github_repo("REDIS"), Some("phpredis/phpredis"));
        assert_eq!(known_pecl_github_repo("nonexistent_ext"), None);

        assert_eq!(
            extract_github_repo_from_text(
                r#"{"homepage": "https://github.com/example-org/php-foo.git"}"#
            )
            .as_deref(),
            Some("example-org/php-foo")
        );
        assert_eq!(
            extract_github_repo_from_text(
                r"<notes>Source: http://github.com/acme/bar-ext/issues</notes>"
            )
            .as_deref(),
            Some("acme/bar-ext")
        );
        assert_eq!(
            extract_github_repo_from_text("see github.com/ignored/no-scheme"),
            None
        );

        let tmp = tempfile::TempDir::new().unwrap();
        fs::write(
            tmp.path().join("package.xml"),
            "<package><notes>https://github.com/myorg/my-ext</notes></package>",
        )
        .unwrap();
        assert_eq!(
            suggest_github_repo_for_pecl("custom_ext", Some(tmp.path())).as_deref(),
            Some("myorg/my-ext")
        );

        assert_eq!(
            pecl_failure_hint("imagick", "8.6.1", None).as_deref(),
            Some("phpup ext install github:Imagick/imagick --php 8.6.1")
        );
        assert_eq!(
            pecl_failure_hint("github:Imagick/imagick", "8.6.1", None),
            None
        );
    }

    #[test]
    fn extracts_commit_sha_from_git_archive_pax_header() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let mut tar = vec![0u8; 1024];
        tar[156] = b'g';
        let entry = format!("52 comment={sha}\n");
        tar[512..512 + entry.len()].copy_from_slice(entry.as_bytes());
        assert_eq!(extract_tar_pax_commit_sha(&tar).as_deref(), Some(sha));

        tar[156] = b'0';
        assert_eq!(extract_tar_pax_commit_sha(&tar), None);
        assert_eq!(extract_tar_pax_commit_sha(&tar[..512]), None);
    }

    #[test]
    fn formats_github_extension_versions() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(format_github_ext_version("HEAD", sha), "0123456789ab");
        assert_eq!(format_github_ext_version(sha, sha), "0123456789ab");
        assert_eq!(
            format_github_ext_version("0123456789ab", sha),
            "0123456789ab"
        );
        assert_eq!(
            format_github_ext_version("master", sha),
            "master@0123456789ab"
        );
    }

    #[test]
    fn prefers_github_retry_commands_for_known_pecl_extensions() {
        let failed = vec!["imagick".to_owned(), "xdebug".to_owned()];
        assert_eq!(
            failed_extension_retry_commands(&failed, "8.6.1"),
            (
                "phpup ext install github:Imagick/imagick github:xdebug/xdebug --php 8.6.1"
                    .to_owned(),
                Some("phpup ext install imagick xdebug --php 8.6.1".to_owned())
            )
        );
        let unknown = vec!["./local-ext".to_owned()];
        assert_eq!(
            failed_extension_retry_commands(&unknown, "8.6.1"),
            ("phpup ext install ./local-ext --php 8.6.1".to_owned(), None)
        );
    }
}
