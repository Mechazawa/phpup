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

impl std::fmt::Display for OsKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MacOs => "macOS",
            Self::Linux => "Linux",
            Self::Other => "Other",
        })
    }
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

impl std::fmt::Display for PackageManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Brew => "Homebrew",
            Self::Apt => "apt",
            Self::Dnf => "dnf",
            Self::Pacman => "pacman",
            Self::Apk => "apk",
            Self::Unknown => "unknown",
        })
    }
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
        let brew_opt_entries = brew_prefix
            .as_deref()
            .map_or_else(BTreeMap::new, scan_brew_opt_entries);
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

    /// Return Homebrew formula names whose `INSTALL_RECEIPT.json` records
    /// `"installed_on_request": false`, meaning `brew autoremove` could remove them.
    pub fn brew_formulas_at_autoremove_risk(&self, formulas: &BTreeSet<String>) -> Vec<String> {
        let mut at_risk = BTreeSet::new();
        for formula in formulas {
            let Some(prefix) = self.brew_formula_prefix(formula) else {
                continue;
            };
            let receipt_path = prefix.join("INSTALL_RECEIPT.json");
            let Ok(raw) = fs::read_to_string(&receipt_path) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            if val
                .get("installed_on_request")
                .and_then(serde_json::Value::as_bool)
                == Some(false)
            {
                let name = prefix
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(formula);
                at_risk.insert(name.to_owned());
            }
        }
        at_risk.into_iter().collect()
    }

    pub fn header_exists(&self, rel_header: &str) -> bool {
        self.header_exists_with_extra(rel_header, &[])
    }

    pub fn header_exists_with_extra(
        &self,
        rel_header: &str,
        extra_include_dirs: &[PathBuf],
    ) -> bool {
        let mut include_dirs: Vec<PathBuf> = extra_include_dirs.to_vec();
        include_dirs.extend([
            PathBuf::from("/usr/include"),
            PathBuf::from("/usr/local/include"),
            PathBuf::from("/usr/include/x86_64-linux-gnu"),
            PathBuf::from("/usr/include/aarch64-linux-gnu"),
            PathBuf::from("/usr/include/arm-linux-gnueabihf"),
        ]);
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
        extra_include_dirs: &[PathBuf],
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
                        || dep
                            .headers
                            .iter()
                            .any(|h| self.header_exists_with_extra(h, extra_include_dirs))
                } else {
                    (dep.pkg_config.is_empty() && dep.headers.is_empty())
                        || dep
                            .pkg_config
                            .iter()
                            .any(|pc| self.pkg_config_exists(pc, extra_pc_paths))
                        || dep
                            .headers
                            .iter()
                            .any(|h| self.header_exists_with_extra(h, extra_include_dirs))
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
        extra_lib_paths: &[PathBuf],
        user_env: &BTreeMap<String, String>,
        add_rpath: bool,
    ) -> BTreeMap<String, String> {
        let mut env_map = BTreeMap::new();
        let mut pkg_paths: Vec<PathBuf> = Vec::new();
        let mut ldflags: Vec<String> = Vec::new();
        let mut cppflags: Vec<String> = Vec::new();
        let mut cxxflags: Vec<String> = Vec::new();
        let mut path_prefixes: Vec<PathBuf> = Vec::new();

        // User-declared library prefixes take priority before Homebrew/system defaults.
        for prefix in extra_lib_paths {
            if prefix.file_name().is_some_and(|n| n == "pkgconfig") && prefix.is_dir() {
                pkg_paths.push(prefix.clone());
            }
            let bin = prefix.join("bin");
            if bin.is_dir() {
                path_prefixes.push(bin);
            }
            for pc_rel in ["lib/pkgconfig", "lib64/pkgconfig", "share/pkgconfig"] {
                let pc = prefix.join(pc_rel);
                if pc.is_dir() {
                    pkg_paths.push(pc);
                }
            }
            for lib_rel in ["lib", "lib64"] {
                let lib = prefix.join(lib_rel);
                if lib.is_dir() {
                    ldflags.push(format!("-L{}", lib.display()));
                    if add_rpath {
                        ldflags.push(format!("-Wl,-rpath,{}", lib.display()));
                    }
                }
            }
            let inc = prefix.join("include");
            if inc.is_dir() {
                cppflags.push(format!("-I{}", inc.display()));
            }
        }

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

        // Prepend user-provided path/flag env vars so they take priority without clobbering
        // auto-detected Homebrew paths or host environment flags.
        let merged_pkg_paths = prepend_user_paths(user_env.get("PKG_CONFIG_PATH"), pkg_paths);
        if !merged_pkg_paths.is_empty() {
            env_map.insert(
                "PKG_CONFIG_PATH".to_owned(),
                join_paths(&merged_pkg_paths, env::var_os("PKG_CONFIG_PATH")),
            );
        }
        let merged_path_prefixes = prepend_user_paths(user_env.get("PATH"), path_prefixes);
        if !merged_path_prefixes.is_empty() {
            env_map.insert(
                "PATH".to_owned(),
                join_paths(&merged_path_prefixes, env::var_os("PATH")),
            );
        }
        for (key, detected) in [
            ("LDFLAGS", ldflags),
            ("CPPFLAGS", cppflags),
            ("CXXFLAGS", cxxflags),
        ] {
            if let Some(combined) =
                merge_flags(user_env.get(key), &detected, env::var(key).ok().as_deref())
            {
                env_map.insert(key.to_owned(), combined);
            }
        }

        // All other explicit user env overrides win verbatim.
        for (k, v) in user_env {
            if !matches!(
                k.as_str(),
                "PKG_CONFIG_PATH" | "PATH" | "LDFLAGS" | "CPPFLAGS" | "CXXFLAGS"
            ) {
                env_map.insert(k.clone(), v.clone());
            }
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

fn prepend_user_paths(user_val: Option<&String>, detected: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(raw) = user_val {
        for p in env::split_paths(raw) {
            if !p.as_os_str().is_empty() {
                out.push(p);
            }
        }
    }
    out.extend(detected);
    out
}

fn merge_flags(
    user_val: Option<&String>,
    detected: &[String],
    host_val: Option<&str>,
) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if let Some(u) = user_val.map(String::as_str).map(str::trim) {
        if !u.is_empty() {
            parts.push(u);
        }
    }
    for f in detected {
        let trimmed = f.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    if let Some(h) = host_val.map(str::trim) {
        if !h.is_empty() {
            parts.push(h);
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Expand a leading `~` or `~/` using `HOME` and trim surrounding whitespace.
pub fn expand_lib_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Merge multiple string path lists, trimming whitespace, skipping blanks, and preserving
/// first-seen order without duplicates.
pub fn merge_lib_paths<'a>(lists: impl IntoIterator<Item = &'a [String]>) -> Vec<String> {
    let mut out = Vec::new();
    for list in lists {
        for raw in list {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
                out.push(trimmed.to_owned());
            }
        }
    }
    out
}

/// Extract `-I/path` and `-I /path` include directories from `CPPFLAGS` (falling back to the
/// host `CPPFLAGS` environment variable when `cppflags` is `None`).
pub fn extract_include_dirs(cppflags: Option<&str>) -> Vec<PathBuf> {
    let host = env::var("CPPFLAGS").ok();
    let mut dirs = Vec::new();
    for raw in cppflags.into_iter().chain(host.as_deref()) {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            if tok == "-I" {
                if let Some(next) = tokens.get(i + 1) {
                    if !next.is_empty() {
                        dirs.push(PathBuf::from(next));
                    }
                    i += 2;
                    continue;
                }
            } else if let Some(rest) = tok.strip_prefix("-I") {
                if !rest.is_empty() {
                    dirs.push(PathBuf::from(rest));
                }
            }
            i += 1;
        }
    }
    dirs
}

fn join_paths(prefixes: &[PathBuf], existing: Option<std::ffi::OsString>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for p in prefixes {
        let s = p.to_string_lossy().into_owned();
        if !s.is_empty() && !parts.contains(&s) {
            parts.push(s);
        }
    }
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

    #[test]
    fn build_env_prepends_user_env_without_clobbering_detected_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let brew = tmp.path().join("homebrew");
        let ssl = brew.join("opt/openssl@3");
        fs::create_dir_all(ssl.join("lib/pkgconfig")).unwrap();
        fs::create_dir_all(ssl.join("include")).unwrap();
        fs::create_dir_all(brew.join("lib/pkgconfig")).unwrap();
        fs::create_dir_all(brew.join("include")).unwrap();

        let mut brew_opt_entries = BTreeMap::new();
        brew_opt_entries.insert("openssl@3".to_owned(), ssl.clone());
        let probe = PlatformProbe {
            os: OsKind::MacOs,
            arch: "aarch64".to_owned(),
            brew_prefix: Some(brew.clone()),
            brew_opt_entries,
            pkg_manager: PackageManager::Brew,
            multiarch_libdir: None,
        };

        let mut user_env = BTreeMap::new();
        user_env.insert(
            "PKG_CONFIG_PATH".to_owned(),
            "/custom/lib/pkgconfig".to_owned(),
        );
        user_env.insert("LDFLAGS".to_owned(), "-L/custom/lib".to_owned());
        user_env.insert("CPPFLAGS".to_owned(), "-I/custom/include".to_owned());
        user_env.insert("CC".to_owned(), "clang".to_owned());

        let env_map = probe.build_env_for_php(
            &PhpVersion::new(8, 4, 0),
            &BTreeSet::new(),
            &[],
            &user_env,
            true,
        );
        let pc = env_map.get("PKG_CONFIG_PATH").unwrap();
        assert!(pc.starts_with("/custom/lib/pkgconfig:"), "got: {pc}");
        assert!(
            pc.contains(&ssl.join("lib/pkgconfig").display().to_string()),
            "got: {pc}"
        );
        let ld = env_map.get("LDFLAGS").unwrap();
        assert!(ld.starts_with("-L/custom/lib "), "got: {ld}");
        assert!(
            ld.contains(&format!("-L{}", ssl.join("lib").display())),
            "got: {ld}"
        );
        let cpp = env_map.get("CPPFLAGS").unwrap();
        assert!(cpp.starts_with("-I/custom/include "), "got: {cpp}");
        assert!(
            cpp.contains(&format!("-I{}", ssl.join("include").display())),
            "got: {cpp}"
        );
        assert_eq!(env_map.get("CC").map(String::as_str), Some("clang"));
    }

    #[test]
    fn extract_include_dirs_and_header_lookup_honor_custom_paths() {
        let tmp = tempfile::TempDir::new().unwrap();
        let custom_inc = tmp.path().join("inc");
        fs::create_dir_all(custom_inc.join("custompkg")).unwrap();
        fs::write(custom_inc.join("custompkg/test.h"), "").unwrap();

        let flags = format!("-O2 -I/foo/include -I {}", custom_inc.display());
        let dirs = extract_include_dirs(Some(&flags));
        assert!(dirs.contains(&PathBuf::from("/foo/include")));
        assert!(dirs.contains(&custom_inc));

        let probe = PlatformProbe {
            os: OsKind::Linux,
            arch: "x86_64".to_owned(),
            brew_prefix: None,
            brew_opt_entries: BTreeMap::new(),
            pkg_manager: PackageManager::Apt,
            multiarch_libdir: None,
        };
        assert!(probe.header_exists_with_extra("custompkg/test.h", &dirs));
        assert!(!probe.header_exists_with_extra("custompkg/test.h", &[]));
    }

    #[test]
    fn extra_lib_paths_wire_pkg_config_rpath_cppflags_and_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let prefix = tmp.path().join("custom-ssl");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        fs::create_dir_all(prefix.join("lib/pkgconfig")).unwrap();
        fs::create_dir_all(prefix.join("include")).unwrap();
        fs::write(prefix.join("include/foo.h"), "").unwrap();

        let probe = PlatformProbe {
            os: OsKind::Linux,
            arch: "x86_64".to_owned(),
            brew_prefix: None,
            brew_opt_entries: BTreeMap::new(),
            pkg_manager: PackageManager::Apt,
            multiarch_libdir: None,
        };

        let env_dyn = probe.build_env_for_php(
            &PhpVersion::new(8, 4, 0),
            &BTreeSet::new(),
            std::slice::from_ref(&prefix),
            &BTreeMap::new(),
            true,
        );
        assert!(env_dyn
            .get("PATH")
            .unwrap()
            .contains(&prefix.join("bin").display().to_string()));
        assert!(env_dyn
            .get("PKG_CONFIG_PATH")
            .unwrap()
            .contains(&prefix.join("lib/pkgconfig").display().to_string()));
        let ld_dyn = env_dyn.get("LDFLAGS").unwrap();
        assert!(
            ld_dyn.contains(&format!("-L{}", prefix.join("lib").display())),
            "got: {ld_dyn}"
        );
        assert!(
            ld_dyn.contains(&format!("-Wl,-rpath,{}", prefix.join("lib").display())),
            "got: {ld_dyn}"
        );
        let cpp = env_dyn.get("CPPFLAGS").unwrap();
        assert!(
            cpp.contains(&format!("-I{}", prefix.join("include").display())),
            "got: {cpp}"
        );

        let env_static = probe.build_env_for_php(
            &PhpVersion::new(8, 4, 0),
            &BTreeSet::new(),
            std::slice::from_ref(&prefix),
            &BTreeMap::new(),
            false,
        );
        assert!(!env_static.get("LDFLAGS").unwrap().contains("-Wl,-rpath,"));

        let merged = merge_lib_paths([
            ["/a".to_owned(), " ".to_owned(), "/b".to_owned()].as_slice(),
            ["/b".to_owned(), "/c".to_owned()].as_slice(),
        ]);
        assert_eq!(merged, vec!["/a", "/b", "/c"]);
        assert_eq!(expand_lib_path("  /opt/ssl  "), PathBuf::from("/opt/ssl"));
    }

    #[test]
    fn detects_brew_formulas_at_autoremove_risk() {
        let tmp = tempfile::TempDir::new().unwrap();
        let opt = tmp.path().join("opt");
        let gd = opt.join("gd");
        let curl = opt.join("curl");
        fs::create_dir_all(&gd).unwrap();
        fs::create_dir_all(&curl).unwrap();
        fs::write(
            gd.join("INSTALL_RECEIPT.json"),
            r#"{"installed_on_request": false}"#,
        )
        .unwrap();
        fs::write(
            curl.join("INSTALL_RECEIPT.json"),
            r#"{"installed_on_request": true}"#,
        )
        .unwrap();

        let mut brew_opt_entries = BTreeMap::new();
        brew_opt_entries.insert("gd".to_owned(), gd);
        brew_opt_entries.insert("curl".to_owned(), curl);
        let probe = PlatformProbe {
            os: OsKind::MacOs,
            arch: "aarch64".to_owned(),
            brew_prefix: Some(tmp.path().to_path_buf()),
            brew_opt_entries,
            pkg_manager: PackageManager::Brew,
            multiarch_libdir: None,
        };

        let formulas = BTreeSet::from(["gd".to_owned(), "curl".to_owned(), "missing".to_owned()]);
        assert_eq!(
            probe.brew_formulas_at_autoremove_risk(&formulas),
            vec!["gd"]
        );
        assert_eq!(OsKind::MacOs.to_string(), "macOS");
        assert_eq!(PackageManager::Brew.to_string(), "Homebrew");
    }
}
