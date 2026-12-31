use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use console::style;

use crate::config::{GlobalConfig, InstallManifest};
use crate::paths::PhpUpPaths;
use crate::platform::{OsKind, PackageManager, PlatformProbe};
use crate::semver::PhpVersion;
use crate::variants;

struct ToolCheck {
    bin: &'static str,
    label: &'static str,
    brew: &'static str,
    apt: &'static str,
    dnf: &'static str,
    pacman: &'static str,
    apk: &'static str,
}

const REQUIRED_TOOLS: &[ToolCheck] = &[
    ToolCheck {
        bin: "cc",
        label: "C compiler",
        brew: "",
        apt: "build-essential",
        dnf: "gcc",
        pacman: "base-devel",
        apk: "build-base",
    },
    ToolCheck {
        bin: "c++",
        label: "C++ compiler (for intl)",
        brew: "",
        apt: "build-essential",
        dnf: "gcc-c++",
        pacman: "base-devel",
        apk: "build-base",
    },
    ToolCheck {
        bin: "make",
        label: "make / gmake",
        brew: "",
        apt: "make",
        dnf: "make",
        pacman: "make",
        apk: "make",
    },
    ToolCheck {
        bin: "autoconf",
        label: "autoconf",
        brew: "autoconf",
        apt: "autoconf",
        dnf: "autoconf",
        pacman: "autoconf",
        apk: "autoconf",
    },
    ToolCheck {
        bin: "bison",
        label: "bison",
        brew: "bison",
        apt: "bison",
        dnf: "bison",
        pacman: "bison",
        apk: "bison",
    },
    ToolCheck {
        bin: "re2c",
        label: "re2c",
        brew: "re2c",
        apt: "re2c",
        dnf: "re2c",
        pacman: "re2c",
        apk: "re2c",
    },
    ToolCheck {
        bin: "pkg-config",
        label: "pkg-config",
        brew: "pkg-config",
        apt: "pkg-config",
        dnf: "pkgconf-pkg-config",
        pacman: "pkgconf",
        apk: "pkgconf",
    },
    ToolCheck {
        bin: "tar",
        label: "tar",
        brew: "",
        apt: "tar",
        dnf: "tar",
        pacman: "tar",
        apk: "tar",
    },
];

pub fn run_doctor(paths: &PhpUpPaths, cfg: &GlobalConfig, version: Option<&str>) -> Result<()> {
    let probe = PlatformProbe::detect();
    println!(
        "{} ({:?}, {}, pkg manager: {:?})",
        style("phpup doctor").bold(),
        probe.os,
        probe.arch,
        probe.pkg_manager
    );
    if probe.os == OsKind::MacOs {
        match &probe.brew_prefix {
            Some(p) => println!("  Homebrew: {}", p.display()),
            None => println!(
                "  Homebrew: {} (install from https://brew.sh)",
                style("MISSING").red().bold()
            ),
        }
    }

    let mut missing_packages: BTreeSet<String> = BTreeSet::new();

    // Determine which variants to check (from version manifest or default profile).
    let variants_to_check: BTreeSet<String> = if let Some(spec) = version {
        let name = paths.require_active_or_selected(Some(spec))?;
        let manifest_path = paths.version_manifest(&name);
        if manifest_path.is_file() {
            InstallManifest::load(&manifest_path)?
                .variants
                .into_iter()
                .collect()
        } else {
            cfg.get_profile(&cfg.default_profile)
                .map(|p| p.variants.iter().cloned().collect())
                .unwrap_or_default()
        }
    } else {
        cfg.get_profile(&cfg.default_profile)
            .map(|p| p.variants.iter().cloned().collect())
            .unwrap_or_default()
    };

    println!("\n{}", style("Build tools").bold());
    for tool in REQUIRED_TOOLS {
        let found = which::which(tool.bin).is_ok()
            || (tool.bin == "make" && which::which("gmake").is_ok())
            || (probe.os == OsKind::MacOs
                && matches!(tool.bin, "bison" | "re2c")
                && probe.brew_formula_prefix(tool.bin).is_some());
        if found {
            println!(
                "  {}  {:<28} ({})",
                style("OK").green(),
                tool.label,
                tool.bin
            );
        } else {
            println!(
                "  {}  {:<28} ({})",
                style("MISS").red().bold(),
                tool.label,
                tool.bin
            );
            let pkg = match probe.pkg_manager {
                PackageManager::Brew => tool.brew,
                PackageManager::Apt => tool.apt,
                PackageManager::Dnf => tool.dnf,
                PackageManager::Pacman => tool.pacman,
                PackageManager::Apk => tool.apk,
                PackageManager::Unknown => "",
            };
            if !pkg.is_empty() {
                missing_packages.insert(pkg.to_owned());
            }
        }
    }

    let env = probe.build_env_for_php(
        &PhpVersion::new(8, 4, 0),
        &variants_to_check,
        &BTreeMap::new(),
    );
    let extra_pc_paths: Vec<std::path::PathBuf> = env
        .get("PKG_CONFIG_PATH")
        .map(|s| std::env::split_paths(s).collect())
        .unwrap_or_default();

    println!(
        "\n{}",
        style("Libraries (for selected profile/version)").bold()
    );
    for v_name in &variants_to_check {
        let Some(def) = variants::find_variant(v_name) else {
            continue;
        };
        if def.deps.is_empty() {
            continue;
        }
        let mut all_ok = true;
        let mut missing_for_var = Vec::new();
        for dep in def.deps {
            let ok = if probe.os == OsKind::MacOs {
                dep.brew
                    .iter()
                    .any(|f| probe.brew_formula_prefix(f).is_some())
                    || dep
                        .pkg_config
                        .iter()
                        .any(|pc| probe.pkg_config_exists(pc, &extra_pc_paths))
                    || dep.headers.iter().any(|h| probe.header_exists(h))
            } else {
                (dep.pkg_config.is_empty() && dep.headers.is_empty())
                    || dep
                        .pkg_config
                        .iter()
                        .any(|pc| probe.pkg_config_exists(pc, &extra_pc_paths))
                    || dep.headers.iter().any(|h| probe.header_exists(h))
            };
            if !ok {
                all_ok = false;
                let pkgs = match probe.pkg_manager {
                    PackageManager::Brew => dep.brew,
                    PackageManager::Apt => dep.apt,
                    PackageManager::Dnf => dep.dnf,
                    PackageManager::Pacman => dep.pacman,
                    PackageManager::Apk => dep.apk,
                    PackageManager::Unknown => dep.pkg_config,
                };
                for p in pkgs {
                    missing_packages.insert((*p).to_owned());
                    missing_for_var.push((*p).to_owned());
                }
            }
        }
        if all_ok {
            println!("  {}  {}", style("OK").green(), v_name);
        } else {
            println!(
                "  {}  {:<14} (missing: {})",
                style("MISS").red().bold(),
                v_name,
                missing_for_var.join(", ")
            );
        }
    }

    if missing_packages.is_empty() {
        println!(
            "\n{} All build tools and libraries look ready.",
            style("✓").green().bold()
        );
    } else {
        let pkgs: Vec<String> = missing_packages.into_iter().collect();
        println!("\n{}", style("Suggested install command:").yellow().bold());
        println!("  {}", probe.pkg_manager.install_cmd(&pkgs));
    }

    Ok(())
}
