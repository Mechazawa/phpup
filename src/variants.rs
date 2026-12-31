use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use crate::platform::{OsKind, PlatformProbe};
use crate::semver::PhpVersion;

#[derive(Debug, Clone, Copy)]
pub struct SysDep {
    pub pkg_config: &'static [&'static str],
    pub headers: &'static [&'static str],
    pub brew: &'static [&'static str],
    pub apt: &'static [&'static str],
    pub dnf: &'static [&'static str],
    pub pacman: &'static [&'static str],
    pub apk: &'static [&'static str],
}

#[derive(Debug, Clone, Copy)]
pub struct VariantDef {
    pub name: &'static str,
    pub description: &'static str,
    pub deps: &'static [SysDep],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerExtKind {
    AlwaysBuiltin,
    BuiltinVariant(&'static str),
    ExternalExtension(String),
}

const DEP_ZLIB: SysDep = SysDep {
    pkg_config: &["zlib"],
    headers: &["zlib.h"],
    brew: &["zlib"],
    apt: &["zlib1g-dev"],
    dnf: &["zlib-devel"],
    pacman: &["zlib"],
    apk: &["zlib-dev"],
};

const DEP_OPENSSL: SysDep = SysDep {
    pkg_config: &["openssl"],
    headers: &["openssl/opensslv.h"],
    brew: &["openssl@3"],
    apt: &["libssl-dev"],
    dnf: &["openssl-devel"],
    pacman: &["openssl"],
    apk: &["openssl-dev"],
};

const DEP_CURL: SysDep = SysDep {
    pkg_config: &["libcurl"],
    headers: &["curl/curl.h"],
    brew: &["curl"],
    apt: &["libcurl4-openssl-dev"],
    dnf: &["libcurl-devel"],
    pacman: &["curl"],
    apk: &["curl-dev"],
};

const DEP_LIBXML: SysDep = SysDep {
    pkg_config: &["libxml-2.0"],
    headers: &["libxml2/libxml/parser.h"],
    brew: &["libxml2"],
    apt: &["libxml2-dev"],
    dnf: &["libxml2-devel"],
    pacman: &["libxml2"],
    apk: &["libxml2-dev"],
};

const DEP_ONIGURUMA: SysDep = SysDep {
    pkg_config: &["oniguruma"],
    headers: &["oniguruma.h"],
    brew: &["oniguruma"],
    apt: &["libonig-dev"],
    dnf: &["oniguruma-devel"],
    pacman: &["oniguruma"],
    apk: &["oniguruma-dev"],
};

const DEP_SQLITE: SysDep = SysDep {
    pkg_config: &["sqlite3"],
    headers: &["sqlite3.h"],
    brew: &["sqlite"],
    apt: &["libsqlite3-dev"],
    dnf: &["sqlite-devel"],
    pacman: &["sqlite"],
    apk: &["sqlite-dev"],
};

const DEP_ICU: SysDep = SysDep {
    pkg_config: &["icu-i18n", "icu-uc"],
    headers: &["unicode/uvernum.h"],
    brew: &["icu4c"],
    apt: &["libicu-dev"],
    dnf: &["libicu-devel"],
    pacman: &["icu"],
    apk: &["icu-dev"],
};

const DEP_ZIP: SysDep = SysDep {
    pkg_config: &["libzip"],
    headers: &["zip.h"],
    brew: &["libzip"],
    apt: &["libzip-dev"],
    dnf: &["libzip-devel"],
    pacman: &["libzip"],
    apk: &["libzip-dev"],
};

const DEP_SODIUM: SysDep = SysDep {
    pkg_config: &["libsodium"],
    headers: &["sodium.h"],
    brew: &["libsodium"],
    apt: &["libsodium-dev"],
    dnf: &["libsodium-devel"],
    pacman: &["libsodium"],
    apk: &["libsodium-dev"],
};

const DEP_READLINE: SysDep = SysDep {
    pkg_config: &["readline"],
    headers: &["readline/readline.h"],
    brew: &["readline"],
    apt: &["libreadline-dev"],
    dnf: &["readline-devel"],
    pacman: &["readline"],
    apk: &["readline-dev"],
};

const DEP_EDITLINE: SysDep = SysDep {
    pkg_config: &["libedit"],
    headers: &["editline/readline.h"],
    brew: &["libedit"],
    apt: &["libedit-dev"],
    dnf: &["libedit-devel"],
    pacman: &["libedit"],
    apk: &["libedit-dev"],
};

const DEP_BZIP2: SysDep = SysDep {
    pkg_config: &["bzip2"],
    headers: &["bzlib.h"],
    brew: &["bzip2"],
    apt: &["libbz2-dev"],
    dnf: &["bzip2-devel"],
    pacman: &["bzip2"],
    apk: &["bzip2-dev"],
};

const DEP_PNG: SysDep = SysDep {
    pkg_config: &["libpng"],
    headers: &["png.h"],
    brew: &["libpng"],
    apt: &["libpng-dev"],
    dnf: &["libpng-devel"],
    pacman: &["libpng"],
    apk: &["libpng-dev"],
};

const DEP_JPEG: SysDep = SysDep {
    pkg_config: &["libjpeg"],
    headers: &["jpeglib.h"],
    brew: &["jpeg-turbo", "libjpeg"],
    apt: &["libjpeg-dev"],
    dnf: &["libjpeg-turbo-devel"],
    pacman: &["libjpeg-turbo"],
    apk: &["libjpeg-turbo-dev"],
};

const DEP_FREETYPE: SysDep = SysDep {
    pkg_config: &["freetype2"],
    headers: &["freetype2/ft2build.h"],
    brew: &["freetype"],
    apt: &["libfreetype6-dev"],
    dnf: &["freetype-devel"],
    pacman: &["freetype2"],
    apk: &["freetype-dev"],
};

const DEP_WEBP: SysDep = SysDep {
    pkg_config: &["libwebp"],
    headers: &["webp/decode.h"],
    brew: &["webp"],
    apt: &["libwebp-dev"],
    dnf: &["libwebp-devel"],
    pacman: &["libwebp"],
    apk: &["libwebp-dev"],
};

const DEP_PGSQL: SysDep = SysDep {
    pkg_config: &["libpq"],
    headers: &["libpq-fe.h", "postgresql/libpq-fe.h"],
    brew: &["libpq"],
    apt: &["libpq-dev"],
    dnf: &["libpq-devel"],
    pacman: &["postgresql-libs"],
    apk: &["libpq-dev"],
};

const DEP_GMP: SysDep = SysDep {
    pkg_config: &["gmp"],
    headers: &["gmp.h"],
    brew: &["gmp"],
    apt: &["libgmp-dev"],
    dnf: &["gmp-devel"],
    pacman: &["gmp"],
    apk: &["gmp-dev"],
};

const DEP_LDAP: SysDep = SysDep {
    pkg_config: &["ldap"],
    headers: &["ldap.h"],
    brew: &["openldap"],
    apt: &["libldap2-dev"],
    dnf: &["openldap-devel"],
    pacman: &["libldap"],
    apk: &["openldap-dev"],
};

const DEP_TIDY: SysDep = SysDep {
    pkg_config: &["tidy"],
    headers: &["tidy.h", "tidy/tidy.h"],
    brew: &["tidy-html5"],
    apt: &["libtidy-dev"],
    dnf: &["libtidy-devel"],
    pacman: &["tidy"],
    apk: &["tidyhtml-dev"],
};

const DEP_XSLT: SysDep = SysDep {
    pkg_config: &["libxslt"],
    headers: &["libxslt/xslt.h"],
    brew: &["libxslt"],
    apt: &["libxslt1-dev"],
    dnf: &["libxslt-devel"],
    pacman: &["libxslt"],
    apk: &["libxslt-dev"],
};

const DEP_FFI: SysDep = SysDep {
    pkg_config: &["libffi"],
    headers: &["ffi.h"],
    brew: &["libffi"],
    apt: &["libffi-dev"],
    dnf: &["libffi-devel"],
    pacman: &["libffi"],
    apk: &["libffi-dev"],
};

const DEP_SNMP: SysDep = SysDep {
    pkg_config: &["netsnmp"],
    headers: &["net-snmp/net-snmp-config.h"],
    brew: &["net-snmp"],
    apt: &["libsnmp-dev"],
    dnf: &["net-snmp-devel"],
    pacman: &["net-snmp"],
    apk: &["net-snmp-dev"],
};

const DEP_ARGON2: SysDep = SysDep {
    pkg_config: &["libargon2"],
    headers: &["argon2.h"],
    brew: &["argon2"],
    apt: &["libargon2-dev"],
    dnf: &["libargon2-devel"],
    pacman: &["argon2"],
    apk: &["argon2-dev"],
};

const DEP_ICONV: SysDep = SysDep {
    pkg_config: &[],
    headers: &["iconv.h"],
    brew: &["libiconv"],
    apt: &[],
    dnf: &[],
    pacman: &[],
    apk: &[],
};

const DEP_GETTEXT: SysDep = SysDep {
    pkg_config: &[],
    headers: &["libintl.h"],
    brew: &["gettext"],
    apt: &[],
    dnf: &[],
    pacman: &[],
    apk: &[],
};

pub static VARIANTS: &[VariantDef] = &[
    VariantDef {
        name: "bcmath",
        description: "Binary calculator math",
        deps: &[],
    },
    VariantDef {
        name: "bz2",
        description: "Bzip2 compression",
        deps: &[DEP_BZIP2],
    },
    VariantDef {
        name: "calendar",
        description: "Calendar conversion",
        deps: &[],
    },
    VariantDef {
        name: "ctype",
        description: "Character type checks",
        deps: &[],
    },
    VariantDef {
        name: "curl",
        description: "cURL HTTP client",
        deps: &[DEP_CURL],
    },
    VariantDef {
        name: "dba",
        description: "Database abstraction",
        deps: &[],
    },
    VariantDef {
        name: "debug",
        description: "Debug build symbols",
        deps: &[],
    },
    VariantDef {
        name: "dom",
        description: "DOM XML extension",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "editline",
        description: "libedit CLI line editing",
        deps: &[DEP_EDITLINE],
    },
    VariantDef {
        name: "exif",
        description: "Image EXIF metadata",
        deps: &[],
    },
    VariantDef {
        name: "ffi",
        description: "Foreign Function Interface",
        deps: &[DEP_FFI],
    },
    VariantDef {
        name: "fileinfo",
        description: "MIME type detection",
        deps: &[],
    },
    VariantDef {
        name: "filter",
        description: "Input filtering",
        deps: &[],
    },
    VariantDef {
        name: "ftp",
        description: "FTP client",
        deps: &[],
    },
    VariantDef {
        name: "gd",
        description: "GD image processing",
        deps: &[DEP_PNG, DEP_JPEG, DEP_FREETYPE, DEP_WEBP],
    },
    VariantDef {
        name: "gettext",
        description: "GNU gettext i18n",
        deps: &[DEP_GETTEXT],
    },
    VariantDef {
        name: "gmp",
        description: "GNU Multiple Precision",
        deps: &[DEP_GMP],
    },
    VariantDef {
        name: "iconv",
        description: "Character encoding conversion",
        deps: &[DEP_ICONV],
    },
    VariantDef {
        name: "intl",
        description: "ICU internationalization",
        deps: &[DEP_ICU],
    },
    VariantDef {
        name: "ipc",
        description: "shmop + sysvmsg/sem/shm",
        deps: &[],
    },
    VariantDef {
        name: "json",
        description: "JSON (bundled/always-on in PHP 8.0+)",
        deps: &[],
    },
    VariantDef {
        name: "ldap",
        description: "LDAP client",
        deps: &[DEP_LDAP],
    },
    VariantDef {
        name: "mbstring",
        description: "Multibyte strings (oniguruma)",
        deps: &[DEP_ONIGURUMA],
    },
    VariantDef {
        name: "mysql",
        description: "mysqli + pdo_mysql via mysqlnd",
        deps: &[],
    },
    VariantDef {
        name: "opcache",
        description: "Zend OPcache (always-on in PHP 8.5+)",
        deps: &[],
    },
    VariantDef {
        name: "openssl",
        description: "OpenSSL TLS/crypto",
        deps: &[DEP_OPENSSL],
    },
    VariantDef {
        name: "argon2",
        description: "Argon2 password hashing",
        deps: &[DEP_ARGON2],
    },
    VariantDef {
        name: "pcntl",
        description: "Process control",
        deps: &[],
    },
    VariantDef {
        name: "pdo",
        description: "PHP Data Objects",
        deps: &[],
    },
    VariantDef {
        name: "pear",
        description: "PEAR installer",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "pgsql",
        description: "PostgreSQL + pdo_pgsql",
        deps: &[DEP_PGSQL],
    },
    VariantDef {
        name: "phar",
        description: "PHAR archives",
        deps: &[],
    },
    VariantDef {
        name: "phpdbg",
        description: "Interactive PHP debugger",
        deps: &[],
    },
    VariantDef {
        name: "posix",
        description: "POSIX functions",
        deps: &[],
    },
    VariantDef {
        name: "readline",
        description: "GNU readline CLI editing",
        deps: &[DEP_READLINE],
    },
    VariantDef {
        name: "session",
        description: "HTTP sessions",
        deps: &[],
    },
    VariantDef {
        name: "shmop",
        description: "Shared memory operations",
        deps: &[],
    },
    VariantDef {
        name: "simplexml",
        description: "SimpleXML",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "snmp",
        description: "SNMP support",
        deps: &[DEP_SNMP],
    },
    VariantDef {
        name: "soap",
        description: "SOAP protocol",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "sockets",
        description: "Low-level sockets",
        deps: &[],
    },
    VariantDef {
        name: "sodium",
        description: "Libsodium cryptography",
        deps: &[DEP_SODIUM],
    },
    VariantDef {
        name: "sqlite",
        description: "SQLite3 + pdo_sqlite",
        deps: &[DEP_SQLITE],
    },
    VariantDef {
        name: "sysvmsg",
        description: "System V messages",
        deps: &[],
    },
    VariantDef {
        name: "sysvsem",
        description: "System V semaphores",
        deps: &[],
    },
    VariantDef {
        name: "sysvshm",
        description: "System V shared memory",
        deps: &[],
    },
    VariantDef {
        name: "tidy",
        description: "HTML Tidy",
        deps: &[DEP_TIDY],
    },
    VariantDef {
        name: "tokenizer",
        description: "PHP tokenizer",
        deps: &[],
    },
    VariantDef {
        name: "xml",
        description: "XML / libxml / dom / simplexml / xmlreader / xmlwriter",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "xmlreader",
        description: "XMLReader",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "xmlwriter",
        description: "XMLWriter",
        deps: &[DEP_LIBXML],
    },
    VariantDef {
        name: "xsl",
        description: "XSL transformations",
        deps: &[DEP_XSLT],
    },
    VariantDef {
        name: "zip",
        description: "ZIP archives (libzip)",
        deps: &[DEP_ZIP],
    },
    VariantDef {
        name: "zlib",
        description: "Zlib compression",
        deps: &[DEP_ZLIB],
    },
    VariantDef {
        name: "zts",
        description: "Zend Thread Safety",
        deps: &[],
    },
];

pub fn find_variant(name: &str) -> Option<&'static VariantDef> {
    VARIANTS.iter().find(|v| v.name == name)
}

pub fn normalize_variant_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mysqli" | "pdo_mysql" | "pdo-mysql" | "mysqlnd" => "mysql".to_owned(),
        "pdo_pgsql" | "pdo-pgsql" => "pgsql".to_owned(),
        "sqlite3" | "pdo_sqlite" | "pdo-sqlite" => "sqlite".to_owned(),
        "libxml" => "xml".to_owned(),
        "zend opcache" | "zend-opcache" | "zend_opcache" => "opcache".to_owned(),
        "libsodium" => "sodium".to_owned(),
        "mbregex" => "mbstring".to_owned(),
        "libedit" => "editline".to_owned(),
        "bz2" | "bzip2" => "bz2".to_owned(),
        other => other.to_owned(),
    }
}

pub fn is_bundled_core_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "bcmath"
            | "bz2"
            | "calendar"
            | "ctype"
            | "curl"
            | "dba"
            | "dom"
            | "enchant"
            | "exif"
            | "ffi"
            | "fileinfo"
            | "filter"
            | "ftp"
            | "gd"
            | "gettext"
            | "gmp"
            | "iconv"
            | "intl"
            | "json"
            | "ldap"
            | "mbstring"
            | "mysqli"
            | "odbc"
            | "opcache"
            | "openssl"
            | "pcntl"
            | "pdo"
            | "pdo_dblib"
            | "pdo_firebird"
            | "pdo_mysql"
            | "pdo_odbc"
            | "pdo_pgsql"
            | "pdo_sqlite"
            | "pgsql"
            | "phar"
            | "posix"
            | "pspell"
            | "readline"
            | "session"
            | "shmop"
            | "simplexml"
            | "snmp"
            | "soap"
            | "sockets"
            | "sodium"
            | "sqlite3"
            | "sysvmsg"
            | "sysvsem"
            | "sysvshm"
            | "tidy"
            | "tokenizer"
            | "xml"
            | "xmlreader"
            | "xmlwriter"
            | "xsl"
            | "zip"
            | "zlib"
    )
}

pub fn classify_composer_ext(raw_name: &str, php_version: Option<&PhpVersion>) -> ComposerExtKind {
    let lower = raw_name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "core" | "date" | "hash" | "pcre" | "random" | "reflection" | "spl" | "standard"
        | "libxml" | "uri" | "lexbor" => ComposerExtKind::AlwaysBuiltin,
        "json" => {
            if php_version.is_some_and(|v| v >= &PhpVersion::new(8, 0, 0)) {
                ComposerExtKind::AlwaysBuiltin
            } else {
                ComposerExtKind::BuiltinVariant("json")
            }
        }
        "opcache" | "zend opcache" | "zend-opcache" | "zend_opcache" => {
            if php_version.is_some_and(|v| v >= &PhpVersion::new(8, 5, 0)) {
                ComposerExtKind::AlwaysBuiltin
            } else {
                ComposerExtKind::BuiltinVariant("opcache")
            }
        }
        "bcmath" | "bz2" | "calendar" | "ctype" | "curl" | "dba" | "dom" | "exif" | "ffi"
        | "fileinfo" | "filter" | "ftp" | "gd" | "gettext" | "gmp" | "iconv" | "intl" | "ldap"
        | "mbstring" | "pcntl" | "pdo" | "phar" | "posix" | "readline" | "session" | "shmop"
        | "simplexml" | "snmp" | "soap" | "sockets" | "sodium" | "sysvmsg" | "sysvsem"
        | "sysvshm" | "tidy" | "tokenizer" | "xml" | "xmlreader" | "xmlwriter" | "xsl" | "zip"
        | "zlib" => {
            let static_name = VARIANTS
                .iter()
                .find(|v| v.name == lower)
                .map_or("xml", |v| v.name);
            ComposerExtKind::BuiltinVariant(static_name)
        }
        "mysqli" | "mysqlnd" | "pdo_mysql" => ComposerExtKind::BuiltinVariant("mysql"),
        "pgsql" | "pdo_pgsql" => ComposerExtKind::BuiltinVariant("pgsql"),
        "sqlite3" | "pdo_sqlite" => ComposerExtKind::BuiltinVariant("sqlite"),
        other => ComposerExtKind::ExternalExtension(other.to_owned()),
    }
}

/// Inputs for generating version-aware `./configure` arguments.
pub struct ConfigureRequest<'a> {
    pub version: &'a PhpVersion,
    pub prefix: &'a Path,
    pub sapis: &'a [String],
    pub enabled: &'a BTreeSet<String>,
    pub disabled: &'a BTreeSet<String>,
    pub probe: &'a PlatformProbe,
    pub extra_user_args: &'a [String],
    pub static_build: bool,
}

/// Generate version-aware `./configure` arguments for the requested SAPIs and variants.
pub fn build_configure_args(req: &ConfigureRequest<'_>) -> Vec<String> {
    let ConfigureRequest {
        version,
        prefix,
        sapis,
        enabled,
        disabled,
        probe,
        extra_user_args,
        static_build,
    } = *req;
    let mut args = vec![
        format!("--prefix={}", prefix.display()),
        format!("--with-config-file-path={}/etc", prefix.display()),
        format!(
            "--with-config-file-scan-dir={}/etc/conf.d",
            prefix.display()
        ),
        "--disable-all".to_owned(),
        "--enable-short-tags".to_owned(),
    ];

    if static_build {
        args.push("--enable-static".to_owned());
        args.push("--disable-shared".to_owned());
    }

    if !enabled.contains("phpdbg") || disabled.contains("phpdbg") {
        args.push("--disable-phpdbg".to_owned());
    }

    let extra_pc_paths: Vec<PathBuf> = probe
        .brew_prefix
        .iter()
        .flat_map(|root| {
            let mut paths = vec![root.join("lib/pkgconfig")];
            for f in ["webp", "libavif"] {
                if let Some(p) = probe.brew_formula_prefix(f) {
                    paths.push(p.join("lib/pkgconfig"));
                }
            }
            paths
        })
        .collect();

    // Single-pass SAPI selection (CLI, FPM, and/or CGI).
    let want_cli = sapis.iter().any(|s| s.eq_ignore_ascii_case("cli"));
    let want_fpm = sapis.iter().any(|s| s.eq_ignore_ascii_case("fpm"));
    let include_cgi = sapis.iter().any(|s| s.eq_ignore_ascii_case("cgi"));
    if want_cli {
        args.push("--enable-cli".to_owned());
    } else {
        args.push("--disable-cli".to_owned());
    }
    if want_fpm {
        args.push("--enable-fpm".to_owned());
        if probe.os == OsKind::Linux && probe.pkg_config_exists("libsystemd", &extra_pc_paths) {
            args.push("--with-fpm-systemd".to_owned());
        }
    } else {
        args.push("--disable-fpm".to_owned());
    }
    if include_cgi {
        args.push("--enable-cgi".to_owned());
    } else {
        args.push("--disable-cgi".to_owned());
    }

    // Linux multiarch libdir hint
    if let Some(ref libdir) = probe.multiarch_libdir {
        args.push(format!("--with-libdir={libdir}"));
    }

    // On Apple Silicon, PHP 8.0–8.1.10 requires external PCRE2.
    if probe.is_apple_silicon()
        && version >= &PhpVersion::new(8, 0, 0)
        && version < &PhpVersion::new(8, 1, 11)
    {
        if let Some(pcre2_prefix) = probe.brew_formula_prefix("pcre2") {
            args.push(format!("--with-external-pcre={}", pcre2_prefix.display()));
        } else {
            args.push("--with-external-pcre".to_owned());
        }
    }

    let has_pdo = enabled.contains("pdo") && !disabled.contains("pdo");
    // Avoid passing both readline and editline; readline takes precedence if both somehow set.
    let use_editline = enabled.contains("editline")
        && !disabled.contains("editline")
        && !enabled.contains("readline");

    for variant in enabled {
        if disabled.contains(variant) {
            continue;
        }
        match variant.as_str() {
            "bcmath" => args.push("--enable-bcmath".to_owned()),
            "bz2" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("bzip2") {
                        args.push(format!("--with-bz2={}", p.display()));
                    } else {
                        args.push("--with-bz2".to_owned());
                    }
                } else {
                    args.push("--with-bz2".to_owned());
                }
            }
            "calendar" => args.push("--enable-calendar".to_owned()),
            "ctype" => args.push("--enable-ctype".to_owned()),
            "curl" => args.push("--with-curl".to_owned()),
            "dba" => args.push("--enable-dba".to_owned()),
            "debug" => args.push("--enable-debug".to_owned()),
            "dom" => args.push("--enable-dom".to_owned()),
            "editline" if use_editline => args.push("--with-libedit".to_owned()),
            "exif" => args.push("--enable-exif".to_owned()),
            "ffi" => args.push("--with-ffi".to_owned()),
            "fileinfo" => args.push("--enable-fileinfo".to_owned()),
            "filter" => args.push("--enable-filter".to_owned()),
            "ftp" => args.push("--enable-ftp".to_owned()),
            "gd" => {
                args.push("--enable-gd".to_owned());
                args.push("--with-jpeg".to_owned());
                args.push("--with-freetype".to_owned());
                if probe.pkg_config_exists("libwebp", &extra_pc_paths)
                    || probe.brew_formula_prefix("webp").is_some()
                {
                    args.push("--with-webp".to_owned());
                }
                if version >= &PhpVersion::new(8, 1, 0)
                    && (probe.pkg_config_exists("libavif", &extra_pc_paths)
                        || probe.brew_formula_prefix("libavif").is_some())
                {
                    args.push("--with-avif".to_owned());
                }
            }
            "gettext" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("gettext") {
                        args.push(format!("--with-gettext={}", p.display()));
                    } else {
                        args.push("--with-gettext".to_owned());
                    }
                } else {
                    args.push("--with-gettext".to_owned());
                }
            }
            "gmp" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("gmp") {
                        args.push(format!("--with-gmp={}", p.display()));
                    } else {
                        args.push("--with-gmp".to_owned());
                    }
                } else {
                    args.push("--with-gmp".to_owned());
                }
            }
            "iconv" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("libiconv") {
                        args.push(format!("--with-iconv={}", p.display()));
                    } else {
                        args.push("--with-iconv".to_owned());
                    }
                } else {
                    args.push("--with-iconv".to_owned());
                }
            }
            "intl" => args.push("--enable-intl".to_owned()),
            "ipc" => {
                args.push("--enable-shmop".to_owned());
                args.push("--enable-sysvmsg".to_owned());
                args.push("--enable-sysvsem".to_owned());
                args.push("--enable-sysvshm".to_owned());
            }
            "json" => {
                if version < &PhpVersion::new(8, 0, 0) {
                    args.push("--enable-json".to_owned());
                }
            }
            "ldap" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("openldap") {
                        args.push(format!("--with-ldap={}", p.display()));
                    } else {
                        args.push("--with-ldap".to_owned());
                    }
                } else {
                    args.push("--with-ldap".to_owned());
                }
            }
            "mbstring" => args.push("--enable-mbstring".to_owned()),
            "mysql" => {
                args.push("--enable-mysqlnd".to_owned());
                args.push("--with-mysqli=mysqlnd".to_owned());
                if has_pdo {
                    args.push("--with-pdo-mysql=mysqlnd".to_owned());
                }
                if !enabled.contains("zlib") || disabled.contains("zlib") {
                    args.push("--disable-mysqlnd-compression-support".to_owned());
                }
                if let Some(sock) = probe.detect_mysql_socket() {
                    args.push(format!("--with-mysql-sock={}", sock.display()));
                }
            }
            "opcache" => {
                // PHP 8.5+ makes OPcache always-on and removed --enable-opcache.
                // Shared opcache.so cannot be dlopen'd by an `-all-static` Linux binary.
                if version < &PhpVersion::new(8, 5, 0) {
                    if static_build && probe.os == OsKind::Linux {
                        args.push("--disable-opcache".to_owned());
                    } else {
                        args.push("--enable-opcache".to_owned());
                    }
                }
            }
            "openssl" => args.push("--with-openssl".to_owned()),
            "argon2" => args.push("--with-password-argon2".to_owned()),
            "pcntl" => args.push("--enable-pcntl".to_owned()),
            "pdo" => args.push("--enable-pdo".to_owned()),
            "pear" => args.push(format!("--with-pear={}/lib/php/pear", prefix.display())),
            "pgsql" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("libpq") {
                        args.push(format!("--with-pgsql={}", p.display()));
                        if has_pdo {
                            args.push(format!("--with-pdo-pgsql={}", p.display()));
                        }
                    } else {
                        args.push("--with-pgsql".to_owned());
                        if has_pdo {
                            args.push("--with-pdo-pgsql".to_owned());
                        }
                    }
                } else {
                    args.push("--with-pgsql".to_owned());
                    if has_pdo {
                        args.push("--with-pdo-pgsql".to_owned());
                    }
                }
            }
            "phar" => args.push("--enable-phar".to_owned()),
            "phpdbg" => args.push("--enable-phpdbg".to_owned()),
            "posix" => args.push("--enable-posix".to_owned()),
            "readline" => {
                if probe.os == OsKind::MacOs {
                    if let Some(p) = probe.brew_formula_prefix("readline") {
                        args.push(format!("--with-readline={}", p.display()));
                    } else {
                        args.push("--with-libedit".to_owned());
                    }
                } else {
                    args.push("--with-readline".to_owned());
                }
            }
            "session" => args.push("--enable-session".to_owned()),
            "shmop" => args.push("--enable-shmop".to_owned()),
            "simplexml" => args.push("--enable-simplexml".to_owned()),
            "snmp" => args.push("--with-snmp".to_owned()),
            "soap" => args.push("--enable-soap".to_owned()),
            "sockets" => args.push("--enable-sockets".to_owned()),
            "sodium" => args.push("--with-sodium".to_owned()),
            "sqlite" => {
                args.push("--with-sqlite3".to_owned());
                if has_pdo {
                    args.push("--with-pdo-sqlite".to_owned());
                }
            }
            "sysvmsg" => args.push("--enable-sysvmsg".to_owned()),
            "sysvsem" => args.push("--enable-sysvsem".to_owned()),
            "sysvshm" => args.push("--enable-sysvshm".to_owned()),
            "tidy" => args.push("--with-tidy".to_owned()),
            "tokenizer" => args.push("--enable-tokenizer".to_owned()),
            "xml" => {
                args.push("--with-libxml".to_owned());
                if !disabled.contains("dom") {
                    args.push("--enable-dom".to_owned());
                }
                if !disabled.contains("simplexml") {
                    args.push("--enable-simplexml".to_owned());
                }
                args.push("--enable-xml".to_owned());
                if !disabled.contains("xmlreader") {
                    args.push("--enable-xmlreader".to_owned());
                }
                if !disabled.contains("xmlwriter") {
                    args.push("--enable-xmlwriter".to_owned());
                }
            }
            "xmlreader" => args.push("--enable-xmlreader".to_owned()),
            "xmlwriter" => args.push("--enable-xmlwriter".to_owned()),
            "xsl" => args.push("--with-xsl".to_owned()),
            "zip" => args.push("--with-zip".to_owned()),
            "zlib" => args.push("--with-zlib".to_owned()),
            "zts" => {
                if version < &PhpVersion::new(8, 0, 0) {
                    args.push("--enable-maintainer-zts".to_owned());
                } else {
                    args.push("--enable-zts".to_owned());
                }
            }
            _ => {}
        }
    }

    // Deduplicate while preserving order.
    let mut deduped = Vec::new();
    let mut seen = HashSet::new();
    for arg in args {
        if seen.insert(arg.clone()) {
            deduped.push(arg);
        }
    }

    // Ensure explicit user raw configure args override any generated flag with the same base key.
    let user_keys: HashSet<&str> = extra_user_args.iter().map(|a| flag_base_name(a)).collect();
    deduped.retain(|a| !user_keys.contains(flag_base_name(a)));
    deduped.extend(extra_user_args.iter().cloned());

    deduped
}

fn flag_base_name(arg: &str) -> &str {
    arg.split('=').next().unwrap_or(arg)
}

/// Extract supported `--enable-*`, `--disable-*`, `--with-*`, `--without-*` option names from
/// `./configure --help` output.
pub fn parse_configure_help(help_output: &str) -> HashSet<String> {
    let mut flags = HashSet::new();
    for line in help_output.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("--") {
            continue;
        }
        let token = trimmed.split_whitespace().next().unwrap_or("");
        let clean = token
            .split(['=', '['])
            .next()
            .unwrap_or(token)
            .trim_end_matches(',');
        if clean.starts_with("--") {
            flags.insert(clean.to_owned());
            // Autoconf prints only one side of --enable/--disable and --with/--without pairs.
            if let Some(rest) = clean.strip_prefix("--enable-") {
                flags.insert(format!("--disable-{rest}"));
            } else if let Some(rest) = clean.strip_prefix("--disable-") {
                flags.insert(format!("--enable-{rest}"));
            } else if let Some(rest) = clean.strip_prefix("--with-") {
                flags.insert(format!("--without-{rest}"));
            } else if let Some(rest) = clean.strip_prefix("--without-") {
                flags.insert(format!("--with-{rest}"));
            }
        }
    }
    flags
}

/// Drop variant-generated flags not present in `./configure --help`, returning `(kept, dropped)`.
/// Explicit user flags passed via `-- <args>` are always kept verbatim.
pub fn filter_supported_configure_args<S: std::hash::BuildHasher>(
    args: Vec<String>,
    supported: &HashSet<String, S>,
    explicit_user_args: &[String],
) -> (Vec<String>, Vec<String>) {
    if supported.is_empty() {
        return (args, Vec::new());
    }
    let user_set: HashSet<&str> = explicit_user_args.iter().map(String::as_str).collect();
    let mut kept = Vec::new();
    let mut dropped = Vec::new();

    for arg in args {
        if user_set.contains(arg.as_str()) {
            kept.push(arg);
            continue;
        }
        let base = flag_base_name(&arg);
        if matches!(
            base,
            "--prefix" | "--with-config-file-path" | "--with-config-file-scan-dir"
        ) || supported.contains(base)
        {
            kept.push(arg);
        } else {
            dropped.push(arg);
        }
    }
    (kept, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_configure_help_and_infers_inverse_flags() {
        let help = r"
  --enable-cli            Build CLI version of PHP
  --disable-all           Disable all extensions enabled by default
  --with-openssl          Include OpenSSL support
  --with-zip              Include Zip read/write support
  --enable-zts            Enable thread safety
";
        let flags = parse_configure_help(help);
        assert!(flags.contains("--enable-cli"));
        assert!(flags.contains("--disable-cli"));
        assert!(flags.contains("--enable-all"));
        assert!(flags.contains("--with-openssl"));
        assert!(flags.contains("--without-openssl"));
        assert!(!flags.contains("--enable-opcache"));
        assert!(!flags.contains("--enable-json"));
    }

    #[test]
    fn filters_unsupported_variant_flags_but_keeps_user_flags() {
        let supported =
            parse_configure_help("  --enable-cli\n  --with-openssl\n  --enable-mbstring\n");
        let args = vec![
            "--prefix=/tmp/php".to_owned(),
            "--enable-cli".to_owned(),
            "--enable-opcache".to_owned(),
            "--with-custom-flag=1".to_owned(),
        ];
        let user = vec!["--with-custom-flag=1".to_owned()];
        let (kept, dropped) = filter_supported_configure_args(args, &supported, &user);
        assert!(kept.contains(&"--prefix=/tmp/php".to_owned()));
        assert!(kept.contains(&"--enable-cli".to_owned()));
        assert!(kept.contains(&"--with-custom-flag=1".to_owned()));
        assert_eq!(dropped, vec!["--enable-opcache".to_owned()]);
    }

    #[test]
    fn version_aware_flags_adapt_across_php_versions() {
        let probe = PlatformProbe {
            os: OsKind::Linux,
            arch: "x86_64".to_owned(),
            brew_prefix: None,
            brew_opt_entries: std::collections::BTreeMap::new(),
            pkg_manager: crate::platform::PackageManager::Apt,
            multiarch_libdir: Some("lib/x86_64-linux-gnu".to_owned()),
        };
        let enabled: BTreeSet<String> = ["json", "opcache", "zts"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let disabled = BTreeSet::new();
        let sapis = vec!["cli".to_owned(), "fpm".to_owned()];

        let args74 = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(7, 4, 33),
            prefix: Path::new("/opt/php/7.4.33"),
            sapis: &sapis,
            enabled: &enabled,
            disabled: &disabled,
            probe: &probe,
            extra_user_args: &[],
            static_build: false,
        });
        assert!(args74.contains(&"--enable-json".to_owned()));
        assert!(args74.contains(&"--enable-opcache".to_owned()));
        assert!(args74.contains(&"--enable-maintainer-zts".to_owned()));

        let args85 = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(8, 5, 1),
            prefix: Path::new("/opt/php/8.5.1"),
            sapis: &sapis,
            enabled: &enabled,
            disabled: &disabled,
            probe: &probe,
            extra_user_args: &[],
            static_build: false,
        });
        assert!(!args85.contains(&"--enable-json".to_owned()));
        assert!(!args85.contains(&"--enable-opcache".to_owned()));
        assert!(args85.contains(&"--enable-zts".to_owned()));

        let mut with_phpdbg = enabled.clone();
        with_phpdbg.insert("phpdbg".to_owned());
        let args_dbg = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(8, 4, 5),
            prefix: Path::new("/opt/php/8.4.5"),
            sapis: &sapis,
            enabled: &with_phpdbg,
            disabled: &disabled,
            probe: &probe,
            extra_user_args: &[],
            static_build: false,
        });
        assert!(args_dbg.contains(&"--enable-phpdbg".to_owned()));
        assert!(!args_dbg.contains(&"--disable-phpdbg".to_owned()));
        assert!(DEP_JPEG.brew.contains(&"jpeg-turbo"));
        assert!(!find_variant("gettext").unwrap().deps.is_empty());
    }

    #[test]
    fn composer_ext_classification() {
        let v84 = PhpVersion::new(8, 4, 5);
        assert_eq!(
            classify_composer_ext("json", Some(&v84)),
            ComposerExtKind::AlwaysBuiltin
        );
        assert_eq!(
            classify_composer_ext("json", Some(&PhpVersion::new(7, 4, 33))),
            ComposerExtKind::BuiltinVariant("json")
        );
        assert_eq!(
            classify_composer_ext("opcache", Some(&PhpVersion::new(8, 5, 0))),
            ComposerExtKind::AlwaysBuiltin
        );
        assert_eq!(
            classify_composer_ext("pdo_pgsql", Some(&v84)),
            ComposerExtKind::BuiltinVariant("pgsql")
        );
        assert_eq!(
            classify_composer_ext("redis", Some(&v84)),
            ComposerExtKind::ExternalExtension("redis".to_owned())
        );
    }

    #[test]
    fn xml_variant_respects_disabled_sub_extensions() {
        let probe = PlatformProbe {
            os: OsKind::Linux,
            arch: "x86_64".to_owned(),
            brew_prefix: None,
            brew_opt_entries: std::collections::BTreeMap::new(),
            pkg_manager: crate::platform::PackageManager::Apt,
            multiarch_libdir: None,
        };
        let enabled: BTreeSet<String> = ["xml"].into_iter().map(str::to_owned).collect();
        let disabled: BTreeSet<String> = ["dom", "xmlwriter"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let args = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(8, 4, 5),
            prefix: Path::new("/opt/php/8.4.5"),
            sapis: &["cli".to_owned()],
            enabled: &enabled,
            disabled: &disabled,
            probe: &probe,
            extra_user_args: &[],
            static_build: false,
        });
        assert!(args.contains(&"--with-libxml".to_owned()));
        assert!(args.contains(&"--enable-xml".to_owned()));
        assert!(args.contains(&"--enable-simplexml".to_owned()));
        assert!(!args.contains(&"--enable-dom".to_owned()));
        assert!(!args.contains(&"--enable-xmlwriter".to_owned()));
    }

    #[test]
    fn mysql_without_zlib_disables_mysqlnd_compression_and_static_flags_work() {
        let probe = PlatformProbe {
            os: OsKind::Linux,
            arch: "x86_64".to_owned(),
            brew_prefix: None,
            brew_opt_entries: std::collections::BTreeMap::new(),
            pkg_manager: crate::platform::PackageManager::Apt,
            multiarch_libdir: None,
        };
        let enabled: BTreeSet<String> = ["mysql", "opcache"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let disabled = BTreeSet::new();

        let args84_static = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(8, 4, 5),
            prefix: Path::new("/opt/php/8.4.5"),
            sapis: &["cli".to_owned()],
            enabled: &enabled,
            disabled: &disabled,
            probe: &probe,
            extra_user_args: &[],
            static_build: true,
        });
        assert!(args84_static.contains(&"--disable-mysqlnd-compression-support".to_owned()));
        assert!(args84_static.contains(&"--enable-static".to_owned()));
        assert!(args84_static.contains(&"--disable-shared".to_owned()));
        assert!(args84_static.contains(&"--disable-opcache".to_owned()));
        assert!(!args84_static.contains(&"--enable-opcache".to_owned()));

        let args85_static = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(8, 5, 1),
            prefix: Path::new("/opt/php/8.5.1"),
            sapis: &["cli".to_owned()],
            enabled: &enabled,
            disabled: &disabled,
            probe: &probe,
            extra_user_args: &[],
            static_build: true,
        });
        assert!(args85_static.contains(&"--enable-static".to_owned()));
        assert!(args85_static.contains(&"--disable-shared".to_owned()));
        assert!(!args85_static.contains(&"--disable-opcache".to_owned()));
        assert!(args85_static.contains(&"--disable-cgi".to_owned()));
        assert!(!args85_static.contains(&"--enable-cgi".to_owned()));

        let args_cgi = build_configure_args(&ConfigureRequest {
            version: &PhpVersion::new(8, 4, 5),
            prefix: Path::new("/opt/php/8.4.5"),
            sapis: &["cli".to_owned(), "fpm".to_owned(), "cgi".to_owned()],
            enabled: &BTreeSet::new(),
            disabled: &BTreeSet::new(),
            probe: &probe,
            extra_user_args: &[],
            static_build: false,
        });
        assert!(args_cgi.contains(&"--enable-cgi".to_owned()));
        assert!(!args_cgi.contains(&"--disable-cgi".to_owned()));
    }
}
