use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;

use crate::semver::PhpVersion;
use crate::variants;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsKind {
    MacOs,
    Linux,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Brew,
    Apt,
    Dnf,
    Pacman,
    Apk,
    Unknown,
}

impl PackageManager {
    pub fn install_cmd(&self, packages: &[String]) -> String {
        let joined = packages.join(" ");
        match self {
            Self::Brew => format!("brew install {joined}"),
            Self::Apt => format!("sudo apt install -y {joined}"),
            Self::Dnf => format!("sudo dnf install -y {joined}"),
            Self::Pacman => format!("sudo pacman -S --needed {joined}"),
            Self::Apk => format!("sudo apk add {joined}"),
            Self::Unknown => format!("# install packages: {joined}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlatformProbe {
    pub os: OsKind,
    pub arch: String,
    pub brew_prefix: Option<PathBuf>,
    pub brew_opt_entries: BTreeMap<String, PathBuf>,
    pub pkg_manager: PackageManager,
    pub multiarch_libdir: Option<String>,
}

impl PlatformProbe {
    pub fn detect() -> Self {
        let os = if cfg!(target_os = "macos") {
            OsKind::MacOs
        } else if cfg!(target_os = "linux") {
            OsKind::Linux
        } else {
            OsKind::Other
        };
        let arch = env::consts::ARCH.to_owned();
        let brew_prefix = if os == OsKind::MacOs {
            detect_brew_prefix(&arch)
        } else {
            None
        };
        let brew_opt_entries = brew_prefix.as_deref().map_or_default(scan_brew_opt_entries);
        let pkg_manager = detect_package_manager(os, brew_prefix.is_some());
        let multiarch_libdir = if os == OsKind::Linux {
            detect_multiarch_libdir()
        } else {
            None
        };

        Self {
            os,
            arch,
            brew_prefix,
            brew_opt_entries,
            pkg_manager,
            multiarch_libdir,
        }
    }

    pub fn is_apple_silicon(&self) -> bool {
        self.os == OsKind::MacOs && self.arch == "aarch64"
    }

    pub fn brew_formula_prefix(&self, formula: &str) -> Option<PathBuf> {
        if !self.brew_opt_entries.is_empty() {
            return lookup_brew_formula(&self.brew_opt_entries, formula);
        }
        let root = self.brew_prefix.as_ref()?;
        let opt_path = root.join("opt").join(formula);
        opt_path.is_dir().then_some(opt_path)
    }

    pub fn header_exists(&self, rel_header: &str) -> bool {
        let mut include_dirs = vec![
            PathBuf::from("/usr/include"),
            PathBuf::from("/usr/local/include"),
            PathBuf::from("/usr/include/x86_64-linux-gnu"),
            PathBuf::from("/usr/include/aarch64-linux-gnu"),
            PathBuf::from("/usr/include/arm-linux-gnueabihf"),
        ];
        if let Some(ref brew) = self.brew_prefix {
            include_dirs.push(brew.join("include"));
        }
        for opt_prefix in self.brew_opt_entries.values() {
            include_dirs.push(opt_prefix.join("include"));
        }
        include_dirs
            .into_iter()
            .any(|dir| dir.join(rel_header).is_file())
    }

    /// On macOS, Apple's `/usr/bin/bison` is 2.3, which cannot compile PHP 7.4+.
    pub fn check_bison_ok(&self) -> bool {
        if self.os == OsKind::MacOs {
            if self.brew_formula_prefix("bison").is_some() {
                return true;
            }
            if let Ok(out) = Command::new("bison").arg("--version").output() {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    return parse_bison_major(&stdout).is_some_and(|m| m >= 3);
                }
            }
            false
        } else {
            which::which("bison").is_ok()
        }
    }

    /// Check system/Homebrew dependencies for the selected variants and return
    /// `(variant_name, missing_package_names)` for each unsatisfied variant.
    pub fn missing_variant_deps(
        &self,
        enabled_variants: &BTreeSet<String>,
        extra_pc_paths: &[PathBuf],
    ) -> Vec<(String, Vec<String>)> {
        let mut missing = Vec::new();
        for v_name in enabled_variants {
            let Some(def) = variants::find_variant(v_name) else {
                continue;
            };
            if def.deps.is_empty() {
                continue;
            }
            let mut missing_for_var = Vec::new();
            for dep in def.deps {
                let ok = if self.os == OsKind::MacOs {
                    dep.brew
                        .iter()
                        .any(|f| self.brew_formula_prefix(f).is_some())
                        || dep
                            .pkg_config
                            .iter()
                            .any(|pc| self.pkg_config_exists(pc, extra_pc_paths))
                        || dep.headers.iter().any(|h| self.header_exists(h))
                } else {
                    (dep.pkg_config.is_empty() && dep.headers.is_empty())
                        || dep
                            .pkg_config
                            .iter()
                            .any(|pc| self.pkg_config_exists(pc, extra_pc_paths))
                        || dep.headers.iter().any(|h| self.header_exists(h))
                };
                if !ok {
                    let pkgs = match self.pkg_manager {
                        PackageManager::Brew => dep.brew,
                        PackageManager::Apt => dep.apt,
                        PackageManager::Dnf => dep.dnf,
                        PackageManager::Pacman => dep.pacman,
                        PackageManager::Apk => dep.apk,
                        PackageManager::Unknown => dep.pkg_config,
                    };
                    for p in pkgs {
                        missing_for_var.push((*p).to_owned());
                    }
                }
            }
            if !missing_for_var.is_empty() {
                missing.push((v_name.clone(), missing_for_var));
            }
        }
        missing
    }

    pub fn pkg_config_exists(&self, pkg: &str, extra_paths: &[PathBuf]) -> bool {
        let mut cmd = Command::new("pkg-config");
        cmd.args(["--exists", pkg]);
        if !extra_paths.is_empty() {
            cmd.env(
                "PKG_CONFIG_PATH",
                join_paths(extra_paths, env::var_os("PKG_CONFIG_PATH")),
            );
        }
        cmd.status().is_ok_and(|s| s.success())
    }

    pub fn pkg_config_prefix(&self, pkg: &str, extra_paths: &[PathBuf]) -> Option<PathBuf> {
        let mut cmd = Command::new("pkg-config");
        cmd.args(["--variable=prefix", pkg]);
        if !extra_paths.is_empty() {
            cmd.env(
                "PKG_CONFIG_PATH",
                join_paths(extra_paths, env::var_os("PKG_CONFIG_PATH")),
            );
        }
        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if s.is_empty() {
            return None;
        }
        let p = PathBuf::from(s);
        p.is_dir().then_some(p)
    }

    pub fn pkg_config_modversion(&self, pkg: &str, extra_paths: &[PathBuf]) -> Option<String> {
        let mut cmd = Command::new("pkg-config");
        cmd.args(["--modversion", pkg]);
        if !extra_paths.is_empty() {
            cmd.env(
                "PKG_CONFIG_PATH",
                join_paths(extra_paths, env::var_os("PKG_CONFIG_PATH")),
            );
        }
        let out = cmd.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (!s.is_empty()).then_some(s)
    }

    /// Select the appropriate Homebrew OpenSSL formula for a PHP version.
    /// PHP < 8.1 cannot build cleanly against OpenSSL 3 (`RSA_SSLV23_PADDING` removed).
    pub fn preferred_openssl_formula(&self, version: &PhpVersion) -> &'static str {
        if version < &PhpVersion::new(8, 1, 0) {
            "openssl@1.1"
        } else {
            "openssl@3"
        }
    }

    /// Build clean environment variables (`PKG_CONFIG_PATH`, `PATH`, `LDFLAGS`, `CPPFLAGS`,
    /// `CXXFLAGS`) for configuring & compiling PHP or a PHP extension without verbose manual flags.
    pub fn build_env_for_php(
        &self,
        version: &PhpVersion,
        enabled_variants: &BTreeSet<String>,
        user_env: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let mut env_map = BTreeMap::new();
        let mut pkg_paths: Vec<PathBuf> = Vec::new();
        let mut ldflags: Vec<String> = Vec::new();
        let mut cppflags: Vec<String> = Vec::new();
        let mut cxxflags: Vec<String> = Vec::new();
        let mut path_prefixes: Vec<PathBuf> = Vec::new();

        if self.os == OsKind::MacOs {
            let openssl_formula = self.preferred_openssl_formula(version);
            let mut formulas: Vec<&str> = vec![
                "bison",
                "re2c",
                "pkg-config",
                "libiconv",
                "bzip2",
                "zlib",
                "curl",
                "libxml2",
                "oniguruma",
                "readline",
                "libedit",
                "libzip",
                "sqlite",
                "gd",
                "jpeg-turbo",
                "libjpeg",
                "libpng",
                "freetype",
                "webp",
                "libavif",
                "libpq",
                "libsodium",
                "gettext",
                "gmp",
                "openldap",
                "tidy-html5",
                "libxslt",
                "net-snmp",
                "argon2",
                "icu4c",
                "pcre2",
                "libffi",
                "krb5",
                "imagemagick",
                "libyaml",
                "librabbitmq",
                "libmemcached",
                "librdkafka",
                "zstd",
                "lz4",
                "snappy",
                "brotli",
                "libevent",
                "libuv",
                "c-ares",
                "protobuf",
                openssl_formula,
            ];

            // On Apple Silicon, PHP 8.0 through 8.1.10 shipped a bundled pcre2 incompatible with arm64 JIT.
            if self.is_apple_silicon()
                && version >= &PhpVersion::new(8, 0, 0)
                && version < &PhpVersion::new(8, 1, 11)
                && !formulas.contains(&"pcre2")
            {
                formulas.push("pcre2");
            }

            let mut seen_prefixes = BTreeSet::new();
            for formula in formulas {
                let Some(prefix) = self.brew_formula_prefix(formula) else {
                    continue;
                };
                if !seen_prefixes.insert(prefix.clone()) {
                    continue;
                }
                if matches!(formula, "bison" | "re2c" | "libpq" | "krb5") {
                    let bin = prefix.join("bin");
                    if bin.is_dir() {
                        path_prefixes.push(bin);
                    }
                }
                for pc_rel in ["lib/pkgconfig", "share/pkgconfig"] {
                    let pc = prefix.join(pc_rel);
                    if pc.is_dir() {
                        pkg_paths.push(pc);
                    }
                }
                // Only add explicit -L/-I for keg-only libs that PHP configure frequently misses.
                if matches!(
                    formula,
                    "libiconv"
                        | "bzip2"
                        | "zlib"
                        | "curl"
                        | "libxml2"
                        | "readline"
                        | "libedit"
                        | "sqlite"
                        | "libpq"
                        | "icu4c"
                        | "krb5"
                        | "openldap"
                        | "gettext"
                ) || formula == openssl_formula
                {
                    let lib = prefix.join("lib");
                    let inc = prefix.join("include");
                    if lib.is_dir() {
                        ldflags.push(format!("-L{}", lib.display()));
                    }
                    if inc.is_dir() {
                        cppflags.push(format!("-I{}", inc.display()));
                    }
                }
            }

            // Ensure Homebrew base lib/include are searchable as well.
            if let Some(ref brew_root) = self.brew_prefix {
                let lib = brew_root.join("lib");
                let inc = brew_root.join("include");
                let pc = brew_root.join("lib").join("pkgconfig");
                if pc.is_dir() && !pkg_paths.contains(&pc) {
                    pkg_paths.push(pc);
                }
                if lib.is_dir() {
                    ldflags.push(format!("-L{}", lib.display()));
                }
                if inc.is_dir() {
                    cppflags.push(format!("-I{}", inc.display()));
                }
            }
        }

        // ICU 75+ requires C++17 headers; PHP < 8.3 defaults to C++11 when compiling ext/intl.
        if enabled_variants.contains("intl") && version < &PhpVersion::new(8, 3, 0) {
            if let Some(icu_ver) = self.pkg_config_modversion("icu-i18n", &pkg_paths) {
                if parse_leading_major(&icu_ver).is_some_and(|m| m >= 75) {
                    cxxflags.push("-std=c++17".to_owned());
                }
            }
        }

        if !pkg_paths.is_empty() {
            env_map.insert(
                "PKG_CONFIG_PATH".to_owned(),
                join_paths(&pkg_paths, env::var_os("PKG_CONFIG_PATH")),
            );
        }
        if !path_prefixes.is_empty() {
            env_map.insert(
                "PATH".to_owned(),
                join_paths(&path_prefixes, env::var_os("PATH")),
            );
        }
        if !ldflags.is_empty() {
            let mut combined = ldflags.join(" ");
            if let Ok(existing) = env::var("LDFLAGS") {
                if !existing.trim().is_empty() {
                    combined.push(' ');
                    combined.push_str(existing.trim());
                }
            }
            env_map.insert("LDFLAGS".to_owned(), combined);
        }
        if !cppflags.is_empty() {
            let mut combined = cppflags.join(" ");
            if let Ok(existing) = env::var("CPPFLAGS") {
                if !existing.trim().is_empty() {
                    combined.push(' ');
                    combined.push_str(existing.trim());
                }
            }
            env_map.insert("CPPFLAGS".to_owned(), combined);
        }
        if !cxxflags.is_empty() {
            let mut combined = cxxflags.join(" ");
            if let Ok(existing) = env::var("CXXFLAGS") {
                if !existing.trim().is_empty() {
                    combined.push(' ');
                    combined.push_str(existing.trim());
                }
            }
            env_map.insert("CXXFLAGS".to_owned(), combined);
        }

        // Explicit user env overrides win last.
        for (k, v) in user_env {
            env_map.insert(k.clone(), v.clone());
        }

        env_map
    }

    pub fn build_warnings(
        &self,
        version: &PhpVersion,
        enabled_variants: &BTreeSet<String>,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.os == OsKind::MacOs
            && enabled_variants.contains("openssl")
            && version < &PhpVersion::new(8, 1, 0)
            && self.brew_formula_prefix("openssl@1.1").is_none()
        {
            warnings.push(format!(
                "PHP {version} requires OpenSSL 1.1 (incompatible with OpenSSL 3). Install `openssl@1.1` or build PHP 8.1+."
            ));
        }
        if self.is_apple_silicon()
            && version >= &PhpVersion::new(8, 0, 0)
            && version < &PhpVersion::new(8, 1, 11)
            && self.brew_formula_prefix("pcre2").is_none()
        {
            warnings.push(format!(
                "PHP {version} on Apple Silicon needs external `pcre2` (`brew install pcre2`)."
            ));
        }
        warnings
    }

    pub fn detect_mysql_socket(&self) -> Option<PathBuf> {
        if let Ok(out) = Command::new("mysql_config").arg("--socket").output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() && Path::new(&s).exists() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        for candidate in [
            "/tmp/mysql.sock",
            "/var/run/mysqld/mysqld.sock",
            "/run/mysqld/mysqld.sock",
            "/var/mysql/mysql.sock",
            "/opt/homebrew/var/mysql/mysql.sock",
            "/usr/local/var/mysql/mysql.sock",
        ] {
            let p = Path::new(candidate);
            if p.exists() {
                return Some(p.to_path_buf());
            }
        }
        None
    }
}

fn detect_brew_prefix(arch: &str) -> Option<PathBuf> {
    if let Ok(out) = Command::new("brew").arg("--prefix").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !s.is_empty() {
                let p = PathBuf::from(s);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    let fallback = if arch == "aarch64" {
        Path::new("/opt/homebrew")
    } else {
        Path::new("/usr/local")
    };
    fallback.is_dir().then(|| fallback.to_path_buf())
}

fn detect_package_manager(os: OsKind, has_brew: bool) -> PackageManager {
    if os == OsKind::MacOs {
        return if has_brew {
            PackageManager::Brew
        } else {
            PackageManager::Unknown
        };
    }
    if let Ok(os_release) = fs::read_to_string("/etc/os-release") {
        let lower = os_release.to_ascii_lowercase();
        if lower.contains("debian") || lower.contains("ubuntu") {
            return PackageManager::Apt;
        }
        if lower.contains("fedora")
            || lower.contains("rhel")
            || lower.contains("centos")
            || lower.contains("rocky")
            || lower.contains("almalinux")
        {
            return PackageManager::Dnf;
        }
        if lower.contains("arch") || lower.contains("manjaro") {
            return PackageManager::Pacman;
        }
        if lower.contains("alpine") {
            return PackageManager::Apk;
        }
    }
    if which::which("apt-get").is_ok() {
        PackageManager::Apt
    } else if which::which("dnf").is_ok() {
        PackageManager::Dnf
    } else if which::which("pacman").is_ok() {
        PackageManager::Pacman
    } else if which::which("apk").is_ok() {
        PackageManager::Apk
    } else {
        PackageManager::Unknown
    }
}

fn detect_multiarch_libdir() -> Option<String> {
    for candidate in [
        "lib/x86_64-linux-gnu",
        "lib/aarch64-linux-gnu",
        "lib/arm-linux-gnueabihf",
        "lib/i386-linux-gnu",
        "lib64",
    ] {
        if Path::new("/usr").join(candidate).is_dir() {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn join_paths(prefixes: &[PathBuf], existing: Option<std::ffi::OsString>) -> String {
    let mut parts: Vec<String> = prefixes
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if let Some(ex) = existing {
        for p in env::split_paths(&ex) {
            let s = p.to_string_lossy().into_owned();
            if !s.is_empty() && !parts.contains(&s) {
                parts.push(s);
            }
        }
    }
    parts.join(":")
}

fn scan_brew_opt_entries(brew_prefix: &Path) -> BTreeMap<String, PathBuf> {
    let mut map = BTreeMap::new();
    let opt_dir = brew_prefix.join("opt");
    if let Ok(entries) = fs::read_dir(&opt_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    map.insert(name.to_owned(), path);
                }
            }
        }
    }
    map
}

fn lookup_brew_formula(entries: &BTreeMap<String, PathBuf>, formula: &str) -> Option<PathBuf> {
    if let Some(exact) = entries.get(formula) {
        return Some(exact.clone());
    }
    if !formula.contains('@') {
        let prefix_pat = format!("{formula}@");
        let best = entries
            .iter()
            .filter_map(|(name, path)| {
                let rest = name.strip_prefix(&prefix_pat)?;
                let ver = parse_leading_major(rest).unwrap_or(0);
                Some((ver, path))
            })
            .max_by_key(|(ver, _)| *ver);
        if let Some((_, path)) = best {
            return Some(path.clone());
        }
    }
    None
}

pub fn parse_bison_major(version_output: &str) -> Option<u32> {
    let first_line = version_output.lines().next()?;
    let token = first_line.split_whitespace().last()?;
    parse_leading_major(token)
}

fn parse_leading_major(ver: &str) -> Option<u32> {
    let digits: String = ver.chars().take_while(char::is_ascii_digit).collect();
    u32::from_str(&digits).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openssl_formula_selection_respects_php_81_boundary() {
        let probe = PlatformProbe {
            os: OsKind::MacOs,
            arch: "aarch64".to_owned(),
            brew_prefix: None,
            brew_opt_entries: BTreeMap::new(),
            pkg_manager: PackageManager::Brew,
            multiarch_libdir: None,
        };
        assert_eq!(
            probe.preferred_openssl_formula(&PhpVersion::new(7, 4, 33)),
            "openssl@1.1"
        );
        assert_eq!(
            probe.preferred_openssl_formula(&PhpVersion::new(8, 0, 30)),
            "openssl@1.1"
        );
        assert_eq!(
            probe.preferred_openssl_formula(&PhpVersion::new(8, 1, 0)),
            "openssl@3"
        );
        assert_eq!(
            probe.preferred_openssl_formula(&PhpVersion::new(8, 5, 1)),
            "openssl@3"
        );
    }

    #[test]
    fn package_manager_install_commands() {
        let pkgs = vec!["pkg-config".to_owned(), "libcurl4-openssl-dev".to_owned()];
        assert_eq!(
            PackageManager::Apt.install_cmd(&pkgs),
            "sudo apt install -y pkg-config libcurl4-openssl-dev"
        );
        assert_eq!(
            PackageManager::Brew.install_cmd(&["openssl@3".to_owned()]),
            "brew install openssl@3"
        );
    }

    #[test]
    fn parse_leading_major_handles_icu_and_bison_versions() {
        assert_eq!(parse_leading_major("75.1"), Some(75));
        assert_eq!(parse_leading_major("77.1"), Some(77));
        assert_eq!(parse_leading_major("74.2"), Some(74));
        assert_eq!(parse_bison_major("bison (GNU Bison) 2.3\n"), Some(2));
        assert_eq!(parse_bison_major("bison (GNU Bison) 3.8.2\n"), Some(3));
    }

    #[test]
    fn brew_opt_lookup_prefers_exact_then_highest_versioned_formula() {
        let mut entries = BTreeMap::new();
        entries.insert(
            "icu4c@76".to_owned(),
            PathBuf::from("/opt/homebrew/opt/icu4c@76"),
        );
        entries.insert(
            "icu4c@77".to_owned(),
            PathBuf::from("/opt/homebrew/opt/icu4c@77"),
        );
        entries.insert(
            "openssl@1.1".to_owned(),
            PathBuf::from("/opt/homebrew/opt/openssl@1.1"),
        );
        entries.insert(
            "openssl@3".to_owned(),
            PathBuf::from("/opt/homebrew/opt/openssl@3"),
        );

        assert_eq!(
            lookup_brew_formula(&entries, "icu4c"),
            Some(PathBuf::from("/opt/homebrew/opt/icu4c@77"))
        );
        assert_eq!(
            lookup_brew_formula(&entries, "openssl@1.1"),
            Some(PathBuf::from("/opt/homebrew/opt/openssl@1.1"))
        );
        assert_eq!(lookup_brew_formula(&entries, "missing"), None);
    }
}
