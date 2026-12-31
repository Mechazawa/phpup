use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use console::{style, Term};
use indicatif::{ProgressBar, ProgressStyle};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
static INTERRUPT_COUNT: AtomicUsize = AtomicUsize::new(0);
static SIGNAL_INIT: OnceLock<()> = OnceLock::new();

struct SharedState {
    log: fs::File,
    tail: VecDeque<String>,
    errors: Vec<String>,
    compiled_count: u64,
    install_count: u64,
}

/// Install a process-wide Ctrl+C / SIGTERM handler so long builds and downloads clean up
/// temp files, kill active subprocesses, and restore the terminal cursor cleanly.
/// A second signal exits immediately with code 130.
pub fn install_signal_handler() {
    SIGNAL_INIT.get_or_init(|| {
        let _ = ctrlc::set_handler(|| {
            let count = INTERRUPT_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
            INTERRUPTED.store(true, Ordering::SeqCst);
            if count >= 2 {
                restore_cursor();
                std::process::exit(130);
            }
        });
    });
}

pub fn is_interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

pub fn restore_cursor() {
    let _ = Term::stderr().show_cursor();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressMode {
    Configure,
    Make { total_targets: Option<u64> },
    MakeInstall,
    Spinner,
}

pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    if secs >= 60 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else if secs >= 10 {
        format!("{secs}s")
    } else {
        format!("{:.1}s", d.as_secs_f64())
    }
}

pub fn with_spinner<T>(msg: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let is_tty = Term::stderr().is_term();
    let pb = if is_tty {
        let bar = ProgressBar::new_spinner();
        bar.set_style(
            ProgressStyle::with_template("{spinner:.cyan} {msg} [{elapsed_precise}]")
                .unwrap_or_else(|_| ProgressStyle::default_spinner()),
        );
        bar.set_message(msg.to_owned());
        bar.enable_steady_tick(Duration::from_millis(80));
        bar
    } else {
        eprintln!("==> {msg}");
        ProgressBar::hidden()
    };

    let result = f();
    let elapsed = start.elapsed();
    if result.is_ok() {
        pb.finish_and_clear();
        eprintln!(
            "{} {msg} ({})",
            style("✓").green().bold(),
            format_duration(elapsed)
        );
    } else {
        pb.finish_and_clear();
        eprintln!(
            "{} {msg} failed ({})",
            style("✗").red().bold(),
            format_duration(elapsed)
        );
    }
    result
}

/// Run a build/configure/install command while streaming both stdout and stderr concurrently
/// to `log_path`, updating a live progress bar or spinner on TTY stderr, and emitting crisp
/// error highlights on failure. Never deadlocks on full stdout/stderr pipes.
pub fn run_command_with_progress(
    cmd: &mut Command,
    extra_env: &std::collections::BTreeMap<String, String>,
    log_path: &Path,
    verbose: bool,
    title: &str,
    mode: ProgressMode,
) -> Result<Duration> {
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .with_context(|| format!("Failed to open log {}", log_path.display()))?;

    let is_tty = Term::stderr().is_term() && !verbose;
    let term_cols = usize::from(Term::stderr().size().1);
    let effective_cols = if term_cols > 0 { term_cols } else { 80 };
    let spinner_max = effective_cols.saturating_sub(18).clamp(24, 72);
    let bar_max = effective_cols.saturating_sub(54).clamp(16, 56);
    let start = Instant::now();

    let pb = if is_tty {
        let bar = if let ProgressMode::Make {
            total_targets: Some(total),
        } = mode
        {
            let b = ProgressBar::new(total);
            b.set_style(
                ProgressStyle::with_template(
                    "{spinner:.cyan} [{elapsed_precise}] [{bar:28.cyan/blue}] {pos}/{len}  {msg}",
                )
                .unwrap_or_else(|_| ProgressStyle::default_bar())
                .progress_chars("=> "),
            );
            b
        } else {
            let b = ProgressBar::new_spinner();
            b.set_style(
                ProgressStyle::with_template("{spinner:.cyan} [{elapsed_precise}] {msg}")
                    .unwrap_or_else(|_| ProgressStyle::default_spinner()),
            );
            b
        };
        bar.set_message(title.to_owned());
        bar.enable_steady_tick(Duration::from_millis(80));
        bar
    } else {
        eprintln!("==> {title}...");
        ProgressBar::hidden()
    };

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to start '{title}'"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Failed to capture stdout for '{title}'"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("Failed to capture stderr for '{title}'"))?;

    let state = Mutex::new(SharedState {
        log: log_file,
        tail: VecDeque::with_capacity(40),
        errors: Vec::new(),
        compiled_count: 0,
        install_count: 0,
    });

    let handle_line = |line: String| {
        if verbose {
            eprintln!("{line}");
        }

        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = writeln!(guard.log, "{line}");
        if guard.tail.len() >= 40 {
            guard.tail.pop_front();
        }
        guard.tail.push_back(line.clone());

        if is_error_line(&line) && guard.errors.len() < 15 && !guard.errors.contains(&line) {
            guard.errors.push(line.clone());
        }

        if is_tty {
            match mode {
                ProgressMode::Configure => {
                    if let Some(status) = extract_configure_status(&line) {
                        pb.set_message(truncate_msg(&format!("{title}: {status}"), spinner_max));
                    }
                }
                ProgressMode::Make { total_targets } => {
                    if let Some(unit) = extract_compile_unit(&line) {
                        guard.compiled_count += 1;
                        let count = guard.compiled_count;
                        if total_targets.is_some() {
                            pb.set_position(count.min(pb.length().unwrap_or(count)));
                            pb.set_message(truncate_msg(&unit, bar_max));
                        } else {
                            pb.set_message(truncate_msg(
                                &format!("{title} [{count} units] {unit}"),
                                spinner_max,
                            ));
                        }
                    }
                }
                ProgressMode::MakeInstall => {
                    if let Some(status) = extract_install_status(&line) {
                        guard.install_count += 1;
                        pb.set_message(truncate_msg(&format!("{title}: {status}"), spinner_max));
                    }
                }
                ProgressMode::Spinner => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        pb.set_message(truncate_msg(&format!("{title}: {trimmed}"), spinner_max));
                    }
                }
            }
        }
    };

    let mut was_interrupted = false;
    let status = thread::scope(|s| {
        let out_handle = s.spawn(|| {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                handle_line(line);
            }
        });
        let err_handle = s.spawn(|| {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                handle_line(line);
            }
        });
        let wait_res = loop {
            if is_interrupted() {
                was_interrupted = true;
                let _ = child.kill();
                break child.wait();
            }
            match child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(e) => break Err(e),
            }
        };
        let _ = out_handle.join();
        let _ = err_handle.join();
        wait_res
    });

    let status = status.with_context(|| format!("Failed waiting for '{title}'"))?;
    let elapsed = start.elapsed();

    if was_interrupted {
        pb.finish_and_clear();
        restore_cursor();
        eprintln!(
            "{} {title} interrupted ({})",
            style("✗").yellow().bold(),
            format_duration(elapsed)
        );
        return Err(anyhow!("{title} interrupted by signal"));
    }

    if status.success() {
        pb.finish_and_clear();
        eprintln!(
            "{} {title} ({})",
            style("✓").green().bold(),
            format_duration(elapsed)
        );
        Ok(elapsed)
    } else {
        pb.finish_and_clear();
        eprintln!(
            "{} {title} failed ({status}) ({})",
            style("✗").red().bold(),
            format_duration(elapsed)
        );
        let guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.errors.is_empty() {
            eprintln!("{}", style("--- detected errors ---").red().bold());
            for err in &guard.errors {
                eprintln!("  {err}");
            }
        }
        if mode == ProgressMode::Configure
            && guard
                .errors
                .iter()
                .any(|e| e.to_ascii_lowercase().contains("configure: error:"))
        {
            eprintln!(
                "{} run `phpup doctor` to check missing libraries and get an install command",
                style("hint:").yellow().bold()
            );
        }
        if !guard.tail.is_empty() {
            eprintln!("{}", style("--- last 30 lines ---").dim());
            let skip = guard.tail.len().saturating_sub(30);
            for line in guard.tail.iter().skip(skip) {
                eprintln!("  {line}");
            }
        }
        eprintln!("  Full log: {}", log_path.display());
        Err(anyhow!("{title} failed ({status})"))
    }
}

fn is_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("configure: error:")
        || lower.contains("fatal error:")
        || lower.contains(" error:")
        || lower.starts_with("error:")
        || lower.contains("undefined symbols")
        || lower.contains("undefined reference to")
        || lower.starts_with("ld:")
        || lower.contains("clang: error:")
        || lower.contains("collect2: error:")
}

pub fn extract_configure_status(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("checking ") {
        let short = rest.split("...").next().unwrap_or(rest).trim();
        if !short.is_empty() {
            return Some(format!("checking {short}"));
        }
    }
    None
}

pub fn extract_install_status(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.starts_with("Installing ") {
        return Some(trimmed.to_owned());
    }
    None
}

/// Extract a clean source file path from compiler/libtool output lines during `make`.
pub fn extract_compile_unit(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("make[")
        || trimmed.starts_with("In file included")
        || trimmed.starts_with("warning:")
        || trimmed.starts_with("note:")
        || trimmed.contains("error:")
    {
        return None;
    }

    // Detect link steps (`--mode=link` / `LD `) so the progress bar stays informative while linking.
    if trimmed.contains("--mode=link") || trimmed.starts_with("LD ") {
        let mut iter = trimmed.split_whitespace();
        while let Some(tok) = iter.next() {
            if tok == "-o" {
                if let Some(target) = iter.next() {
                    let clean = target.trim_matches(['"', '\'', ';', ',']);
                    let name = Path::new(clean)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(clean);
                    if !name.is_empty() {
                        return Some(format!("linking {name}"));
                    }
                }
            }
        }
    }

    // Only examine lines that look like compiler / libtool invocations.
    let looks_like_compile = trimmed.contains("-c ")
        || trimmed.contains("libtool")
        || trimmed.starts_with("CC ")
        || trimmed.starts_with("CXX ")
        || trimmed.starts_with("LD ");
    if !looks_like_compile {
        return None;
    }

    for token in trimmed.split_whitespace().rev() {
        let clean = token.trim_matches(['"', '\'', ';', ',']);
        let is_source = Path::new(clean).extension().is_some_and(|e| {
            e.eq_ignore_ascii_case("c")
                || e.eq_ignore_ascii_case("cpp")
                || e.eq_ignore_ascii_case("cc")
        });
        if is_source && !clean.starts_with('-') {
            // Shorten absolute build dir prefixes if present (prefer ext/..., Zend/..., main/..., sapi/...).
            for marker in ["ext/", "Zend/", "main/", "sapi/", "TSRM/"] {
                if let Some(idx) = clean.find(marker) {
                    return Some(clean[idx..].to_owned());
                }
            }
            return Some(
                Path::new(clean)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(clean)
                    .to_owned(),
            );
        }
    }
    None
}

/// Parse generated PHP `Makefile` object lists to estimate total compilation units for a
/// determinate progress bar during `make`.
pub fn estimate_make_targets(src_dir: &Path) -> Option<u64> {
    let makefile = src_dir.join("Makefile");
    let raw = fs::read_to_string(makefile).ok()?;
    let mut joined_lines = Vec::new();
    let mut current = String::new();

    for line in raw.lines() {
        if let Some(stripped) = line.strip_suffix('\\') {
            current.push_str(stripped);
            current.push(' ');
        } else {
            current.push_str(line);
            joined_lines.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        joined_lines.push(current);
    }

    let mut total = 0u64;
    for line in joined_lines {
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let key = lhs.trim();
        let tracked = matches!(
            key,
            "PHP_GLOBAL_OBJS"
                | "PHP_CLI_OBJS"
                | "PHP_FPM_OBJS"
                | "PHP_SAPI_OBJS"
                | "PHP_EXTRA_OBJS"
        ) || key.starts_with("shared_objects_");
        if !tracked {
            continue;
        }
        let count = rhs
            .split_whitespace()
            .filter(|tok| {
                Path::new(tok)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("lo") || e.eq_ignore_ascii_case("o"))
            })
            .count() as u64;
        total += count;
    }

    (total > 0).then_some(total)
}

fn truncate_msg(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Suggest the closest candidate within Levenshtein edit distance 2.
pub fn suggest_closest<'a>(needle: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let target = needle.to_ascii_lowercase();
    let mut best: Option<(&'a str, usize)> = None;
    for &cand in candidates {
        let dist = levenshtein(&target, &cand.to_ascii_lowercase());
        if dist > 0 && dist <= 2 && best.is_none_or(|(_, bd)| dist < bd) {
            best = Some((cand, dist));
        }
    }
    best.map(|(c, _)| c)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn extracts_compile_units_and_configure_status() {
        let libtool_line = "/bin/sh libtool --mode=compile cc -O2 -Iinclude -c /tmp/build/php-8.4.5/ext/mbstring/mbstring.c -o ext/mbstring/mbstring.lo";
        assert_eq!(
            extract_compile_unit(libtool_line).as_deref(),
            Some("ext/mbstring/mbstring.c")
        );
        assert_eq!(extract_compile_unit("warning: unused variable"), None);
        assert_eq!(
            extract_configure_status("checking for openssl >= 1.0.2... yes").as_deref(),
            Some("checking for openssl >= 1.0.2")
        );
        assert_eq!(
            extract_install_status("Installing PHP CLI binary: /opt/php/bin/").as_deref(),
            Some("Installing PHP CLI binary: /opt/php/bin/")
        );
        let link_line = "/bin/sh libtool --mode=link cc -o sapi/cli/php main/main.lo";
        assert_eq!(
            extract_compile_unit(link_line).as_deref(),
            Some("linking php")
        );
    }

    #[test]
    fn estimates_make_targets_with_continuations() {
        let tmp = TempDir::new().unwrap();
        let makefile = r"
PHP_GLOBAL_OBJS = Zend/zend_alloc.lo \
    main/main.lo \
    ext/json/json.lo
PHP_CLI_OBJS = sapi/cli/php_cli.lo sapi/cli/php_http_parser.lo
shared_objects_redis = redis.lo redis_cluster.lo
OTHER_VAR = ignore_me.lo
";
        fs::write(tmp.path().join("Makefile"), makefile).unwrap();
        assert_eq!(estimate_make_targets(tmp.path()), Some(7));
    }

    #[test]
    fn suggests_closest_variant_name() {
        let cands = &["intl", "mbstring", "openssl", "pgsql", "sqlite"];
        assert_eq!(suggest_closest("intll", cands), Some("intl"));
        assert_eq!(suggest_closest("opnssl", cands), Some("openssl"));
        assert_eq!(suggest_closest("completelydifferent", cands), None);
    }

    #[test]
    fn run_command_with_progress_streams_both_pipes_and_reports_errors() {
        let tmp = TempDir::new().unwrap();
        let log_path = tmp.path().join("build.log");

        let mut ok_cmd = Command::new("sh");
        ok_cmd.args([
            "-c",
            "echo 'checking for gcc... yes'; echo 'stderr line' >&2",
        ]);
        run_command_with_progress(
            &mut ok_cmd,
            &BTreeMap::new(),
            &log_path,
            false,
            "Test ok",
            ProgressMode::Configure,
        )
        .unwrap();
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("checking for gcc... yes"));
        assert!(log.contains("stderr line"));

        let mut fail_cmd = Command::new("sh");
        fail_cmd.args(["-c", "echo 'configure: error: missing libxml2' >&2; exit 2"]);
        let err = run_command_with_progress(
            &mut fail_cmd,
            &BTreeMap::new(),
            &log_path,
            false,
            "Test fail",
            ProgressMode::Configure,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Test fail"));
    }
}
