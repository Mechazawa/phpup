use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// Deserialize a JSON object into `BTreeMap<String, String>` while also accepting PHP's
/// `json_encode([])` empty array `[]` and skipping non-string map values (e.g. `"ext-pcntl": false`).
fn deserialize_string_map_or_empty_seq<'de, D>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    struct MapOrEmptySeq;

    impl<'de> Visitor<'de> for MapOrEmptySeq {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object or an empty JSON array")
        }

        fn visit_seq<A: SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_type(
                    de::Unexpected::Seq,
                    &"an empty JSON array or object",
                ));
            }
            Ok(BTreeMap::new())
        }

        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, val)) = map.next_entry::<String, serde_json::Value>()? {
                if let Some(s) = val.as_str() {
                    out.insert(key, s.to_owned());
                }
            }
            Ok(out)
        }
    }

    deserializer.deserialize_any(MapOrEmptySeq)
}

/// Deserialize a JSON object into `BTreeMap<String, serde_json::Value>` while accepting `[]`.
fn deserialize_value_map_or_empty_seq<'de, D>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, serde_json::Value>, D::Error>
where
    D: Deserializer<'de>,
{
    struct ValueMapOrEmptySeq;

    impl<'de> Visitor<'de> for ValueMapOrEmptySeq {
        type Value = BTreeMap<String, serde_json::Value>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object or an empty JSON array")
        }

        fn visit_seq<A: SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            if seq.next_element::<de::IgnoredAny>()?.is_some() {
                return Err(de::Error::invalid_type(
                    de::Unexpected::Seq,
                    &"an empty JSON array or object",
                ));
            }
            Ok(BTreeMap::new())
        }

        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, val)) = map.next_entry::<String, serde_json::Value>()? {
                out.insert(key, val);
            }
            Ok(out)
        }
    }

    deserializer.deserialize_any(ValueMapOrEmptySeq)
}

#[derive(Debug, Clone, Default)]
pub struct ComposerRequirements {
    pub php_constraints: Vec<(String, String)>,
    pub extensions: BTreeSet<String>,
    pub platform_override: Option<(String, String)>,
    pub sources: Vec<String>,
}

impl ComposerRequirements {
    pub fn merge(&mut self, other: Self) {
        self.php_constraints.extend(other.php_constraints);
        self.extensions.extend(other.extensions);
        if self.platform_override.is_none() {
            self.platform_override = other.platform_override;
        }
        for s in other.sources {
            if !self.sources.contains(&s) {
                self.sources.push(s);
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct ComposerJson {
    #[serde(default, deserialize_with = "deserialize_string_map_or_empty_seq")]
    require: BTreeMap<String, String>,
    #[serde(
        default,
        rename = "require-dev",
        deserialize_with = "deserialize_string_map_or_empty_seq"
    )]
    require_dev: BTreeMap<String, String>,
    #[serde(default)]
    config: Option<ComposerConfig>,
}

#[derive(Debug, Deserialize)]
struct ComposerConfig {
    #[serde(default, deserialize_with = "deserialize_value_map_or_empty_seq")]
    platform: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ComposerLock {
    #[serde(default, deserialize_with = "deserialize_string_map_or_empty_seq")]
    platform: BTreeMap<String, String>,
    #[serde(
        default,
        rename = "platform-dev",
        deserialize_with = "deserialize_string_map_or_empty_seq"
    )]
    platform_dev: BTreeMap<String, String>,
    #[serde(
        default,
        rename = "platform-overrides",
        deserialize_with = "deserialize_string_map_or_empty_seq"
    )]
    platform_overrides: BTreeMap<String, String>,
    #[serde(default)]
    packages: Vec<ComposerPackage>,
    #[serde(default, rename = "packages-dev")]
    packages_dev: Vec<ComposerPackage>,
}

#[derive(Debug, Deserialize)]
struct ComposerPackage {
    name: String,
    #[serde(default, deserialize_with = "deserialize_string_map_or_empty_seq")]
    require: BTreeMap<String, String>,
}

pub fn parse_composer_json(path: &Path, include_dev: bool) -> Result<ComposerRequirements> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
    let parsed: ComposerJson = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse {}", path.display()))?;

    let mut reqs = ComposerRequirements::default();
    let label = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("composer.json")
        .to_owned();
    reqs.sources.push(label.clone());

    if let Some(cfg) = parsed.config {
        if let Some(val) = cfg.platform.get("php") {
            if let Some(ver) = val.as_str() {
                reqs.platform_override =
                    Some((format!("{label} config.platform.php"), ver.to_owned()));
            }
        }
    }

    collect_req_map(&parsed.require, &label, &mut reqs);
    if include_dev {
        collect_req_map(&parsed.require_dev, &format!("{label} (dev)"), &mut reqs);
    }

    Ok(reqs)
}

pub fn parse_composer_lock(path: &Path, include_dev: bool) -> Result<ComposerRequirements> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
    let parsed: ComposerLock = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse {}", path.display()))?;

    let mut reqs = ComposerRequirements::default();
    let label = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("composer.lock")
        .to_owned();
    reqs.sources.push(label.clone());

    if let Some(php_override) = parsed.platform_overrides.get("php") {
        reqs.platform_override = Some((
            format!("{label} platform-overrides.php"),
            php_override.clone(),
        ));
    }

    collect_req_map(&parsed.platform, &format!("{label} platform"), &mut reqs);
    if include_dev {
        collect_req_map(
            &parsed.platform_dev,
            &format!("{label} platform-dev"),
            &mut reqs,
        );
    }

    for pkg in &parsed.packages {
        collect_req_map(&pkg.require, &pkg.name, &mut reqs);
    }
    if include_dev {
        for pkg in &parsed.packages_dev {
            collect_req_map(&pkg.require, &format!("{} (dev)", pkg.name), &mut reqs);
        }
    }

    Ok(reqs)
}

fn collect_req_map(map: &BTreeMap<String, String>, source: &str, out: &mut ComposerRequirements) {
    for (dep, constraint) in map {
        let lower = dep.to_ascii_lowercase();
        if lower == "php" || (cfg!(target_pointer_width = "64") && lower == "php-64bit") {
            out.php_constraints
                .push((source.to_owned(), constraint.clone()));
        } else if let Some(ext) = lower.strip_prefix("ext-") {
            out.extensions.insert(ext.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_composer_json_with_platform_and_exts() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("composer.json");
        fs::write(
            &path,
            r#"{
                "require": {
                    "php": "^8.2",
                    "ext-intl": "*",
                    "ext-redis": "*"
                },
                "require-dev": {
                    "ext-xdebug": "*"
                },
                "config": {
                    "platform": {
                        "php": "8.3.10"
                    }
                }
            }"#,
        )
        .unwrap();

        let with_dev = parse_composer_json(&path, true).unwrap();
        assert_eq!(
            with_dev.platform_override.as_ref().map(|x| x.1.as_str()),
            Some("8.3.10")
        );
        assert!(with_dev.extensions.contains("intl"));
        assert!(with_dev.extensions.contains("redis"));
        assert!(with_dev.extensions.contains("xdebug"));

        let no_dev = parse_composer_json(&path, false).unwrap();
        assert!(!no_dev.extensions.contains("xdebug"));
    }

    #[test]
    fn parses_composer_lock_packages_and_platform() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("composer.lock");
        fs::write(
            &path,
            r#"{
                "platform": {
                    "php": ">=8.1",
                    "ext-mbstring": "*"
                },
                "platform-dev": {
                    "php": ">=8.2"
                },
                "platform-overrides": {
                    "php": "8.2.20"
                },
                "packages": [
                    {
                        "name": "laravel/framework",
                        "require": {
                            "php": "^8.2",
                            "ext-pdo_pgsql": "*"
                        }
                    },
                    {
                        "name": "vendor/legacy",
                        "require": {
                            "php": "<8.4"
                        }
                    }
                ],
                "packages-dev": [
                    {
                        "name": "phpunit/phpunit",
                        "require": {
                            "php": ">=8.2",
                            "ext-dom": "*"
                        }
                    }
                ]
            }"#,
        )
        .unwrap();

        let reqs = parse_composer_lock(&path, true).unwrap();
        assert_eq!(
            reqs.platform_override.as_ref().map(|x| x.1.as_str()),
            Some("8.2.20")
        );
        assert_eq!(reqs.php_constraints.len(), 5);
        assert!(reqs.extensions.contains("mbstring"));
        assert!(reqs.extensions.contains("pdo_pgsql"));
        assert!(reqs.extensions.contains("dom"));
    }

    #[test]
    fn handles_php_empty_arrays_non_string_values_and_php64bit() {
        let tmp = TempDir::new().unwrap();
        let lock_path = tmp.path().join("composer.lock");
        fs::write(
            &lock_path,
            r#"{
                "platform": [],
                "platform-dev": [],
                "platform-overrides": [],
                "packages": [
                    {
                        "name": "vendor/empty-req",
                        "require": []
                    },
                    {
                        "name": "vendor/sixtyfour",
                        "require": {
                            "php-64bit": "^8.2"
                        }
                    }
                ],
                "packages-dev": []
            }"#,
        )
        .unwrap();

        let lock = parse_composer_lock(&lock_path, true).unwrap();
        if cfg!(target_pointer_width = "64") {
            assert_eq!(lock.php_constraints.len(), 1);
            assert_eq!(lock.php_constraints[0].1, "^8.2");
        }

        let json_path = tmp.path().join("composer.json");
        fs::write(
            &json_path,
            r#"{
                "require": { "php": ">=8.1", "ext-intl": "*" },
                "require-dev": [],
                "config": {
                    "platform": {
                        "php": "8.2.15",
                        "ext-pcntl": false
                    }
                }
            }"#,
        )
        .unwrap();
        let json = parse_composer_json(&json_path, true).unwrap();
        assert_eq!(
            json.platform_override.as_ref().map(|x| x.1.as_str()),
            Some("8.2.15")
        );
        assert!(json.extensions.contains("intl"));

        let empty_platform = tmp.path().join("empty-platform.json");
        fs::write(
            &empty_platform,
            r#"{ "require": [], "config": { "platform": [] } }"#,
        )
        .unwrap();
        assert!(parse_composer_json(&empty_platform, true).is_ok());
    }
}
