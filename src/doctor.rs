use std::collections::{BTreeMap, BTreeSet};
use std::env;

use anyhow::{anyhow, Result};
use console::style;

use crate::config::{GlobalConfig, InstallManifest};
use crate::paths::PhpUpPaths;
use crate::platform::{OsKind, PackageManager, PlatformProbe};
use crate::semver::PhpVersion;
use crate::shell::ShellKind;

struct ToolCheck {
    bin: &'static str,
    label: &'static str,
    optional: bool,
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
        optional: false,
        brew: "",
        apt: "build-essential",
        dnf: "gcc",
        pacman: "base-devel",
        apk: "build-base",
    },
    ToolCheck {
        bin: "c++",
        label: "C++ compiler (for intl)",
        optional: false,
        brew: "",
        apt: "build-essential",
        dnf: "gcc-c++",
        pacman: "base-devel",
        apk: "build-base",
    },
    ToolCheck {
        bin: "make",
        label: "make / gmake",
        optional: false,
        brew: "",
        apt: "make",
        dnf: "make",
        pacman: "make",
        apk: "make",
    },
    ToolCheck {
        bin: "autoconf",
        label: "autoconf",
        optional: false,
        brew: "autoconf",
        apt: "autoconf",
        dnf: "autoconf",
        pacman: "autoconf",
        apk: "autoconf",
    },
    ToolCheck {
        bin: "bison",
        label: "bison",
        optional: true,
        brew: "bison",
        apt: "bison",
        dnf: "bison",
        pacman: "bison",
        apk: "bison",
    },
    ToolCheck {
        bin: "re2c",
        label: "re2c",
        optional: true,
        brew: "re2c",
        apt: "re2c",
        dnf: "re2c",
        pacman: "re2c",
        apk: "re2c",
    },
    ToolCheck {
        bin: "pkg-config",
        label: "pkg-config",
        optional: false,
        brew: "pkg-config",
        apt: "pkg-config",
        dnf: "pkgconf-pkg-config",
        pacman: "pkgconf",
        apk: "pkgconf",
    },
    ToolCheck {
        bin: "tar",
        label: "tar",
        optional: false,
        brew: "",
        apt: "tar",
        dnf: "tar",
        pacman: "tar",
        apk: "tar",
    },
];

pub fn run_doctor(
    paths: &PhpUpPaths,
    cfg: &GlobalConfig,
    version: Option<&str>,
    profile: Option<&str>,
) -> Result<()> {
    let probe = PlatformProbe::detect();
    println!(
        "{} ({}, {}, pkg manager: {})",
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

    // Determine which variants, library prefixes, and env overrides to check
    // (explicit profile, version manifest, or default profile).
    let (scope_label, variants_to_check, scope_lib_paths, scope_env): (
        String,
        BTreeSet<String>,
        Vec<String>,
        BTreeMap<String, String>,
    ) = if let Some(prof_name) = profile {
        let prof = cfg
            .get_profile(prof_name)
            .ok_or_else(|| anyhow!("Profile '{prof_name}' not found"))?;
        (
            format!("profile '{prof_name}'"),
            prof.variants.iter().cloned().collect(),
            prof.lib_paths.clone(),
            prof.env.clone(),
        )
    } else if let Some(spec) = version {
        let name = paths.require_active_or_selected(Some(spec))?;
        let manifest_path = paths.version_manifest(&name);
        if manifest_path.is_file() {
            let m = InstallManifest::load(&manifest_path)?;
            (
                format!("PHP {name}"),
                m.variants.into_iter().collect(),
                m.lib_paths,
                m.env,
            )
        } else {
            let default_prof = cfg.get_profile(&cfg.default_profile);
            (
                format!("profile '{}'", cfg.default_profile),
                default_prof
                    .map_or_else(Default::default, |p| p.variants.iter().cloned().collect()),
                default_prof.map_or_else(Default::default, |p| p.lib_paths.clone()),
                default_prof.map_or_else(Default::default, |p| p.env.clone()),
            )
        }
    } else {
        let default_prof = cfg.get_profile(&cfg.default_profile);
        (
            format!("profile '{}'", cfg.default_profile),
            default_prof.map_or_else(Default::default, |p| p.variants.iter().cloned().collect()),
            default_prof.map_or_else(Default::default, |p| p.lib_paths.clone()),
            default_prof.map_or_else(Default::default, |p| p.env.clone()),
        )
    };

    let merged_lib_paths =
        crate::platform::merge_lib_paths([scope_lib_paths.as_slice(), cfg.lib_paths.as_slice()]);
    let effective_lib_paths: Vec<std::path::PathBuf> = merged_lib_paths
        .iter()
        .map(|s| crate::platform::expand_lib_path(s))
        .collect();
    if !merged_lib_paths.is_empty() {
        println!("  Lib dirs: {}", merged_lib_paths.join(", "));
    }

    println!("\n{}", style("Build tools").bold());
    for tool in REQUIRED_TOOLS {
        let found = match tool.bin {
            "make" => which::which("make").is_ok() || which::which("gmake").is_ok(),
            "c++" => {
                which::which("c++").is_ok()
                    || which::which("g++").is_ok()
                    || which::which("clang++").is_ok()
            }
            "bison" => probe.check_bison_ok(),
            "re2c" if probe.os == OsKind::MacOs => {
                which::which("re2c").is_ok() || probe.brew_formula_prefix("re2c").is_some()
            }
            other => which::which(other).is_ok(),
        };
        if found {
            println!(
                "  {}  {:<28} ({})",
                style("OK").green(),
                tool.label,
                tool.bin
            );
        } else if tool.optional {
            let extra = if tool.bin == "bison"
                && probe.os == OsKind::MacOs
                && which::which("bison").is_ok()
            {
                " (system bison 2.3; install Homebrew bison 3+ for git/nightly builds)"
            } else {
                " (only needed for git/nightly builds)"
            };
            println!(
                "  {}   {:<28} ({}){extra}",
                style("OPT").yellow(),
                tool.label,
                tool.bin
            );
        } else {
            let extra = if tool.bin == "bison"
                && probe.os == OsKind::MacOs
                && which::which("bison").is_ok()
            {
                " (system bison 2.3 is too old; install Homebrew bison 3+)"
            } else {
                ""
            };
            println!(
                "  {}  {:<28} ({}){extra}",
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

    let env_map = probe.build_env_for_php(
        &PhpVersion::new(8, 4, 0),
        &variants_to_check,
        &effective_lib_paths,
        &scope_env,
        true,
    );
    let extra_pc_paths: Vec<std::path::PathBuf> = env_map
        .get("PKG_CONFIG_PATH")
        .map_or_else(Default::default, |s| env::split_paths(s).collect());
    let extra_include_dirs =
        crate::platform::extract_include_dirs(env_map.get("CPPFLAGS").map(String::as_str));

    let missing_map: BTreeMap<String, Vec<String>> = probe
        .missing_variant_deps(&variants_to_check, &extra_pc_paths, &extra_include_dirs)
        .into_iter()
        .collect();

    println!(
        "\n{}",
        style(format!("Libraries (for {scope_label})")).bold()
    );
    for v_name in &variants_to_check {
        let Some(def) = crate::variants::find_variant(v_name) else {
            continue;
        };
        if def.deps.is_empty() {
            continue;
        }
        if let Some(missing_for_var) = missing_map.get(v_name) {
            for p in missing_for_var {
                missing_packages.insert(p.clone());
            }
            println!(
                "  {}  {:<14} (missing: {})",
                style("MISS").red().bold(),
                v_name,
                missing_for_var.join(", ")
            );
        } else {
            println!("  {}  {}", style("OK").green(), v_name);
        }
    }

    println!("\n{}", style("Environment & shell").bold());
    let installed = paths.list_installed_versions().unwrap_or_default();
    let installed_count = installed.len();
    let active = paths
        .active_version()
        .ok()
        .flatten()
        .unwrap_or_else(|| "system".to_owned());
    let default_v = paths
        .default_version()
        .ok()
        .flatten()
        .unwrap_or_else(|| "system".to_owned());
    println!("  PHPUP_ROOT:   {}", paths.root().display());
    println!("  Installed:    {installed_count}");
    println!("  Active:       {active} (default: {default_v})");
    let current_dir = paths.current_symlink();
    let versions_dir = paths.versions_dir();
    let path_has_phpup = env::var_os("PATH").is_some_and(|p| {
        env::split_paths(&p)
            .any(|entry| entry.starts_with(&current_dir) || entry.starts_with(&versions_dir))
    });
    if path_has_phpup {
        println!("  PATH hook:    {}", style("configured").green());
    } else {
        let sh = match ShellKind::from_env() {
            ShellKind::Bash => "bash",
            ShellKind::Zsh => "zsh",
            ShellKind::Fish => "fish",
        };
        let hint = if sh == "fish" {
            "phpup init fish --auto --prompt | source".to_owned()
        } else {
            format!("eval \"$(phpup init {sh} --auto --prompt)\"")
        };
        println!(
            "  PATH hook:    {} (add `{hint}` to your shell profile; pass `--notify-switch --notify-missing` for cd-hook notices)",
            style("not detected").yellow()
        );
    }

    let mut broken_installs = Vec::new();
    for entry in &installed {
        if let crate::builder::InstallHealth::Broken { reasons } =
            crate::builder::check_install_health(paths, &entry.name)
        {
            broken_installs.push((entry.name.clone(), reasons));
        }
    }
    if !installed.is_empty() {
        if broken_installs.is_empty() {
            println!("  Health:       {}", style("all OK").green());
        } else {
            println!("\n{}", style("Installed PHP health").bold());
            for (name, reasons) in &broken_installs {
                let first = reasons.first().map_or("failed to run", String::as_str);
                println!("  {}  {:<12} ({first})", style("BROKEN").red().bold(), name);
            }
            println!(
                "  Run `{}` to recompile broken installations against current libraries.",
                style("phpup rebuild --broken").cyan()
            );
        }
    }

    if probe.os == OsKind::MacOs && probe.pkg_manager == PackageManager::Brew {
        let mut brew_formulas: BTreeSet<String> = BTreeSet::new();
        let mut all_variants = variants_to_check.clone();
        for entry in &installed {
            let mp = paths.version_manifest(&entry.name);
            if let Ok(m) = InstallManifest::load(&mp) {
                all_variants.extend(m.variants);
            }
        }
        for v_name in &all_variants {
            if let Some(def) = crate::variants::find_variant(v_name) {
                for dep in def.deps {
                    for f in dep.brew {
                        brew_formulas.insert((*f).to_owned());
                    }
                }
            }
        }
        for extra in ["openssl@3", "openssl@1.1", "capstone", "imagemagick"] {
            brew_formulas.insert(extra.to_owned());
        }
        let at_risk = probe.brew_formulas_at_autoremove_risk(&brew_formulas);
        if !at_risk.is_empty() {
            println!("\n{}", style("Homebrew autoremove protection").bold());
            println!(
                "  The following linked formulae were installed as dependencies and may be removed by `brew autoremove`:"
            );
            println!("    brew tab --installed-on-request {}", at_risk.join(" "));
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
