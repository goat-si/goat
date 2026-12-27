//! Stray host process detection and safe cleanup.
//!
//! Identifies orphaned or detached server processes owned by the current user — whether reparented
//! to PID 1, a user-session/container subreaper (such as `systemd --user`), a dead/missing parent,
//! or a lingering non-GOAT parent — whose home directory is either deleted or an aged temporary
//! directory. Active GOAT host/desktop process trees (`self`, ancestors, descendants, and children
//! of active GOAT parents) and unrelated processes are strictly protected. Raw command lines are
//! parsed in memory only and never serialized, returned in diagnostic payloads, or written to logs.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::diagnostics::host_log::{HostLogLevel, HostLogWriter};
use crate::util::now_rfc3339;

/// A temporary-home server younger than this may still belong to a test run in progress.
pub const STRAY_TEMPORARY_HOME_MIN_AGE_MS: u64 = 60 * 60 * 1000;

const DEFAULT_TERM_GRACE: Duration = Duration::from_secs(3);
const DEFAULT_TERM_POLL: Duration = Duration::from_millis(100);
#[cfg(unix)]
const MAX_PS_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
#[cfg(unix)]
const PS_TIMEOUT: Duration = Duration::from_secs(5);

/// Classification for why an orphaned server process is considered stray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrayReason {
    HomeDeleted,
    TemporaryHome,
}

impl StrayReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HomeDeleted => "home_deleted",
            Self::TemporaryHome => "temporary_home",
        }
    }
}

/// Internal process-table row parsed from `ps`.
///
/// Intentionally does not implement `Serialize`, and its `Debug` representation masks `command`
/// so raw process arguments can never leak into logs or wire payloads.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessRow {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub started_at_ms: i64,
    pub command: String,
}

impl fmt::Debug for ProcessRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessRow")
            .field("pid", &self.pid)
            .field("ppid", &self.ppid)
            .field("uid", &self.uid)
            .field("started_at_ms", &self.started_at_ms)
            .field("command", &"<redacted>")
            .finish()
    }
}

/// Sanitized descriptor of one detected stray server process (never contains raw argv).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayProcess {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub started_at: String,
    pub started_at_ms: i64,
    pub base_dir: String,
    pub age_ms: u64,
    pub reason: StrayReason,
}

/// Result of a stray process scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayScanReport {
    pub scanned_at: String,
    pub supported: bool,
    pub self_pid: u32,
    pub strays: Vec<StrayProcess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Per-process outcome of a stray cleanup attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrayCleanupOutcome {
    StoppedTerm,
    StoppedKill,
    AlreadyExited,
    DryRun,
    SkippedIdentityChanged,
    SkippedProtected,
    Failed,
}

impl StrayCleanupOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StoppedTerm => "stopped_term",
            Self::StoppedKill => "stopped_kill",
            Self::AlreadyExited => "already_exited",
            Self::DryRun => "dry_run",
            Self::SkippedIdentityChanged => "skipped_identity_changed",
            Self::SkippedProtected => "skipped_protected",
            Self::Failed => "failed",
        }
    }
}

/// Per-process record in a [`StrayCleanupResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayCleanupEntry {
    pub pid: u32,
    pub base_dir: String,
    pub reason: StrayReason,
    pub outcome: StrayCleanupOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Aggregate result of a stray cleanup run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrayCleanupResult {
    pub cleaned_at: String,
    pub dry_run: bool,
    pub attempted: usize,
    pub stopped: usize,
    pub skipped: usize,
    pub failed: usize,
    pub entries: Vec<StrayCleanupEntry>,
}

/// Parse lines from `LC_ALL=C TZ=UTC ps -axww -o pid=,ppid=,uid=,lstart=,command=`.
pub fn parse_ps_rows(stdout: &str) -> Vec<ProcessRow> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        if let Some(row) = parse_ps_line(line) {
            rows.push(row);
        }
    }
    rows
}

fn parse_ps_line(line: &str) -> Option<ProcessRow> {
    let mut rest = line.trim_start();
    if rest.is_empty() {
        return None;
    }

    let (pid_tok, after) = split_ws_token(rest)?;
    let pid: u32 = pid_tok.parse().ok()?;
    rest = after.trim_start();

    let (ppid_tok, after) = split_ws_token(rest)?;
    let ppid: u32 = ppid_tok.parse().ok()?;
    rest = after.trim_start();

    let (uid_tok, after) = split_ws_token(rest)?;
    let uid: u32 = uid_tok.parse().ok()?;
    rest = after.trim_start();

    let (started_at_ms, command) = parse_lstart_then_rest(rest)?;

    Some(ProcessRow {
        pid,
        ppid,
        uid,
        started_at_ms,
        command: command.to_owned(),
    })
}

/// Parses `lstart` at the start of `rest` and returns its epoch milliseconds with the text after
/// it. In `LC_ALL=C` it has 5 whitespace-separated fields, `Weekday Month Day HH:MM:SS Year`
/// (`Sun Oct 19 08:20:11 2026` or `Tue Oct  7 09:01:02 2026`), read in `TZ=UTC`. The rest (the
/// command) must follow at least one space after the year.
pub(crate) fn parse_lstart_then_rest(rest: &str) -> Option<(i64, &str)> {
    let (wday_tok, after) = split_ws_token(rest)?;
    if !is_ascii_weekday(wday_tok) {
        return None;
    }
    let rest = after.trim_start();

    let (mon_tok, after) = split_ws_token(rest)?;
    let month = parse_month(mon_tok)?;
    let rest = after.trim_start();

    let (day_tok, after) = split_ws_token(rest)?;
    let day: u32 = day_tok.parse().ok()?;
    let rest = after.trim_start();

    let (time_tok, after) = split_ws_token(rest)?;
    let time = NaiveTime::parse_from_str(time_tok, "%H:%M:%S").ok()?;
    let rest = after.trim_start();

    let (year_tok, after) = split_ws_token(rest)?;
    if year_tok.len() != 4 {
        return None;
    }
    let year: i32 = year_tok.parse().ok()?;

    let command = after.trim_start();
    if after.len() == command.len() {
        return None;
    }

    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    Some((date.and_time(time).and_utc().timestamp_millis(), command))
}

pub(crate) fn split_ws_token(input: &str) -> Option<(&str, &str)> {
    let end = input
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(input.len());
    if end == 0 {
        return None;
    }
    Some((&input[..end], &input[end..]))
}

fn is_ascii_weekday(tok: &str) -> bool {
    matches!(tok, "Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun")
}

fn parse_month(tok: &str) -> Option<u32> {
    match tok {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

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

fn next_ws_token_range(s: &str, from: usize) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut start = from;
    while start < bytes.len() && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    if start >= bytes.len() {
        return None;
    }
    let mut end = start;
    while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
        end += 1;
    }
    Some((start, end))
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
    for tok in &exe_tokens[1..] {
        if tok.starts_with('-')
            || tok.starts_with('/')
            || tok.starts_with('\\')
            || tok.contains('=')
            || tok.contains(':')
        {
            return false;
        }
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
        for tok in &script_tokens[1..] {
            if tok.starts_with('-')
                || tok.starts_with('/')
                || tok.starts_with('\\')
                || tok.contains('=')
                || tok.contains(':')
            {
                return false;
            }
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

fn is_option_token(tok: &str) -> bool {
    if tok == "--" {
        return true;
    }
    let head = tok.split_once('=').map_or(tok, |(k, _)| k);
    if head.contains('/') || head.contains('\\') {
        return false;
    }
    if let Some(long) = head.strip_prefix("--") {
        return !long.is_empty()
            && long.as_bytes()[0].is_ascii_alphanumeric()
            && long
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    if let Some(short) = head.strip_prefix('-') {
        return !short.is_empty()
            && short
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'?');
    }
    false
}

fn find_next_option(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            let ws_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let tok_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if is_option_token(&tail[tok_start..i]) {
                return Some(ws_start);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn parse_flag_value(args: &str, val_start: usize) -> (Option<String>, usize) {
    let bytes = args.as_bytes();
    if val_start >= bytes.len() || bytes[val_start].is_ascii_whitespace() {
        return (None, val_start);
    }
    let tail = &args[val_start..];
    // Parse balanced quoted values BEFORE calling `find_next_option` so paths such as
    // `"/tmp/my -p home"` are never truncated inside quotes.
    if let Some(q @ (b'"' | b'\'')) = tail.as_bytes().first().copied() {
        if let Some(rel_close) = tail[1..].find(q as char) {
            let close_idx = 1 + rel_close;
            let after_close = close_idx + 1;
            if after_close == tail.len() || tail.as_bytes()[after_close].is_ascii_whitespace() {
                let inner = &tail[1..close_idx];
                let val = (!inner.is_empty()).then(|| inner.to_owned());
                return (val, val_start + after_close);
            }
        }
        return (None, args.len());
    }

    // Unquoted value: refuse missing value followed immediately by another option token.
    let first_end = tail
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(tail.len());
    if is_option_token(&tail[..first_end]) {
        return (None, val_start);
    }

    let end = find_next_option(tail).unwrap_or(tail.len());
    let value = tail[..end].trim();
    if value.is_empty() {
        (None, val_start + end)
    } else {
        (Some(value.to_owned()), val_start + end)
    }
}

/// Scans `args_after_serve` left-to-right before standalone `--`, applying last-flag-wins across
/// `--base-dir` and `--data-dir` (matching `goat2-host` / `goat2` CLI parsing).
fn extract_last_dir_flag(args_after_serve: &str) -> Option<String> {
    let mut pos = 0;
    let mut last_dir: Option<Option<String>> = None;

    while let Some((tok_start, tok_end)) = next_ws_token_range(args_after_serve, pos) {
        let tok = &args_after_serve[tok_start..tok_end];
        if tok == "--" {
            break;
        }
        if tok == "--data-dir" || tok == "--base-dir" {
            let bytes = args_after_serve.as_bytes();
            let mut val_start = tok_end;
            while val_start < bytes.len() && bytes[val_start].is_ascii_whitespace() {
                val_start += 1;
            }
            let (val, next_pos) = parse_flag_value(args_after_serve, val_start);
            last_dir = Some(val);
            pos = next_pos;
            continue;
        }
        if let Some(flag_len) = if tok.starts_with("--data-dir=") {
            Some("--data-dir=".len())
        } else if tok.starts_with("--base-dir=") {
            Some("--base-dir=".len())
        } else {
            None
        } {
            let val_start = tok_start + flag_len;
            let (val, next_pos) = parse_flag_value(args_after_serve, val_start);
            last_dir = Some(val);
            pos = next_pos.max(tok_end);
            continue;
        }

        // Skip balanced quoted argument strings on unrelated flags (both standalone `"..."` and
        // `--flag="..."`) so interior text like `--label="--data-dir /fake"` cannot be mistaken
        // for a real `--data-dir` flag.
        let quote_start_rel = match tok.as_bytes().first().copied() {
            Some(b'"' | b'\'') => Some(0),
            _ => tok.find('=').and_then(|eq| {
                matches!(tok.as_bytes().get(eq + 1), Some(b'"' | b'\'')).then_some(eq + 1)
            }),
        };
        if let Some(q_rel) = quote_start_rel {
            let q = tok.as_bytes()[q_rel] as char;
            let open_abs = tok_start + q_rel;
            let rest = &args_after_serve[open_abs + 1..];
            if let Some(rel_close) = rest.find(q) {
                pos = (open_abs + 1 + rel_close + 1).max(tok_end);
                continue;
            }
        }
        pos = tok_end;
    }

    last_dir.flatten()
}

/// Determine whether a process row is an orphaned server owned by `self_uid` (not `self_pid`,
/// reparented to PID 1, and serving a different data dir than `self_data_dir`).
pub fn orphaned_server(
    row: &ProcessRow,
    self_pid: u32,
    self_uid: u32,
    self_data_dir: &Path,
) -> Option<String> {
    if row.pid == self_pid || row.uid != self_uid || row.ppid != 1 {
        return None;
    }
    let base_dir = serve_base_dir(&row.command)?;
    if paths_match(&base_dir, self_data_dir) {
        return None;
    }
    Some(base_dir)
}

/// Process-table-aware variant of [`orphaned_server`] that also detects detached/orphaned servers
/// whose parent is not PID 1 (e.g., `systemd --user`, `tini`, `dumb-init`, `supervisord`, or a
/// parent PID missing from the process table) while strictly protecting processes whose launcher is
/// still alive, `self_pid`, its ancestors and descendants, other users' processes, and unrelated
/// processes.
pub fn orphaned_server_in_table(
    row: &ProcessRow,
    rows: &[ProcessRow],
    self_pid: u32,
    self_uid: u32,
    self_data_dir: &Path,
) -> Option<String> {
    let by_pid = index_by_pid(rows);
    let self_ancestors = collect_ancestors(self_pid, &by_pid);
    let self_descendants = collect_descendants(self_pid, rows);
    classify_candidate_in_table(
        row,
        &by_pid,
        &self_ancestors,
        &self_descendants,
        self_pid,
        self_uid,
        self_data_dir,
    )
}

fn index_by_pid(rows: &[ProcessRow]) -> HashMap<u32, &ProcessRow> {
    let mut map = HashMap::with_capacity(rows.len());
    for row in rows {
        map.insert(row.pid, row);
    }
    map
}

fn collect_ancestors(start_pid: u32, by_pid: &HashMap<u32, &ProcessRow>) -> HashSet<u32> {
    let mut ancestors = HashSet::new();
    let mut current = start_pid;
    for _ in 0..=by_pid.len() {
        let Some(row) = by_pid.get(&current) else {
            break;
        };
        if row.ppid == 0 || row.ppid == current || !ancestors.insert(row.ppid) {
            break;
        }
        current = row.ppid;
    }
    ancestors
}

fn collect_descendants(root_pid: u32, rows: &[ProcessRow]) -> HashSet<u32> {
    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::new();
    for row in rows {
        if row.pid != row.ppid {
            children_by_ppid.entry(row.ppid).or_default().push(row.pid);
        }
    }
    let mut descendants = HashSet::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if let Some(children) = children_by_ppid.get(&pid) {
            for &child in children {
                if descendants.insert(child) {
                    stack.push(child);
                }
            }
        }
    }
    descendants
}

fn command_executable_basename(command: &str) -> Option<String> {
    let first = command.split_whitespace().next()?;
    let trimmed = first.trim_matches(|c| c == '"' || c == '\'');
    let base = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .trim_start_matches('-')
        .to_ascii_lowercase();
    (!base.is_empty()).then_some(base)
}

fn is_subreaper_process(command: &str) -> bool {
    let Some(base) = command_executable_basename(command) else {
        return false;
    };
    match base.as_str() {
        "systemd" => {
            command.split_whitespace().any(|tok| tok == "--user")
                || command.starts_with("/lib/systemd/systemd")
                || command.starts_with("/usr/lib/systemd/systemd")
        }
        "init" | "upstart" | "tini" | "dumb-init" | "docker-init" | "catatonit" | "launchd"
        | "s6-svscan" | "s6-supervise" | "supervisord" => true,
        _ => false,
    }
}

fn classify_candidate_in_table(
    row: &ProcessRow,
    by_pid: &HashMap<u32, &ProcessRow>,
    self_ancestors: &HashSet<u32>,
    self_descendants: &HashSet<u32>,
    self_pid: u32,
    self_uid: u32,
    self_data_dir: &Path,
) -> Option<String> {
    if row.pid == self_pid
        || row.uid != self_uid
        || self_ancestors.contains(&row.pid)
        || self_descendants.contains(&row.pid)
    {
        return None;
    }
    let base_dir = serve_base_dir(&row.command)?;
    if paths_match(&base_dir, self_data_dir) {
        return None;
    }

    // Only orphaned processes qualify: reparented to init (PID 1/0), missing parent in the process
    // table, or reparented to a known user-session / container subreaper (e.g. `systemd --user`).
    // Any server whose launcher is still alive (shell, tmux, test harness, desktop app) is never
    // classified as a stray.
    let detached = if row.ppid == 1 || row.ppid == 0 {
        true
    } else {
        match by_pid.get(&row.ppid) {
            None => true,
            Some(parent) => is_subreaper_process(&parent.command),
        }
    };
    if !detached {
        return None;
    }

    Some(base_dir)
}

fn paths_match(candidate: &str, self_dir: &Path) -> bool {
    let cand_norm = normalize_path_str(candidate);
    let self_norm = normalize_path_str(&self_dir.to_string_lossy());
    if cand_norm == self_norm {
        return true;
    }
    if let (Ok(c_real), Ok(s_real)) = (fs::canonicalize(candidate), fs::canonicalize(self_dir))
        && c_real == s_real
    {
        return true;
    }
    false
}

fn normalize_path_str(raw: &str) -> String {
    let mut out = raw.to_owned();
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// Classify whether an orphaned server is stray based on its home directory and age.
pub fn stray_reason(home_exists: bool, home_is_temp: bool, age_ms: u64) -> Option<StrayReason> {
    if !home_exists {
        return Some(StrayReason::HomeDeleted);
    }
    if home_is_temp && age_ms >= STRAY_TEMPORARY_HOME_MIN_AGE_MS {
        return Some(StrayReason::TemporaryHome);
    }
    None
}

/// Abstraction over OS process listing and signaling for unit testing.
pub trait ProcessInspector: Send + Sync {
    fn supported(&self) -> bool;
    fn self_uid(&self) -> Option<u32>;
    fn list_processes(&self) -> Result<Vec<ProcessRow>, String>;
    fn send_term(&self, pid: u32) -> Result<(), String>;
    fn send_kill(&self, pid: u32) -> Result<(), String>;
    fn is_alive(&self, pid: u32) -> bool;
}

/// Default OS-backed process inspector (Unix `ps` + `libc::kill`; unsupported on Windows).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemProcessInspector;

/// Output of one bounded `ps` run. The text holds raw process command lines when the format asks
/// for them: parse it in memory and never log, serialize or return it.
#[cfg(unix)]
pub(crate) struct PsOutput {
    pub(crate) stdout: String,
    /// True when the output hit [MAX_PS_OUTPUT_BYTES] and its end was dropped.
    pub(crate) truncated: bool,
}

/// Runs `LC_ALL=C TZ=UTC ps -axww -o <format>` with a [PS_TIMEOUT] deadline, keeping at most
/// [MAX_PS_OUTPUT_BYTES] of its output. Errors are fixed text plus an I/O error or exit status, never
/// any of the output.
#[cfg(unix)]
pub(crate) fn run_ps(format: &str) -> Result<PsOutput, String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut ps = goat2_host_kit::fenced_start::system_command("ps").map_err(|e| {
        goat2_host_kit::fenced_start::log_refusal("ps", &e);
        format!("failed to spawn ps: {e}")
    })?;
    // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard): the stdout pipe is made
    // there, so no guarded spawn on another thread inherits it (an unguarded one still can until
    // every site uses the lock). Only the spawn holds the lock.
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| {
        ps.args(["-axww", "-o", format])
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    })
    .map_err(|e| format!("failed to spawn ps: {e}"))?;

    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "ps stdout pipe unavailable".to_owned())?;

    let reader_handle = std::thread::spawn(move || -> Result<(Vec<u8>, bool), String> {
        let mut buf = Vec::new();
        let mut truncated = false;
        let mut chunk = [0u8; 8192];
        loop {
            match stdout_pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_PS_OUTPUT_BYTES.saturating_sub(buf.len());
                    if n > remaining {
                        truncated = true;
                    }
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(e) => return Err(format!("failed reading ps output: {e}")),
            }
        }
        Ok((buf, truncated))
    });

    let deadline = Instant::now() + PS_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader_handle.join();
                    return Err("ps timed out".to_owned());
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader_handle.join();
                return Err(format!("failed waiting for ps: {e}"));
            }
        }
    };

    let (raw_bytes, truncated) = reader_handle
        .join()
        .map_err(|_| "ps output reader panicked".to_owned())??;

    if !status.success() {
        return Err(format!("ps exited with status {status}"));
    }

    Ok(PsOutput {
        stdout: String::from_utf8_lossy(&raw_bytes).into_owned(),
        truncated,
    })
}

/// Parse a bounded `ps` run into [`ProcessRow`] entries, failing closed when the output hit
/// [`MAX_PS_OUTPUT_BYTES`].
///
/// A truncated process table may omit a live launcher/parent PID, which would cause
/// [`classify_candidate_in_table`] to treat a live child as detached and risk signaling it.
#[cfg(unix)]
pub(crate) fn parse_ps_output(output: &PsOutput) -> Result<Vec<ProcessRow>, String> {
    if output.truncated {
        return Err("ps output exceeded 8 MiB limit; refusing partial stray scan".to_owned());
    }
    Ok(parse_ps_rows(&output.stdout))
}

impl ProcessInspector for SystemProcessInspector {
    fn supported(&self) -> bool {
        cfg!(unix)
    }

    fn self_uid(&self) -> Option<u32> {
        #[cfg(unix)]
        {
            // SAFETY: geteuid has no preconditions and always succeeds.
            Some(unsafe { libc::geteuid() })
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
        #[cfg(unix)]
        {
            let output = run_ps("pid=,ppid=,uid=,lstart=,command=")?;
            parse_ps_output(&output)
        }
        #[cfg(not(unix))]
        {
            Ok(Vec::new())
        }
    }

    fn send_term(&self, pid: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            send_unix_signal(pid, libc::SIGTERM, "SIGTERM")
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Err("stray process signaling is unsupported on this platform".to_owned())
        }
    }

    fn send_kill(&self, pid: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            send_unix_signal(pid, libc::SIGKILL, "SIGKILL")
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Err("stray process signaling is unsupported on this platform".to_owned())
        }
    }

    fn is_alive(&self, pid: u32) -> bool {
        #[cfg(unix)]
        {
            if pid == 0 || pid > i32::MAX as u32 {
                return false;
            }
            // SAFETY: signal 0 only checks existence/permissions for positive pid.
            let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
            if rc == 0 {
                return true;
            }
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            false
        }
    }
}

#[cfg(unix)]
fn send_unix_signal(pid: u32, sig: libc::c_int, sig_name: &str) -> Result<(), String> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(format!("refusing to send {sig_name} to invalid pid {pid}"));
    }
    // SAFETY: pid is strictly positive and fits in libc::pid_t.
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    Err(format!("could not send {sig_name} to pid {pid}: {err}"))
}

type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

struct Inner {
    data_dir: PathBuf,
    self_pid: u32,
    inspector: Arc<dyn ProcessInspector>,
    term_grace: Duration,
    poll_interval: Duration,
    now_ms: ClockFn,
    temp_roots_override: Option<Vec<PathBuf>>,
    op_lock: Mutex<()>,
    latest: Mutex<Option<StrayScanReport>>,
}

/// Scans for and safely terminates orphaned stray host processes.
#[derive(Clone)]
pub struct StrayProcessMonitor {
    inner: Arc<Inner>,
}

impl StrayProcessMonitor {
    /// Create a monitor using the default OS process inspector.
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_inspector(
            data_dir,
            Arc::new(SystemProcessInspector),
            std::process::id(),
            DEFAULT_TERM_GRACE,
            DEFAULT_TERM_POLL,
        )
    }

    /// Create a monitor with a custom [`ProcessInspector`], self PID, and termination grace period.
    pub fn with_inspector(
        data_dir: PathBuf,
        inspector: Arc<dyn ProcessInspector>,
        self_pid: u32,
        term_grace: Duration,
        poll_interval: Duration,
    ) -> Self {
        Self::with_inspector_and_clock(
            data_dir,
            inspector,
            self_pid,
            term_grace,
            poll_interval,
            Arc::new(|| Utc::now().timestamp_millis()),
            None,
        )
    }

    /// Create a monitor with injectable inspector, clock, and optional temporary-root overrides.
    pub fn with_inspector_and_clock(
        data_dir: PathBuf,
        inspector: Arc<dyn ProcessInspector>,
        self_pid: u32,
        term_grace: Duration,
        poll_interval: Duration,
        now_ms: ClockFn,
        temp_roots_override: Option<Vec<PathBuf>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                data_dir,
                self_pid,
                inspector,
                term_grace,
                poll_interval,
                now_ms,
                temp_roots_override,
                op_lock: Mutex::new(()),
                latest: Mutex::new(None),
            }),
        }
    }

    /// Return the most recent cached scan report, if any.
    pub fn latest(&self) -> Option<StrayScanReport> {
        self.inner
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Perform a fresh scan and update the cached report.
    pub fn scan(&self) -> StrayScanReport {
        let _guard = self.inner.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.scan_locked()
    }

    fn scan_locked(&self) -> StrayScanReport {
        let scanned_at = now_rfc3339();
        let self_pid = self.inner.self_pid;

        if !self.inner.inspector.supported() {
            let report = StrayScanReport {
                scanned_at,
                supported: false,
                self_pid,
                strays: Vec::new(),
                error: None,
            };
            *self.inner.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
            return report;
        }

        let Some(self_uid) = self.inner.inspector.self_uid() else {
            let report = StrayScanReport {
                scanned_at,
                supported: false,
                self_pid,
                strays: Vec::new(),
                error: Some("current user id is unavailable".to_owned()),
            };
            *self.inner.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
            return report;
        };

        let rows = match self.inner.inspector.list_processes() {
            Ok(rows) => rows,
            Err(err) => {
                let report = StrayScanReport {
                    scanned_at,
                    supported: true,
                    self_pid,
                    strays: Vec::new(),
                    error: Some(err),
                };
                *self.inner.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
                return report;
            }
        };

        let temp_roots = self.temp_roots();
        let now_ms = (self.inner.now_ms)();
        let by_pid = index_by_pid(&rows);
        let self_ancestors = collect_ancestors(self_pid, &by_pid);
        let self_descendants = collect_descendants(self_pid, &rows);
        let mut strays = Vec::new();

        for row in &rows {
            let Some(base_dir) = classify_candidate_in_table(
                row,
                &by_pid,
                &self_ancestors,
                &self_descendants,
                self_pid,
                self_uid,
                self.inner.data_dir.as_path(),
            ) else {
                continue;
            };
            let base_path = Path::new(&base_dir);
            // Defense-in-depth: never resolve relative paths against the scanner's CWD, or a live
            // server running from another working directory would be misclassified as `home_deleted`.
            if !base_path.is_absolute() {
                continue;
            }
            // Fail closed on EACCES / IO errors: treat an unreadable home as present so a live
            // server whose directory cannot be probed is never classified as `home_deleted`.
            let home_exists = base_path.try_exists().unwrap_or(true);
            let resolved_home = if home_exists {
                fs::canonicalize(base_path).unwrap_or_else(|_| base_path.to_path_buf())
            } else {
                base_path.to_path_buf()
            };
            let home_is_temp = is_under_any_root(&resolved_home, &temp_roots);
            let age_ms = now_ms.saturating_sub(row.started_at_ms).max(0) as u64;
            let Some(reason) = stray_reason(home_exists, home_is_temp, age_ms) else {
                continue;
            };
            strays.push(StrayProcess {
                pid: row.pid,
                ppid: row.ppid,
                uid: row.uid,
                started_at: format_epoch_ms(row.started_at_ms),
                started_at_ms: row.started_at_ms,
                base_dir,
                age_ms,
                reason,
            });
        }

        strays.sort_by(|a, b| {
            a.started_at_ms
                .cmp(&b.started_at_ms)
                .then(a.pid.cmp(&b.pid))
        });

        let report = StrayScanReport {
            scanned_at,
            supported: true,
            self_pid,
            strays,
            error: None,
        };
        *self.inner.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        report
    }

    fn temp_roots(&self) -> Vec<PathBuf> {
        let raw_roots: Vec<PathBuf> = if let Some(ref custom) = self.inner.temp_roots_override {
            custom.clone()
        } else {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut roots = vec![std::env::temp_dir()];
            #[cfg(unix)]
            {
                roots.push(PathBuf::from("/tmp"));
                roots.push(PathBuf::from("/private/tmp"));
            }
            roots
        };

        let mut canonical = Vec::new();
        for root in raw_roots {
            let resolved = fs::canonicalize(&root).unwrap_or(root);
            if !canonical.contains(&resolved) {
                canonical.push(resolved);
            }
        }
        canonical
    }

    /// Clean up detected stray processes, or preview cleanup without signaling when `dry_run` is true.
    pub fn cleanup(&self, dry_run: bool, host_log: Option<&HostLogWriter>) -> StrayCleanupResult {
        let _guard = self.inner.op_lock.lock().unwrap_or_else(|e| e.into_inner());
        let report = self.scan_locked();
        let cleaned_at = now_rfc3339();

        if !report.supported || report.error.is_some() {
            return StrayCleanupResult {
                cleaned_at,
                dry_run,
                attempted: 0,
                stopped: 0,
                skipped: 0,
                failed: 0,
                entries: Vec::new(),
            };
        }

        let Some(self_uid) = self.inner.inspector.self_uid() else {
            return StrayCleanupResult {
                cleaned_at,
                dry_run,
                attempted: 0,
                stopped: 0,
                skipped: 0,
                failed: 0,
                entries: Vec::new(),
            };
        };

        let mut entries = Vec::with_capacity(report.strays.len());
        let mut stopped = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;

        for stray in &report.strays {
            let entry = if dry_run {
                StrayCleanupEntry {
                    pid: stray.pid,
                    base_dir: stray.base_dir.clone(),
                    reason: stray.reason,
                    outcome: StrayCleanupOutcome::DryRun,
                    message: Some("dry_run: would stop stray process".to_owned()),
                }
            } else {
                self.stop_verified_stray(stray, self_uid)
            };

            match entry.outcome {
                StrayCleanupOutcome::StoppedTerm | StrayCleanupOutcome::StoppedKill => stopped += 1,
                StrayCleanupOutcome::AlreadyExited
                | StrayCleanupOutcome::DryRun
                | StrayCleanupOutcome::SkippedIdentityChanged
                | StrayCleanupOutcome::SkippedProtected => skipped += 1,
                StrayCleanupOutcome::Failed => failed += 1,
            }

            if let Some(log) = host_log {
                let level = match entry.outcome {
                    StrayCleanupOutcome::Failed => HostLogLevel::Warn,
                    _ => HostLogLevel::Info,
                };
                log.record(
                    level,
                    "diagnostics.strays",
                    format!(
                        "stray process cleanup pid={} outcome={}",
                        entry.pid,
                        entry.outcome.as_str()
                    ),
                    Some(json!({
                        "pid": entry.pid,
                        "baseDir": entry.base_dir,
                        "reason": entry.reason.as_str(),
                        "outcome": entry.outcome.as_str(),
                        "dryRun": dry_run,
                    })),
                );
            }

            entries.push(entry);
        }

        if !dry_run && !report.strays.is_empty() {
            let _ = self.scan_locked();
        }

        StrayCleanupResult {
            cleaned_at,
            dry_run,
            attempted: entries.len(),
            stopped,
            skipped,
            failed,
            entries,
        }
    }

    fn verify_live_candidate(&self, stray: &StrayProcess, self_uid: u32) -> CandidateCheck {
        let rows = match self.inner.inspector.list_processes() {
            Ok(rows) => rows,
            Err(err) => return CandidateCheck::Error(err),
        };
        let Some(row) = rows.iter().find(|r| r.pid == stray.pid) else {
            return CandidateCheck::Exited;
        };
        if row.started_at_ms != stray.started_at_ms {
            return CandidateCheck::IdentityChanged;
        }
        let by_pid = index_by_pid(&rows);
        let self_ancestors = collect_ancestors(self.inner.self_pid, &by_pid);
        let self_descendants = collect_descendants(self.inner.self_pid, &rows);
        let Some(base_dir) = classify_candidate_in_table(
            row,
            &by_pid,
            &self_ancestors,
            &self_descendants,
            self.inner.self_pid,
            self_uid,
            self.inner.data_dir.as_path(),
        ) else {
            return CandidateCheck::Protected;
        };
        if normalize_path_str(&base_dir) != normalize_path_str(&stray.base_dir) {
            return CandidateCheck::IdentityChanged;
        }
        let base_path = Path::new(&base_dir);
        if !base_path.is_absolute() {
            return CandidateCheck::Protected;
        }
        let home_exists = base_path.try_exists().unwrap_or(true);
        let resolved_home = if home_exists {
            fs::canonicalize(base_path).unwrap_or_else(|_| base_path.to_path_buf())
        } else {
            base_path.to_path_buf()
        };
        let temp_roots = self.temp_roots();
        let home_is_temp = is_under_any_root(&resolved_home, &temp_roots);
        let age_ms = (self.inner.now_ms)()
            .saturating_sub(row.started_at_ms)
            .max(0) as u64;
        if stray_reason(home_exists, home_is_temp, age_ms).is_none() {
            return CandidateCheck::Protected;
        }
        CandidateCheck::Verified
    }

    fn stop_verified_stray(&self, stray: &StrayProcess, self_uid: u32) -> StrayCleanupEntry {
        let make_entry =
            |outcome: StrayCleanupOutcome, message: Option<String>| StrayCleanupEntry {
                pid: stray.pid,
                base_dir: stray.base_dir.clone(),
                reason: stray.reason,
                outcome,
                message,
            };

        match self.verify_live_candidate(stray, self_uid) {
            CandidateCheck::Verified => {}
            CandidateCheck::Exited => {
                return make_entry(StrayCleanupOutcome::AlreadyExited, None);
            }
            CandidateCheck::IdentityChanged => {
                return make_entry(
                    StrayCleanupOutcome::SkippedIdentityChanged,
                    Some("process identity changed before SIGTERM".to_owned()),
                );
            }
            CandidateCheck::Protected => {
                return make_entry(
                    StrayCleanupOutcome::SkippedProtected,
                    Some("process no longer qualifies as an unprotected stray".to_owned()),
                );
            }
            CandidateCheck::Error(err) => {
                return make_entry(StrayCleanupOutcome::Failed, Some(err));
            }
        }

        if let Err(err) = self.inner.inspector.send_term(stray.pid) {
            if !self.inner.inspector.is_alive(stray.pid) {
                return make_entry(StrayCleanupOutcome::AlreadyExited, None);
            }
            return make_entry(StrayCleanupOutcome::Failed, Some(err));
        }

        let deadline = Instant::now() + self.inner.term_grace;
        let poll = self.inner.poll_interval.max(Duration::from_millis(5));
        loop {
            if !self.inner.inspector.is_alive(stray.pid) {
                return make_entry(StrayCleanupOutcome::StoppedTerm, None);
            }
            match self.verify_live_candidate(stray, self_uid) {
                CandidateCheck::Exited | CandidateCheck::IdentityChanged => {
                    return make_entry(StrayCleanupOutcome::StoppedTerm, None);
                }
                CandidateCheck::Protected => {
                    return make_entry(
                        StrayCleanupOutcome::SkippedProtected,
                        Some("process became protected during SIGTERM grace period".to_owned()),
                    );
                }
                CandidateCheck::Error(_) | CandidateCheck::Verified => {}
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            std::thread::sleep(poll.min(deadline.saturating_duration_since(now)));
        }

        // Re-verify process identity right before SIGKILL so a reused PID is never killed.
        match self.verify_live_candidate(stray, self_uid) {
            CandidateCheck::Exited => {
                return make_entry(StrayCleanupOutcome::StoppedTerm, None);
            }
            CandidateCheck::IdentityChanged => {
                return make_entry(
                    StrayCleanupOutcome::SkippedIdentityChanged,
                    Some("pid was reused before SIGKILL".to_owned()),
                );
            }
            CandidateCheck::Protected => {
                return make_entry(
                    StrayCleanupOutcome::SkippedProtected,
                    Some("process is protected before SIGKILL".to_owned()),
                );
            }
            CandidateCheck::Error(err) => {
                return make_entry(StrayCleanupOutcome::Failed, Some(err));
            }
            CandidateCheck::Verified => {}
        }

        match self.inner.inspector.send_kill(stray.pid) {
            Ok(()) => make_entry(StrayCleanupOutcome::StoppedKill, None),
            Err(err) => {
                if !self.inner.inspector.is_alive(stray.pid) {
                    make_entry(StrayCleanupOutcome::StoppedTerm, None)
                } else {
                    make_entry(StrayCleanupOutcome::Failed, Some(err))
                }
            }
        }
    }
}

enum CandidateCheck {
    Verified,
    Exited,
    IdentityChanged,
    Protected,
    Error(String),
}

fn is_under_any_root(candidate: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| candidate == root.as_path() || candidate.starts_with(root))
}

fn format_epoch_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[cfg(all(test, unix))]
mod unit_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct PsOutputInspector {
        uid: u32,
        output: PsOutput,
        term_calls: AtomicUsize,
        kill_calls: AtomicUsize,
    }

    impl ProcessInspector for PsOutputInspector {
        fn supported(&self) -> bool {
            true
        }

        fn self_uid(&self) -> Option<u32> {
            Some(self.uid)
        }

        fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
            parse_ps_output(&self.output)
        }

        fn send_term(&self, _pid: u32) -> Result<(), String> {
            self.term_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn send_kill(&self, _pid: u32) -> Result<(), String> {
            self.kill_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        fn is_alive(&self, _pid: u32) -> bool {
            true
        }
    }

    #[test]
    fn parse_ps_output_fails_closed_when_truncated_producing_zero_candidates_and_signals() {
        let root = tempfile::tempdir().unwrap();
        let self_data_dir = root.path().join("self-home");
        fs::create_dir_all(&self_data_dir).unwrap();
        let missing_home = root.path().join("deleted-home");

        // Live child (ppid=4242) whose parent row 4242 was truncated away from ps output.
        let stdout = format!(
            "72341  4242   501 Sun Oct 19 08:20:11 2026 /usr/local/bin/goat2-host serve --data-dir {}\n",
            missing_home.display()
        );

        // Non-truncated output parses normally.
        let ok_rows = parse_ps_output(&PsOutput {
            stdout: stdout.clone(),
            truncated: false,
        })
        .expect("non-truncated ps output must parse");
        assert_eq!(ok_rows.len(), 1);
        assert_eq!(ok_rows[0].pid, 72341);

        // Truncated output MUST fail closed with an error.
        let err = parse_ps_output(&PsOutput {
            stdout: stdout.clone(),
            truncated: true,
        })
        .expect_err("truncated ps output must fail closed");
        assert!(
            err.contains("8 MiB") || err.contains("partial"),
            "unexpected error message: {err}"
        );

        // End-to-end through StrayProcessMonitor: 0 stray candidates and 0 signals.
        let inspector = Arc::new(PsOutputInspector {
            uid: 501,
            output: PsOutput {
                stdout,
                truncated: true,
            },
            term_calls: AtomicUsize::new(0),
            kill_calls: AtomicUsize::new(0),
        });
        let fake_tmp_root = root.path().join("unrelated-tmp");
        let monitor = StrayProcessMonitor::with_inspector_and_clock(
            self_data_dir,
            inspector.clone(),
            999,
            Duration::from_millis(20),
            Duration::from_millis(5),
            Arc::new(|| Utc::now().timestamp_millis()),
            Some(vec![fake_tmp_root]),
        );

        let report = monitor.scan();
        assert!(report.supported);
        assert!(report.strays.is_empty(), "expected 0 strays: {report:?}");
        assert!(report.error.is_some(), "expected scan error: {report:?}");

        let cleanup = monitor.cleanup(false, None);
        assert_eq!(cleanup.attempted, 0);
        assert_eq!(cleanup.stopped, 0);
        assert_eq!(cleanup.failed, 0);
        assert!(cleanup.entries.is_empty());
        assert_eq!(inspector.term_calls.load(Ordering::SeqCst), 0);
        assert_eq!(inspector.kill_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stray_monitor_never_kills_ssh_wrappers_relative_dirs_or_short_flag_servers() {
        let root = tempfile::tempdir().unwrap();
        let self_data_dir = root.path().join("self-home");
        let live_home = root.path().join("live-home");
        fs::create_dir_all(&self_data_dir).unwrap();
        fs::create_dir_all(&live_home).unwrap();
        let missing = root.path().join("missing-remote-home");

        let stdout = [
            format!(
                "71001     1   501 Sun Oct 19 08:20:11 2026 ssh goat serve --data-dir {}",
                missing.display()
            ),
            format!(
                "71002     1   501 Sun Oct 19 08:20:11 2026 /usr/bin/ssh prod-box /usr/local/bin/goat2-host serve --data-dir {}",
                missing.display()
            ),
            "71003     1   501 Sun Oct 19 08:20:11 2026 goat2-host serve --data-dir ./nonexistent-relative-home".to_owned(),
            format!(
                "71004     1   501 Sun Oct 19 08:20:11 2026 goat2-host serve --data-dir {} -p 8080",
                live_home.display()
            ),
            format!(
                "71005     1   501 Sun Oct 19 08:20:11 2026 goat2-host serve --data-dir {} -- extra",
                live_home.display()
            ),
        ]
        .join("\n");

        let inspector = Arc::new(PsOutputInspector {
            uid: 501,
            output: PsOutput {
                stdout,
                truncated: false,
            },
            term_calls: AtomicUsize::new(0),
            kill_calls: AtomicUsize::new(0),
        });
        let fake_tmp_root = root.path().join("unrelated-tmp");
        let monitor = StrayProcessMonitor::with_inspector_and_clock(
            self_data_dir,
            inspector.clone(),
            999,
            Duration::from_millis(20),
            Duration::from_millis(5),
            Arc::new(|| Utc::now().timestamp_millis()),
            Some(vec![fake_tmp_root]),
        );

        let report = monitor.scan();
        assert!(
            report.strays.is_empty(),
            "false-positive strays detected: {:?}",
            report.strays
        );

        let cleanup = monitor.cleanup(false, None);
        assert_eq!(cleanup.attempted, 0);
        assert_eq!(cleanup.stopped, 0);
        assert_eq!(inspector.term_calls.load(Ordering::SeqCst), 0);
        assert_eq!(inspector.kill_calls.load(Ordering::SeqCst), 0);
    }
}

#[cfg(test)]
mod parser_security_tests {
    use super::*;

    #[test]
    fn serve_base_dir_rejects_ssh_wrappers_relative_paths_and_parses_short_flags() {
        // Multi-token wrapper commands must NEVER match as host entrypoints.
        assert_eq!(
            serve_base_dir("ssh goat serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("ssh host /usr/local/bin/goat2-host serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("/usr/bin/ssh goat serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("/usr/bin/ssh host /usr/bin/goat2-host serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("/usr/bin/ssh host bin/goat serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("\"/usr/bin/ssh\" \"host\" \"dir/goat\" serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("/opt/custom/wrapper host ./goat serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("/opt/custom/wrapper FOO=1 dir/goat serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("sudo goat serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("bash -c \"goat serve --data-dir /tmp/missing\""),
            None
        );
        assert_eq!(
            serve_base_dir("goat doctor serve --data-dir /tmp/missing"),
            None
        );

        // JS runtime bypasses must NEVER match.
        assert_eq!(
            serve_base_dir(
                "node -e 'const x = \"/tmp/goat-foo/x\";' serve --data-dir /tmp/missing"
            ),
            None
        );
        assert_eq!(
            serve_base_dir(
                "node /opt/vite/bin/vite.js /Users/alice/goat-docs serve --data-dir /tmp/missing"
            ),
            None
        );
        assert_eq!(
            serve_base_dir(
                "node /opt/app/cli.js --config /Users/alice/goat-proj/cfg.json serve --data-dir /tmp/missing"
            ),
            None
        );
        assert_eq!(
            serve_base_dir("bun run dir/goat-app serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("deno run dir/goat-app serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("node -e\"x\" /tmp/goat-foo serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir("node /bin/sh dir/goat-docs serve --data-dir /tmp/missing"),
            None
        );
        assert_eq!(
            serve_base_dir(
                "goat2-host serve --label=\"foo --data-dir /tmp/missing\" --data-dir /tmp/live"
            ),
            Some("/tmp/live".to_owned())
        );

        // Relative data-dir values must NEVER be accepted.
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir ./rel-data"),
            None
        );
        assert_eq!(serve_base_dir("goat2-host serve --data-dir rel-data"), None);
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir ../rel-data"),
            None
        );
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir ~/rel-data"),
            None
        );

        // Short flags, `--` terminator, and uppercase long flags must stop flag value parsing.
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir /tmp/live -p 8080"),
            Some("/tmp/live".to_owned())
        );
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir /tmp/live -v"),
            Some("/tmp/live".to_owned())
        );
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir /tmp/live -- extra"),
            Some("/tmp/live".to_owned())
        );
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir /tmp/live --Port 8080"),
            Some("/tmp/live".to_owned())
        );
        assert_eq!(
            serve_base_dir("goat2-host serve -- --data-dir /tmp/missing"),
            None
        );
        assert_eq!(serve_base_dir("goat2-host serve --data-dir -p 8080"), None);
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir /tmp/deleted --data-dir /tmp/live"),
            Some("/tmp/live".to_owned())
        );

        // Valid paths with spaces, quotes, and `-<alnum>/...` segments must still parse cleanly.
        assert_eq!(
            serve_base_dir(
                "goat2-host serve --data-dir /Users/alice/Project -v1/goat-home --port 3773"
            ),
            Some("/Users/alice/Project -v1/goat-home".to_owned())
        );
        assert_eq!(
            serve_base_dir("goat2-host serve --data-dir \"/tmp/my -p home\" --port 9000"),
            Some("/tmp/my -p home".to_owned())
        );
        assert_eq!(
            serve_base_dir("\"/Applications/GOAT Desktop/goat2-host\" serve --data-dir /tmp/x"),
            Some("/tmp/x".to_owned())
        );
        assert_eq!(
            serve_base_dir(
                "/Applications/GOAT 2.app/Contents/Resources/bin/goat2-host serve --wait --data-dir /tmp/my home -p 9000"
            ),
            Some("/tmp/my home".to_owned())
        );
        assert_eq!(
            serve_base_dir("node \"/tmp/goat-test/my entry.cjs\" serve --data-dir /tmp/x -p 9000"),
            Some("/tmp/x".to_owned())
        );
    }
}
