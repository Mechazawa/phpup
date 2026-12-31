use std::path::Path;
use std::process::Command;

fn main() {
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());

    if Path::new(".git").exists() {
        println!("cargo:rerun-if-changed=.git/HEAD");
        println!("cargo:rerun-if-changed=.git/refs");
    }

    let on_exact_tag = Command::new("git")
        .args(["describe", "--tags", "--exact-match", "HEAD"])
        .output()
        .is_ok_and(|o| o.status.success());

    let long_version = if on_exact_tag {
        pkg_version
    } else if let Some(sha) = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        format!("{pkg_version} ({sha})")
    } else {
        pkg_version
    };

    println!("cargo:rustc-env=PHPUP_LONG_VERSION={long_version}");
}
