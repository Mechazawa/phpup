use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::paths::PhpUpPaths;

pub const DEFAULT_VARIANTS: &[&str] = &[
    "bcmath",
    "bz2",
    "calendar",
    "ctype",
    "curl",
    "dom",
    "exif",
    "fileinfo",
    "filter",
    "gd",
    "iconv",
    "intl",
    "mbstring",
    "mysql",
    "opcache",
    "openssl",
    "pcntl",
    "pdo",
    "pgsql",
    "phar",
    "posix",
    "readline",
    "session",
    "simplexml",
    "sockets",
    "sodium",
    "sqlite",
    "tokenizer",
    "xml",
    "xmlreader",
    "xmlwriter",
    "zip",
    "zlib",
];

pub const MINIMAL_VARIANTS: &[&str] = &[
    "curl",
    "dom",
    "fileinfo",
    "filter",
    "mbstring",
    "opcache",
    "openssl",
    "phar",
    "posix",
    "readline",
    "session",
    "tokenizer",
    "xml",
    "zlib",
];

fn default_profile_name() -> String {
    "default".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_cache_ttl() -> u64 {
    24
}

fn default_sapis() -> Vec<String> {
    vec!["cli".to_owned(), "fpm".to_owned()]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalConfig {
    #[serde(default = "default_profile_name")]
    pub default_profile: String,
    #[serde(default = "default_true")]
    pub auto_clean: bool,
    #[serde(default)]
    pub keep_distfiles: bool,
    #[serde(default = "default_cache_ttl")]
    pub release_cache_ttl_hours: u64,
    #[serde(default)]
    pub jobs: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lib_paths: Vec<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, BuildProfile>,
}

impl Default for GlobalConfig {
    fn default() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "default".to_owned(),
            BuildProfile {
                sapis: default_sapis(),
                variants: DEFAULT_VARIANTS.iter().map(|s| (*s).to_owned()).collect(),
                disabled_variants: Vec::new(),
                extensions: Vec::new(),
                configure_args: Vec::new(),
                env: BTreeMap::new(),
                ini: BTreeMap::new(),
                production_ini: false,
                static_build: false,
                lib_paths: Vec::new(),
            },
        );
        profiles.insert(
            "minimal".to_owned(),
            BuildProfile {
                sapis: vec!["cli".to_owned()],
                variants: MINIMAL_VARIANTS.iter().map(|s| (*s).to_owned()).collect(),
                disabled_variants: Vec::new(),
                extensions: Vec::new(),
                configure_args: Vec::new(),
                env: BTreeMap::new(),
                ini: BTreeMap::new(),
                production_ini: false,
                static_build: false,
                lib_paths: Vec::new(),
            },
        );
        Self {
            default_profile: default_profile_name(),
            auto_clean: true,
            keep_distfiles: false,
            release_cache_ttl_hours: default_cache_ttl(),
            jobs: None,
            lib_paths: Vec::new(),
            profiles,
        }
    }
}

fn atomic_write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory {}", parent.display()))?;
    }
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.toml");
    let tmp = path.with_file_name(format!(".{filename}.tmp.{}", std::process::id()));
    fs::write(&tmp, content).with_context(|| format!("Failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to rename {} to {}", tmp.display(), path.display())
    })?;
    Ok(())
}

impl GlobalConfig {
    pub fn load(paths: &PhpUpPaths) -> Result<Self> {
        let file = paths.config_file();
        if !file.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read config {}", file.display()))?;
        let mut cfg: Self = toml::from_str(&raw)
            .with_context(|| format!("Failed to parse config {}", file.display()))?;
        // Ensure built-in profiles exist if the user didn't define any.
        let defaults = Self::default();
        for (k, v) in defaults.profiles {
            cfg.profiles.entry(k).or_insert(v);
        }
        Ok(cfg)
    }

    pub fn save(&self, paths: &PhpUpPaths) -> Result<()> {
        paths.ensure_base_dirs()?;
        let file = paths.config_file();
        let text = toml::to_string_pretty(self).context("Failed to serialize config")?;
        atomic_write_file(&file, &text)
            .with_context(|| format!("Failed to write config {}", file.display()))?;
        Ok(())
    }

    pub fn get_profile(&self, name: &str) -> Option<&BuildProfile> {
        self.profiles.get(name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildProfile {
    #[serde(default = "default_sapis")]
    pub sapis: Vec<String>,
    #[serde(default)]
    pub variants: Vec<String>,
    #[serde(default)]
    pub disabled_variants: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub configure_args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub ini: BTreeMap<String, String>,
    #[serde(default)]
    pub production_ini: bool,
    #[serde(default)]
    pub static_build: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lib_paths: Vec<String>,
}

impl Default for BuildProfile {
    fn default() -> Self {
        Self {
            sapis: default_sapis(),
            variants: Vec::new(),
            disabled_variants: Vec::new(),
            extensions: Vec::new(),
            configure_args: Vec::new(),
            env: BTreeMap::new(),
            ini: BTreeMap::new(),
            production_ini: false,
            static_build: false,
            lib_paths: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceInfo {
    Release {
        version: String,
        url: String,
        #[serde(default)]
        sha256: Option<String>,
    },
    Github {
        repo: String,
        reference: String,
        url: String,
    },
    Url {
        url: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledExtension {
    pub name: String,
    pub spec: String,
    #[serde(default)]
    pub version: Option<String>,
    pub source: String,
    #[serde(default)]
    pub zend: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub ini_file: Option<String>,
    #[serde(default)]
    pub configure_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lib_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallManifest {
    pub name: String,
    pub version: String,
    pub source: SourceInfo,
    pub installed_at: Timestamp,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default = "default_sapis")]
    pub sapis: Vec<String>,
    #[serde(default)]
    pub variants: Vec<String>,
    #[serde(default)]
    pub disabled_variants: Vec<String>,
    #[serde(default)]
    pub configure_args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lib_paths: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<InstalledExtension>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_extensions: Vec<String>,
    #[serde(default)]
    pub ini: BTreeMap<String, String>,
    #[serde(default)]
    pub production_ini: bool,
    #[serde(default)]
    pub static_build: bool,
}

impl InstallManifest {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Failed to read manifest {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("Failed to parse manifest {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).context("Failed to serialize manifest")?;
        atomic_write_file(path, &text)
            .with_context(|| format!("Failed to write manifest {}", path.display()))?;
        Ok(())
    }

    pub fn to_profile(&self) -> BuildProfile {
        let mut extensions: Vec<String> = self.extensions.iter().map(|e| e.spec.clone()).collect();
        for failed in &self.failed_extensions {
            let failed_name = crate::ext::ExtSpec::parse(failed)
                .ok()
                .map_or_else(|| failed.clone(), |s| s.display_name());
            let already_present = self
                .extensions
                .iter()
                .any(|e| e.name.eq_ignore_ascii_case(&failed_name))
                || extensions.iter().any(|e| e.eq_ignore_ascii_case(failed));
            if !already_present {
                extensions.push(failed.clone());
            }
        }
        BuildProfile {
            sapis: self.sapis.clone(),
            variants: self.variants.clone(),
            disabled_variants: self.disabled_variants.clone(),
            extensions,
            configure_args: self.configure_args.clone(),
            env: self.env.clone(),
            ini: self.ini.clone(),
            production_ini: self.production_ini,
            static_build: self.static_build,
            lib_paths: self.lib_paths.clone(),
        }
    }

    pub fn clear_failed_extension(&mut self, ext_name: &str, raw_spec: Option<&str>) -> bool {
        let before = self.failed_extensions.len();
        self.failed_extensions.retain(|entry| {
            let entry_name = crate::ext::ExtSpec::parse(entry)
                .ok()
                .map(|s| s.display_name());
            let matches_name = entry.eq_ignore_ascii_case(ext_name)
                || entry_name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(ext_name));
            let matches_spec = raw_spec.is_some_and(|spec| entry.eq_ignore_ascii_case(spec));
            !(matches_name || matches_spec)
        });
        self.failed_extensions.len() != before
    }

    pub fn upsert_extension(&mut self, ext: InstalledExtension) {
        self.clear_failed_extension(&ext.name, Some(&ext.spec));
        if let Some(existing) = self
            .extensions
            .iter_mut()
            .find(|e| e.name.eq_ignore_ascii_case(&ext.name))
        {
            *existing = ext;
        } else {
            self.extensions.push(ext);
            self.extensions.sort_by(|a, b| a.name.cmp(&b.name));
        }
    }

    pub fn remove_extension(&mut self, name: &str) -> bool {
        let before = self.extensions.len();
        self.extensions
            .retain(|e| !e.name.eq_ignore_ascii_case(name));
        let removed_failed = self.clear_failed_extension(name, None);
        self.extensions.len() != before || removed_failed
    }
}

/// Project-local configuration stored in `.phpup.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectConfig {
    #[serde(default)]
    pub php: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub sapis: Option<Vec<String>>,
    #[serde(default)]
    pub variants: Vec<String>,
    #[serde(default)]
    pub disabled_variants: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub ini: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lib_paths: Vec<String>,
}

impl ProjectConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;
        toml::from_str(&raw).with_context(|| format!("Failed to parse {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn config_round_trips_and_preserves_defaults() {
        let tmp = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        let mut cfg = GlobalConfig::load(&paths).unwrap();
        assert_eq!(cfg.default_profile, "default");
        assert!(cfg.profiles.contains_key("default"));
        assert!(cfg.profiles.contains_key("minimal"));

        cfg.keep_distfiles = true;
        cfg.profiles.insert(
            "api".to_owned(),
            BuildProfile {
                sapis: vec!["cli".to_owned()],
                variants: vec!["openssl".to_owned(), "pdo".to_owned()],
                ..Default::default()
            },
        );
        cfg.save(&paths).unwrap();

        let reloaded = GlobalConfig::load(&paths).unwrap();
        assert!(reloaded.keep_distfiles);
        assert!(reloaded.profiles.contains_key("api"));
        assert!(reloaded.profiles.contains_key("default"));
    }

    #[test]
    fn manifest_round_trips_and_converts_to_profile() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("manifest.toml");
        let mut manifest = InstallManifest {
            name: "8.4.5".to_owned(),
            version: "8.4.5".to_owned(),
            source: SourceInfo::Release {
                version: "8.4.5".to_owned(),
                url: "https://www.php.net/distributions/php-8.4.5.tar.xz".to_owned(),
                sha256: Some("abc123".to_owned()),
            },
            installed_at: Timestamp::now(),
            profile: Some("default".to_owned()),
            sapis: vec!["cli".to_owned(), "fpm".to_owned()],
            variants: vec!["intl".to_owned(), "openssl".to_owned()],
            disabled_variants: vec!["pear".to_owned()],
            configure_args: vec!["--enable-dtrace".to_owned()],
            env: BTreeMap::new(),
            extensions: Vec::new(),
            failed_extensions: vec!["imagick".to_owned()],
            ini: BTreeMap::from([("memory_limit".to_owned(), "512M".to_owned())]),
            production_ini: false,
            static_build: false,
            lib_paths: Vec::new(),
        };
        manifest.upsert_extension(InstalledExtension {
            name: "redis".to_owned(),
            spec: "redis@6.4.0".to_owned(),
            version: Some("6.4.0".to_owned()),
            source: "pecl".to_owned(),
            zend: false,
            enabled: true,
            ini_file: Some("20-redis.ini".to_owned()),
            configure_args: Vec::new(),
            lib_paths: Vec::new(),
        });
        manifest.save(&path).unwrap();

        let loaded = InstallManifest::load(&path).unwrap();
        assert_eq!(loaded.name, "8.4.5");
        assert_eq!(loaded.extensions.len(), 1);
        assert_eq!(loaded.failed_extensions, vec!["imagick"]);
        let profile = loaded.to_profile();
        assert_eq!(profile.extensions, vec!["redis@6.4.0", "imagick"]);
        assert_eq!(
            profile.ini.get("memory_limit").map(String::as_str),
            Some("512M")
        );

        let mut cleared = loaded;
        cleared.upsert_extension(InstalledExtension {
            name: "imagick".to_owned(),
            spec: "github:Imagick/imagick".to_owned(),
            version: Some("HEAD".to_owned()),
            source: "github".to_owned(),
            zend: false,
            enabled: true,
            ini_file: Some("20-imagick.ini".to_owned()),
            configure_args: Vec::new(),
            lib_paths: Vec::new(),
        });
        assert_eq!(cleared.failed_extensions, Vec::<String>::new());
    }

    #[test]
    fn deserializes_legacy_chrono_rfc3339_timestamp() {
        let toml_text = r#"
name = "8.4.5"
version = "8.4.5"
installed_at = "2025-03-14T12:34:56.789012345Z"

[source]
type = "release"
version = "8.4.5"
url = "https://www.php.net/distributions/php-8.4.5.tar.xz"
"#;
        let loaded: InstallManifest = toml::from_str(toml_text).unwrap();
        assert_eq!(loaded.failed_extensions, Vec::<String>::new());
        assert_eq!(
            loaded
                .installed_at
                .strftime("%Y-%m-%d %H:%M UTC")
                .to_string(),
            "2025-03-14 12:34 UTC"
        );
    }
}
