use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::Result;
use console::style;

use crate::paths::PhpUpPaths;

fn is_active_staging_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some((_, pid_str)) = name.rsplit_once('-') else {
        return false;
    };
    let Ok(pid) = pid_str.parse::<u32>() else {
        return false;
    };
    if pid == std::process::id() {
        return true;
    }
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[derive(Debug, Clone, Default)]
pub struct CleanOptions {
    pub distfiles: bool,
    pub logs: bool,
    pub cache: bool,
    pub all: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CleanReport {
    pub reclaimed_bytes: u64,
    pub removed_paths: Vec<String>,
}

pub fn clean(paths: &PhpUpPaths, opts: &CleanOptions) -> Result<CleanReport> {
    let mut targets: Vec<(&str, std::path::PathBuf, bool)> = Vec::new();

    // Always include orphaned build staging dirs in tmp/.
    targets.push(("tmp", paths.tmp_dir(), true));

    if opts.all || opts.distfiles {
        targets.push(("distfiles", paths.distfiles_dir(), true));
    }
    if opts.all || opts.logs {
        targets.push(("logs", paths.logs_dir(), true));
    }
    if opts.all || opts.cache {
        targets.push(("releases cache", paths.releases_cache_file(), false));
    }

    let mut report = CleanReport::default();
    let mut skipped_active = 0usize;

    for (label, target, is_dir_contents) in targets {
        if !target.exists() {
            continue;
        }
        let mut bytes = 0u64;
        if opts.dry_run {
            if is_dir_contents && target.is_dir() {
                for entry in fs::read_dir(&target)? {
                    let p = entry?.path();
                    if label == "tmp" && is_active_staging_dir(&p) {
                        skipped_active += 1;
                        continue;
                    }
                    bytes = bytes.saturating_add(path_size(&p));
                }
            } else {
                bytes = path_size(&target);
            }
            if bytes == 0 && !target.is_file() {
                continue;
            }
            println!(
                "Would clean {:<16} {} ({})",
                label,
                target.display(),
                format_bytes(bytes)
            );
        } else {
            if is_dir_contents && target.is_dir() {
                for entry in fs::read_dir(&target)? {
                    let entry = entry?;
                    let p = entry.path();
                    if label == "tmp" && is_active_staging_dir(&p) {
                        skipped_active += 1;
                        continue;
                    }
                    bytes = bytes.saturating_add(path_size(&p));
                    if p.is_dir() {
                        fs::remove_dir_all(&p)?;
                    } else {
                        fs::remove_file(&p)?;
                    }
                }
            } else if target.is_file() {
                bytes = path_size(&target);
                fs::remove_file(&target)?;
            }
            if bytes == 0 && !target.is_file() {
                continue;
            }
            println!(
                "Cleaned {:<16} {} ({})",
                label,
                target.display(),
                format_bytes(bytes)
            );
        }

        report.reclaimed_bytes += bytes;
        report.removed_paths.push(target.display().to_string());
    }

    if skipped_active > 0 {
        eprintln!(
            "{} Skipped {skipped_active} active build staging director{} (process still running).",
            style("note:").dim(),
            if skipped_active == 1 { "y" } else { "ies" }
        );
    }

    if report.removed_paths.is_empty() {
        println!("Nothing to clean.");
    } else if opts.dry_run {
        println!(
            "{} Total reclaimable: {}",
            style("Dry run:").bold(),
            format_bytes(report.reclaimed_bytes)
        );
    } else {
        println!(
            "{} Reclaimed {}",
            style("✓").green().bold(),
            format_bytes(report.reclaimed_bytes)
        );
    }

    Ok(report)
}

pub fn path_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if meta.is_dir() {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                total = total.saturating_add(path_size(&entry.path()));
            }
        }
        return total;
    }
    0
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn clean_dry_run_and_execute() {
        let tmp = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        paths.ensure_base_dirs().unwrap();
        let staged = paths.tmp_dir().join("build-8.4.5-123");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("artifact.o"), vec![0u8; 2048]).unwrap();
        fs::write(paths.logs_dir().join("8.4.5.log"), vec![1u8; 1024]).unwrap();

        let dry = clean(
            &paths,
            &CleanOptions {
                logs: true,
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(dry.reclaimed_bytes, 3072);
        assert!(staged.exists());

        let real = clean(
            &paths,
            &CleanOptions {
                logs: true,
                dry_run: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(real.reclaimed_bytes, 3072);
        assert!(!staged.exists());
        assert!(!paths.logs_dir().join("8.4.5.log").exists());
    }

    #[test]
    fn clean_skips_active_pid_staging_dirs() {
        let tmp = TempDir::new().unwrap();
        let paths = PhpUpPaths::from_root(tmp.path());
        paths.ensure_base_dirs().unwrap();
        let live_dir = paths
            .tmp_dir()
            .join(format!("build-8.4.5-{}", std::process::id()));
        let dead_dir = paths.tmp_dir().join("build-8.4.5-999999");
        fs::create_dir_all(&live_dir).unwrap();
        fs::create_dir_all(&dead_dir).unwrap();
        fs::write(live_dir.join("active.o"), vec![0u8; 512]).unwrap();
        fs::write(dead_dir.join("stale.o"), vec![0u8; 1024]).unwrap();

        let report = clean(
            &paths,
            &CleanOptions {
                dry_run: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(report.reclaimed_bytes, 1024);
        assert!(live_dir.exists());
        assert!(!dead_dir.exists());
    }
}
