use std::cmp::Ordering;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{anyhow, Context, Result};

use crate::semver::PhpVersion;

#[derive(Debug, Clone)]
pub struct PhpUpPaths {
    root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledVersion {
    pub name: String,
    pub version: Option<PhpVersion>,
    pub prefix: PathBuf,
}

/// Reject version or profile names that could escape directories or collide with reserved keywords.
pub fn validate_version_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(anyhow!("Name cannot be empty"));
    }
    if matches!(name, "." | ".." | "system" | "auto") {
        return Err(anyhow!("Name '{name}' is reserved"));
    }
    if name.starts_with('.') || name.starts_with('-') {
        return Err(anyhow!("Name '{name}' cannot start with '.' or '-'"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
    {
        return Err(anyhow!(
            "Name '{name}' contains invalid characters (allowed: letters, digits, '.', '_', '+', '-')"
        ));
    }
    Ok(())
}

impl PhpUpPaths {
    pub fn from_env() -> Result<Self> {
        if let Ok(custom) = env::var("PHPUP_ROOT") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return Ok(Self {
                    root: PathBuf::from(trimmed),
                });
            }
        }
        let home = env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or_else(|| anyhow!("Neither PHPUP_ROOT nor HOME is set"))?;
        Ok(Self {
            root: PathBuf::from(home).join(".phpup"),
        })
    }

    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn current_symlink(&self) -> PathBuf {
        self.root.join("current")
    }

    pub fn default_file(&self) -> PathBuf {
        self.root.join("default")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn releases_cache_file(&self) -> PathBuf {
        self.cache_dir().join("releases.json")
    }

    pub fn distfiles_dir(&self) -> PathBuf {
        self.cache_dir().join("distfiles")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.root.join("versions")
    }

    pub fn version_dir(&self, name: &str) -> PathBuf {
        self.versions_dir().join(name)
    }

    pub fn version_manifest(&self, name: &str) -> PathBuf {
        self.version_dir(name).join("manifest.toml")
    }

    pub fn version_bin_dir(&self, name: &str) -> PathBuf {
        self.version_dir(name).join("bin")
    }

    pub fn version_sbin_dir(&self, name: &str) -> PathBuf {
        self.version_dir(name).join("sbin")
    }

    pub fn version_etc_dir(&self, name: &str) -> PathBuf {
        self.version_dir(name).join("etc")
    }

    pub fn version_conf_d(&self, name: &str) -> PathBuf {
        self.version_etc_dir(name).join("conf.d")
    }

    pub fn version_user_ini(&self, name: &str) -> PathBuf {
        self.version_conf_d(name).join("99-phpup-user.ini")
    }

    pub fn version_base_ini(&self, name: &str) -> PathBuf {
        self.version_etc_dir(name).join("php.ini")
    }

    pub fn version_sapi_ini(&self, name: &str, sapi: &str) -> PathBuf {
        self.version_etc_dir(name).join(format!("php-{sapi}.ini"))
    }

    pub fn version_fpm_conf(&self, name: &str) -> PathBuf {
        self.version_etc_dir(name).join("php-fpm.conf")
    }

    pub fn version_fpm_www_conf(&self, name: &str) -> PathBuf {
        self.version_etc_dir(name)
            .join("php-fpm.d")
            .join("www.conf")
    }

    pub fn version_run_dir(&self, name: &str) -> PathBuf {
        self.version_dir(name).join("var").join("run")
    }

    pub fn version_fpm_pid(&self, name: &str) -> PathBuf {
        self.version_run_dir(name).join("php-fpm.pid")
    }

    pub fn version_fpm_sock(&self, name: &str) -> PathBuf {
        self.version_run_dir(name).join("php-fpm.sock")
    }

    pub fn version_php_bin(&self, name: &str) -> PathBuf {
        self.version_bin_dir(name).join("php")
    }

    pub fn version_phpize_bin(&self, name: &str) -> PathBuf {
        self.version_bin_dir(name).join("phpize")
    }

    pub fn version_php_config_bin(&self, name: &str) -> PathBuf {
        self.version_bin_dir(name).join("php-config")
    }

    pub fn version_fpm_bin(&self, name: &str) -> PathBuf {
        self.version_sbin_dir(name).join("php-fpm")
    }

    pub fn version_cgi_bin(&self, name: &str) -> PathBuf {
        self.version_bin_dir(name).join("php-cgi")
    }

    pub fn ensure_base_dirs(&self) -> Result<()> {
        for dir in [
            self.root().to_path_buf(),
            self.cache_dir(),
            self.distfiles_dir(),
            self.logs_dir(),
            self.tmp_dir(),
            self.versions_dir(),
        ] {
            fs::create_dir_all(&dir)
                .with_context(|| format!("Failed to create directory {}", dir.display()))?;
        }
        Ok(())
    }

    pub fn list_installed_versions(&self) -> Result<Vec<InstalledVersion>> {
        let versions_dir = self.versions_dir();
        if !versions_dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut installed = Vec::new();
        for entry in fs::read_dir(&versions_dir)
            .with_context(|| format!("Failed to read {}", versions_dir.display()))?
        {
            let entry = entry?;
            // Skip minor-series symlinks (e.g. `versions/8.4 -> 8.4.29`) so they are not double-counted.
            if entry.file_type()?.is_symlink() {
                continue;
            }
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let php_bin = path.join("bin").join("php");
            let fpm_bin = path.join("sbin").join("php-fpm");
            let cgi_bin = path.join("bin").join("php-cgi");
            if !is_executable_file(&php_bin)
                && !is_executable_file(&fpm_bin)
                && !is_executable_file(&cgi_bin)
            {
                continue;
            }

            let manifest_version = read_manifest_version(&path.join("manifest.toml"));
            let version = manifest_version.or_else(|| parse_version_from_name(&name));
            installed.push(InstalledVersion {
                name,
                version,
                prefix: path,
            });
        }

        installed.sort_by(|a, b| match (&b.version, &a.version) {
            (Some(vb), Some(va)) => vb
                .cmp(va)
                .then_with(|| {
                    let a_canonical = a.name == va.to_string();
                    let b_canonical = b.name == vb.to_string();
                    b_canonical.cmp(&a_canonical)
                })
                .then_with(|| a.name.cmp(&b.name)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a.name.cmp(&b.name),
        });

        Ok(installed)
    }

    /// Maintain stable relative minor-series symlinks (`versions/8.4 -> 8.4.29`) pointing to the
    /// newest installed patch of each minor series, without ever overwriting a real directory.
    pub fn sync_minor_symlinks(&self) -> Result<()> {
        let versions_dir = self.versions_dir();
        if !versions_dir.is_dir() {
            return Ok(());
        }

        let installed = self.list_installed_versions()?;
        let mut desired: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();
        for entry in &installed {
            if let Some(ref v) = entry.version {
                let minor = v.minor_series();
                desired.entry(minor).or_insert_with(|| entry.name.clone());
            }
        }

        for (minor, target_name) in &desired {
            let link_path = versions_dir.join(minor);
            if let Ok(meta) = fs::symlink_metadata(&link_path) {
                if !meta.file_type().is_symlink() {
                    // Never clobber a real directory (e.g. a custom `--name 8.4` install).
                    continue;
                }
                if fs::read_link(&link_path)
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .as_deref()
                    == Some(target_name.as_str())
                {
                    continue;
                }
            }
            let tmp_link = versions_dir.join(format!(".{minor}.tmp.{}", std::process::id()));
            let _ = fs::remove_file(&tmp_link);
            std::os::unix::fs::symlink(target_name, &tmp_link).with_context(|| {
                format!(
                    "Failed to create symlink {} -> {target_name}",
                    tmp_link.display()
                )
            })?;
            fs::rename(&tmp_link, &link_path).with_context(|| {
                let _ = fs::remove_file(&tmp_link);
                format!(
                    "Failed to replace symlink {} -> {target_name}",
                    link_path.display()
                )
            })?;
        }

        for entry in fs::read_dir(&versions_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if is_minor_series_name(&name) && !desired.contains_key(&name) {
                let _ = fs::remove_file(entry.path());
            }
        }

        Ok(())
    }

    /// Resolve a user-supplied spec (`8.4.5`, `8.4`, `8`, `8.4-zts`, `php-8.4.5`, `system`)
    /// to an installed version name, or `"system"`.
    pub fn resolve_installed_name(&self, spec: &str) -> Result<Option<String>> {
        let trimmed = spec.trim().trim_start_matches("php-");
        if trimmed.eq_ignore_ascii_case("system") {
            return Ok(Some("system".to_owned()));
        }

        let installed = self.list_installed_versions()?;
        // 1. Exact name match (check both raw spec and stripped spec)
        if let Some(found) = installed
            .iter()
            .find(|v| v.name == spec.trim() || v.name == trimmed)
        {
            return Ok(Some(found.name.clone()));
        }

        // 2. Partial version prefix (`8.4` -> latest installed `8.4.x`, `8` -> latest `8.x.y`)
        let parts: Vec<&str> = trimmed.split('.').collect();
        if (1..=3).contains(&parts.len())
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        {
            let major = parts[0].parse::<u32>().ok();
            let minor = parts.get(1).and_then(|p| p.parse::<u32>().ok());
            let patch = parts.get(2).and_then(|p| p.parse::<u32>().ok());

            let found = installed.iter().find(|entry| {
                let Some(ref v) = entry.version else {
                    return false;
                };
                if major != Some(v.major) {
                    return false;
                }
                if let Some(m) = minor {
                    if v.minor != m {
                        return false;
                    }
                }
                if let Some(p) = patch {
                    if v.patch != p {
                        return false;
                    }
                }
                true
            });
            if let Some(entry) = found {
                return Ok(Some(entry.name.clone()));
            }
        }

        // 3. Fallback: custom alias prefix with dash stripped (e.g. `8.4-zts` already matched exact)
        Ok(None)
    }

    pub fn default_version(&self) -> Result<Option<String>> {
        let path = self.default_file();
        if !path.is_file() {
            return Ok(None);
        }
        let content = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        let trimmed = content.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("system") {
            return Ok(None);
        }
        Ok(Some(trimmed.to_owned()))
    }

    pub fn active_version(&self) -> Result<Option<String>> {
        if let Ok(active) = env::var("PHPUP_ACTIVE") {
            let trimmed = active.trim();
            if !trimmed.is_empty() {
                if trimmed.eq_ignore_ascii_case("system") {
                    return Ok(None);
                }
                return Ok(Some(trimmed.to_owned()));
            }
        }
        self.default_version()
    }

    pub fn is_version_installed(&self, name: &str) -> bool {
        is_executable_file(&self.version_php_bin(name))
            || is_executable_file(&self.version_fpm_bin(name))
            || is_executable_file(&self.version_cgi_bin(name))
    }

    pub fn require_active_or_selected(&self, explicit: Option<&str>) -> Result<String> {
        if let Some(spec) = explicit {
            let resolved = self
                .resolve_installed_name(spec)?
                .ok_or_else(|| anyhow!("PHP version '{spec}' is not installed"))?;
            if resolved == "system" {
                return Err(anyhow!("Cannot operate on 'system' PHP"));
            }
            return Ok(resolved);
        }
        let active = self.active_version()?.ok_or_else(|| {
            anyhow!("No active PHP version managed by phpup. Run `phpup use <version>` or pass `--php <version>`.")
        })?;
        let resolved = if self.is_version_installed(&active) {
            active
        } else if let Some(found) = self
            .resolve_installed_name(&active)?
            .filter(|n| n != "system")
        {
            found
        } else {
            return Err(anyhow!(
                "Active PHP version '{active}' is not installed under {}",
                self.versions_dir().display()
            ));
        };
        Ok(resolved)
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

fn read_manifest_version(manifest_path: &Path) -> Option<PhpVersion> {
    let text = fs::read_to_string(manifest_path).ok()?;
    let val: toml::Value = toml::from_str(&text).ok()?;
    let ver_str = val.get("version")?.as_str()?;
    PhpVersion::from_str(ver_str).ok()
}

fn parse_version_from_name(name: &str) -> Option<PhpVersion> {
    let stripped = name.strip_prefix("php-").unwrap_or(name);
    if let Ok(v) = PhpVersion::from_str(stripped) {
        return Some(v);
    }
    // Handle custom names like `8.4.5-zts` or `8.4-debug`
    let prefix = stripped.split('-').next()?;
    PhpVersion::from_str(prefix).ok()
}

fn is_minor_series_name(name: &str) -> bool {
    let mut parts = name.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(maj), Some(min), None) => {
            !maj.is_empty()
                && !min.is_empty()
                && maj.chars().all(|c| c.is_ascii_digit())
                && min.chars().all(|c| c.is_ascii_digit())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_stub_version(paths: &PhpUpPaths, name: &str, manifest_version: Option<&str>) {
        let bin_dir = paths.version_bin_dir(name);
        fs::create_dir_all(&bin_dir).unwrap();
        let php_bin = bin_dir.join("php");
        fs::write(&php_bin, "#!/bin/sh\necho PHP\n").unwrap();
        let mut perms = fs::metadata(&php_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&php_bin, perms).unwrap();
        if let Some(v) = manifest_version {
            fs::write(
                paths.version_manifest(name),
                format!("name = \"{name}\"\nversion = \"{v}\"\n"),
            )
            .unwrap();
        }
    }

    #[test]
    fn lists_and_resolves_installed_versions() {
        let tmp = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        make_stub_version(&paths, "8.3.12", Some("8.3.12"));
        make_stub_version(&paths, "8.4.5", Some("8.4.5"));
        make_stub_version(&paths, "8.4.12", Some("8.4.12"));
        make_stub_version(&paths, "8.4-zts", Some("8.4.12"));

        let list = paths.list_installed_versions().unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].name, "8.4.12");
        assert_eq!(list[1].name, "8.4-zts");
        assert_eq!(list[2].name, "8.4.5");
        assert_eq!(list[3].name, "8.3.12");

        assert_eq!(
            paths.resolve_installed_name("8.4").unwrap().as_deref(),
            Some("8.4.12")
        );
        assert_eq!(
            paths.resolve_installed_name("8.4.5").unwrap().as_deref(),
            Some("8.4.5")
        );
        assert_eq!(
            paths
                .resolve_installed_name("php-8.3.12")
                .unwrap()
                .as_deref(),
            Some("8.3.12")
        );
        assert_eq!(
            paths.resolve_installed_name("8.3").unwrap().as_deref(),
            Some("8.3.12")
        );
        assert_eq!(
            paths.resolve_installed_name("system").unwrap().as_deref(),
            Some("system")
        );
        assert_eq!(paths.resolve_installed_name("8.1").unwrap(), None);
    }

    #[test]
    fn recognizes_fpm_only_install_and_validates_names() {
        let tmp = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        let sbin = paths.version_sbin_dir("8.4.5");
        fs::create_dir_all(&sbin).unwrap();
        let fpm_bin = sbin.join("php-fpm");
        fs::write(&fpm_bin, "#!/bin/sh\necho fpm\n").unwrap();
        let mut perms = fs::metadata(&fpm_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fpm_bin, perms).unwrap();

        assert!(paths.is_version_installed("8.4.5"));
        let list = paths.list_installed_versions().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "8.4.5");

        assert!(validate_version_name("8.4.5").is_ok());
        assert!(validate_version_name("8.4-zts+debug_1").is_ok());
        for bad in [
            "", ".", "..", "system", "auto", "-bad", ".hidden", "a/b", "a\\b", "a b", "a;b",
        ] {
            assert!(
                validate_version_name(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn syncs_minor_symlinks_without_double_counting_or_clobbering_dirs() {
        let tmp = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        let make_ver = |name: &str| {
            let bin = paths.version_bin_dir(name);
            fs::create_dir_all(&bin).unwrap();
            let php = bin.join("php");
            fs::write(&php, "#!/bin/sh\necho ok\n").unwrap();
            let mut perms = fs::metadata(&php).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&php, perms).unwrap();
        };

        make_ver("8.4.29");
        // Real directory named `8.3` must not be clobbered.
        fs::create_dir_all(paths.version_dir("8.3")).unwrap();

        paths.sync_minor_symlinks().unwrap();
        assert_eq!(
            fs::read_link(paths.versions_dir().join("8.4")).unwrap(),
            PathBuf::from("8.4.29")
        );
        assert!(!fs::symlink_metadata(paths.versions_dir().join("8.3"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(paths.list_installed_versions().unwrap().len(), 1);

        // Installing 8.4.30 updates the symlink to 8.4.30.
        make_ver("8.4.30");
        paths.sync_minor_symlinks().unwrap();
        assert_eq!(
            fs::read_link(paths.versions_dir().join("8.4")).unwrap(),
            PathBuf::from("8.4.30")
        );
        assert_eq!(paths.list_installed_versions().unwrap().len(), 2);

        // Removing all 8.4.x installs cleans up the stale symlink.
        fs::remove_dir_all(paths.version_dir("8.4.29")).unwrap();
        fs::remove_dir_all(paths.version_dir("8.4.30")).unwrap();
        paths.sync_minor_symlinks().unwrap();
        assert!(!paths.versions_dir().join("8.4").exists());
    }
}
