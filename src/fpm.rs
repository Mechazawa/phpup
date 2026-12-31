use std::fs;
use std::process::Command;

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
        .status()
        .is_ok_and(|s| s.success())
}

pub fn start(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let fpm_bin = require_fpm_bin(paths, version_name)?;
    if let Some(pid) = read_pid(paths, version_name) {
        if is_pid_running(pid) {
            println!("php-fpm ({version_name}) is already running (pid {pid}).");
            return Ok(());
        }
    }

    let run_dir = paths.version_run_dir(version_name);
    fs::create_dir_all(&run_dir)?;
    let conf = paths.version_fpm_conf(version_name);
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
    println!(
        "{} Started php-fpm for {version_name} (socket: {})",
        style("✓").green().bold(),
        paths.version_fpm_sock(version_name).display()
    );
    Ok(())
}

pub fn stop(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let Some(pid) = read_pid(paths, version_name) else {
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
        println!("Stopped php-fpm ({version_name}, pid {pid}).");
    } else {
        println!("Removed stale PID file for php-fpm ({version_name}).");
    }
    let _ = fs::remove_file(paths.version_fpm_pid(version_name));
    Ok(())
}

pub fn restart(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    stop(paths, version_name)?;
    start(paths, version_name)
}

pub fn status(paths: &PhpUpPaths, version_name: Option<&str>, all: bool) -> Result<()> {
    let targets: Vec<String> = if all {
        paths
            .list_installed_versions()?
            .into_iter()
            .map(|v| v.name)
            .collect()
    } else {
        vec![paths.require_active_or_selected(version_name)?]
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
                println!(
                    "{name:<15} {} (pid {pid}, socket {})",
                    style("running").green(),
                    paths.version_fpm_sock(&name).display()
                );
            }
            _ => {
                println!("{name:<15} {}", style("stopped").dim());
            }
        }
    }
    Ok(())
}

pub fn config(paths: &PhpUpPaths, version_name: &str) -> Result<()> {
    let conf = paths.version_fpm_conf(version_name);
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
