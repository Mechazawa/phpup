use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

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
    #[serde(default)]
    require: BTreeMap<String, String>,
    #[serde(default, rename = "require-dev")]
    require_dev: BTreeMap<String, String>,
    #[serde(default)]
    config: Option<ComposerConfig>,
}

#[derive(Debug, Deserialize)]
struct ComposerConfig {
    #[serde(default)]
    platform: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ComposerLock {
    #[serde(default)]
    platform: BTreeMap<String, String>,
    #[serde(default, rename = "platform-dev")]
    platform_dev: BTreeMap<String, String>,
    #[serde(default, rename = "platform-overrides")]
    platform_overrides: BTreeMap<String, String>,
    #[serde(default)]
    packages: Vec<ComposerPackage>,
    #[serde(default, rename = "packages-dev")]
    packages_dev: Vec<ComposerPackage>,
}

#[derive(Debug, Deserialize)]
struct ComposerPackage {
    name: String,
    #[serde(default)]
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
        if lower == "php" {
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
}
