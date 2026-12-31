use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{anyhow, Context, Result};

use crate::config::InstallManifest;
use crate::paths::PhpUpPaths;

pub fn list_ini_files(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let php_bin = paths.version_php_bin(version_name);
    let out = Command::new(&php_bin)
        .arg("--ini")
        .output()
        .with_context(|| format!("Failed to execute {} --ini", php_bin.display()))?;
    if out.status.success() {
        print!("{}", String::from_utf8_lossy(&out.stdout));
    } else {
        eprintln!(
            "Base php.ini: {}",
            paths.version_base_ini(version_name).display()
        );
        eprintln!(
            "User overrides: {}",
            paths.version_user_ini(version_name).display()
        );
        eprintln!("Scan dir: {}", paths.version_conf_d(version_name).display());
    }
    Ok(())
}

pub fn target_ini_path(
    paths: &PhpUpPaths,
    version_name: &str,
    sapi: Option<&str>,
    base: bool,
) -> PathBuf {
    if base {
        return paths.version_base_ini(version_name);
    }
    if let Some(s) = sapi {
        return paths.version_sapi_ini(version_name, s);
    }
    paths.version_user_ini(version_name)
}

pub fn set_ini_value(
    paths: &PhpUpPaths,
    version_name: &str,
    key: &str,
    value: &str,
    sapi: Option<&str>,
) -> Result<PathBuf> {
    let ini_path = target_ini_path(paths, version_name, sapi, false);
    upsert_ini_key(&ini_path, key, value)?;

    // Record global user overrides in manifest.toml so `phpup upgrade` carries them forward.
    if sapi.is_none() {
        let manifest_path = paths.version_manifest(version_name);
        if manifest_path.is_file() {
            let mut manifest = InstallManifest::load(&manifest_path)?;
            manifest.ini.insert(key.to_owned(), value.to_owned());
            manifest.save(&manifest_path)?;
        }
    }

    Ok(ini_path)
}

pub fn upsert_ini_key(path: &Path, key: &str, value: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }
    let existing = if path.is_file() {
        fs::read_to_string(path)?
    } else {
        "; Managed by phpup (preserved across upgrades)\n".to_owned()
    };

    let updated = update_ini_text(&existing, key, value);
    fs::write(path, updated).with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

pub fn update_ini_text(content: &str, key: &str, value: &str) -> String {
    let mut found = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if !trimmed.starts_with(';') && !trimmed.starts_with('#') {
                if let Some((lhs, _)) = trimmed.split_once('=') {
                    if lhs.trim() == key {
                        found = true;
                        return format!("{key} = {value}");
                    }
                }
            }
            line.to_owned()
        })
        .collect();

    if !found {
        lines.push(format!("{key} = {value}"));
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub fn open_in_editor(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        fs::write(path, "; Managed by phpup\n")?;
    }

    let editor = env::var("VISUAL")
        .or_else(|_| env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_owned());
    let parts =
        shlex::split(&editor).ok_or_else(|| anyhow!("Could not parse editor command: {editor}"))?;
    let (bin, args) = parts
        .split_first()
        .ok_or_else(|| anyhow!("Empty editor command"))?;

    let status = Command::new(bin)
        .args(args)
        .arg(path)
        .status()
        .with_context(|| format!("Failed to launch editor '{editor}'"))?;
    if !status.success() {
        return Err(anyhow!("Editor '{editor}' exited with status {status}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_existing_or_appends_ini_key() {
        let initial = "; comment\nmemory_limit = 128M\n; max_execution_time = 30\n";
        let updated = update_ini_text(initial, "memory_limit", "512M");
        assert!(updated.contains("memory_limit = 512M"));
        assert!(!updated.contains("128M"));

        let appended = update_ini_text(&updated, "max_execution_time", "120");
        assert!(appended.contains("; max_execution_time = 30"));
        assert!(appended.contains("\nmax_execution_time = 120\n"));
    }
}
