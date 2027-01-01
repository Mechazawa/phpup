use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;

use anyhow::{anyhow, Context, Result};
use console::style;
use reqwest::blocking::Client;
use serde::Deserialize;

use crate::builder;
use crate::paths::PhpUpPaths;
use crate::releases;
use crate::semver::PhpVersion;
use crate::ui;

const REPO: &str = "Mechazawa/phpup";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LONG_VERSION: &str = env!("PHPUP_LONG_VERSION");

#[derive(Debug, Clone, Default)]
pub struct SelfUpdateOptions {
    pub version: Option<String>,
    pub check: bool,
    pub force: bool,
    pub verify_attestation: bool,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn target_triple_for(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        _ => Err(anyhow!(
            "No prebuilt phpup binary is available for {os}/{arch}. Install from source with `cargo install --git https://github.com/{REPO}`."
        )),
    }
}

pub fn normalize_tag(spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.starts_with('v') {
        trimmed.to_owned()
    } else {
        format!("v{trimmed}")
    }
}

pub fn parse_sha256sums(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let Some(raw_name) = parts.next() else {
            continue;
        };
        let entry_name = raw_name.trim_start_matches('*');
        if entry_name == filename && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn is_newer_version(current: &str, candidate_tag: &str) -> bool {
    let Ok(cur) = PhpVersion::from_str(current.trim().trim_start_matches('v')) else {
        return false;
    };
    let Ok(cand) = PhpVersion::from_str(candidate_tag.trim().trim_start_matches('v')) else {
        return false;
    };
    cand > cur
}

pub fn detect_package_manager_install(exe: &Path) -> Option<&'static str> {
    let s = exe.to_string_lossy();
    if s.contains("/Cellar/") {
        Some("Homebrew")
    } else if s.starts_with("/usr/bin/") || s.starts_with("/bin/") {
        Some("system package manager")
    } else {
        None
    }
}

fn fetch_release(client: &Client, requested_version: Option<&str>) -> Result<GithubRelease> {
    let api_url = match requested_version {
        Some(v) => format!(
            "https://api.github.com/repos/{REPO}/releases/tags/{}",
            normalize_tag(v)
        ),
        None => format!("https://api.github.com/repos/{REPO}/releases/latest"),
    };

    let mut req = client
        .get(&api_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json");
    if let Ok(tok) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN")) {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            req = req.bearer_auth(trimmed);
        }
    }

    let resp = req
        .send()
        .with_context(|| format!("Failed to query GitHub Releases ({api_url})"))?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "Failed to fetch release metadata from {api_url}: HTTP {}",
            resp.status()
        ));
    }
    resp.json::<GithubRelease>()
        .context("Failed to parse GitHub release metadata")
}

fn verify_provenance(archive_path: &Path, required: bool) -> Result<()> {
    if which::which("gh").is_err() {
        if required {
            return Err(anyhow!(
                "`gh` CLI is required for --verify-attestation (install from https://cli.github.com)"
            ));
        }
        return Ok(());
    }

    let out = Command::new("gh")
        .args(["attestation", "verify"])
        .arg(archive_path)
        .args(["--repo", REPO])
        .output()
        .context("Failed to execute `gh attestation verify`")?;
    if out.status.success() {
        eprintln!(
            "{} Build provenance attestation verified (gh attestation verify)",
            style("✓").green().bold()
        );
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&out.stderr);
    let lower = stderr.to_ascii_lowercase();
    let unauthenticated = lower.contains("not logged")
        || lower.contains("gh auth login")
        || lower.contains("authentication")
        || lower.contains("no token");
    if unauthenticated && !required {
        eprintln!(
            "{} skipped build provenance check (`gh` CLI is not authenticated)",
            style("note:").dim()
        );
        return Ok(());
    }

    Err(anyhow!(
        "Build provenance attestation verification failed: {}",
        stderr.trim()
    ))
}

fn find_extracted_binary(extract_dir: &Path) -> Result<PathBuf> {
    let direct = extract_dir.join("phpup");
    if direct.is_file() {
        return Ok(direct);
    }
    if let Ok(entries) = fs::read_dir(extract_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let nested = p.join("phpup");
                if nested.is_file() {
                    return Ok(nested);
                }
            }
        }
    }
    Err(anyhow!(
        "Downloaded archive did not contain a `phpup` binary"
    ))
}

pub fn run_self_update(paths: &PhpUpPaths, opts: &SelfUpdateOptions) -> Result<()> {
    let target = target_triple_for(std::env::consts::OS, std::env::consts::ARCH)?;
    let client = releases::http_client()?;

    let release = ui::with_spinner("Checking latest phpup release", || {
        fetch_release(&client, opts.version.as_deref())
    })?;
    let tag = release.tag_name.trim().to_owned();

    if opts.check {
        if is_newer_version(CURRENT_VERSION, &tag) {
            println!("Update available: {LONG_VERSION} -> {tag} (run `phpup self-update`)");
        } else {
            println!(
                "{} phpup {LONG_VERSION} is up to date.",
                style("✓").green().bold()
            );
        }
        return Ok(());
    }

    if opts.version.is_none() && !opts.force && !is_newer_version(CURRENT_VERSION, &tag) {
        println!(
            "{} phpup {LONG_VERSION} is already up to date.",
            style("✓").green().bold()
        );
        return Ok(());
    }

    let archive_name = format!("phpup-{tag}-{target}.tar.gz");
    let archive_url = release
        .assets
        .iter()
        .find(|a| a.name == archive_name)
        .map_or_else(
            || format!("https://github.com/{REPO}/releases/download/{tag}/{archive_name}"),
            |a| a.browser_download_url.clone(),
        );
    let checksums_url = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .map_or_else(
            || format!("https://github.com/{REPO}/releases/download/{tag}/SHA256SUMS.txt"),
            |a| a.browser_download_url.clone(),
        );

    paths.ensure_base_dirs()?;
    let stage_dir = paths
        .tmp_dir()
        .join(format!("self-update-{}", std::process::id()));
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)?;
    let _guard = TempDirGuard(stage_dir.clone());

    let checksums_path = stage_dir.join("SHA256SUMS.txt");
    releases::download_file(
        &client,
        &checksums_url,
        &checksums_path,
        None,
        "SHA256SUMS.txt",
    )?;
    let checksums_text = fs::read_to_string(&checksums_path)?;
    let expected_sha256 = parse_sha256sums(&checksums_text, &archive_name).ok_or_else(|| {
        anyhow!("Checksum entry for '{archive_name}' not found in SHA256SUMS.txt")
    })?;

    let archive_path = stage_dir.join(&archive_name);
    releases::download_file(
        &client,
        &archive_url,
        &archive_path,
        Some(&expected_sha256),
        &archive_name,
    )?;
    eprintln!(
        "{} SHA-256 checksum verified ({})",
        style("✓").green().bold(),
        &expected_sha256[..12]
    );

    verify_provenance(&archive_path, opts.verify_attestation)?;

    let extract_dir = stage_dir.join("extract");
    let _ = builder::extract_tarball_into(&archive_path, &extract_dir)?;
    let new_bin = find_extracted_binary(&extract_dir)?;

    let mut perms = fs::metadata(&new_bin)?.permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&new_bin, perms)?;

    // Smoke-test the downloaded binary before replacing the running executable.
    let smoke = Command::new(&new_bin)
        .arg("--version")
        .output()
        .context("Failed to execute downloaded phpup binary")?;
    if !smoke.status.success() {
        return Err(anyhow!(
            "Downloaded phpup binary failed `--version` smoke test: {}",
            String::from_utf8_lossy(&smoke.stderr).trim()
        ));
    }

    let raw_exe = std::env::current_exe().context("Could not determine current executable path")?;
    let exe_path = fs::canonicalize(&raw_exe).unwrap_or(raw_exe);
    if let Some(mgr) = detect_package_manager_install(&exe_path) {
        eprintln!(
            "{} {} appears to be managed by {mgr}",
            style("note:").yellow().bold(),
            exe_path.display()
        );
    }

    let exe_dir = exe_path.parent().ok_or_else(|| {
        anyhow!(
            "Executable path has no parent directory: {}",
            exe_path.display()
        )
    })?;
    let staged_exe = exe_dir.join(format!(".phpup.update.{}", std::process::id()));
    if let Err(err) = fs::copy(&new_bin, &staged_exe) {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            return Err(anyhow!(
                "Permission denied updating {}. Re-run with sudo or reinstall via install.sh.",
                exe_path.display()
            ));
        }
        return Err(err).with_context(|| {
            format!("Failed to stage updated binary at {}", staged_exe.display())
        });
    }
    let mut staged_perms = fs::metadata(&staged_exe)?.permissions();
    staged_perms.set_mode(0o755);
    fs::set_permissions(&staged_exe, staged_perms)?;

    if let Err(err) = fs::rename(&staged_exe, &exe_path) {
        let _ = fs::remove_file(&staged_exe);
        return Err(err).with_context(|| {
            format!(
                "Failed to replace {} with updated binary",
                exe_path.display()
            )
        });
    }

    println!(
        "{} Updated phpup {CURRENT_VERSION} -> {tag} ({})",
        style("✓").green().bold(),
        exe_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_supported_platform_triples() {
        assert_eq!(
            target_triple_for("macos", "aarch64").unwrap(),
            "aarch64-apple-darwin"
        );
        assert_eq!(
            target_triple_for("macos", "x86_64").unwrap(),
            "x86_64-apple-darwin"
        );
        assert_eq!(
            target_triple_for("linux", "x86_64").unwrap(),
            "x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            target_triple_for("linux", "aarch64").unwrap(),
            "aarch64-unknown-linux-gnu"
        );
        assert!(target_triple_for("windows", "x86_64").is_err());
    }

    #[test]
    fn normalizes_tags_and_compares_versions() {
        assert_eq!(normalize_tag("1.1.0"), "v1.1.0");
        assert_eq!(normalize_tag("v1.1.0"), "v1.1.0");
        assert!(is_newer_version("1.0.0", "v1.1.0"));
        assert!(!is_newer_version("1.1.0", "v1.1.0"));
        assert!(!is_newer_version("1.2.0", "v1.1.0"));
    }

    #[test]
    fn parses_sha256sums_lines() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let sums = format!(
            "{hash}  phpup-v1.1.0-x86_64-unknown-linux-gnu.tar.gz\n\
             {hash} *phpup-v1.1.0-aarch64-apple-darwin.tar.gz\n"
        );
        assert_eq!(
            parse_sha256sums(&sums, "phpup-v1.1.0-x86_64-unknown-linux-gnu.tar.gz").as_deref(),
            Some(hash)
        );
        assert_eq!(
            parse_sha256sums(&sums, "phpup-v1.1.0-aarch64-apple-darwin.tar.gz").as_deref(),
            Some(hash)
        );
        assert_eq!(parse_sha256sums(&sums, "other.tar.gz"), None);
    }

    #[test]
    fn detects_package_manager_paths() {
        assert_eq!(
            detect_package_manager_install(Path::new("/opt/homebrew/Cellar/phpup/1.0.0/bin/phpup")),
            Some("Homebrew")
        );
        assert_eq!(
            detect_package_manager_install(Path::new("/usr/bin/phpup")),
            Some("system package manager")
        );
        assert_eq!(
            detect_package_manager_install(Path::new("/home/u/.local/bin/phpup")),
            None
        );
    }
}
