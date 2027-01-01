use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

fn phpup_bin() -> &'static str {
    env!("CARGO_BIN_EXE_phpup")
}

fn create_mock_php(root: &Path, name: &str, version: &str, modules: &[&str]) {
    let ver_dir = root.join("versions").join(name);
    let bin_dir = ver_dir.join("bin");
    let conf_d = ver_dir.join("etc").join("conf.d");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&conf_d).unwrap();

    let mod_lines = modules.join("\\n");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "-m" ]; then
  printf '[PHP Modules]\n{mod_lines}\n'
elif [ "$1" = "--ini" ]; then
  printf 'Configuration File (php.ini) Path: {etc}\nScan for additional .ini files in: {conf_d}\n'
elif [ "$1" = "-v" ]; then
  printf 'PHP {version} (cli)\n'
elif [ "$1" = "-r" ]; then
  printf '/mock/ext\n'
fi
"#,
        etc = ver_dir.join("etc").display(),
        conf_d = conf_d.display()
    );

    let php_path = bin_dir.join("php");
    fs::write(&php_path, script).unwrap();
    let mut perms = fs::metadata(&php_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&php_path, perms).unwrap();

    let manifest = format!(
        r#"name = "{name}"
version = "{version}"
installed_at = "2026-12-31T00:00:00Z"
profile = "default"
sapis = ["cli", "fpm"]
variants = ["curl", "intl", "mbstring", "openssl", "pdo", "mysql"]
disabled_variants = []
configure_args = []
production_ini = false

[source]
type = "release"
version = "{version}"
url = "https://www.php.net/distributions/php-{version}.tar.xz"

[env]

[ini]
"#,
    );
    fs::write(ver_dir.join("manifest.toml"), manifest).unwrap();
}

#[test]
fn cli_list_default_info_path_which_and_exec() {
    let root = TempDir::new().unwrap();
    create_mock_php(
        root.path(),
        "8.3.12",
        "8.3.12",
        &["Core", "intl", "mbstring"],
    );
    create_mock_php(
        root.path(),
        "8.4.5",
        "8.4.5",
        &["Core", "intl", "mbstring", "redis"],
    );

    // default 8.4 -> resolves prefix to 8.4.5 and creates `current` symlink
    let out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["default", "8.4"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(root.path().join("current").is_symlink());

    // list --json
    let list_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 2);
    assert_eq!(json[0]["name"], "8.4.5");
    assert_eq!(json[0]["default"], true);

    // info
    let info_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["info"])
        .output()
        .unwrap();
    assert!(info_out.status.success());
    let info_txt = String::from_utf8_lossy(&info_out.stdout);
    assert!(info_txt.contains("8.4.5"));
    assert!(info_txt.contains("cli, fpm"));

    // path bin & which php
    let path_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["path", "bin"])
        .output()
        .unwrap();
    assert!(path_out.status.success());
    assert!(String::from_utf8_lossy(&path_out.stdout).contains("8.4.5/bin"));

    let which_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["which", "php"])
        .output()
        .unwrap();
    assert!(which_out.status.success());
    assert!(String::from_utf8_lossy(&which_out.stdout).contains("8.4.5/bin/php"));

    // exec 8.3 -- php -v
    let exec_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["exec", "8.3", "--", "php", "-v"])
        .output()
        .unwrap();
    assert!(exec_out.status.success());
    assert!(String::from_utf8_lossy(&exec_out.stdout).contains("PHP 8.3.12"));
}

#[test]
fn cli_auto_detects_composer_lock_and_checks_extensions() {
    let root = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    let nested = project.path().join("app/Http");
    fs::create_dir_all(&nested).unwrap();

    create_mock_php(root.path(), "8.2.20", "8.2.20", &["Core", "intl"]);
    create_mock_php(root.path(), "8.3.12", "8.3.12", &["Core", "intl", "redis"]);
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core", "intl", "redis"]);

    fs::write(
        project.path().join("composer.lock"),
        r#"{
            "platform": { "php": "^8.2", "ext-intl": "*", "ext-redis": "*" },
            "packages": [{ "name": "demo/pkg", "require": { "php": "<8.4" } }]
        }"#,
    )
    .unwrap();

    let print_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["auto", "--dir", nested.to_str().unwrap(), "--print"])
        .output()
        .unwrap();
    assert!(
        print_out.status.success(),
        "{}",
        String::from_utf8_lossy(&print_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&print_out.stdout).trim(), "8.3.12");

    let check_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["auto", "--dir", nested.to_str().unwrap(), "--check"])
        .output()
        .unwrap();
    assert!(check_out.status.success());
    let check_txt = String::from_utf8_lossy(&check_out.stdout);
    assert!(check_txt.contains("composer.lock"));
    assert!(check_txt.contains("8.3.12"));
    assert!(check_txt.contains("Missing:    none"));
}

#[test]
fn cli_ini_set_config_export_profile_save_ext_toggle_and_uninstall() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core", "mbstring"]);

    // ini set persists to both conf.d/99-phpup-user.ini and manifest.toml
    let ini_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_ACTIVE", "8.4.5")
        .args(["ini", "set", "memory_limit", "512M"])
        .output()
        .unwrap();
    assert!(
        ini_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ini_out.stderr)
    );
    let user_ini = fs::read_to_string(
        root.path()
            .join("versions/8.4.5/etc/conf.d/99-phpup-user.ini"),
    )
    .unwrap();
    assert!(user_ini.contains("memory_limit = 512M"));

    // config export includes the saved ini override
    let exp_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["config", "export", "8.4.5"])
        .output()
        .unwrap();
    assert!(exp_out.status.success());
    assert!(String::from_utf8_lossy(&exp_out.stdout).contains("memory_limit = \"512M\""));

    // profile save & show
    let prof_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["profile", "save", "myweb", "--from", "8.4.5"])
        .output()
        .unwrap();
    assert!(prof_out.status.success());
    let show_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["profile", "show", "myweb"])
        .output()
        .unwrap();
    assert!(show_out.status.success());
    assert!(String::from_utf8_lossy(&show_out.stdout).contains("memory_limit = \"512M\""));

    // ext disable / enable toggles ini file
    let ext_ini = root.path().join("versions/8.4.5/etc/conf.d/20-redis.ini");
    fs::write(&ext_ini, "extension=redis.so\n").unwrap();

    let dis = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_ACTIVE", "8.4.5")
        .args(["ext", "disable", "redis"])
        .output()
        .unwrap();
    assert!(
        dis.status.success(),
        "{}",
        String::from_utf8_lossy(&dis.stderr)
    );
    assert!(!ext_ini.exists());
    assert!(ext_ini.with_file_name("20-redis.ini.disabled").exists());

    let en = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_ACTIVE", "8.4.5")
        .args(["ext", "enable", "redis"])
        .output()
        .unwrap();
    assert!(en.status.success());
    assert!(ext_ini.exists());

    // uninstall --keep-ini archives user ini
    let rm_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["uninstall", "8.4.5", "--keep-ini"])
        .output()
        .unwrap();
    assert!(rm_out.status.success());
    assert!(!root.path().join("versions/8.4.5").exists());
    assert!(root.path().join("archived-ini/8.4.5.ini").is_file());
}

#[test]
fn cli_init_completions_doctor_and_use_env_file() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);

    // init scripts for all 3 shells
    for shell in ["bash", "zsh", "fish"] {
        let out = Command::new(phpup_bin())
            .env("PHPUP_ROOT", root.path())
            .args(["init", shell, "--auto", "--prompt"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(txt.contains("PHPUP_ENV_FILE"));
        assert!(txt.contains("__phpup_prompt"));
    }

    // use writes PHPUP_ENV_FILE instead of requiring eval of stdout
    let env_file = root.path().join("env.sh");
    let use_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_SHELL", "zsh")
        .args(["use", "8.4"])
        .output()
        .unwrap();
    assert!(use_out.status.success());
    let env_txt = fs::read_to_string(&env_file).unwrap();
    assert!(env_txt.contains("PHPUP_ACTIVE='8.4.5'"));
    assert!(env_txt.contains("8.4.5/bin"));

    // completions
    let comp_out = Command::new(phpup_bin())
        .args(["completions", "zsh"])
        .output()
        .unwrap();
    assert!(comp_out.status.success());
    assert_ne!(comp_out.stdout, [] as [u8; 0]);

    // doctor runs cleanly even if some system libs are missing
    let doc_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["doctor"])
        .output()
        .unwrap();
    assert!(doc_out.status.success());
    assert!(String::from_utf8_lossy(&doc_out.stdout).contains("Build tools"));
}

#[test]
fn cli_variant_typo_suggestion_list_system_and_ext_project_hints() {
    let root = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4-zts", "8.4.12", &["Core", "mbstring"]);

    // list shows * (system) when no default/active version is set and shows real version for alias
    let list_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["list"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_txt = String::from_utf8_lossy(&list_out.stdout);
    assert!(list_txt.contains("* (system)"));
    assert!(list_txt.contains("8.4-zts"));
    assert!(list_txt.contains("(8.4.12)"));

    // install --with intll fails fast with a "Did you mean 'intl'?" suggestion
    let typo_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["install", "8.4.0RC1", "--with", "intll", "--dry-run"])
        .output()
        .unwrap();
    assert!(!typo_out.status.success());
    let stderr = String::from_utf8_lossy(&typo_out.stderr);
    assert!(stderr.contains("Unknown variant 'intll'"), "got: {stderr}");
    assert!(stderr.contains("Did you mean 'intl'?"), "got: {stderr}");

    // ext list surfaces missing extensions required by current project's composer.json
    fs::write(
        project.path().join("composer.json"),
        r#"{"require": {"php": "^8.4", "ext-redis": "*", "ext-pdo_mysql": "*"}}"#,
    )
    .unwrap();
    let ext_out = Command::new(phpup_bin())
        .current_dir(project.path())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_ACTIVE", "8.4-zts")
        .args(["ext", "list"])
        .output()
        .unwrap();
    assert!(
        ext_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ext_out.stderr)
    );
    let ext_txt = String::from_utf8_lossy(&ext_out.stdout);
    assert!(ext_txt.contains("Missing for current project:"));
    assert!(ext_txt.contains("pdo_mysql"));
    assert!(ext_txt.contains("redis"));
}

#[test]
fn cli_generated_bash_init_and_installer_pass_syntax_check() {
    let root = TempDir::new().unwrap();
    let init_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["init", "bash", "--auto", "--prompt"])
        .output()
        .unwrap();
    assert!(init_out.status.success());

    let script_path = root.path().join("init.sh");
    fs::write(&script_path, &init_out.stdout).unwrap();
    let bash_check = Command::new("bash")
        .args(["-n", script_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        bash_check.status.success(),
        "bash -n failed: {}",
        String::from_utf8_lossy(&bash_check.stderr)
    );

    let installer = Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh");
    let sh_check = Command::new("sh")
        .args(["-n", installer.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        sh_check.status.success(),
        "sh -n install.sh failed: {}",
        String::from_utf8_lossy(&sh_check.stderr)
    );

    // Ensure generated bash init script executes cleanly under strict `set -eu` (nounset).
    let bash_run = Command::new("bash")
        .args([
            "-eu",
            "-c",
            &format!(
                "source '{}' && __phpup_prompt",
                script_path.to_str().unwrap()
            ),
        ])
        .output()
        .unwrap();
    assert!(
        bash_run.status.success(),
        "bash -eu source init.sh failed: {}",
        String::from_utf8_lossy(&bash_run.stderr)
    );

    // Notify-enabled bash init passes syntax check and stays quiet in non-interactive shells.
    let notify_init = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "init",
            "bash",
            "--auto",
            "--notify-switch",
            "--notify-missing",
            "--prompt",
        ])
        .output()
        .unwrap();
    assert!(notify_init.status.success());
    let notify_script = root.path().join("init-notify.sh");
    fs::write(&notify_script, &notify_init.stdout).unwrap();
    let notify_syntax = Command::new("bash")
        .args(["-n", notify_script.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        notify_syntax.status.success(),
        "bash -n init-notify.sh failed: {}",
        String::from_utf8_lossy(&notify_syntax.stderr)
    );
    let unmatched = TempDir::new().unwrap();
    fs::write(
        unmatched.path().join("composer.json"),
        r#"{ "require": { "php": "7.4.*" } }"#,
    )
    .unwrap();
    let notify_run = Command::new("bash")
        .current_dir(unmatched.path())
        .env("PHPUP_ROOT", root.path())
        .env(
            "PATH",
            format!(
                "{}:/usr/bin:/bin",
                Path::new(phpup_bin()).parent().unwrap().display()
            ),
        )
        .args([
            "-eu",
            "-c",
            &format!(
                "source '{}' && __phpup_prompt",
                notify_script.to_str().unwrap()
            ),
        ])
        .output()
        .unwrap();
    assert!(
        notify_run.status.success(),
        "bash -eu source init-notify.sh failed: {}",
        String::from_utf8_lossy(&notify_run.stderr)
    );
    assert_eq!(notify_run.stderr, b"");
}

#[test]
fn cli_variants_typo_hint_grouped_auto_info_and_dry_run() {
    let root = TempDir::new().unwrap();
    let project = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core", "intl"]);

    // variants command lists built-in variants with default markers
    let var_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["variants"])
        .output()
        .unwrap();
    assert!(var_out.status.success());
    let var_txt = String::from_utf8_lossy(&var_out.stdout);
    assert!(var_txt.contains("Available variants"));
    assert!(var_txt.contains("intl"));
    assert!(var_txt.contains("openssl"));

    // unknown version in `use` suggests closest installed version
    let use_err = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["use", "8.4.6"])
        .output()
        .unwrap();
    assert!(!use_err.status.success());
    let err_txt = String::from_utf8_lossy(&use_err.stderr);
    assert!(err_txt.contains("Did you mean '8.4.5'?"), "got: {err_txt}");

    // real-style composer.lock with empty [] arrays and 15 packages sharing >=8.1
    let packages: Vec<String> = (1..=15)
        .map(|i| format!(r#"{{"name": "vendor/pkg-{i}", "require": {{"php": ">=8.1"}}}}"#))
        .collect();
    fs::write(
        project.path().join("composer.lock"),
        format!(
            r#"{{
                "platform": [],
                "platform-dev": [],
                "platform-overrides": [],
                "packages": [{}],
                "packages-dev": []
            }}"#,
            packages.join(",")
        ),
    )
    .unwrap();
    let auto_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["auto", "--dir", project.path().to_str().unwrap(), "--check"])
        .output()
        .unwrap();
    assert!(
        auto_out.status.success(),
        "{}",
        String::from_utf8_lossy(&auto_out.stderr)
    );
    let auto_txt = String::from_utf8_lossy(&auto_out.stdout);
    assert!(auto_txt.contains("15 sources"), "got: {auto_txt}");
    assert!(auto_txt.contains("8.4.5"), "got: {auto_txt}");

    // info shows disk size and [disabled] extension badge
    let manifest_with_disabled = r#"name = "8.4.5"
version = "8.4.5"
installed_at = "2026-12-31T00:00:00Z"
profile = "default"
sapis = ["cli", "fpm"]
variants = ["curl", "intl"]
disabled_variants = []
configure_args = []
production_ini = false

[source]
type = "release"
version = "8.4.5"
url = "https://www.php.net/distributions/php-8.4.5.tar.xz"

[env]

[ini]

[[extensions]]
name = "xdebug"
spec = "xdebug@3.4.0"
version = "3.4.0"
source = "pecl"
zend = true
enabled = false
"#;
    fs::write(
        root.path().join("versions/8.4.5/manifest.toml"),
        manifest_with_disabled,
    )
    .unwrap();
    let info_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_ACTIVE", "8.4.5")
        .args(["info"])
        .output()
        .unwrap();
    assert!(info_out.status.success());
    let info_txt = String::from_utf8_lossy(&info_out.stdout);
    assert!(info_txt.contains("Size:"), "got: {info_txt}");
    assert!(
        info_txt.contains("xdebug@3.4.0 [disabled]"),
        "got: {info_txt}"
    );

    // install 8.4.0RC1 --dry-run succeeds and prints build plan
    let dry_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["install", "8.4.0RC1", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        dry_out.status.success(),
        "{}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let dry_txt = String::from_utf8_lossy(&dry_out.stdout);
    assert!(dry_txt.contains("Build plan:"), "got: {dry_txt}");
    assert!(dry_txt.contains("./configure"), "got: {dry_txt}");
}

#[test]
fn cli_rebuild_broken_and_doctor_health_checks() {
    let root = TempDir::new().unwrap();
    let make_bin = |dir: &Path, name: &str, body: &str| {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, body).unwrap();
        let mut perms = fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&p, perms).unwrap();
    };
    let make_manifest = |name: &str, ver: &str| {
        let dir = root.path().join("versions").join(name);
        let m = format!(
            r#"name = "{name}"
version = "{ver}"
installed_at = "2026-12-31T00:00:00Z"
profile = "default"
sapis = ["cli"]
variants = ["openssl"]
disabled_variants = []
configure_args = []
production_ini = false
static_build = false

[source]
type = "github"
repo = "php/php-src"
reference = "php-{ver}"
url = "https://github.com/php/php-src/archive/php-{ver}.tar.gz"

[env]

[ini]

[[extensions]]
name = "redis"
spec = "redis@6.4.0"
version = "6.4.0"
source = "pecl"
zend = false
enabled = true
"#
        );
        fs::write(dir.join("manifest.toml"), m).unwrap();
    };

    // 8.4.5: healthy php + php-fpm
    let d84 = root.path().join("versions/8.4.5");
    make_bin(
        &d84.join("bin"),
        "php",
        "#!/bin/sh\necho 'PHP 8.4.5 (cli)'\n",
    );
    make_bin(
        &d84.join("sbin"),
        "php-fpm",
        "#!/bin/sh\necho 'PHP 8.4.5 (fpm-fcgi)'\n",
    );
    make_manifest("8.4.5", "8.4.5");

    // 8.3.12: broken shared library (exit 127)
    let d83 = root.path().join("versions/8.3.12");
    make_bin(
        &d83.join("bin"),
        "php",
        "#!/bin/sh\necho 'error while loading shared libraries: libicui18n.so.75' >&2\nexit 127\n",
    );
    make_manifest("8.3.12", "8.3.12");

    // 8.2.20: exits 0 with extension startup warning
    let d82 = root.path().join("versions/8.2.20");
    make_bin(
        &d82.join("bin"),
        "php",
        "#!/bin/sh\necho \"PHP Warning: PHP Startup: Unable to load dynamic library 'imagick.so'\" >&2\necho 'PHP 8.2.20 (cli)'\n",
    );
    make_manifest("8.2.20", "8.2.20");

    // doctor reports 8.3.12 and 8.2.20 as broken and suggests `phpup rebuild --broken`
    let doc_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["doctor"])
        .output()
        .unwrap();
    assert!(doc_out.status.success());
    let doc_txt = String::from_utf8_lossy(&doc_out.stdout);
    assert!(doc_txt.contains("Installed PHP health"), "got: {doc_txt}");
    assert!(doc_txt.contains("8.3.12"), "got: {doc_txt}");
    assert!(doc_txt.contains("8.2.20"), "got: {doc_txt}");
    assert!(doc_txt.contains("phpup rebuild --broken"), "got: {doc_txt}");

    // rebuild --broken --dry-run plans only 8.3.12 and 8.2.20 (skips healthy 8.4.5)
    let brk_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["rebuild", "--broken", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        brk_out.status.success(),
        "{}",
        String::from_utf8_lossy(&brk_out.stderr)
    );
    let brk_txt = String::from_utf8_lossy(&brk_out.stdout);
    assert!(brk_txt.contains("Rebuilding 8.3.12"), "got: {brk_txt}");
    assert!(brk_txt.contains("Rebuilding 8.2.20"), "got: {brk_txt}");
    assert!(!brk_txt.contains("Rebuilding 8.4.5"), "got: {brk_txt}");
    assert!(brk_txt.contains("redis@6.4.0"), "got: {brk_txt}");

    // rebuild --all --dry-run plans all 3 versions
    let all_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["rebuild", "--all", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        all_out.status.success(),
        "{}",
        String::from_utf8_lossy(&all_out.stderr)
    );
    let all_txt = String::from_utf8_lossy(&all_out.stdout);
    assert!(all_txt.contains("Rebuilding 8.4.5"), "got: {all_txt}");
    assert!(all_txt.contains("Rebuilding 8.3.12"), "got: {all_txt}");
    assert!(all_txt.contains("Rebuilding 8.2.20"), "got: {all_txt}");

    // rebuild --broken when only healthy install exists exits 0 cleanly
    let healthy_root = TempDir::new().unwrap();
    let dh = healthy_root.path().join("versions/8.4.5");
    make_bin(
        &dh.join("bin"),
        "php",
        "#!/bin/sh\necho 'PHP 8.4.5 (cli)'\n",
    );
    let ok_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", healthy_root.path())
        .args(["rebuild", "--broken"])
        .output()
        .unwrap();
    assert!(ok_out.status.success());
    assert!(String::from_utf8_lossy(&ok_out.stdout).contains("healthy"));
}

#[test]
fn cli_self_update_help_and_version() {
    let help_out = Command::new(phpup_bin())
        .args(["self-update", "--help"])
        .output()
        .unwrap();
    assert!(help_out.status.success());
    let help_txt = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_txt.contains("--verify-attestation"), "got: {help_txt}");
    assert!(help_txt.contains("--check"), "got: {help_txt}");

    let ver_out = Command::new(phpup_bin()).arg("--version").output().unwrap();
    assert!(ver_out.status.success());
    assert!(String::from_utf8_lossy(&ver_out.stdout).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn cli_auto_quiet_fish_handles_subdirs_and_unmatched_revert() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);
    create_mock_php(root.path(), "8.3.12", "8.3.12", &["Core"]);
    fs::write(root.path().join("default"), "8.4.5\n").unwrap();

    // Project A requires 8.3.*; invoke from a nested subdirectory.
    let proj_a = TempDir::new().unwrap();
    fs::write(
        proj_a.path().join("composer.json"),
        r#"{ "require": { "php": "8.3.*" } }"#,
    )
    .unwrap();
    let nested = proj_a.path().join("src/Controller");
    fs::create_dir_all(&nested).unwrap();

    let env_file = root.path().join("env.fish");
    let out_sub = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .args(["auto", "--quiet", "--dir"])
        .arg(&nested)
        .output()
        .unwrap();
    assert!(
        out_sub.status.success(),
        "{}",
        String::from_utf8_lossy(&out_sub.stderr)
    );
    let env_sub = fs::read_to_string(&env_file).unwrap();
    assert!(env_sub.contains("set -gx PATH"), "got: {env_sub}");
    assert!(env_sub.contains("versions/8.3.12/bin"), "got: {env_sub}");
    assert!(
        env_sub.contains("set -gx PHPUP_ACTIVE '8.3.12'"),
        "got: {env_sub}"
    );
    assert!(
        env_sub.contains("set -gx PHPUP_AUTO_ACTIVE 1"),
        "got: {env_sub}"
    );

    // Project B requires 8.2.* (not installed); with PHPUP_AUTO_ACTIVE=1 it must revert to default.
    let proj_b = TempDir::new().unwrap();
    fs::write(
        proj_b.path().join("composer.json"),
        r#"{ "require": { "php": "8.2.*" } }"#,
    )
    .unwrap();
    fs::write(&env_file, "").unwrap();
    let out_unmatched = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_ACTIVE", "8.3.12")
        .env("PHPUP_AUTO_ACTIVE", "1")
        .args(["auto", "--quiet", "--dir"])
        .arg(proj_b.path())
        .output()
        .unwrap();
    assert!(
        out_unmatched.status.success(),
        "{}",
        String::from_utf8_lossy(&out_unmatched.stderr)
    );
    let env_rev = fs::read_to_string(&env_file).unwrap();
    assert!(env_rev.contains("current/bin"), "got: {env_rev}");
    assert!(env_rev.contains("set -e PHPUP_ACTIVE"), "got: {env_rev}");
    assert!(
        env_rev.contains("set -e PHPUP_AUTO_ACTIVE"),
        "got: {env_rev}"
    );
}

#[test]
fn cli_nested_shell_phpup_off_and_manual_override_restore() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);
    create_mock_php(root.path(), "8.2.37", "8.2.37", &["Core"]);
    fs::write(root.path().join("default"), "8.4.5\n").unwrap();
    let current = root.path().join("current");
    std::os::unix::fs::symlink(root.path().join("versions/8.4.5"), &current).unwrap();

    let proj_84 = TempDir::new().unwrap();
    fs::write(
        proj_84.path().join("composer.json"),
        r#"{ "require": { "php": "8.4.*" } }"#,
    )
    .unwrap();
    let non_proj = TempDir::new().unwrap();

    let init_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["init", "bash", "--auto", "--prompt"])
        .output()
        .unwrap();
    assert!(init_out.status.success());
    let init_sh = root.path().join("init.sh");
    fs::write(&init_sh, &init_out.stdout).unwrap();

    let bin_dir = Path::new(phpup_bin()).parent().unwrap().display();
    let nested_out = Command::new("bash")
        .current_dir(proj_84.path())
        .env("PHPUP_ROOT", root.path())
        .env(
            "PATH",
            format!(
                "{}/versions/8.2.37/bin:{bin_dir}:/usr/bin:/bin",
                root.path().display()
            ),
        )
        .env("PHPUP_ACTIVE", "8.2.37")
        .env_remove("PHPUP_AUTO_ACTIVE")
        .args([
            "-c",
            &format!(
                "source '{}' && printf '%s|%s|%s' \"$PHPUP_ACTIVE\" \"$(__phpup_prompt)\" \"$PATH\"",
                init_sh.display()
            ),
        ])
        .output()
        .unwrap();
    assert!(
        nested_out.status.success(),
        "{}",
        String::from_utf8_lossy(&nested_out.stderr)
    );
    let nested_txt = String::from_utf8_lossy(&nested_out.stdout);
    assert!(
        nested_txt.starts_with("8.2.37|[php:8.2.37]|"),
        "nested shell lost active version: {nested_txt}"
    );
    let nested_path = nested_txt.split('|').nth(2).unwrap();
    assert!(
        nested_path.starts_with(&format!("{}/versions/8.2.37/bin", root.path().display())),
        "nested shell clobbered PATH: {nested_path}"
    );

    // phpup off writes PHPUP_ACTIVE='system', clears prompt, and warns when no system php exists.
    let empty_bin = TempDir::new().unwrap();
    let env_file = root.path().join("off.sh");
    let off_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "bash")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PATH", empty_bin.path())
        .args(["off"])
        .output()
        .unwrap();
    assert!(off_out.status.success());
    let off_stdout = String::from_utf8_lossy(&off_out.stdout);
    assert!(
        off_stdout.contains("no system 'php' binary found in PATH"),
        "expected missing system php warning, got: {off_stdout}"
    );
    let off_env = fs::read_to_string(&env_file).unwrap();
    assert!(
        off_env.contains("export PHPUP_ACTIVE='system'"),
        "got: {off_env}"
    );

    let prompt_off = Command::new("/bin/bash")
        .env("PHPUP_ROOT", root.path())
        .env("PATH", empty_bin.path())
        .args([
            "-c",
            &format!(
                "source '{}' && source '{}' && __phpup_prompt",
                env_file.display(),
                init_sh.display()
            ),
        ])
        .output()
        .unwrap();
    assert!(prompt_off.status.success());
    assert_eq!(prompt_off.stdout, b"");

    // Manual phpup use 8.2.37 -> enter project 8.4 -> leave project restores 8.2.37 (not default).
    let manual_env = root.path().join("manual.sh");
    let enter_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "bash")
        .env("PHPUP_ENV_FILE", &manual_env)
        .env("PHPUP_ACTIVE", "8.2.37")
        .env_remove("PHPUP_AUTO_ACTIVE")
        .args(["auto", "--quiet", "--dir"])
        .arg(proj_84.path())
        .output()
        .unwrap();
    assert!(enter_out.status.success());
    let enter_txt = fs::read_to_string(&manual_env).unwrap();
    assert!(
        enter_txt.contains("export PHPUP_AUTO_PREV='8.2.37'"),
        "got: {enter_txt}"
    );

    let leave_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "bash")
        .env("PHPUP_ENV_FILE", &manual_env)
        .env("PHPUP_ACTIVE", "8.4.5")
        .env("PHPUP_AUTO_ACTIVE", "1")
        .env("PHPUP_AUTO_PREV", "8.2.37")
        .args(["auto", "--quiet", "--dir"])
        .arg(non_proj.path())
        .output()
        .unwrap();
    assert!(leave_out.status.success());
    let leave_txt = fs::read_to_string(&manual_env).unwrap();
    assert!(
        leave_txt.contains("export PHPUP_ACTIVE='8.2.37'"),
        "got: {leave_txt}"
    );
    assert!(
        leave_txt.contains("unset PHPUP_AUTO_PREV"),
        "got: {leave_txt}"
    );
}

#[test]
fn cli_auto_quiet_reverts_on_broken_composer_json() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);
    create_mock_php(root.path(), "8.3.12", "8.3.12", &["Core"]);
    fs::write(root.path().join("default"), "8.4.5\n").unwrap();

    let broken = TempDir::new().unwrap();
    fs::write(broken.path().join("composer.json"), "{ invalid json").unwrap();

    let env_file = root.path().join("env.sh");
    let out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "bash")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_ACTIVE", "8.3.12")
        .env("PHPUP_AUTO_ACTIVE", "1")
        .args([
            "auto",
            "--quiet",
            "--notify-switch",
            "--notify-missing",
            "--dir",
        ])
        .arg(broken.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("failed to parse project config"), "got: {err}");
    let env_txt = fs::read_to_string(&env_file).unwrap();
    assert!(env_txt.contains("current/bin"), "got: {env_txt}");
    assert!(env_txt.contains("unset PHPUP_ACTIVE"), "got: {env_txt}");
    assert!(
        env_txt.contains("unset PHPUP_AUTO_ACTIVE"),
        "got: {env_txt}"
    );
}

#[test]
fn cli_install_dry_run_and_doctor_honor_lib_dirs() {
    let root = TempDir::new().unwrap();
    let lib_prefix = TempDir::new().unwrap();
    fs::create_dir_all(lib_prefix.path().join("bin")).unwrap();
    fs::create_dir_all(lib_prefix.path().join("lib/pkgconfig")).unwrap();
    fs::create_dir_all(lib_prefix.path().join("include")).unwrap();
    let prefix_str = lib_prefix.path().display().to_string();

    let dry_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["install", "8.4.0RC1", "--lib-dir", &prefix_str, "--dry-run"])
        .output()
        .unwrap();
    assert!(
        dry_out.status.success(),
        "{}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let dry_txt = String::from_utf8_lossy(&dry_out.stdout);
    assert!(
        dry_txt.contains(&format!("Lib dirs:   {prefix_str}")),
        "got: {dry_txt}"
    );
    assert!(
        dry_txt.contains("auto-configured (pass -v to inspect)"),
        "got: {dry_txt}"
    );
    assert!(!dry_txt.contains("PKG_CONFIG_PATH="), "got: {dry_txt}");

    let verbose_dry = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "install",
            "8.4.0RC1",
            "--lib-dir",
            &prefix_str,
            "--dry-run",
            "-v",
        ])
        .output()
        .unwrap();
    assert!(
        verbose_dry.status.success(),
        "{}",
        String::from_utf8_lossy(&verbose_dry.stderr)
    );
    let verbose_txt = String::from_utf8_lossy(&verbose_dry.stdout);
    assert!(
        verbose_txt.contains("PKG_CONFIG_PATH="),
        "got: {verbose_txt}"
    );
    assert!(verbose_txt.contains("LDFLAGS="), "got: {verbose_txt}");
    assert!(verbose_txt.contains("-Wl,-rpath,"), "got: {verbose_txt}");
    assert!(verbose_txt.contains("CPPFLAGS="), "got: {verbose_txt}");
    assert!(verbose_txt.contains("PATH="), "got: {verbose_txt}");

    fs::write(
        root.path().join("config.toml"),
        format!("lib_paths = [\"{prefix_str}\"]\n"),
    )
    .unwrap();
    let doc_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["doctor"])
        .output()
        .unwrap();
    assert!(doc_out.status.success());
    let doc_txt = String::from_utf8_lossy(&doc_out.stdout);
    assert!(
        doc_txt.contains(&format!("Lib dirs: {prefix_str}")),
        "got: {doc_txt}"
    );
}

#[test]
fn cli_project_aware_install_and_switch_only_auto() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);

    // `phpup auto --install` no longer exists.
    let old_flag = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["auto", "--install"])
        .output()
        .unwrap();
    assert!(!old_flag.status.success());

    // Unmatched project: `auto` errors and suggests `phpup install`.
    let unmatched = TempDir::new().unwrap();
    fs::write(
        unmatched.path().join("composer.json"),
        r#"{ "require": { "php": "8.2.*" } }"#,
    )
    .unwrap();
    let auto_err = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .current_dir(unmatched.path())
        .args(["auto"])
        .output()
        .unwrap();
    assert!(!auto_err.status.success());
    let auto_err_txt = String::from_utf8_lossy(&auto_err.stderr);
    assert!(
        auto_err_txt.contains("phpup install"),
        "got: {auto_err_txt}"
    );

    let auto_chk = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .current_dir(unmatched.path())
        .args(["auto", "--check"])
        .output()
        .unwrap();
    assert!(auto_chk.status.success());
    assert!(
        String::from_utf8_lossy(&auto_chk.stdout).contains("run `phpup install`"),
        "got: {}",
        String::from_utf8_lossy(&auto_chk.stdout)
    );

    // Matched local PHP with missing extension: bare `install --dry-run` reports missing ext.
    let matched_missing_ext = TempDir::new().unwrap();
    fs::write(
        matched_missing_ext.path().join("composer.json"),
        r#"{ "require": { "php": "8.4.*", "ext-redis": "*" } }"#,
    )
    .unwrap();
    let ext_dry = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .current_dir(matched_missing_ext.path())
        .args(["install", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        ext_dry.status.success(),
        "{}",
        String::from_utf8_lossy(&ext_dry.stderr)
    );
    let ext_txt = String::from_utf8_lossy(&ext_dry.stdout);
    assert!(
        ext_txt.contains("already satisfies project"),
        "got: {ext_txt}"
    );
    assert!(
        ext_txt.contains("would install missing extensions: redis"),
        "got: {ext_txt}"
    );

    // Unmatched local PHP with cached release: bare `install --dry-run -j 4` plans the build.
    fs::create_dir_all(root.path().join("cache")).unwrap();
    fs::write(
        root.path().join("cache/releases.json"),
        r#"{
  "fetched_at": "2026-12-31T21:00:00Z",
  "releases": [
    {
      "version": "8.3.28",
      "filename": "php-8.3.28.tar.xz",
      "url": "https://www.php.net/distributions/php-8.3.28.tar.xz"
    }
  ]
}"#,
    )
    .unwrap();
    let proj_83 = TempDir::new().unwrap();
    fs::write(
        proj_83.path().join("composer.json"),
        r#"{ "require": { "php": "8.3.*" } }"#,
    )
    .unwrap();
    let plan_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .current_dir(proj_83.path())
        .args(["install", "--dry-run", "-j", "4"])
        .output()
        .unwrap();
    assert!(
        plan_out.status.success(),
        "{}",
        String::from_utf8_lossy(&plan_out.stderr)
    );
    let plan_txt = String::from_utf8_lossy(&plan_out.stdout);
    assert!(
        plan_txt.contains("Build plan: PHP 8.3.28"),
        "got: {plan_txt}"
    );
    assert!(plan_txt.contains("Jobs:       4"), "got: {plan_txt}");

    // Outside any project directory: bare `install` fails clearly.
    let empty_dir = TempDir::new().unwrap();
    let none_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .current_dir(empty_dir.path())
        .args(["install"])
        .output()
        .unwrap();
    assert!(!none_out.status.success());
    assert!(
        String::from_utf8_lossy(&none_out.stderr).contains("No project PHP constraint found"),
        "got: {}",
        String::from_utf8_lossy(&none_out.stderr)
    );
}

#[test]
fn cli_upgrade_jobs_and_ext_list_php_flag() {
    let up_help = Command::new(phpup_bin())
        .args(["upgrade", "--help"])
        .output()
        .unwrap();
    assert!(up_help.status.success());
    let up_txt = String::from_utf8_lossy(&up_help.stdout);
    assert!(
        up_txt.contains("-j") && up_txt.contains("--jobs"),
        "got: {up_txt}"
    );

    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core", "intl"]);
    let list_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["ext", "list", "--php", "8.4.5"])
        .output()
        .unwrap();
    assert!(
        list_out.status.success(),
        "{}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    assert!(String::from_utf8_lossy(&list_out.stdout).contains("intl"));
}

#[test]
fn cli_ini_set_accepts_negative_values_without_double_dash() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);

    let out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["ini", "set", "memory_limit", "-1", "--php", "8.4.5"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ini_path = root
        .path()
        .join("versions/8.4.5/etc/conf.d/99-phpup-user.ini");
    let body = fs::read_to_string(&ini_path).unwrap();
    assert!(body.contains("memory_limit = -1"), "got: {body}");

    // Semicolon values are quoted; bitwise expressions stay unquoted.
    let manifest_path = root.path().join("versions/8.4.5/manifest.toml");
    fs::write(
        &manifest_path,
        r#"name = "8.4.5"
version = "8.4.5"
installed_at = "2027-01-01T00:00:00Z"
sapis = ["cli"]
variants = []
disabled_variants = []
configure_args = []
extensions = []
production_ini = false
static_build = false

[source]
type = "release"
version = "8.4.5"
url = "https://www.php.net/distributions/php-8.4.5.tar.xz"
"#,
    )
    .unwrap();
    let log_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "ini",
            "set",
            "error_log",
            "/tmp/a b;c.log",
            "--php",
            "8.4.5",
        ])
        .output()
        .unwrap();
    assert!(log_out.status.success());
    let expr_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "ini",
            "set",
            "error_reporting",
            "E_ALL & ~E_DEPRECATED",
            "--php",
            "8.4.5",
        ])
        .output()
        .unwrap();
    assert!(expr_out.status.success());
    let ua_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["ini", "set", "user_agent", "(a) !b", "--php", "8.4.5"])
        .output()
        .unwrap();
    assert!(ua_out.status.success());
    let body2 = fs::read_to_string(&ini_path).unwrap();
    assert!(
        body2.contains("error_log = \"/tmp/a b;c.log\""),
        "got: {body2}"
    );
    assert!(
        body2.contains("error_reporting = E_ALL & ~E_DEPRECATED"),
        "got: {body2}"
    );
    assert!(body2.contains("user_agent = \"(a) !b\""), "got: {body2}");

    let unset_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["ini", "unset", "error_log", "--php", "8.4.5"])
        .output()
        .unwrap();
    assert!(unset_out.status.success());
    let body3 = fs::read_to_string(&ini_path).unwrap();
    assert!(!body3.contains("error_log"), "got: {body3}");
    let manifest_after = fs::read_to_string(&manifest_path).unwrap();
    assert!(
        !manifest_after.contains("error_log"),
        "got: {manifest_after}"
    );
}

#[test]
fn cli_auto_hook_notifications_switch_revert_and_missing() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);
    create_mock_php(root.path(), "8.3.12", "8.3.12", &["Core"]);
    fs::write(root.path().join("default"), "8.4.5\n").unwrap();

    // init --help advertises the notify flags.
    let help_out = Command::new(phpup_bin())
        .args(["init", "--help"])
        .output()
        .unwrap();
    assert!(help_out.status.success());
    let help_txt = String::from_utf8_lossy(&help_out.stdout);
    assert!(
        help_txt.contains("--notify-switch --notify-missing"),
        "got: {help_txt}"
    );

    // init fish emits flags and keeps stderr open when notify flags are set.
    let init_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "init",
            "fish",
            "--auto",
            "--notify-switch",
            "--notify-missing",
        ])
        .output()
        .unwrap();
    assert!(init_out.status.success());
    let init_txt = String::from_utf8_lossy(&init_out.stdout);
    assert!(
        init_txt.contains("if status is-interactive"),
        "got: {init_txt}"
    );
    assert!(
        init_txt
            .contains("phpup auto --quiet --notify-switch --notify-missing >/dev/null; or true"),
        "got: {init_txt}"
    );
    assert!(
        init_txt.contains("phpup auto --quiet >/dev/null 2>&1; or true"),
        "got: {init_txt}"
    );

    let proj_83 = TempDir::new().unwrap();
    fs::write(
        proj_83.path().join("composer.json"),
        r#"{ "require": { "php": "8.3.*" } }"#,
    )
    .unwrap();
    let env_file = root.path().join("env.fish");
    let switch_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .args(["auto", "--quiet", "--notify-switch", "--dir"])
        .arg(proj_83.path())
        .output()
        .unwrap();
    assert!(switch_out.status.success());
    assert!(
        String::from_utf8_lossy(&switch_out.stderr).contains("switched to PHP 8.3.12"),
        "got: {}",
        String::from_utf8_lossy(&switch_out.stderr)
    );

    // Switching while already auto-active on 8.3.12 stays silent.
    let same_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_ACTIVE", "8.3.12")
        .env("PHPUP_AUTO_ACTIVE", "1")
        .args(["auto", "--quiet", "--notify-switch", "--dir"])
        .arg(proj_83.path())
        .output()
        .unwrap();
    assert!(same_out.status.success());
    assert_eq!(same_out.stderr, b"");

    // Entering an unmatched project emits both revert and missing notices.
    let proj_missing = TempDir::new().unwrap();
    fs::write(
        proj_missing.path().join("composer.json"),
        r#"{ "require": { "php": "7.4.*" } }"#,
    )
    .unwrap();
    let miss_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_ACTIVE", "8.3.12")
        .env("PHPUP_AUTO_ACTIVE", "1")
        .args([
            "auto",
            "--quiet",
            "--notify-switch",
            "--notify-missing",
            "--dir",
        ])
        .arg(proj_missing.path())
        .output()
        .unwrap();
    assert!(miss_out.status.success());
    let miss_err = String::from_utf8_lossy(&miss_out.stderr);
    assert!(
        miss_err.contains("reverted to PHP 8.4.5"),
        "got: {miss_err}"
    );
    assert!(
        miss_err.contains("no installed PHP matches"),
        "got: {miss_err}"
    );
    assert!(
        miss_err.contains("7.4.* (composer.json)"),
        "got: {miss_err}"
    );
    assert!(!miss_err.contains("7.4.*  ("), "got: {miss_err}");
    let miss_env = fs::read_to_string(&env_file).unwrap();
    let expected_missing = format!(
        "set -gx PHPUP_AUTO_MISSING_DIR '{}'",
        proj_missing.path().display()
    );
    assert!(
        miss_env.contains(&expected_missing),
        "expected {expected_missing} in: {miss_env}"
    );

    // Moving to a subdirectory of the same unmatched project does not repeat the notice.
    let miss_sub = proj_missing.path().join("src");
    fs::create_dir_all(&miss_sub).unwrap();
    let miss_sub_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_AUTO_MISSING_DIR", proj_missing.path())
        .args([
            "auto",
            "--quiet",
            "--notify-switch",
            "--notify-missing",
            "--dir",
        ])
        .arg(&miss_sub)
        .output()
        .unwrap();
    assert!(miss_sub_out.status.success());
    assert_eq!(miss_sub_out.stderr, b"");

    // Leaving the unmatched project clears PHPUP_AUTO_MISSING_DIR.
    let non_proj = TempDir::new().unwrap();
    let leave_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .env("PHPUP_SHELL", "fish")
        .env("PHPUP_ENV_FILE", &env_file)
        .env("PHPUP_AUTO_MISSING_DIR", proj_missing.path())
        .args([
            "auto",
            "--quiet",
            "--notify-switch",
            "--notify-missing",
            "--dir",
        ])
        .arg(non_proj.path())
        .output()
        .unwrap();
    assert!(leave_out.status.success());
    let leave_env = fs::read_to_string(&env_file).unwrap();
    assert!(
        leave_env.contains("set -e PHPUP_AUTO_MISSING_DIR"),
        "got: {leave_env}"
    );
}

#[test]
fn cli_fpm_status_includes_other_running_pools() {
    let root = TempDir::new().unwrap();
    let make_fpm = |name: &str| {
        create_mock_php(root.path(), name, name, &["Core"]);
        let sbin = root.path().join("versions").join(name).join("sbin");
        fs::create_dir_all(&sbin).unwrap();
        let fpm_bin = sbin.join("php-fpm");
        fs::write(&fpm_bin, "#!/bin/sh\necho 'PHP (fpm-fcgi)'\n").unwrap();
        let mut perms = fs::metadata(&fpm_bin).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fpm_bin, perms).unwrap();
    };
    make_fpm("8.5.14");
    make_fpm("8.2.37");
    fs::write(root.path().join("default"), "8.5.14\n").unwrap();

    // Simulate a live PID for 8.2.37 using the current test process PID.
    let run_dir = root.path().join("versions/8.2.37/var/run");
    fs::create_dir_all(&run_dir).unwrap();
    fs::write(
        run_dir.join("php-fpm.pid"),
        format!("{}\n", std::process::id()),
    )
    .unwrap();

    let out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["fpm", "status"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let txt = String::from_utf8_lossy(&out.stdout);
    assert!(
        txt.contains("8.5.14") && txt.contains("stopped"),
        "got: {txt}"
    );
    assert!(
        txt.contains("8.2.37") && txt.contains("running"),
        "got: {txt}"
    );
}

#[test]
fn cli_install_sapi_cgi_and_rejects_unknown_sapi() {
    let root = TempDir::new().unwrap();
    let ok_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["install", "8.4.0RC1", "--sapi", "cli,fpm,cgi", "--dry-run"])
        .output()
        .unwrap();
    assert!(
        ok_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let ok_txt = String::from_utf8_lossy(&ok_out.stdout);
    assert!(ok_txt.contains("--enable-cgi"), "got: {ok_txt}");
    assert!(!ok_txt.contains("--disable-cgi"), "got: {ok_txt}");

    let bad_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["install", "8.4.0RC1", "--sapi", "bogus", "--dry-run"])
        .output()
        .unwrap();
    assert!(!bad_out.status.success());
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("Unsupported SAPI"),
        "got: {}",
        String::from_utf8_lossy(&bad_out.stderr)
    );
}

#[test]
fn cli_incomplete_extensions_manifest_and_multi_ext_install_continues() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.6.1", "8.6.1", &["Core"]);
    let manifest_path = root.path().join("versions/8.6.1/manifest.toml");
    fs::write(
        &manifest_path,
        r#"name = "8.6.1"
version = "8.6.1"
installed_at = "2027-01-01T00:00:00Z"
sapis = ["cli"]
variants = []
disabled_variants = []
configure_args = []
failed_extensions = ["imagick"]
production_ini = false
static_build = false

[source]
type = "release"
version = "8.6.1"
url = "https://www.php.net/distributions/php-8.6.1.tar.xz"

[[extensions]]
name = "redis"
spec = "redis@6.4.0"
version = "6.4.0"
source = "pecl"
enabled = true

[[extensions]]
name = "xdebug"
spec = "github:xdebug/xdebug@0123456789abcdef0123456789abcdef01234567"
version = "0123456789ab"
source = "github"
zend = true
enabled = true
"#,
    )
    .unwrap();

    let info_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["info", "8.6.1"])
        .output()
        .unwrap();
    assert!(info_out.status.success());
    let info_txt = String::from_utf8_lossy(&info_out.stdout);
    assert!(info_txt.contains("Failed:"), "got: {info_txt}");
    assert!(
        info_txt.contains("phpup ext install github:Imagick/imagick --php 8.6.1"),
        "got: {info_txt}"
    );

    let ext_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["ext", "list", "--php", "8.6.1"])
        .output()
        .unwrap();
    assert!(ext_out.status.success());
    let ext_txt = String::from_utf8_lossy(&ext_out.stdout);
    let redis_col = ext_txt
        .lines()
        .find(|l| l.contains("redis"))
        .and_then(|l| l.find("[enabled]"));
    let xdebug_col = ext_txt
        .lines()
        .find(|l| l.contains("xdebug"))
        .and_then(|l| l.find("[enabled]"));
    assert!(
        redis_col.is_some() && redis_col == xdebug_col,
        "misaligned columns:\n{ext_txt}"
    );
    assert!(
        ext_txt.contains("pinned to their commit SHA"),
        "expected pinning note, got: {ext_txt}"
    );
    assert!(
        ext_txt.contains("Failed during install:")
            && ext_txt.contains("phpup ext install github:Imagick/imagick --php 8.6.1"),
        "got: {ext_txt}"
    );

    let list_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["list"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_txt = String::from_utf8_lossy(&list_out.stdout);
    assert!(
        list_txt.contains("[incomplete: 1 failed ext]"),
        "got: {list_txt}"
    );

    let json_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["list", "--json"])
        .output()
        .unwrap();
    assert!(json_out.status.success());
    let json_val: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    let arr = json_val.as_array().unwrap();
    let entry = arr.iter().find(|e| e["name"] == "8.6.1").unwrap();
    assert_eq!(entry["failed_extensions"], serde_json::json!(["imagick"]));

    // Multi-spec `phpup ext install` must try every spec even when the first fails.
    let multi_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "ext",
            "install",
            "./does-not-exist-a",
            "./does-not-exist-b",
            "--php",
            "8.6.1",
        ])
        .output()
        .unwrap();
    assert!(!multi_out.status.success());
    let multi_err = String::from_utf8_lossy(&multi_out.stderr);
    assert!(
        multi_err.contains("does-not-exist-a") && multi_err.contains("does-not-exist-b"),
        "expected both specs attempted, got: {multi_err}"
    );
    assert!(
        multi_err.contains("Failed extensions:"),
        "expected summary, got: {multi_err}"
    );

    // Disabling a compiled-in extension gives a clear message instead of "No ini file found".
    let builtin_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["ext", "disable", "Core", "--php", "8.6.1"])
        .output()
        .unwrap();
    assert!(!builtin_out.status.success());
    let builtin_err = String::from_utf8_lossy(&builtin_out.stderr);
    assert!(
        builtin_err.contains("compiled into PHP") && builtin_err.contains("cannot be disabled"),
        "got: {builtin_err}"
    );
}

#[test]
fn cli_exec_preserves_not_found_and_signal_exit_codes() {
    let root = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);

    let missing_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args([
            "exec",
            "8.4.5",
            "--",
            "definitely-nonexistent-phpup-cmd-xyz",
        ])
        .output()
        .unwrap();
    assert_eq!(missing_out.status.code(), Some(127));
    assert!(
        String::from_utf8_lossy(&missing_out.stderr).contains("command not found"),
        "got: {}",
        String::from_utf8_lossy(&missing_out.stderr)
    );

    let sig_out = Command::new(phpup_bin())
        .env("PHPUP_ROOT", root.path())
        .args(["exec", "8.4.5", "--", "sh", "-c", "kill -TERM $$"])
        .output()
        .unwrap();
    assert_eq!(sig_out.status.code(), Some(143));
}

#[test]
fn cli_fish_completions_include_installed_versions() {
    let out = Command::new(phpup_bin())
        .args(["completions", "fish"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let txt = String::from_utf8_lossy(&out.stdout);
    assert!(txt.contains("function __phpup_installed_versions"));
    assert!(txt.contains("function __phpup_install_specs"));
    assert!(
        txt.contains(
            "complete -c phpup -n \"__fish_phpup_using_subcommand use default switch\" -f -a '(__phpup_installed_versions)'"
        ),
        "got:\n{txt}"
    );

    let require_all = std::env::var("PHPUP_REQUIRE_ALL_SHELLS").as_deref() == Ok("1");
    let fish_check = Command::new("which").arg("fish").output().ok();
    let fish_bin = fish_check
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty());
    let Some(fish_bin) = fish_bin else {
        assert!(!require_all, "required shell 'fish' not found in PATH");
        return;
    };

    let root = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    fs::write(cwd.path().join("random-cwd-file.txt"), "x").unwrap();
    create_mock_php(root.path(), "8.4.5", "8.4.5", &["Core"]);
    std::os::unix::fs::symlink(
        root.path().join("versions/8.4.5"),
        root.path().join("versions/8.4"),
    )
    .unwrap();
    let comp_file = root.path().join("phpup.fish");
    fs::write(&comp_file, txt.as_bytes()).unwrap();

    let run_complete = |cmd: &str| {
        let out = Command::new(&fish_bin)
            .current_dir(cwd.path())
            .env("PHPUP_ROOT", root.path())
            .args([
                "-c",
                &format!("source '{}'; complete -C '{cmd}'", comp_file.display()),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "fish complete failed for {cmd}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let use_comp = run_complete("phpup use ");
    assert!(
        use_comp.lines().any(|l| l.starts_with("8.4.5")),
        "got: {use_comp}"
    );
    assert!(
        use_comp.lines().any(|l| l.starts_with("system")),
        "got: {use_comp}"
    );
    assert!(
        !use_comp
            .lines()
            .any(|l| l.split('\t').next() == Some("8.4")),
        "symlink leaked: {use_comp}"
    );
    assert!(
        !use_comp.contains("random-cwd-file.txt"),
        "cwd leaked: {use_comp}"
    );

    let inst_fallback = run_complete("phpup install ");
    assert!(
        inst_fallback.lines().any(|l| l.starts_with("latest")),
        "got: {inst_fallback}"
    );
    assert!(
        inst_fallback.lines().any(|l| l.starts_with("8.5")),
        "got: {inst_fallback}"
    );
    assert!(
        inst_fallback.lines().any(|l| l.starts_with("8.4")),
        "got: {inst_fallback}"
    );
    assert!(
        !inst_fallback.contains("random-cwd-file.txt"),
        "cwd leaked: {inst_fallback}"
    );

    let cache_dir = root.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(
        cache_dir.join("releases.json"),
        r#"{"fetched_at":"2027-01-01T00:00:00Z","releases":[{"version":"8.7.0","filename":"php-8.7.0.tar.xz","url":"https://example.invalid/php-8.7.0.tar.xz"}]}"#,
    )
    .unwrap();
    let inst_cached = run_complete("phpup install ");
    assert!(
        inst_cached.lines().any(|l| l.starts_with("latest")),
        "got: {inst_cached}"
    );
    assert!(
        inst_cached.lines().any(|l| l.starts_with("8.7")),
        "got: {inst_cached}"
    );

    fs::write(
        root.path().join("config.toml"),
        r#"[profiles.web] # custom profile
sapis = ["cli", "fpm"]
[profiles.web.ini]
memory_limit = "512M"
[profiles."my.web"]
sapis = ["cli"]
# [profiles.commented]
"#,
    )
    .unwrap();

    let inst_profile = run_complete("phpup install --profile ");
    for expected in ["default", "minimal", "web", "my.web"] {
        assert!(
            inst_profile
                .lines()
                .any(|l| l.split('\t').next() == Some(expected)),
            "missing '{expected}' in install --profile: {inst_profile}"
        );
    }
    for unwanted in ["web.ini", "commented", "random-cwd-file.txt"] {
        assert!(
            !inst_profile.contains(unwanted),
            "unexpected '{unwanted}' in install --profile: {inst_profile}"
        );
    }

    let doc_profile = run_complete("phpup doctor --profile ");
    for expected in ["default", "minimal", "web"] {
        assert!(
            doc_profile
                .lines()
                .any(|l| l.split('\t').next() == Some(expected)),
            "missing '{expected}' in doctor --profile: {doc_profile}"
        );
    }
    assert!(
        !doc_profile.contains("random-cwd-file.txt"),
        "cwd leaked in doctor --profile: {doc_profile}"
    );

    let prof_show = run_complete("phpup profile show ");
    for expected in ["default", "minimal", "web"] {
        assert!(
            prof_show
                .lines()
                .any(|l| l.split('\t').next() == Some(expected)),
            "missing '{expected}' in profile show: {prof_show}"
        );
    }
    assert!(
        !prof_show.contains("random-cwd-file.txt"),
        "cwd leaked in profile show: {prof_show}"
    );

    let prof_save = run_complete("phpup profile save ");
    for expected in ["default", "minimal", "web"] {
        assert!(
            prof_save
                .lines()
                .any(|l| l.split('\t').next() == Some(expected)),
            "missing '{expected}' in profile save: {prof_save}"
        );
    }
    assert!(
        !prof_save.contains("random-cwd-file.txt"),
        "cwd leaked in profile save: {prof_save}"
    );

    let prof_save_from = run_complete("phpup profile save web --from ");
    assert!(
        prof_save_from
            .lines()
            .any(|l| l.split('\t').next() == Some("8.4.5")),
        "missing '8.4.5' in profile save --from: {prof_save_from}"
    );
    assert!(
        !prof_save_from
            .lines()
            .any(|l| l.split('\t').next() == Some("default")),
        "profile leaked into profile save --from: {prof_save_from}"
    );
    assert!(
        !prof_save_from.contains("random-cwd-file.txt"),
        "cwd leaked in profile save --from: {prof_save_from}"
    );

    let ini_sapi = run_complete("phpup ini set --sapi ");
    for expected in ["cli", "fpm", "cgi"] {
        assert!(
            ini_sapi
                .lines()
                .any(|l| l.split('\t').next() == Some(expected)),
            "missing '{expected}' in ini set --sapi: {ini_sapi}"
        );
    }
    assert!(
        !ini_sapi.contains("random-cwd-file.txt"),
        "cwd leaked in ini set --sapi: {ini_sapi}"
    );
}

#[test]
fn cli_live_shell_wrappers_bash_zsh_and_fish() {
    let require_all = std::env::var("PHPUP_REQUIRE_ALL_SHELLS").as_deref() == Ok("1");
    let find_shell = |name: &str| -> Option<std::path::PathBuf> {
        let out = Command::new("which").arg(name).output().ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            (!s.is_empty()).then(|| std::path::PathBuf::from(s))
        } else {
            None
        }
    };

    let root = TempDir::new().unwrap();
    let tmpdir = TempDir::new().unwrap();
    create_mock_php(root.path(), "8.5.14", "8.5.14", &["Core"]);
    create_mock_php(root.path(), "8.4.29", "8.4.29", &["Core"]);
    create_mock_php(root.path(), "8.2.37", "8.2.37", &["Core"]);
    fs::write(root.path().join("default"), "8.5.14\n").unwrap();
    std::os::unix::fs::symlink(
        root.path().join("versions/8.5.14"),
        root.path().join("current"),
    )
    .unwrap();

    let proj_84 = TempDir::new().unwrap();
    fs::write(
        proj_84.path().join("composer.json"),
        r#"{ "require": { "php": "8.4.*" } }"#,
    )
    .unwrap();
    let non_proj = TempDir::new().unwrap();
    let bin_dir = Path::new(phpup_bin()).parent().unwrap().display();
    let base_path = format!("{bin_dir}:/usr/bin:/bin");

    let assert_no_temp_leaks = |shell_name: &str| {
        let leaked: Vec<_> = fs::read_dir(tmpdir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("phpup-env."))
            .collect();
        assert!(
            leaked.is_empty(),
            "{shell_name} leaked env temp files: {leaked:?}"
        );
    };

    for (shell_name, script) in [
        (
            "bash",
            format!(
                r#"set -e
"{phpup}" init bash --auto --prompt > "{init}"
source "{init}"
phpup use 8.2 >/dev/null
v1=$(php -v | head -n1)
a1="$PHPUP_ACTIVE"
nested=$(bash -c 'cd "{proj84}" && source "{init}" && printf "%s|%s" "$(php -v | head -n1)" "$(__phpup_prompt)"')
cd "{proj84}"
__phpup_auto_hook
v_proj=$(php -v | head -n1)
cd "{non_proj}"
__phpup_auto_hook
v_back=$(php -v | head -n1)
phpup off >/dev/null
a_off="$PHPUP_ACTIVE"
p_off="$(__phpup_prompt)"
printf '%s|%s|%s|%s|%s|%s|%s\n' "$v1" "$a1" "$nested" "$v_proj" "$v_back" "$a_off" "$p_off"
"#,
                phpup = phpup_bin(),
                init = root.path().join("init.bash").display(),
                proj84 = proj_84.path().display(),
                non_proj = non_proj.path().display(),
            ),
        ),
        (
            "zsh",
            format!(
                r#"set -e
"{phpup}" init zsh --auto --prompt > "{init}"
source "{init}"
phpup use 8.2 >/dev/null
v1=$(php -v | head -n1)
a1="$PHPUP_ACTIVE"
nested=$(zsh -c 'cd "{proj84}" && source "{init}" && printf "%s|%s" "$(php -v | head -n1)" "$(__phpup_prompt)"')
cd "{proj84}"
v_proj=$(php -v | head -n1)
cd "{non_proj}"
v_back=$(php -v | head -n1)
phpup off >/dev/null
a_off="$PHPUP_ACTIVE"
p_off="$(__phpup_prompt)"
printf '%s|%s|%s|%s|%s|%s|%s\n' "$v1" "$a1" "$nested" "$v_proj" "$v_back" "$a_off" "$p_off"
"#,
                phpup = phpup_bin(),
                init = root.path().join("init.zsh").display(),
                proj84 = proj_84.path().display(),
                non_proj = non_proj.path().display(),
            ),
        ),
        (
            "fish",
            format!(
                r#"{phpup} init fish --auto --prompt > "{init}"
or exit 1
source "{init}"
or exit 1
phpup use 8.2 >/dev/null
or exit 1
set v1 (php -v | head -n1)
set a1 "$PHPUP_ACTIVE"
set nested (fish -c 'cd "{proj84}"; and source "{init}"; and printf "%s|%s" (php -v | head -n1) (__phpup_prompt)')
cd "{proj84}"
set v_proj (php -v | head -n1)
cd "{non_proj}"
set v_back (php -v | head -n1)
phpup off >/dev/null
or exit 1
set a_off "$PHPUP_ACTIVE"
set p_off (__phpup_prompt)
printf '%s|%s|%s|%s|%s|%s|%s\n' "$v1" "$a1" "$nested" "$v_proj" "$v_back" "$a_off" "$p_off"
"#,
                phpup = phpup_bin(),
                init = root.path().join("init.fish").display(),
                proj84 = proj_84.path().display(),
                non_proj = non_proj.path().display(),
            ),
        ),
    ] {
        let Some(shell_bin) = find_shell(shell_name) else {
            assert!(
                !require_all,
                "required shell '{shell_name}' not found in PATH"
            );
            continue;
        };
        let out = Command::new(&shell_bin)
            .current_dir(non_proj.path())
            .env("PHPUP_ROOT", root.path())
            .env("TMPDIR", tmpdir.path())
            .env("PATH", &base_path)
            .env_remove("PHPUP_ACTIVE")
            .env_remove("PHPUP_AUTO_ACTIVE")
            .env_remove("PHPUP_AUTO_PREV")
            .env_remove("PHPUP_AUTO_MISSING_DIR")
            .args(["-c", &script])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{shell_name} failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let line = stdout.trim();
        let parts: Vec<&str> = line.split('|').collect();
        assert_eq!(parts.len(), 8, "{shell_name} unexpected output: {line:?}");
        assert!(
            parts[0].contains("PHP 8.2.37"),
            "{shell_name} use 8.2 php -v: {line}"
        );
        assert_eq!(parts[1], "8.2.37", "{shell_name} PHPUP_ACTIVE: {line}");
        assert!(
            parts[2].contains("PHP 8.2.37"),
            "{shell_name} nested php -v: {line}"
        );
        assert_eq!(
            parts[3], "[php:8.2.37]",
            "{shell_name} nested prompt: {line}"
        );
        assert!(
            parts[4].contains("PHP 8.4.29"),
            "{shell_name} project php -v: {line}"
        );
        assert!(
            parts[5].contains("PHP 8.2.37"),
            "{shell_name} restored php -v: {line}"
        );
        assert_eq!(parts[6], "system", "{shell_name} off PHPUP_ACTIVE: {line}");
        assert_eq!(parts[7], "", "{shell_name} off prompt: {line}");
        assert_no_temp_leaks(shell_name);
    }
}
