use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use console::{style, Term};
use indicatif::{ProgressBar, ProgressStyle};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{GlobalConfig, SourceInfo};
use crate::paths::PhpUpPaths;
use crate::semver::{Constraint, PhpVersion};
use crate::ui;

pub const MIN_SUPPORTED_PHP: PhpVersion = PhpVersion::new(7, 4, 0);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhpRelease {
    pub version: PhpVersion,
    pub filename: String,
    pub url: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub md5: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub museum: bool,
    #[serde(default)]
    pub security: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseCache {
    pub fetched_at: DateTime<Utc>,
    pub releases: Vec<PhpRelease>,
}

impl ReleaseCache {
    pub fn load(paths: &PhpUpPaths) -> Result<Option<Self>> {
        let file = paths.releases_cache_file();
        if !file.is_file() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read release cache {}", file.display()))?;
        let cache = serde_json::from_str(&raw)
            .with_context(|| format!("Failed to parse release cache {}", file.display()))?;
        Ok(Some(cache))
    }

    pub fn save(&self, paths: &PhpUpPaths) -> Result<()> {
        paths.ensure_base_dirs()?;
        let file = paths.releases_cache_file();
        let json = serde_json::to_string_pretty(self)?;
        let tmp = file.with_file_name(format!("releases.json.tmp.{}", std::process::id()));
        fs::write(&tmp, json).with_context(|| format!("Failed to write {}", tmp.display()))?;
        fs::rename(&tmp, &file).with_context(|| {
            let _ = fs::remove_file(&tmp);
            format!("Failed to rename {} to {}", tmp.display(), file.display())
        })?;
        Ok(())
    }

    pub fn is_stale(&self, ttl_hours: u64) -> bool {
        let age = Utc::now().signed_duration_since(self.fetched_at);
        age.num_seconds() < 0 || age.num_seconds() as u64 >= ttl_hours.saturating_mul(3600)
    }

    pub fn sorted_releases(&self) -> Vec<&PhpRelease> {
        let mut refs: Vec<&PhpRelease> = self
            .releases
            .iter()
            .filter(|r| r.version >= MIN_SUPPORTED_PHP)
            .collect();
        refs.sort_by(|a, b| b.version.cmp(&a.version));
        refs
    }

    pub fn latest_overall(&self) -> Option<&PhpRelease> {
        self.sorted_releases().into_iter().next()
    }

    pub fn latest_matching(&self, constraint: &Constraint) -> Option<&PhpRelease> {
        self.sorted_releases()
            .into_iter()
            .find(|r| constraint.matches(&r.version))
    }

    pub fn latest_in_minor(&self, major: u32, minor: u32) -> Option<&PhpRelease> {
        self.sorted_releases()
            .into_iter()
            .find(|r| r.version.major == major && r.version.minor == minor)
    }

    pub fn find_exact(&self, version: &PhpVersion) -> Option<&PhpRelease> {
        self.releases.iter().find(|r| &r.version == version)
    }
}

pub fn http_client() -> Result<Client> {
    Client::builder()
        .user_agent(concat!("phpup/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .build()
        .context("Failed to construct HTTP client")
}

#[derive(Debug, Deserialize)]
struct RawReleaseEntry {
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    source: Vec<RawSource>,
    #[serde(default)]
    museum: bool,
    #[serde(default)]
    tags: Vec<String>,
    // php.net returns either a bool (`true`) or an object (`{"English": "/releases/..."}`).
    #[serde(default, rename = "announcement")]
    _announcement: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct RawSource {
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    md5: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

/// Parse a php.net `/releases/index.php?json&version=<major>&max=...` response payload.
pub fn parse_php_net_releases_json(json_str: &str) -> Result<Option<Vec<PhpRelease>>> {
    let val: serde_json::Value =
        serde_json::from_str(json_str).context("Invalid JSON from php.net releases API")?;
    let Some(obj) = val.as_object() else {
        return Ok(None);
    };
    if obj.contains_key("error") || obj.is_empty() {
        return Ok(None);
    }

    let mut releases = Vec::new();
    for (ver_key, entry_val) in obj {
        let Ok(version) = PhpVersion::from_str(ver_key) else {
            continue;
        };
        if version < MIN_SUPPORTED_PHP {
            continue;
        }
        let Ok(entry) = serde_json::from_value::<RawReleaseEntry>(entry_val.clone()) else {
            continue;
        };
        let Some(src) = pick_preferred_source(&entry.source) else {
            continue;
        };
        let Some(filename) = src.filename.clone() else {
            continue;
        };
        let url = if entry.museum {
            format!("https://museum.php.net/php{}/{}", version.major, filename)
        } else {
            format!("https://www.php.net/distributions/{filename}")
        };
        let security = entry
            .tags
            .iter()
            .any(|t| t.eq_ignore_ascii_case("security"));
        releases.push(PhpRelease {
            version,
            filename,
            url,
            sha256: src.sha256.clone(),
            md5: src.md5.clone(),
            date: src.date.clone().or(entry.date),
            museum: entry.museum,
            security,
        });
    }

    Ok(Some(releases))
}

fn pick_preferred_source(sources: &[RawSource]) -> Option<&RawSource> {
    for suffix in [".tar.xz", ".tar.bz2", ".tar.gz"] {
        if let Some(s) = sources
            .iter()
            .find(|s| s.filename.as_deref().is_some_and(|f| f.ends_with(suffix)))
        {
            return Some(s);
        }
    }
    sources.first()
}

pub fn fetch_remote_releases(client: &Client) -> Result<ReleaseCache> {
    let mut by_version: BTreeMap<PhpVersion, PhpRelease> = BTreeMap::new();
    // Dynamically probe major versions starting from 7 upward so PHP 9+ works without code edits.
    let mut major: u32 = 7;
    loop {
        let url = format!("https://www.php.net/releases/index.php?json&version={major}&max=1000");
        let resp = client
            .get(&url)
            .send()
            .with_context(|| format!("Failed to fetch PHP {major} releases from {url}"))?;
        if !resp.status().is_success() {
            if major > 8 {
                break;
            }
            return Err(anyhow!(
                "php.net returned HTTP {} for {}",
                resp.status(),
                url
            ));
        }
        let body = resp.text()?;
        match parse_php_net_releases_json(&body)? {
            Some(list) => {
                for rel in list {
                    by_version.insert(rel.version.clone(), rel);
                }
            }
            None => break,
        }
        major += 1;
        if major > 30 {
            break;
        }
    }

    let mut releases: Vec<PhpRelease> = by_version.into_values().collect();
    releases.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(ReleaseCache {
        fetched_at: Utc::now(),
        releases,
    })
}

pub fn load_or_fetch_releases(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    force_refresh: bool,
) -> Result<ReleaseCache> {
    let cached = ReleaseCache::load(paths).unwrap_or(None);
    if !force_refresh {
        if let Some(ref c) = cached {
            if !c.is_stale(cfg.release_cache_ttl_hours) {
                return Ok(c.clone());
            }
        }
    }

    let client = http_client()?;
    match ui::with_spinner("Fetching release list from php.net", || {
        fetch_remote_releases(&client)
    }) {
        Ok(fresh) => {
            let _ = fresh.save(paths);
            Ok(fresh)
        }
        Err(err) => {
            if let Some(stale) = cached {
                eprintln!(
                    "warning: failed to refresh release list ({err}); using cached data from {}",
                    stale.fetched_at.format("%Y-%m-%d %H:%M UTC")
                );
                Ok(stale)
            } else {
                Err(err)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedSpec {
    pub version: PhpVersion,
    pub default_name: String,
    pub source: SourceInfo,
    pub filename: String,
}

/// Resolve an install spec: `latest`, `8.4`, `8.4.5`, `8.4.0RC1`, `github:owner/repo@ref`, or URL.
pub fn resolve_install_spec(
    spec: &str,
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    force_refresh: bool,
) -> Result<ResolvedSpec> {
    let trimmed = spec.trim();

    // Direct URL
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let filename = trimmed
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("php-src.tar.gz")
            .to_owned();
        let version =
            extract_version_from_url(&filename).unwrap_or_else(|| PhpVersion::new(8, 0, 0));
        let default_name = version.to_string();
        return Ok(ResolvedSpec {
            version,
            default_name,
            source: SourceInfo::Url {
                url: trimmed.to_owned(),
            },
            filename,
        });
    }

    // GitHub shorthand: `github:owner/repo@ref` or `github:owner/repo`
    if let Some(gh) = trimmed
        .strip_prefix("github:")
        .or_else(|| trimmed.strip_prefix("github.com/"))
    {
        let (repo, reference) = match gh.split_once('@') {
            Some((r, rf)) => (r.trim(), rf.trim()),
            None => (gh.trim(), "master"),
        };
        let url = format!("https://github.com/{repo}/archive/{reference}.tar.gz");
        let sanitized_ref = reference.trim_start_matches("php-").replace('/', "-");
        let owner = repo.split('/').next().unwrap_or("custom");
        let default_name = if repo.eq_ignore_ascii_case("php/php-src") {
            sanitized_ref.clone()
        } else {
            format!("{owner}-{sanitized_ref}")
        };
        let version = PhpVersion::from_str(&sanitized_ref).unwrap_or_else(|_| {
            if sanitized_ref.eq_ignore_ascii_case("master")
                || sanitized_ref.eq_ignore_ascii_case("main")
            {
                PhpVersion::new(9, 0, 0)
            } else {
                PhpVersion::from_str(sanitized_ref.trim_start_matches("PHP-"))
                    .unwrap_or_else(|_| PhpVersion::new(8, 5, 0))
            }
        });
        let filename = format!("php-{default_name}.tar.gz");
        return Ok(ResolvedSpec {
            version,
            default_name,
            source: SourceInfo::Github {
                repo: repo.to_owned(),
                reference: reference.to_owned(),
                url,
            },
            filename,
        });
    }

    let cleaned = trimmed.strip_prefix("php-").unwrap_or(trimmed);

    // Pre-release tags (alpha/beta/RC) come from GitHub tags on php/php-src.
    if let Ok(parsed) = PhpVersion::from_str(cleaned) {
        if parsed.is_prerelease() {
            let tag = format!("php-{parsed}");
            let url = format!("https://github.com/php/php-src/archive/refs/tags/{tag}.tar.gz");
            return Ok(ResolvedSpec {
                version: parsed.clone(),
                default_name: parsed.to_string(),
                source: SourceInfo::Github {
                    repo: "php/php-src".to_owned(),
                    reference: tag.clone(),
                    url,
                },
                filename: format!("{tag}.tar.gz"),
            });
        }
    }

    let cache = load_or_fetch_releases(paths, cfg, force_refresh)?;

    let release = if cleaned.eq_ignore_ascii_case("latest") {
        cache
            .latest_overall()
            .ok_or_else(|| anyhow!("No PHP releases found in release cache"))?
    } else if let Some((maj, min)) = parse_major_minor(cleaned) {
        cache
            .latest_in_minor(maj, min)
            .ok_or_else(|| anyhow!("No PHP {maj}.{min}.x release found (>= 7.4)"))?
    } else if let Ok(maj) = cleaned.parse::<u32>() {
        cache
            .sorted_releases()
            .into_iter()
            .find(|r| r.version.major == maj)
            .ok_or_else(|| anyhow!("No PHP {maj}.x release found (>= 7.4)"))?
    } else {
        let ver = PhpVersion::from_str(cleaned)
            .with_context(|| format!("Invalid PHP version spec: '{spec}'"))?;
        if ver < MIN_SUPPORTED_PHP {
            return Err(anyhow!(
                "phpup v1 targets PHP >= {MIN_SUPPORTED_PHP} (requested {ver})"
            ));
        }
        cache
            .find_exact(&ver)
            .ok_or_else(|| anyhow!("PHP release {ver} was not found on php.net (try --refresh)"))?
    };

    Ok(ResolvedSpec {
        version: release.version.clone(),
        default_name: release.version.to_string(),
        source: SourceInfo::Release {
            version: release.version.to_string(),
            url: release.url.clone(),
            sha256: release.sha256.clone(),
        },
        filename: release.filename.clone(),
    })
}

fn parse_major_minor(s: &str) -> Option<(u32, u32)> {
    let mut parts = s.split('.');
    let maj = parts.next()?.parse::<u32>().ok()?;
    let min = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((maj, min))
}

fn extract_version_from_url(filename: &str) -> Option<PhpVersion> {
    let base = filename
        .strip_prefix("php-")
        .unwrap_or(filename)
        .trim_end_matches(".tar.xz")
        .trim_end_matches(".tar.bz2")
        .trim_end_matches(".tar.gz")
        .trim_end_matches(".tgz");
    PhpVersion::from_str(base).ok()
}

pub fn download_file(
    client: &Client,
    url: &str,
    dest: &Path,
    expected_sha256: Option<&str>,
    label: &str,
) -> Result<PathBuf> {
    if dest.is_file() {
        if let Some(expected) = expected_sha256 {
            let actual = sha256_file(dest)?;
            if actual.eq_ignore_ascii_case(expected) {
                return Ok(dest.to_path_buf());
            }
            eprintln!(
                "Cached file {} failed SHA-256 verification; re-downloading",
                dest.display()
            );
            let _ = fs::remove_file(dest);
        } else {
            return Ok(dest.to_path_buf());
        }
    }

    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }

    let mut resp = client
        .get(url)
        .send()
        .with_context(|| format!("Failed to download {url}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("Download failed for {url}: HTTP {}", resp.status()));
    }

    // Never save an HTML error/challenge page as a source tarball.
    if let Some(ct) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        if ct.contains("text/html")
            && (url.contains(".tar")
                || Path::new(url).extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("tgz") || e.eq_ignore_ascii_case("zip")
                }))
        {
            return Err(anyhow!(
                "Expected archive from {url}, but server returned Content-Type: {ct}"
            ));
        }
    }

    let start = Instant::now();
    let total_size = resp.content_length().unwrap_or(0);
    let is_tty = Term::stderr().is_term();
    let pb = if is_tty && total_size > 0 {
        let bar = ProgressBar::new(total_size);
        bar.set_style(
            ProgressStyle::with_template(
                "{msg} [{bar:32.cyan/blue}] {bytes}/{total_bytes} ({bytes_per_sec}, {eta})",
            )
            .unwrap_or_else(|_| ProgressStyle::default_bar())
            .progress_chars("=> "),
        );
        bar.set_message(format!("Downloading {label}"));
        bar
    } else if is_tty {
        let bar = ProgressBar::new_spinner();
        bar.set_style(
            ProgressStyle::with_template("{spinner:.cyan} {msg} {bytes} ({bytes_per_sec})")
                .unwrap_or_else(|_| ProgressStyle::default_spinner()),
        );
        bar.set_message(format!("Downloading {label}"));
        bar.enable_steady_tick(Duration::from_millis(80));
        bar
    } else {
        eprintln!("==> Downloading {label}...");
        ProgressBar::hidden()
    };

    let part_path = dest.with_file_name(format!(
        "{}.part.{}",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download"),
        std::process::id()
    ));
    let mut out = File::create(&part_path)
        .with_context(|| format!("Failed to create {}", part_path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total_bytes = 0u64;

    loop {
        if ui::is_interrupted() {
            pb.finish_and_clear();
            ui::restore_cursor();
            let _ = fs::remove_file(&part_path);
            return Err(anyhow!("Download interrupted by signal"));
        }
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        total_bytes += n as u64;
        pb.inc(n as u64);
    }
    out.flush()?;
    pb.finish_and_clear();

    let digest = hex::encode(hasher.finalize());
    if let Some(expected) = expected_sha256 {
        if !digest.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&part_path);
            return Err(anyhow!(
                "SHA-256 mismatch for {url}: expected {expected}, got {digest}"
            ));
        }
    }

    fs::rename(&part_path, dest).with_context(|| {
        format!(
            "Failed to move {} to {}",
            part_path.display(),
            dest.display()
        )
    })?;
    eprintln!(
        "{} Downloaded {label} ({}, {})",
        style("✓").green().bold(),
        crate::clean::format_bytes(total_bytes),
        ui::format_duration(start.elapsed())
    );
    Ok(dest.to_path_buf())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_php_net_json_with_bool_and_object_announcements() {
        let sample = r#"{
            "8.6.1": {
                "announcement": true,
                "tags": ["security"],
                "date": "17 Dec 2026",
                "source": [
                    { "filename": "php-8.6.1.tar.gz", "sha256": "aaa", "date": "17 Dec 2026" },
                    { "filename": "php-8.6.1.tar.xz", "sha256": "bbb", "date": "17 Dec 2026" }
                ]
            },
            "7.4.33": {
                "announcement": { "English": "/releases/7_4_33.php" },
                "tags": ["security"],
                "date": "03 Nov 2022",
                "museum": false,
                "source": [
                    { "filename": "php-7.4.33.tar.bz2", "sha256": "ccc", "date": "03 Nov 2022" }
                ]
            },
            "7.3.33": {
                "announcement": { "English": "/releases/7_3_33.php" },
                "source": [
                    { "filename": "php-7.3.33.tar.xz", "sha256": "ddd" }
                ]
            }
        }"#;

        let releases = parse_php_net_releases_json(sample).unwrap().unwrap();
        assert_eq!(releases.len(), 2); // 7.3.33 filtered out (< 7.4.0)
        let r86 = releases
            .iter()
            .find(|r| r.version == PhpVersion::new(8, 6, 1))
            .unwrap();
        assert_eq!(r86.filename, "php-8.6.1.tar.xz");
        assert_eq!(r86.sha256.as_deref(), Some("bbb"));
        assert!(r86.security);
    }

    #[test]
    fn handles_php_net_error_sentinel() {
        let parsed = parse_php_net_releases_json(r#"{"error":"Unknown version"}"#).unwrap();
        assert!(parsed.is_none());
    }

    #[test]
    fn resolves_prerelease_and_github_specs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        let cfg = GlobalConfig::default();

        let rc = resolve_install_spec("8.4.0RC1", &paths, &cfg, false).unwrap();
        assert_eq!(rc.default_name, "8.4.0RC1");
        assert!(matches!(rc.source, SourceInfo::Github { .. }));

        let gh = resolve_install_spec("github:php/php-src@master", &paths, &cfg, false).unwrap();
        assert_eq!(gh.default_name, "master");
    }
}
