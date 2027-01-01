use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{anyhow, Result};
use console::style;

use crate::composer;
use crate::config::ProjectConfig;
use crate::ext;
use crate::paths::{InstalledVersion, PhpUpPaths};
use crate::semver::{Constraint, ConstraintSet, PhpVersion};
use crate::shell;
use crate::variants::{self, ComposerExtKind};

#[derive(Debug, Clone, Default)]
pub struct AutoOptions {
    pub dir: Option<PathBuf>,
    pub check: bool,
    pub no_dev: bool,
    pub print_only: bool,
    pub quiet: bool,
    pub notify_switch: bool,
    pub notify_missing: bool,
}

#[derive(Debug, Clone)]
pub struct ProjectDetection {
    pub project_dir: PathBuf,
    pub detected_files: Vec<String>,
    pub constraints: ConstraintSet,
    pub platform_override: Option<(String, PhpVersion)>,
    pub required_variants: BTreeSet<String>,
    pub required_php_modules: BTreeSet<String>,
    pub required_external_exts: BTreeSet<String>,
    pub profile_hint: Option<String>,
    pub project_config: Option<ProjectConfig>,
}

/// Walk upward from `start_dir` stopping at `/` or filesystem boundary.
pub fn detect_project(start_dir: &Path, include_dev: bool) -> Result<Option<ProjectDetection>> {
    let start_dev = fs::metadata(start_dir).ok().map(|m| m.dev());
    let mut current = start_dir.to_path_buf();

    loop {
        if let Some(dev0) = start_dev {
            if let Ok(meta) = fs::metadata(&current) {
                if meta.dev() != dev0 {
                    break;
                }
            }
        }

        if let Some(detected) = inspect_directory(&current, include_dev)? {
            return Ok(Some(detected));
        }

        if !current.pop() {
            break;
        }
    }

    Ok(None)
}

fn inspect_directory(dir: &Path, include_dev: bool) -> Result<Option<ProjectDetection>> {
    let phpup_toml = dir.join(".phpup.toml");
    let php_version = dir.join(".php-version");
    let tool_versions = dir.join(".tool-versions");
    let composer_lock = dir.join("composer.lock");
    let composer_json = dir.join("composer.json");

    let mut detected_files = Vec::new();
    let mut constraints = ConstraintSet::new();
    let mut platform_override = None;
    let mut all_exts = BTreeSet::new();
    let mut profile_hint = None;
    let mut project_config = None;

    // 1. `.phpup.toml` (highest precedence)
    if phpup_toml.is_file() {
        detected_files.push(".phpup.toml".to_owned());
        let cfg = ProjectConfig::load(&phpup_toml)?;
        if let Some(ref php_spec) = cfg.php {
            let c = Constraint::parse(php_spec)?;
            constraints.push(".phpup.toml", c);
        }
        profile_hint.clone_from(&cfg.profile);
        for ext_name in &cfg.extensions {
            all_exts.insert(ext_name.clone());
        }
        project_config = Some(cfg);
    }

    // 2. `.php-version` / `.tool-versions`
    if constraints.is_empty() && php_version.is_file() {
        if let Ok(raw) = fs::read_to_string(&php_version) {
            let line = raw
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'));
            if let Some(ver) = line {
                if let Ok(c) = Constraint::parse(ver) {
                    detected_files.push(".php-version".to_owned());
                    constraints.push(".php-version", c);
                }
            }
        }
    }

    if constraints.is_empty() && tool_versions.is_file() {
        if let Some(ver) = parse_tool_versions_php(&tool_versions) {
            if let Ok(c) = Constraint::parse(&ver) {
                detected_files.push(".tool-versions".to_owned());
                constraints.push(".tool-versions", c);
            }
        }
    }

    // 3. `composer.lock` (+ sibling `composer.json` for extensions / platform config)
    let mut composer_reqs = composer::ComposerRequirements::default();
    if composer_lock.is_file() {
        detected_files.push("composer.lock".to_owned());
        composer_reqs.merge(composer::parse_composer_lock(&composer_lock, include_dev)?);
    }
    if composer_json.is_file() {
        detected_files.push("composer.json".to_owned());
        composer_reqs.merge(composer::parse_composer_json(&composer_json, include_dev)?);
    }

    if !composer_reqs.extensions.is_empty() {
        all_exts.extend(composer_reqs.extensions);
    }
    if let Some((src, ver_str)) = composer_reqs.platform_override {
        if let Ok(pv) = PhpVersion::from_str(&ver_str) {
            platform_override = Some((src, pv));
        }
    }
    if constraints.is_empty() {
        for (src, raw_c) in composer_reqs.php_constraints {
            if let Ok(c) = Constraint::parse(&raw_c) {
                constraints.push(src, c);
            }
        }
    }
    if constraints.is_empty() {
        if let Some((ref src, ref pv)) = platform_override {
            if let Ok(c) = Constraint::parse(&format!("{}.*", pv.minor_series())) {
                constraints.push(src.clone(), c);
            }
        }
    }

    if detected_files.is_empty() {
        return Ok(None);
    }

    let mut required_variants = BTreeSet::new();
    let mut required_php_modules = BTreeSet::new();
    let mut required_external_exts = BTreeSet::new();
    let ref_ver = platform_override.as_ref().map(|(_, v)| v);

    for ext_name in all_exts {
        // Explicit `vendor/pkg` or `github:` specs are always external extensions.
        if ext_name.contains('/') || ext_name.starts_with("github:") || ext_name.contains('@') {
            required_external_exts.insert(ext_name);
            continue;
        }
        match variants::classify_composer_ext(&ext_name, ref_ver) {
            ComposerExtKind::AlwaysBuiltin => {}
            ComposerExtKind::BuiltinVariant(v) => {
                required_variants.insert(v.to_owned());
                required_php_modules.insert(ext_name.to_ascii_lowercase());
            }
            ComposerExtKind::ExternalExtension(e) => {
                required_external_exts.insert(e);
            }
        }
    }

    Ok(Some(ProjectDetection {
        project_dir: dir.to_path_buf(),
        detected_files,
        constraints,
        platform_override,
        required_variants,
        required_php_modules,
        required_external_exts,
        profile_hint,
        project_config,
    }))
}

fn parse_tool_versions_php(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        if parts.next() == Some("php") {
            let ver = parts.next()?.trim_start_matches("php-");
            if !ver.is_empty() {
                return Some(ver.to_owned());
            }
        }
    }
    None
}

pub fn pick_best_installed<'a>(
    paths: &PhpUpPaths,
    installed: &'a [InstalledVersion],
    detection: &ProjectDetection,
) -> Option<&'a InstalledVersion> {
    let compatible: Vec<&'a InstalledVersion> = installed
        .iter()
        .filter(|entry| {
            entry
                .version
                .as_ref()
                .is_some_and(|v| detection.constraints.matches(v))
        })
        .collect();
    if compatible.is_empty() {
        return None;
    }

    // Prefer the newest compatible installed version that already has all required extensions loaded.
    if let Some(complete) = compatible.iter().copied().find(|entry| {
        let (mb, me) = find_missing_extensions(paths, &entry.name, detection);
        mb.is_empty() && me.is_empty()
    }) {
        return Some(complete);
    }

    Some(compatible[0])
}

/// Returns `(missing_bundled_modules, missing_external_exts)` using real PHP module names
/// (e.g. `pdo_mysql`, `pdo_pgsql`, `intl`) so `ext::install_extension` can extract `ext/<name>`.
pub fn find_missing_extensions(
    paths: &PhpUpPaths,
    version_name: &str,
    detection: &ProjectDetection,
) -> (Vec<String>, Vec<String>) {
    let loaded = ext::list_loaded_modules(paths, version_name).unwrap_or_default();
    let mut missing_bundled = Vec::new();
    let mut missing_external = Vec::new();

    for m in &detection.required_php_modules {
        let needle = match m.as_str() {
            "opcache" | "zend-opcache" => "zend opcache",
            other => other,
        };
        if !loaded.contains(needle) && !loaded.contains(m) {
            missing_bundled.push(m.clone());
        }
    }

    for e in &detection.required_external_exts {
        let key = e
            .split('@')
            .next()
            .unwrap_or(e)
            .split('/')
            .next_back()
            .unwrap_or(e)
            .trim_start_matches("php-")
            .to_ascii_lowercase();
        if !loaded.contains(&key) {
            missing_external.push(e.clone());
        }
    }

    (missing_bundled, missing_external)
}

fn emit_revert_notice(prev: Option<&str>, fallback: Option<&str>) {
    if prev == fallback {
        return;
    }
    match fallback {
        Some(v) if v != "system" => eprintln!(
            "{} reverted to PHP {} (default)",
            style("phpup:").dim(),
            style(v).cyan()
        ),
        _ => eprintln!("{} reverted to system PHP", style("phpup:").dim()),
    }
}

fn revert_auto_switch(
    paths: &PhpUpPaths,
    opts: &AutoOptions,
    missing_dir: Option<&str>,
) -> Result<()> {
    let prev_active = std::env::var("PHPUP_ACTIVE").ok().filter(|s| !s.is_empty());
    let saved_prev = std::env::var("PHPUP_AUTO_PREV")
        .ok()
        .filter(|s| !s.is_empty());
    let state = shell::AutoEnvState {
        auto_active: false,
        prev: None,
        missing_dir,
    };

    if let Some(saved) = saved_prev {
        if saved == "system" {
            shell::write_env_file_for_target(paths, shell::ShellTarget::System, state)?;
            if opts.notify_switch && prev_active.as_deref() != Some("system") {
                eprintln!("{} reverted to system PHP", style("phpup:").dim());
            }
        } else {
            shell::write_env_file_for_target(paths, shell::ShellTarget::Version(&saved), state)?;
            if opts.notify_switch && prev_active.as_deref() != Some(saved.as_str()) {
                eprintln!(
                    "{} reverted to PHP {}",
                    style("phpup:").dim(),
                    style(&saved).cyan()
                );
            }
        }
        return Ok(());
    }

    let fallback = paths.default_version()?;
    if let Some(def) = fallback {
        shell::write_env_file_for_target(paths, shell::ShellTarget::Default, state)?;
        if opts.notify_switch {
            emit_revert_notice(prev_active.as_deref(), Some(&def));
        }
    } else {
        shell::write_env_file_for_target(paths, shell::ShellTarget::System, state)?;
        if opts.notify_switch {
            emit_revert_notice(prev_active.as_deref(), None);
        }
    }
    Ok(())
}

pub fn run_auto(paths: &PhpUpPaths, opts: &AutoOptions) -> Result<()> {
    let start = match opts.dir {
        Some(ref d) => d.clone(),
        None => std::env::current_dir()?,
    };

    let detection = match detect_project(&start, !opts.no_dev) {
        Ok(d) => d,
        Err(err) if opts.quiet => {
            if std::env::var("PHPUP_AUTO_ACTIVE").as_deref() == Ok("1") {
                revert_auto_switch(paths, opts, None)?;
            } else if std::env::var("PHPUP_AUTO_MISSING_DIR").is_ok_and(|s| !s.is_empty()) {
                shell::write_missing_dir_env_file(None)?;
            }
            if opts.notify_missing || opts.notify_switch {
                eprintln!(
                    "{} failed to parse project config: {err:#}",
                    style("phpup:").yellow().bold()
                );
            }
            return Ok(());
        }
        Err(err) => return Err(err),
    };
    let Some(det) = detection else {
        // When leaving a project directory via the shell `cd` hook, revert if phpup auto switched it.
        if opts.quiet {
            if std::env::var("PHPUP_AUTO_ACTIVE").as_deref() == Ok("1") {
                revert_auto_switch(paths, opts, None)?;
            } else if std::env::var("PHPUP_AUTO_MISSING_DIR").is_ok_and(|s| !s.is_empty()) {
                shell::write_missing_dir_env_file(None)?;
            }
            return Ok(());
        }
        if !opts.quiet && !opts.print_only {
            println!(
                "No project PHP constraint found walking up from {}.",
                start.display()
            );
        }
        return Ok(());
    };

    let installed = paths.list_installed_versions()?;
    let local_match = pick_best_installed(paths, &installed, &det);

    // `--print` stays fast and offline.
    if opts.print_only {
        if let Some(m) = local_match {
            println!("{}", m.name);
            return Ok(());
        }
        return Err(anyhow!(
            "No installed PHP version satisfies detected constraints"
        ));
    }

    // Quiet mode (used by the shell `cd` hook) never makes network calls or installs anything.
    if opts.quiet {
        if let Some(m) = local_match {
            let active_env = std::env::var("PHPUP_ACTIVE").ok().filter(|s| !s.is_empty());
            let already_active = active_env.as_deref() == Some(m.name.as_str())
                && std::env::var("PHPUP_AUTO_ACTIVE").as_deref() == Ok("1");
            if !already_active {
                let was_auto = std::env::var("PHPUP_AUTO_ACTIVE").as_deref() == Ok("1");
                let prev_to_save = if was_auto {
                    std::env::var("PHPUP_AUTO_PREV")
                        .ok()
                        .filter(|s| !s.is_empty())
                } else {
                    active_env.clone()
                };
                let effective_prev = active_env.or_else(|| paths.default_version().ok().flatten());
                shell::write_env_file_for_target(
                    paths,
                    shell::ShellTarget::Version(&m.name),
                    shell::AutoEnvState {
                        auto_active: true,
                        prev: prev_to_save.as_deref(),
                        missing_dir: None,
                    },
                )?;
                if opts.notify_switch && effective_prev.as_deref() != Some(m.name.as_str()) {
                    eprintln!(
                        "{} switched to PHP {} ({})",
                        style("phpup:").cyan(),
                        style(&m.name).cyan().bold(),
                        det.detected_files.join(", ")
                    );
                }
            } else if std::env::var("PHPUP_AUTO_MISSING_DIR").is_ok_and(|s| !s.is_empty()) {
                shell::write_missing_dir_env_file(None)?;
            }
        } else {
            let project_dir = det.project_dir.to_string_lossy();
            let prev_missing = std::env::var("PHPUP_AUTO_MISSING_DIR")
                .ok()
                .filter(|s| !s.is_empty());
            let same_missing_project = prev_missing.as_deref() == Some(project_dir.as_ref());
            let missing_to_record = opts.notify_missing.then_some(project_dir.as_ref());
            if std::env::var("PHPUP_AUTO_ACTIVE").as_deref() == Ok("1") {
                revert_auto_switch(paths, opts, missing_to_record)?;
            } else if opts.notify_missing && !same_missing_project {
                shell::write_missing_dir_env_file(Some(project_dir.as_ref()))?;
            }
            if opts.notify_missing && !same_missing_project {
                let req = if det.constraints.is_empty() {
                    "project constraints".to_owned()
                } else {
                    format_grouped_constraints(&det.constraints).join(", ")
                };
                eprintln!(
                    "{} no installed PHP matches {req} — run `phpup install`",
                    style("phpup:").yellow().bold()
                );
            }
        }
        return Ok(());
    }

    if opts.check {
        print_detection_report(paths, &installed, &det, local_match);
        return Ok(());
    }

    let Some(matched) = local_match else {
        print_detection_report(paths, &installed, &det, None);
        return Err(anyhow!(
            "No installed PHP version matches project constraints. Run `phpup install` to install one."
        ));
    };
    let name = matched.name.clone();

    let (missing_bundled, missing_external) = find_missing_extensions(paths, &name, &det);

    if opts.print_only {
        println!("{name}");
        return Ok(());
    }

    let env_written = shell::write_env_file_for_target(
        paths,
        shell::ShellTarget::Version(&name),
        shell::AutoEnvState::default(),
    )?;
    if !opts.quiet {
        println!(
            "{} Using PHP {} (from {})",
            style("✓").green().bold(),
            style(&name).cyan(),
            det.detected_files.join(", ")
        );
        if !missing_bundled.is_empty() || !missing_external.is_empty() {
            let mut all_missing = missing_bundled;
            all_missing.extend(missing_external);
            eprintln!(
                "{} Missing required extensions on {name}: {} (run `phpup install` or `phpup ext install {} --php {name}`)",
                style("warning:").yellow().bold(),
                all_missing.join(", "),
                all_missing.join(" ")
            );
        }
        if !env_written {
            eprintln!(
                "  (Run `eval \"$(phpup init <shell>)\"` so `phpup auto` updates your current shell PATH)"
            );
        }
    }

    Ok(())
}

pub fn format_grouped_constraints(constraints: &ConstraintSet) -> Vec<String> {
    use std::collections::BTreeMap;

    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for (src, c) in constraints.entries() {
        let key = c.to_string();
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(src.clone());
    }

    let mut lines = Vec::new();
    for key in order {
        let sources = &groups[&key];
        if sources.len() <= 2 {
            lines.push(format!("{key} ({})", sources.join(", ")));
        } else {
            let preview = sources[..2].join(", ");
            lines.push(format!(
                "{key} ({} sources, e.g. {preview}, ...)",
                sources.len()
            ));
        }
    }
    lines
}

fn print_detection_report(
    paths: &PhpUpPaths,
    installed: &[InstalledVersion],
    det: &ProjectDetection,
    local_match: Option<&InstalledVersion>,
) {
    println!("{} {}", style("Project:").bold(), det.project_dir.display());
    println!("  Detected:   {}", det.detected_files.join(", "));
    if let Some((ref src, ref ver)) = det.platform_override {
        println!("  Platform:   {ver} ({src})");
    }
    if det.constraints.is_empty() {
        println!("  PHP req:    (none)");
    } else {
        println!("  PHP req:");
        for line in format_grouped_constraints(&det.constraints) {
            println!("    - {line}");
        }
    }
    if !det.required_variants.is_empty() {
        println!(
            "  Variants:   {}",
            det.required_variants
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !det.required_external_exts.is_empty() {
        println!(
            "  Extensions: {}",
            det.required_external_exts
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(m) = local_match {
        println!(
            "  Selected:   {} (installed)",
            style(&m.name).green().bold()
        );
        let (mv, me) = find_missing_extensions(paths, &m.name, det);
        if !mv.is_empty() || !me.is_empty() {
            let mut all = mv;
            all.extend(me);
            println!("  Missing:    {}", style(all.join(", ")).yellow());
        } else {
            println!("  Missing:    none");
        }
    } else {
        println!(
            "  Selected:   {}",
            style("none installed (run `phpup install`)").yellow()
        );
        if !installed.is_empty() {
            let names: Vec<&str> = installed.iter().map(|v| v.name.as_str()).collect();
            println!("  Checked:    {}", names.join(", "));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn walks_up_to_find_composer_lock_and_precedence() {
        let tmp = TempDir::new().unwrap();
        let nested = tmp.path().join("packages/app/src");
        fs::create_dir_all(&nested).unwrap();

        fs::write(
            tmp.path().join("composer.json"),
            r#"{"require": {"php": "^8.1", "ext-intl": "*", "ext-redis": "*"}}"#,
        )
        .unwrap();
        fs::write(
            tmp.path().join("composer.lock"),
            r#"{"platform": {"php": ">=8.2"}, "packages": [{"name": "a/b", "require": {"php": "<8.5"}}]}"#,
        )
        .unwrap();

        let det = detect_project(&nested, true).unwrap().unwrap();
        assert_eq!(det.project_dir, tmp.path());
        assert!(det.detected_files.contains(&"composer.lock".to_owned()));
        assert!(det.constraints.matches(&PhpVersion::new(8, 3, 12)));
        assert!(!det.constraints.matches(&PhpVersion::new(8, 1, 20)));
        assert!(!det.constraints.matches(&PhpVersion::new(8, 5, 0)));
        assert!(det.required_variants.contains("intl"));
        assert!(det.required_external_exts.contains("redis"));
    }

    #[test]
    fn phpup_toml_takes_precedence_over_composer() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("composer.json"),
            r#"{"require": {"php": "^8.1"}}"#,
        )
        .unwrap();
        fs::write(
            tmp.path().join(".phpup.toml"),
            "php = \"8.3.*\"\nextensions = [\"xdebug\"]\n",
        )
        .unwrap();

        let det = detect_project(tmp.path(), true).unwrap().unwrap();
        assert!(det.constraints.matches(&PhpVersion::new(8, 3, 5)));
        assert!(!det.constraints.matches(&PhpVersion::new(8, 4, 0)));
        assert!(det.required_external_exts.contains("xdebug"));
    }

    #[test]
    fn parses_tool_versions() {
        let tmp = TempDir::new().unwrap();
        let tv = tmp.path().join(".tool-versions");
        fs::write(&tv, "nodejs 22.0.0\nphp 8.3.12\n").unwrap();
        assert_eq!(parse_tool_versions_php(&tv).as_deref(), Some("8.3.12"));
    }

    #[test]
    fn exact_missing_module_and_extension_preferring_selection() {
        use std::os::unix::fs::PermissionsExt;

        let root = TempDir::new().unwrap();
        let proj = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(root.path());

        let make_mock = |name: &str, mods: &[&str]| {
            let bin = paths.version_bin_dir(name);
            fs::create_dir_all(&bin).unwrap();
            let php = bin.join("php");
            fs::write(
                &php,
                format!(
                    "#!/bin/sh\nprintf '[PHP Modules]\\n{}\\n'\n",
                    mods.join("\\n")
                ),
            )
            .unwrap();
            let mut perms = fs::metadata(&php).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&php, perms).unwrap();
        };

        // 8.4.5 has mysqli but NOT pdo_mysql; 8.3.12 has pdo_mysql!
        make_mock("8.4.5", &["Core", "mysqli"]);
        make_mock("8.3.12", &["Core", "mysqli", "pdo_mysql"]);

        fs::write(
            proj.path().join("composer.json"),
            r#"{"require": {"php": "^8.2", "ext-pdo_mysql": "*"}}"#,
        )
        .unwrap();

        let det = detect_project(proj.path(), true).unwrap().unwrap();
        let (mb_84, _) = find_missing_extensions(&paths, "8.4.5", &det);
        assert_eq!(mb_84, vec!["pdo_mysql".to_owned()]);

        let installed = paths.list_installed_versions().unwrap();
        let best = pick_best_installed(&paths, &installed, &det).unwrap();
        assert_eq!(best.name, "8.3.12");
    }

    #[test]
    fn platform_override_acts_as_fallback_constraint() {
        let tmp = TempDir::new().unwrap();
        fs::write(
            tmp.path().join("composer.json"),
            r#"{"config": {"platform": {"php": "8.2.15"}}}"#,
        )
        .unwrap();
        let det = detect_project(tmp.path(), true).unwrap().unwrap();
        assert!(det.constraints.matches(&PhpVersion::new(8, 2, 20)));
        assert!(!det.constraints.matches(&PhpVersion::new(8, 4, 0)));
    }

    #[test]
    fn groups_identical_constraints_compactly() {
        let mut set = ConstraintSet::new();
        set.push("composer.json", Constraint::parse("^8.2").unwrap());
        set.push("pkg/a", Constraint::parse(">=8.1").unwrap());
        set.push("pkg/b", Constraint::parse(">=8.1").unwrap());
        set.push("pkg/c", Constraint::parse(">=8.1").unwrap());

        let lines = format_grouped_constraints(&set);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "^8.2 (composer.json)");
        assert_eq!(lines[1], ">=8.1 (3 sources, e.g. pkg/a, pkg/b, ...)");
    }
}
