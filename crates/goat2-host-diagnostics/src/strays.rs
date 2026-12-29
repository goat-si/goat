//! Stray host process detection and safe cleanup.
//!
//! Identifies orphaned or detached server processes owned by the current user — whether reparented
//! to PID 1, a user-session/container subreaper (such as `systemd --user`), a dead/missing parent,
//! or a lingering non-GOAT parent — whose home directory is either deleted or an aged temporary
//! directory. Active GOAT host/desktop process trees (`self`, ancestors, descendants, and children
//! of active GOAT parents) and unrelated processes are strictly protected. Raw command lines are
//! parsed in memory only and never serialized, returned in diagnostic payloads, or written to logs.

use std::fs;

mod args;
mod classify;
mod monitor;
mod ps;
mod types;

use args::{extract_last_dir_flag, next_ws_token_range};
pub use classify::{orphaned_server, orphaned_server_in_table, stray_reason};
pub use monitor::StrayProcessMonitor;
#[cfg(unix)]
pub(crate) use ps::run_ps;
pub use ps::{ProcessInspector, SystemProcessInspector, parse_ps_rows};
pub(crate) use ps::{parse_lstart_then_rest, split_ws_token};
pub use types::{
    ProcessRow, StrayCleanupEntry, StrayCleanupOutcome, StrayCleanupResult, StrayProcess,
    StrayReason, StrayScanReport,
};

/// A temporary-home server younger than this may still belong to a test run in progress.
pub const STRAY_TEMPORARY_HOME_MIN_AGE_MS: u64 = 60 * 60 * 1000;

/// Extract the absolute data/base directory from a `goat` / `goat2-host` `serve` command line.
///
/// Paths may contain spaces; unquoted values stop at the next option-shaped flag (`-<char>`,
/// `--<flag>`, or `--`), and balanced quoted values are parsed directly. Relative paths and
/// wrapper commands (such as `ssh goat serve ...`) are strictly rejected.
pub fn serve_base_dir(command: &str) -> Option<String> {
    let args_after_serve = split_serve_args(command)?;
    let dir = extract_last_dir_flag(args_after_serve)?;
    if !is_absolute_dir_str(&dir) {
        return None;
    }
    Some(dir)
}

fn is_absolute_dir_str(path: &str) -> bool {
    if path.is_empty() || path.contains('\0') {
        return false;
    }
    if path.starts_with('/') || path.starts_with("\\\\") {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn strip_balanced_outer_quotes(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    match bytes.first().copied() {
        Some(q @ (b'"' | b'\'')) => {
            if bytes.len() >= 2 && bytes.last() == Some(&q) {
                let inner = &s[1..s.len() - 1];
                if !inner.contains(q as char) {
                    Some(inner)
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => {
            if s.contains('"') || s.contains('\'') {
                None
            } else {
                Some(s)
            }
        }
    }
}

fn executable_stem(token: &str) -> String {
    let base = token
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    base.strip_suffix(".exe").unwrap_or(&base).to_owned()
}

fn is_host_binary_stem(stem: &str) -> bool {
    matches!(stem, "goat" | "goat2" | "goat2-host")
}

fn contains_shell_meta_or_at(s: &str) -> bool {
    s.bytes()
        .any(|b| matches!(b, b';' | b'|' | b'&' | b'$' | b'`' | b'\n' | b'\r' | b'@'))
}

fn has_dot_or_dotdot_component(path: &str) -> bool {
    path.split(['/', '\\']).any(|seg| seg == "." || seg == "..")
}

/// A later word that starts an option or another path, or holds `=` or `:`, is an argument and no
/// part of a path with spaces.
fn is_argument_like(tok: &str) -> bool {
    tok.starts_with('-')
        || tok.starts_with('/')
        || tok.starts_with('\\')
        || tok.contains('=')
        || tok.contains(':')
}

fn is_known_wrapper_stem(stem: &str) -> bool {
    matches!(
        stem,
        "ssh"
            | "sudo"
            | "su"
            | "env"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "dash"
            | "ash"
            | "ksh"
            | "csh"
            | "tcsh"
            | "tmux"
            | "screen"
            | "watch"
            | "timeout"
            | "nohup"
            | "nice"
            | "ionice"
            | "chrt"
            | "taskset"
            | "setsid"
            | "strace"
            | "ltrace"
            | "gdb"
            | "lldb"
            | "valgrind"
            | "docker"
            | "podman"
            | "kubectl"
            | "grep"
            | "rg"
            | "awk"
            | "sed"
            | "python"
            | "python3"
            | "perl"
            | "ruby"
            | "vim"
            | "nvim"
            | "nano"
            | "less"
            | "cat"
            | "tail"
            | "head"
            | "echo"
            | "printf"
            | "xargs"
            | "find"
    )
}

/// Splits `command` at the `serve` subcommand and validates that the prefix before `serve` is a
/// verified GOAT host entrypoint (single host binary, JS runtime invoking a GOAT script, or a
/// verified absolute path with spaces to a host binary).
fn split_serve_args(command: &str) -> Option<&str> {
    let mut pos = 0;
    let mut serve_range = None;
    while let Some((start, end)) = next_ws_token_range(command, pos) {
        if &command[start..end] == "serve" {
            serve_range = Some((start, end));
            break;
        }
        pos = end;
    }
    let (serve_start, serve_end) = serve_range?;
    let prefix = command[..serve_start].trim();
    if prefix.is_empty() || !is_valid_host_entrypoint(prefix) {
        return None;
    }
    Some(command[serve_end..].trim_start())
}

fn is_valid_host_entrypoint(prefix: &str) -> bool {
    // Case A: Single-token binary (optionally balanced-quoted), e.g. `goat`, `/opt/bin/goat2-host`.
    if let Some(unquoted) = strip_balanced_outer_quotes(prefix) {
        let mut iter = unquoted.split_whitespace();
        if let Some(first) = iter.next()
            && iter.next().is_none()
        {
            return is_host_binary_stem(&executable_stem(first));
        }
    }

    // Case B: JS runtime (`node`, `bun`, `deno`, `electron`) invoking a GOAT server script.
    if let Some((first_start, first_end)) = next_ws_token_range(prefix, 0) {
        let first_raw = &prefix[first_start..first_end];
        let rest_after_first = prefix[first_end..].trim_start();
        if !rest_after_first.is_empty()
            && let Some(first_exe) = strip_balanced_outer_quotes(first_raw)
            && matches!(
                executable_stem(first_exe).as_str(),
                "node" | "bun" | "deno" | "electron"
            )
        {
            return is_valid_js_runtime_invocation(rest_after_first);
        }
    }

    // Case C: Multi-token absolute executable path with spaces (e.g.
    // `/Applications/GOAT Desktop/goat2-host` or `"/Applications/GOAT Desktop/goat2-host"`).
    let Some(candidate_exe) = strip_balanced_outer_quotes(prefix) else {
        return false;
    };
    if !is_absolute_dir_str(candidate_exe)
        || contains_shell_meta_or_at(candidate_exe)
        || has_dot_or_dotdot_component(candidate_exe)
    {
        return false;
    }
    let exe_tokens: Vec<&str> = candidate_exe.split_whitespace().collect();
    if exe_tokens.len() < 2
        || exe_tokens
            .iter()
            .any(|tok| has_dot_or_dotdot_component(tok))
    {
        return false;
    }
    if exe_tokens[1..].iter().any(|tok| is_argument_like(tok)) {
        return false;
    }
    let Some(last_tok) = exe_tokens.last() else {
        return false;
    };
    if !(last_tok.contains('/') || last_tok.contains('\\')) {
        return false;
    }
    if !is_host_binary_stem(&executable_stem(last_tok)) {
        return false;
    }
    let first_tok = exe_tokens[0];
    if is_known_wrapper_stem(&executable_stem(first_tok)) {
        return false;
    }
    if fs::metadata(first_tok).is_ok_and(|m| m.is_file()) {
        return false;
    }
    true
}

fn is_valid_js_runtime_invocation(rest: &str) -> bool {
    let mut pos = 0;
    let script_start = loop {
        let Some((start, end)) = next_ws_token_range(rest, pos) else {
            return false;
        };
        let tok = &rest[start..end];
        if tok == "--" {
            return false;
        }
        if tok.starts_with('-') {
            if is_disallowed_js_eval_flag(tok) {
                return false;
            }
            pos = end;
            if is_value_taking_js_runtime_flag(tok) {
                let Some((_, val_end)) = next_ws_token_range(rest, pos) else {
                    return false;
                };
                pos = val_end;
            }
            continue;
        }
        // Reject non-script runtime subcommands before checking script path.
        if matches!(
            tok.to_ascii_lowercase().as_str(),
            "eval" | "repl" | "run" | "test" | "install" | "add" | "exec" | "x"
        ) {
            return false;
        }
        break start;
    };

    let script_raw = rest[script_start..].trim();
    let Some(script_path) = strip_balanced_outer_quotes(script_raw) else {
        return false;
    };
    if script_path.is_empty() || contains_shell_meta_or_at(script_path) {
        return false;
    }
    let script_tokens: Vec<&str> = script_path.split_whitespace().collect();
    if script_tokens.is_empty() {
        return false;
    }
    if script_tokens.len() > 1 {
        if !is_absolute_dir_str(script_path)
            || has_dot_or_dotdot_component(script_path)
            || script_tokens
                .iter()
                .any(|tok| has_dot_or_dotdot_component(tok))
        {
            return false;
        }
        if fs::metadata(script_tokens[0]).is_ok_and(|m| m.is_file()) {
            return false;
        }
        if script_tokens[1..].iter().any(|tok| is_argument_like(tok)) {
            return false;
        }
        // If an earlier token already looks like a completed JS/TS script filename, subsequent
        // tokens before `serve` are script arguments rather than spaces inside the script path.
        for tok in &script_tokens[..script_tokens.len() - 1] {
            let lower = tok.to_ascii_lowercase();
            if lower.ends_with(".js")
                || lower.ends_with(".cjs")
                || lower.ends_with(".mjs")
                || lower.ends_with(".ts")
                || lower.ends_with(".mts")
                || lower.ends_with(".cts")
            {
                return false;
            }
        }
    }

    script_path.split(['/', '\\']).any(|seg| {
        let seg_lower = seg.to_ascii_lowercase();
        matches!(seg_lower.as_str(), "goat" | "goat2" | "goat2-host")
            || seg_lower.starts_with("goat-")
            || seg_lower.starts_with("goat2-")
    })
}

fn is_disallowed_js_eval_flag(tok: &str) -> bool {
    if matches!(tok, "-e" | "--eval" | "-p" | "--print" | "-c" | "--check")
        || tok.starts_with("--eval=")
        || tok.starts_with("--print=")
    {
        return true;
    }
    if let Some(short) = tok.strip_prefix('-')
        && !short.starts_with('-')
        && let Some(&first) = short.as_bytes().first()
    {
        if matches!(first, b'e' | b'p' | b'c') {
            return true;
        }
        if short.bytes().all(|b| b.is_ascii_alphabetic())
            && short.bytes().any(|b| matches!(b, b'e' | b'p' | b'c'))
        {
            return true;
        }
    }
    false
}

fn is_value_taking_js_runtime_flag(tok: &str) -> bool {
    matches!(
        tok,
        "-r" | "-C"
            | "--require"
            | "--import"
            | "--loader"
            | "--experimental-loader"
            | "--conditions"
            | "--env-file"
            | "--max-old-space-size"
            | "--inspect"
            | "--inspect-brk"
            | "--title"
            | "--redirect-warnings"
            | "--heapsnapshot-signal"
            | "--diagnostic-dir"
            | "--cpu-prof-dir"
            | "--heap-prof-dir"
    )
}

#[cfg(test)]
mod parser_security_tests;
#[cfg(all(test, unix))]
mod unit_tests;
