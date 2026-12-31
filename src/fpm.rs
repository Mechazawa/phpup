use std::fs;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use console::style;

use crate::ini;
use crate::paths::PhpUpPaths;

fn require_fpm_bin(paths: &PhpUpPaths, version_name: &str) -> Result<std::path::PathBuf> {
    let bin = paths.version_fpm_bin(version_name);
    if !bin.is_file() {
        return Err(anyhow!(
            "PHP '{version_name}' does not have php-fpm installed (expected {})",
            bin.display()
        ));
    }
    Ok(bin)
}

fn read_pid(paths: &PhpUpPaths, version_name: &str) -> Option<u32> {
    let pid_file = paths.version_fpm_pid(version_name);
    let raw = fs::read_to_string(pid_file).ok()?;
    raw.trim().parse::<u32>().ok()
}

fn is_pid_running(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn is_running(paths: &PhpUpPaths, version_name: &str) -> bool {
    read_pid(paths, version_name).is_some_and(is_pid_running)
}

pub fn start(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let fpm_bin = require_fpm_bin(paths, version_name)?;
    if let Some(pid) = read_pid(paths, version_name) {
        if is_pid_running(pid) {
            println!("php-fpm ({version_name}) is already running (pid {pid}).");
            return Ok(());
        }
    }

    let conf = paths.version_fpm_conf(version_name);
    if !conf.is_file() {
        return Err(anyhow!(
            "php-fpm config not found at {}. Run `phpup fpm config {version_name}` or reinstall with `--sapi cli,fpm`.",
            conf.display()
        ));
    }

    let run_dir = paths.version_run_dir(version_name);
    let log_dir = paths.version_dir(version_name).join("var").join("log");
    fs::create_dir_all(&run_dir)?;
    fs::create_dir_all(&log_dir)?;
    let pid_file = paths.version_fpm_pid(version_name);

    let mut cmd = Command::new(&fpm_bin);
    cmd.args(["--fpm-config"])
        .arg(&conf)
        .args(["--pid"])
        .arg(&pid_file);

    let base_ini = paths.version_base_ini(version_name);
    if base_ini.is_file() {
        cmd.arg("--php-ini").arg(&base_ini);
    }

    let status = cmd
        .status()
        .with_context(|| format!("Failed to start {}", fpm_bin.display()))?;
    if !status.success() {
        return Err(anyhow!("php-fpm ({version_name}) failed to start"));
    }

    let deadline = Instant::now() + Duration::from_secs(1);
    let mut started_pid = None;
    while Instant::now() < deadline {
        if let Some(pid) = read_pid(paths, version_name) {
            if is_pid_running(pid) {
                started_pid = Some(pid);
                break;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }

    if let Some(pid) = started_pid {
        println!(
            "{} Started php-fpm for {version_name} (pid {pid}, socket: {})",
            style("✓").green().bold(),
            paths.version_fpm_sock(version_name).display()
        );
    } else {
        println!(
            "{} Started php-fpm for {version_name} (socket: {})",
            style("✓").green().bold(),
            paths.version_fpm_sock(version_name).display()
        );
    }
    Ok(())
}

pub fn stop(paths: &PhpUpPaths, version_name: &str, force: bool) -> Result<()> {
    let Some(pid) = read_pid(paths, version_name) else {
        let _ = fs::remove_file(paths.version_fpm_sock(version_name));
        println!("php-fpm ({version_name}) is not running.");
        return Ok(());
    };
    if is_pid_running(pid) {
        let status = Command::new("kill")
            .arg(pid.to_string())
            .status()
            .context("Failed to signal php-fpm process")?;
        if !status.success() {
            return Err(anyhow!("Failed to stop php-fpm pid {pid}"));
        }
        // Wait up to 5s for the process to exit cleanly so `restart()` never races on socket bind.
        let deadline = Instant::now() + Duration::from_secs(5);
        while is_pid_running(pid) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        if is_pid_running(pid) {
            if force {
                let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
                let kill_deadline = Instant::now() + Duration::from_secs(2);
                while is_pid_running(pid) && Instant::now() < kill_deadline {
                    thread::sleep(Duration::from_millis(50));
                }
                if is_pid_running(pid) {
                    return Err(anyhow!(
                        "php-fpm ({version_name}, pid {pid}) did not exit even after SIGKILL"
                    ));
                }
                println!("Force-stopped php-fpm ({version_name}, pid {pid}).");
            } else {
                return Err(anyhow!(
                    "php-fpm ({version_name}, pid {pid}) did not exit within 5s (retry with `--force` or `kill -9 {pid}`)"
                ));
            }
        } else {
            println!("Stopped php-fpm ({version_name}, pid {pid}).");
        }
    } else {
        println!("Removed stale PID file for php-fpm ({version_name}).");
    }
    let _ = fs::remove_file(paths.version_fpm_pid(version_name));
    let _ = fs::remove_file(paths.version_fpm_sock(version_name));
    Ok(())
}

pub fn restart(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    stop(paths, version_name, false)?;
    start(paths, version_name)
}

pub fn status(paths: &PhpUpPaths, version_name: Option<&str>, all: bool) -> Result<()> {
    let targets: Vec<String> = if all {
        paths
            .list_installed_versions()?
            .into_iter()
            .map(|v| v.name)
            .collect()
    } else if version_name.is_some() {
        vec![paths.require_active_or_selected(version_name)?]
    } else {
        let mut list = Vec::new();
        if let Ok(active) = paths.require_active_or_selected(None) {
            list.push(active);
        }
        for v in paths.list_installed_versions()? {
            if is_running(paths, &v.name) && !list.contains(&v.name) {
                list.push(v.name);
            }
        }
        if list.is_empty() {
            println!("No php-fpm pools running (no active PHP selected).");
            return Ok(());
        }
        list
    };

    if targets.is_empty() {
        println!("No PHP versions installed.");
        return Ok(());
    }

    for name in targets {
        if !paths.version_fpm_bin(&name).is_file() {
            println!("{name:<15} no fpm binary");
            continue;
        }
        match read_pid(paths, &name) {
            Some(pid) if is_pid_running(pid) => {
                let err_log = paths
                    .version_dir(&name)
                    .join("var")
                    .join("log")
                    .join("php-fpm.log");
                println!(
                    "{name:<15} {} (pid {pid}, socket: {}, log: {})",
                    style("running").green(),
                    paths.version_fpm_sock(&name).display(),
                    err_log.display()
                );
            }
            _ => {
                println!("{name:<15} {}", style("stopped").dim());
            }
        }
    }
    Ok(())
}

pub fn config(paths: &PhpUpPaths, version_name: &str, pool: bool) -> Result<()> {
    let conf = if pool {
        paths.version_fpm_www_conf(version_name)
    } else {
        paths.version_fpm_conf(version_name)
    };
    ini::open_in_editor(&conf)
}

pub fn test(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let fpm_bin = require_fpm_bin(paths, version_name)?;
    let conf = paths.version_fpm_conf(version_name);
    let status = Command::new(&fpm_bin)
        .args(["--fpm-config"])
        .arg(&conf)
        .arg("--test")
        .status()
        .with_context(|| format!("Failed to test {}", fpm_bin.display()))?;
    if !status.success() {
        return Err(anyhow!("php-fpm config test failed for {version_name}"));
    }
    Ok(())
}
