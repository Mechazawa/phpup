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

pub fn unset_ini_value(
    paths: &PhpUpPaths,
    version_name: &str,
    key: &str,
    sapi: Option<&str>,
) -> Result<(PathBuf, bool)> {
    let ini_path = target_ini_path(paths, version_name, sapi, false);
    let mut removed_from_ini = false;
    if ini_path.is_file() {
        let existing = fs::read_to_string(&ini_path)?;
        let (updated, removed) = remove_ini_text(&existing, key);
        if removed {
            fs::write(&ini_path, updated)
                .with_context(|| format!("Failed to write {}", ini_path.display()))?;
            removed_from_ini = true;
        }
    }

    let mut removed_from_manifest = false;
    if sapi.is_none() {
        let manifest_path = paths.version_manifest(version_name);
        if manifest_path.is_file() {
            let mut manifest = InstallManifest::load(&manifest_path)?;
            if manifest.ini.remove(key).is_some() {
                manifest.save(&manifest_path)?;
                removed_from_manifest = true;
            }
        }
    }

    Ok((ini_path, removed_from_ini || removed_from_manifest))
}

fn is_safe_unquoted_ini_literal(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '@' | '+' | '-')
        })
}

fn is_php_ini_constant_expr(value: &str) -> bool {
    let mut depth = 0i32;
    let mut saw_operator = false;
    for ch in value.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            '&' | '|' | '^' | '~' => saw_operator = true,
            c if c.is_ascii_whitespace() || c.is_ascii_alphanumeric() || c == '_' => {}
            _ => return false,
        }
    }
    if depth != 0 || !saw_operator {
        return false;
    }

    let mut saw_operand = false;
    for token in value
        .split(|c: char| c.is_ascii_whitespace() || matches!(c, '&' | '|' | '^' | '~' | '(' | ')'))
    {
        if token.is_empty() {
            continue;
        }
        saw_operand = true;
        let is_digits = token.chars().all(|c| c.is_ascii_digit());
        let is_const = token.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && token
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !is_digits && !is_const {
            return false;
        }
    }
    saw_operand
}

/// Format an INI directive value so only simple literals and PHP bitwise constant expressions
/// (like `E_ALL & ~E_DEPRECATED`) stay unquoted, preventing PHP INI parser errors.
pub fn format_ini_value(value: &str) -> String {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        return value.to_owned();
    }
    if is_safe_unquoted_ini_literal(value) || is_php_ini_constant_expr(value) {
        return value.to_owned();
    }
    let escaped = value.replace('"', "\\\"");
    format!("\"{escaped}\"")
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
    let formatted = format_ini_value(value);
    let mut found = false;
    let mut lines: Vec<String> = content
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if !trimmed.starts_with(';') && !trimmed.starts_with('#') {
                if let Some((lhs, _)) = trimmed.split_once('=') {
                    if lhs.trim() == key {
                        found = true;
                        return format!("{key} = {formatted}");
                    }
                }
            }
            line.to_owned()
        })
        .collect();

    if !found {
        lines.push(format!("{key} = {formatted}"));
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub fn remove_ini_text(content: &str, key: &str) -> (String, bool) {
    let mut removed = false;
    let lines: Vec<&str> = content
        .lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            if !trimmed.starts_with(';') && !trimmed.starts_with('#') {
                if let Some((lhs, _)) = trimmed.split_once('=') {
                    if lhs.trim() == key {
                        removed = true;
                        return false;
                    }
                }
            }
            true
        })
        .collect();
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    (out, removed)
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

    #[test]
    fn quotes_special_values_and_removes_keys() {
        assert_eq!(format_ini_value("/tmp/a b;c.log"), "\"/tmp/a b;c.log\"");
        assert_eq!(format_ini_value("(a) !b"), "\"(a) !b\"");
        assert_eq!(format_ini_value("foo bar"), "\"foo bar\"");
        assert_eq!(format_ini_value("a=b"), "\"a=b\"");
        assert_eq!(format_ini_value("$var"), "\"$var\"");
        assert_eq!(
            format_ini_value("E_ALL & ~E_DEPRECATED"),
            "E_ALL & ~E_DEPRECATED"
        );
        assert_eq!(
            format_ini_value("E_ALL & ~(E_DEPRECATED | E_USER_DEPRECATED)"),
            "E_ALL & ~(E_DEPRECATED | E_USER_DEPRECATED)"
        );
        assert_eq!(format_ini_value("E_ALL & ("), "\"E_ALL & (\"");
        assert_eq!(format_ini_value("(a) & b"), "\"(a) & b\"");
        assert_eq!(format_ini_value("-1"), "-1");
        assert_eq!(format_ini_value("512M"), "512M");
        assert_eq!(format_ini_value("Europe/Amsterdam"), "Europe/Amsterdam");
        assert_eq!(
            format_ini_value("tcp://127.0.0.1:6379"),
            "tcp://127.0.0.1:6379"
        );
        assert_eq!(format_ini_value(""), "\"\"");
        assert_eq!(format_ini_value("\"already\""), "\"already\"");
        assert_eq!(format_ini_value("a\"b;c"), "\"a\\\"b;c\"");

        let with_log = update_ini_text(
            "; comment\nmemory_limit = 512M\n",
            "error_log",
            "/tmp/a b;c.log",
        );
        assert!(with_log.contains("error_log = \"/tmp/a b;c.log\""));

        let (removed_txt, removed) = remove_ini_text(&with_log, "error_log");
        assert!(removed);
        assert!(!removed_txt.contains("error_log"));
        assert!(removed_txt.contains("; comment"));
        assert!(removed_txt.contains("memory_limit = 512M"));
        let (_, removed_again) = remove_ini_text(&removed_txt, "error_log");
        assert!(!removed_again);
    }
}
