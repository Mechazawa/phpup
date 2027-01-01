use std::env;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::ValueEnum;

use crate::paths::PhpUpPaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
}

impl ShellKind {
    pub fn from_env() -> Self {
        if let Ok(sh) = env::var("SHELL") {
            if sh.ends_with("/fish") || sh == "fish" {
                return Self::Fish;
            }
            if sh.ends_with("/zsh") || sh == "zsh" {
                return Self::Zsh;
            }
        }
        Self::Bash
    }
}

pub fn set_default_version(paths: &PhpUpPaths, name: &str) -> Result<()> {
    paths.ensure_base_dirs()?;
    let default_file = paths.default_file();
    let current_link = paths.current_symlink();

    if name == "system" {
        let _ = fs::remove_file(&default_file);
        let _ = fs::remove_file(&current_link);
        return Ok(());
    }

    let target = paths.version_dir(name);
    fs::write(&default_file, format!("{name}\n"))
        .with_context(|| format!("Failed to write {}", default_file.display()))?;

    // Atomic symlink replacement so concurrent shells/IDEs never observe a dangling `current`.
    let tmp_link = paths
        .root()
        .join(format!(".current.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp_link);
    symlink(&target, &tmp_link).with_context(|| {
        format!(
            "Failed to create symlink {} -> {}",
            tmp_link.display(),
            target.display()
        )
    })?;
    fs::rename(&tmp_link, &current_link).with_context(|| {
        let _ = fs::remove_file(&tmp_link);
        format!("Failed to replace symlink {}", current_link.display())
    })?;

    Ok(())
}

fn requested_env_file_and_shell() -> Option<(String, ShellKind)> {
    let env_file = env::var("PHPUP_ENV_FILE").ok()?;
    if env_file.trim().is_empty() {
        return None;
    }
    let shell = match env::var("PHPUP_SHELL").ok().as_deref() {
        Some("fish") => ShellKind::Fish,
        Some("zsh") => ShellKind::Zsh,
        Some("bash") => ShellKind::Bash,
        _ => ShellKind::from_env(),
    };
    Some((env_file, shell))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellTarget<'a> {
    /// Follow global default (`$PHPUP_ROOT/current/bin`, unset `PHPUP_ACTIVE`).
    Default,
    /// Explicitly disable phpup (`PHPUP_ACTIVE=system`, strip phpup dirs from PATH).
    System,
    /// Pin a specific installed version (`versions/<name>/bin`, `PHPUP_ACTIVE=<name>`).
    Version(&'a str),
}

impl<'a> ShellTarget<'a> {
    fn from_legacy(version_name: Option<&'a str>) -> Self {
        match version_name {
            Some(name) if name != "system" => Self::Version(name),
            _ => Self::System,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutoEnvState<'a> {
    pub auto_active: bool,
    pub prev: Option<&'a str>,
    pub missing_dir: Option<&'a str>,
}

/// Return true if an executable `php` binary exists in `PATH` outside `$PHPUP_ROOT`.
pub fn system_php_available(paths: &PhpUpPaths) -> bool {
    use std::os::unix::fs::PermissionsExt;

    let existing = env::var_os("PATH").unwrap_or_default();
    let sys_path = rewrite_path_for_target(paths.root(), &existing, ShellTarget::System);
    env::split_paths(&sys_path).any(|dir| {
        let candidate = dir.join("php");
        fs::metadata(&candidate).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
    })
}

/// If invoked through the `phpup` shell wrapper (`PHPUP_ENV_FILE` is set), writes clean shell
/// statements to update `PATH`, `PHPUP_ACTIVE`, `PHPUP_AUTO_ACTIVE`, `PHPUP_AUTO_PREV`, and
/// `PHPUP_AUTO_MISSING_DIR` without polluting stdout.
pub fn write_env_file_for_target(
    paths: &PhpUpPaths,
    target: ShellTarget<'_>,
    state: AutoEnvState<'_>,
) -> Result<bool> {
    let Some((env_file, shell)) = requested_env_file_and_shell() else {
        return Ok(false);
    };
    let script = render_env_update_for_target(paths, shell, target, state);
    fs::write(&env_file, script)
        .with_context(|| format!("Failed to write shell env file {env_file}"))?;
    Ok(true)
}

pub fn write_env_file_if_requested(paths: &PhpUpPaths, version_name: Option<&str>) -> Result<bool> {
    write_env_file_for_target(
        paths,
        ShellTarget::from_legacy(version_name),
        AutoEnvState::default(),
    )
}

pub fn write_env_file_if_requested_with_mode(
    paths: &PhpUpPaths,
    version_name: Option<&str>,
    auto_active: bool,
) -> Result<bool> {
    write_env_file_for_target(
        paths,
        ShellTarget::from_legacy(version_name),
        AutoEnvState {
            auto_active,
            prev: None,
            missing_dir: None,
        },
    )
}

pub fn write_env_file_with_auto_state(
    paths: &PhpUpPaths,
    version_name: Option<&str>,
    auto_active: bool,
    missing_dir: Option<&str>,
) -> Result<bool> {
    write_env_file_for_target(
        paths,
        ShellTarget::from_legacy(version_name),
        AutoEnvState {
            auto_active,
            prev: None,
            missing_dir,
        },
    )
}

pub fn write_missing_dir_env_file(missing_dir: Option<&str>) -> Result<bool> {
    let Some((env_file, shell)) = requested_env_file_and_shell() else {
        return Ok(false);
    };
    let script = render_missing_dir_update(shell, missing_dir);
    fs::write(&env_file, script)
        .with_context(|| format!("Failed to write shell env file {env_file}"))?;
    Ok(true)
}

pub fn render_missing_dir_update(shell: ShellKind, missing_dir: Option<&str>) -> String {
    match (shell, missing_dir) {
        (ShellKind::Bash | ShellKind::Zsh, Some(dir)) => {
            format!(
                "export PHPUP_AUTO_MISSING_DIR='{}'\n",
                shell_escape_single(dir)
            )
        }
        (ShellKind::Bash | ShellKind::Zsh, None) => "unset PHPUP_AUTO_MISSING_DIR\n".to_owned(),
        (ShellKind::Fish, Some(dir)) => {
            format!(
                "set -gx PHPUP_AUTO_MISSING_DIR '{}'\n",
                shell_escape_single(dir)
            )
        }
        (ShellKind::Fish, None) => "set -e PHPUP_AUTO_MISSING_DIR\n".to_owned(),
    }
}

pub fn render_env_update(
    paths: &PhpUpPaths,
    shell: ShellKind,
    version_name: Option<&str>,
) -> String {
    render_env_update_with_mode(paths, shell, version_name, false)
}

pub fn render_env_update_with_mode(
    paths: &PhpUpPaths,
    shell: ShellKind,
    version_name: Option<&str>,
    auto_active: bool,
) -> String {
    render_env_update_with_state(paths, shell, version_name, auto_active, None)
}

pub fn render_env_update_for_target(
    paths: &PhpUpPaths,
    shell: ShellKind,
    target: ShellTarget<'_>,
    state: AutoEnvState<'_>,
) -> String {
    let existing = env::var_os("PATH").unwrap_or_default();
    let new_path = rewrite_path_for_target(paths.root(), &existing, target);
    let path_str = new_path.to_string_lossy();
    let missing_line = render_missing_dir_update(shell, state.missing_dir);

    match shell {
        ShellKind::Bash | ShellKind::Zsh => {
            let escaped_path = shell_escape_single(&path_str);
            let auto_line = if state.auto_active {
                "export PHPUP_AUTO_ACTIVE=1\n"
            } else {
                "unset PHPUP_AUTO_ACTIVE\n"
            };
            let prev_line = match state.prev {
                Some(p) => format!("export PHPUP_AUTO_PREV='{}'\n", shell_escape_single(p)),
                None => "unset PHPUP_AUTO_PREV\n".to_owned(),
            };
            let active_line = match target {
                ShellTarget::Default => "unset PHPUP_ACTIVE\n".to_owned(),
                ShellTarget::System => "export PHPUP_ACTIVE='system'\n".to_owned(),
                ShellTarget::Version(name) => {
                    format!("export PHPUP_ACTIVE='{}'\n", shell_escape_single(name))
                }
            };
            format!(
                "export PATH='{escaped_path}'\n{active_line}{auto_line}{prev_line}{missing_line}hash -r 2>/dev/null || true\n"
            )
        }
        ShellKind::Fish => {
            let escaped_parts: Vec<String> = env::split_paths(&new_path)
                .map(|p| format!("'{}'", shell_escape_single(&p.to_string_lossy())))
                .collect();
            let joined = escaped_parts.join(" ");
            let auto_line = if state.auto_active {
                "set -gx PHPUP_AUTO_ACTIVE 1\n"
            } else {
                "set -e PHPUP_AUTO_ACTIVE\n"
            };
            let prev_line = match state.prev {
                Some(p) => format!("set -gx PHPUP_AUTO_PREV '{}'\n", shell_escape_single(p)),
                None => "set -e PHPUP_AUTO_PREV\n".to_owned(),
            };
            let active_line = match target {
                ShellTarget::Default => "set -e PHPUP_ACTIVE\n".to_owned(),
                ShellTarget::System => "set -gx PHPUP_ACTIVE 'system'\n".to_owned(),
                ShellTarget::Version(name) => {
                    format!("set -gx PHPUP_ACTIVE '{}'\n", shell_escape_single(name))
                }
            };
            format!("set -gx PATH {joined}\n{active_line}{auto_line}{prev_line}{missing_line}")
        }
    }
}

pub fn render_env_update_with_state(
    paths: &PhpUpPaths,
    shell: ShellKind,
    version_name: Option<&str>,
    auto_active: bool,
    missing_dir: Option<&str>,
) -> String {
    render_env_update_for_target(
        paths,
        shell,
        ShellTarget::from_legacy(version_name),
        AutoEnvState {
            auto_active,
            prev: None,
            missing_dir,
        },
    )
}

/// Remove any existing `$PHPUP_ROOT/current/*` or `$PHPUP_ROOT/versions/*` entries from PATH,
/// and prepend the selected target's `bin` and `sbin` (omitted for `System`).
pub fn rewrite_path_for_target(
    root: &Path,
    existing_path: &std::ffi::OsStr,
    target: ShellTarget<'_>,
) -> std::ffi::OsString {
    let versions_prefix = root.join("versions");
    let current_prefix = root.join("current");

    let mut entries: Vec<PathBuf> = Vec::new();
    match target {
        ShellTarget::Default => {
            entries.push(current_prefix.join("bin"));
            entries.push(current_prefix.join("sbin"));
        }
        ShellTarget::Version(name) => {
            entries.push(versions_prefix.join(name).join("bin"));
            entries.push(versions_prefix.join(name).join("sbin"));
        }
        ShellTarget::System => {}
    }

    for p in env::split_paths(existing_path) {
        if p.starts_with(&versions_prefix) || p.starts_with(&current_prefix) {
            continue;
        }
        if !entries.contains(&p) {
            entries.push(p);
        }
    }

    env::join_paths(entries).unwrap_or_else(|_| existing_path.to_os_string())
}

/// Remove any existing `$PHPUP_ROOT/current/*` or `$PHPUP_ROOT/versions/*` entries from PATH,
/// and prepend the selected version's `bin` and `sbin` (when not `system`/`None`).
pub fn rewrite_path(
    root: &Path,
    existing_path: &std::ffi::OsStr,
    version_name: Option<&str>,
) -> std::ffi::OsString {
    rewrite_path_for_target(root, existing_path, ShellTarget::from_legacy(version_name))
}

#[derive(Debug, Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct InitOptions {
    pub auto_hook: bool,
    pub prompt: bool,
    pub notify_switch: bool,
    pub notify_missing: bool,
}

pub fn render_init_script(paths: &PhpUpPaths, shell: ShellKind, opts: InitOptions) -> String {
    let root = paths.root().to_string_lossy();
    let esc_root = shell_escape_single(&root);
    let has_notify = opts.notify_switch || opts.notify_missing;
    let mut notify_hook_cmd = String::from("phpup auto --quiet");
    if opts.notify_switch {
        notify_hook_cmd.push_str(" --notify-switch");
    }
    if opts.notify_missing {
        notify_hook_cmd.push_str(" --notify-missing");
    }
    notify_hook_cmd.push_str(" >/dev/null");
    let silent_hook_cmd = "phpup auto --quiet >/dev/null 2>&1";

    match shell {
        ShellKind::Bash => {
            let mut s = format!(
                r#"export PHPUP_ROOT='{esc_root}'
if [ -z "${{PHPUP_ACTIVE:-}}" ]; then
  case ":${{PATH:-}}:" in
    *":$PHPUP_ROOT/current/bin:"*) ;;
    *) export PATH="$PHPUP_ROOT/current/bin:$PHPUP_ROOT/current/sbin${{PATH:+:$PATH}}" ;;
  esac
fi

phpup() {{
  case "${{1:-}}" in
    use|auto|off|default|switch|upgrade|up|uninstall|rm|remove)
      local env_file
      env_file="$(mktemp "${{TMPDIR:-/tmp}}/phpup-env.XXXXXX")" || return 1
      PHPUP_ENV_FILE="$env_file" PHPUP_SHELL=bash command phpup "$@"
      local cmd_status=$?
      if [ "$cmd_status" -eq 0 ] && [ -s "$env_file" ]; then
        # shellcheck disable=SC1090
        source "$env_file"
      fi
      rm -f "$env_file"
      return "$cmd_status"
      ;;
    *)
      command phpup "$@"
      ;;
  esac
}}
"#
            );
            if opts.auto_hook {
                if has_notify {
                    let _ = write!(
                        s,
                        r#"
__phpup_last_dir="$PWD"
__phpup_auto_hook() {{
  if [ "$PWD" != "${{__phpup_last_dir:-}}" ]; then
    __phpup_last_dir="$PWD"
    case "$-" in
      *i*) {notify_hook_cmd} || true ;;
      *) {silent_hook_cmd} || true ;;
    esac
  fi
}}
case ";${{PROMPT_COMMAND:-}};" in
  *";__phpup_auto_hook;"*) ;;
  *) PROMPT_COMMAND="__phpup_auto_hook${{PROMPT_COMMAND:+;$PROMPT_COMMAND}}" ;;
esac
if [ -z "${{PHPUP_ACTIVE:-}}" ] || [ "${{PHPUP_AUTO_ACTIVE:-}}" = "1" ]; then
  __phpup_last_dir=""
  __phpup_auto_hook
fi
"#
                    );
                } else {
                    let _ = write!(
                        s,
                        r#"
__phpup_last_dir="$PWD"
__phpup_auto_hook() {{
  if [ "$PWD" != "${{__phpup_last_dir:-}}" ]; then
    __phpup_last_dir="$PWD"
    {silent_hook_cmd} || true
  fi
}}
case ";${{PROMPT_COMMAND:-}};" in
  *";__phpup_auto_hook;"*) ;;
  *) PROMPT_COMMAND="__phpup_auto_hook${{PROMPT_COMMAND:+;$PROMPT_COMMAND}}" ;;
esac
if [ -z "${{PHPUP_ACTIVE:-}}" ] || [ "${{PHPUP_AUTO_ACTIVE:-}}" = "1" ]; then
  __phpup_last_dir=""
  __phpup_auto_hook
fi
"#
                    );
                }
            }
            if opts.prompt {
                s.push_str(
                    r#"
__phpup_prompt() {
  local ver="${PHPUP_ACTIVE:-}"
  if [ -z "$ver" ] && [ -r "${PHPUP_ROOT:-}/default" ]; then
    IFS= read -r ver < "$PHPUP_ROOT/default" || true
  fi
  if [ -n "$ver" ] && [ "$ver" != "system" ]; then
    printf '[php:%s]' "$ver"
  fi
}
"#,
                );
            }
            s
        }
        ShellKind::Zsh => {
            let mut s = format!(
                r#"export PHPUP_ROOT='{esc_root}'
if [ -z "${{PHPUP_ACTIVE:-}}" ]; then
  case ":${{PATH:-}}:" in
    *":$PHPUP_ROOT/current/bin:"*) ;;
    *) export PATH="$PHPUP_ROOT/current/bin:$PHPUP_ROOT/current/sbin${{PATH:+:$PATH}}" ;;
  esac
fi

phpup() {{
  case "${{1:-}}" in
    use|auto|off|default|switch|upgrade|up|uninstall|rm|remove)
      local env_file
      env_file="$(mktemp "${{TMPDIR:-/tmp}}/phpup-env.XXXXXX")" || return 1
      PHPUP_ENV_FILE="$env_file" PHPUP_SHELL=zsh command phpup "$@"
      local cmd_status=$?
      if [ "$cmd_status" -eq 0 ] && [ -s "$env_file" ]; then
        source "$env_file"
      fi
      rm -f "$env_file"
      return "$cmd_status"
      ;;
    *)
      command phpup "$@"
      ;;
  esac
}}
"#
            );
            if opts.auto_hook {
                if has_notify {
                    let _ = write!(
                        s,
                        r#"
autoload -U add-zsh-hook
__phpup_auto_hook() {{
  if [[ -o interactive ]]; then
    {notify_hook_cmd} || true
  else
    {silent_hook_cmd} || true
  fi
}}
add-zsh-hook chpwd __phpup_auto_hook
if [ -z "${{PHPUP_ACTIVE:-}}" ] || [ "${{PHPUP_AUTO_ACTIVE:-}}" = "1" ]; then
  __phpup_auto_hook
fi
"#
                    );
                } else {
                    let _ = write!(
                        s,
                        r#"
autoload -U add-zsh-hook
__phpup_auto_hook() {{
  {silent_hook_cmd} || true
}}
add-zsh-hook chpwd __phpup_auto_hook
if [ -z "${{PHPUP_ACTIVE:-}}" ] || [ "${{PHPUP_AUTO_ACTIVE:-}}" = "1" ]; then
  __phpup_auto_hook
fi
"#
                    );
                }
            }
            if opts.prompt {
                s.push_str(
                    r#"
__phpup_prompt() {
  local ver="${PHPUP_ACTIVE:-}"
  if [ -z "$ver" ] && [ -r "${PHPUP_ROOT:-}/default" ]; then
    IFS= read -r ver < "$PHPUP_ROOT/default" || true
  fi
  if [ -n "$ver" ] && [ "$ver" != "system" ]; then
    printf '[php:%s]' "$ver"
  fi
}
"#,
                );
            }
            s
        }
        ShellKind::Fish => {
            let mut s = format!(
                r#"set -gx PHPUP_ROOT '{esc_root}'
if not set -q PHPUP_ACTIVE; or test -z "$PHPUP_ACTIVE"
    fish_add_path --path --prepend "$PHPUP_ROOT/current/bin" "$PHPUP_ROOT/current/sbin"
end

function phpup --description 'phpup wrapper with shell PATH switching'
    switch "$argv[1]"
        case use auto off default switch upgrade up uninstall rm remove
            set -l tmpdir /tmp
            if set -q TMPDIR; and test -n "$TMPDIR"
                set tmpdir "$TMPDIR"
            end
            set -l env_file (mktemp "$tmpdir/phpup-env.XXXXXX")
            or return 1
            PHPUP_ENV_FILE="$env_file" PHPUP_SHELL=fish command phpup $argv
            set -l cmd_status $status
            if test $cmd_status -eq 0; and test -s "$env_file"
                source "$env_file"
            end
            rm -f "$env_file"
            return $cmd_status
        case '*'
            command phpup $argv
    end
end
"#
            );
            if opts.auto_hook {
                if has_notify {
                    let _ = write!(
                        s,
                        r#"
function __phpup_auto_hook --on-variable PWD --description 'Auto-switch PHP on directory change'
    status --is-command-substitution; and return
    if status is-interactive
        {notify_hook_cmd}; or true
    else
        {silent_hook_cmd}; or true
    end
end
if not set -q PHPUP_ACTIVE; or test -z "$PHPUP_ACTIVE"; or begin; set -q PHPUP_AUTO_ACTIVE; and test "$PHPUP_AUTO_ACTIVE" = "1"; end
    __phpup_auto_hook
end
"#
                    );
                } else {
                    let _ = write!(
                        s,
                        r#"
function __phpup_auto_hook --on-variable PWD --description 'Auto-switch PHP on directory change'
    status --is-command-substitution; and return
    {silent_hook_cmd}; or true
end
if not set -q PHPUP_ACTIVE; or test -z "$PHPUP_ACTIVE"; or begin; set -q PHPUP_AUTO_ACTIVE; and test "$PHPUP_AUTO_ACTIVE" = "1"; end
    __phpup_auto_hook
end
"#
                    );
                }
            }
            if opts.prompt {
                s.push_str(
                    r#"
function __phpup_prompt
    set -l ver ""
    if set -q PHPUP_ACTIVE; and test -n "$PHPUP_ACTIVE"
        set ver "$PHPUP_ACTIVE"
    else if test -r "$PHPUP_ROOT/default"
        read ver < "$PHPUP_ROOT/default"
    end
    if test -n "$ver"; and test "$ver" != "system"
        printf '[php:%s]' "$ver"
    end
end
"#,
                );
            }
            s
        }
    }
}

fn shell_escape_single(s: &str) -> String {
    s.replace('\'', "'\\''")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn rewrites_path_cleanly_without_duplicates() {
        let root = Path::new("/home/u/.phpup");
        let existing = OsStr::new(
            "/home/u/.phpup/versions/8.2.0/bin:/home/u/.phpup/versions/8.2.0/sbin:/home/u/.phpup/current/bin:/usr/local/bin:/usr/bin",
        );

        let switched = rewrite_path(root, existing, Some("8.4.5"));
        let s = switched.to_string_lossy();
        assert_eq!(
            s,
            "/home/u/.phpup/versions/8.4.5/bin:/home/u/.phpup/versions/8.4.5/sbin:/usr/local/bin:/usr/bin"
        );

        let off = rewrite_path(root, &switched, None);
        assert_eq!(off.to_string_lossy(), "/usr/local/bin:/usr/bin");
    }

    #[test]
    fn init_scripts_use_env_file_handoff() {
        let paths = PhpUpPaths::from_root("/home/u/.phpup");
        let default_opts = InitOptions {
            auto_hook: true,
            prompt: true,
            notify_switch: false,
            notify_missing: false,
        };
        for shell in [ShellKind::Bash, ShellKind::Zsh, ShellKind::Fish] {
            let script = render_init_script(&paths, shell, default_opts);
            assert!(script.contains("PHPUP_ENV_FILE"));
            assert!(script.contains("upgrade"));
            assert!(script.contains("uninstall"));
            assert!(script.contains("__phpup_auto_hook"));
            assert!(script.contains("__phpup_prompt"));
            assert!(script.contains("/default"));
            assert!(script.contains(">/dev/null 2>&1"));
        }
        let bash = render_init_script(&paths, ShellKind::Bash, default_opts);
        assert!(bash.contains("case \":${PATH:-}:\" in"));
        assert!(bash.contains("local cmd_status=$?"));
        assert!(!bash.contains("local status="));
        assert!(bash.contains("if [ -z \"${PHPUP_ACTIVE:-}\" ]; then"));
        assert!(bash.contains(
            "if [ -z \"${PHPUP_ACTIVE:-}\" ] || [ \"${PHPUP_AUTO_ACTIVE:-}\" = \"1\" ]; then"
        ));
        let zsh = render_init_script(&paths, ShellKind::Zsh, default_opts);
        assert!(zsh.contains("local cmd_status=$?"));
        assert!(!zsh.contains("local status="));
        assert!(zsh.contains("if [ -z \"${PHPUP_ACTIVE:-}\" ]; then"));
        assert!(zsh.contains(
            "if [ -z \"${PHPUP_ACTIVE:-}\" ] || [ \"${PHPUP_AUTO_ACTIVE:-}\" = \"1\" ]; then"
        ));
        let fish = render_init_script(&paths, ShellKind::Fish, default_opts);
        assert!(fish.contains("set -l tmpdir /tmp"));
        assert!(fish.contains("if not set -q PHPUP_ACTIVE; or test -z \"$PHPUP_ACTIVE\""));
        assert!(fish.contains("fish_add_path --path --prepend"));
        assert!(fish.contains("; and test -s"));
        assert!(fish.contains("read ver < \"$PHPUP_ROOT/default\""));
        assert!(!fish.contains("read -l ver"));

        let notify_opts = InitOptions {
            auto_hook: true,
            prompt: false,
            notify_switch: true,
            notify_missing: true,
        };
        for (shell, guard) in [
            (ShellKind::Bash, "case \"$-\" in"),
            (ShellKind::Zsh, "[[ -o interactive ]]"),
            (ShellKind::Fish, "if status is-interactive"),
        ] {
            let script = render_init_script(&paths, shell, notify_opts);
            assert!(
                script.contains(guard),
                "expected interactive guard `{guard}` in: {script}"
            );
            assert!(
                script.contains("phpup auto --quiet --notify-switch --notify-missing >/dev/null"),
                "got: {script}"
            );
            assert!(!script
                .contains("phpup auto --quiet --notify-switch --notify-missing >/dev/null 2>&1"));
            assert!(
                script.contains("phpup auto --quiet >/dev/null 2>&1"),
                "expected silent non-interactive fallback in: {script}"
            );
        }
    }

    #[test]
    fn env_update_emits_and_clears_auto_active() {
        let paths = PhpUpPaths::from_root("/home/u/.phpup");
        let auto_sh = render_env_update_with_mode(&paths, ShellKind::Zsh, Some("8.4.5"), true);
        assert!(auto_sh.contains("export PHPUP_AUTO_ACTIVE=1"));

        let manual_sh = render_env_update_with_mode(&paths, ShellKind::Zsh, Some("8.4.5"), false);
        assert!(manual_sh.contains("unset PHPUP_AUTO_ACTIVE"));

        let auto_fish = render_env_update_with_mode(&paths, ShellKind::Fish, Some("8.4.5"), true);
        assert!(auto_fish.contains("set -gx PHPUP_AUTO_ACTIVE 1"));

        let manual_fish = render_env_update_with_mode(&paths, ShellKind::Fish, None, false);
        assert!(manual_fish.contains("set -gx PHPUP_ACTIVE 'system'"));
        assert!(manual_fish.contains("set -e PHPUP_AUTO_ACTIVE"));
        assert!(manual_fish.contains("set -e PHPUP_AUTO_PREV"));
        assert!(manual_fish.contains("set -e PHPUP_AUTO_MISSING_DIR"));

        let default_fish = render_env_update_for_target(
            &paths,
            ShellKind::Fish,
            ShellTarget::Default,
            AutoEnvState::default(),
        );
        assert!(default_fish.contains("current/bin"));
        assert!(default_fish.contains("set -e PHPUP_ACTIVE"));
        assert!(default_fish.contains("set -e PHPUP_AUTO_PREV"));

        let prev_sh = render_env_update_for_target(
            &paths,
            ShellKind::Bash,
            ShellTarget::Version("8.3.12"),
            AutoEnvState {
                auto_active: true,
                prev: Some("8.2.37"),
                missing_dir: None,
            },
        );
        assert!(prev_sh.contains("export PHPUP_AUTO_PREV='8.2.37'"));
        assert!(prev_sh.contains("export PHPUP_AUTO_ACTIVE=1"));

        let missing_sh =
            render_env_update_with_state(&paths, ShellKind::Bash, None, false, Some("/tmp/proj"));
        assert!(missing_sh.contains("export PHPUP_AUTO_MISSING_DIR='/tmp/proj'"));

        let missing_fish = render_env_update_with_state(
            &paths,
            ShellKind::Fish,
            Some("8.4.5"),
            false,
            Some("/tmp/it's"),
        );
        assert!(missing_fish.contains("set -gx PHPUP_AUTO_MISSING_DIR '/tmp/it'\\''s'"));

        assert_eq!(
            render_missing_dir_update(ShellKind::Zsh, Some("/p")),
            "export PHPUP_AUTO_MISSING_DIR='/p'\n"
        );
        assert_eq!(
            render_missing_dir_update(ShellKind::Zsh, None),
            "unset PHPUP_AUTO_MISSING_DIR\n"
        );
        assert_eq!(
            render_missing_dir_update(ShellKind::Fish, Some("/p")),
            "set -gx PHPUP_AUTO_MISSING_DIR '/p'\n"
        );
        assert_eq!(
            render_missing_dir_update(ShellKind::Fish, None),
            "set -e PHPUP_AUTO_MISSING_DIR\n"
        );
    }
}
