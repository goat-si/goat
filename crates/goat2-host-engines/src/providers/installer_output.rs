//! What a failed installer printed, as a person, an agent and the host log may read it (#7237).
//!
//! The raw output stays in this process. What leaves it is a short tail: terminal escapes gone, secrets
//! removed before anything is cut for length, and the home folder written as `~`.

use std::sync::{Arc, Mutex};

use goat2_engine_api::process::StderrTail;
use goat2_engine_api::terminal_text::strip_ansi;
use goat2_secret_redaction::{
    is_secret_name, redact_diagnostic, redact_exact_needles, replacement,
};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Raw output kept of each pipe while an installer runs.
const RAW_MAX_BYTES: usize = 16 * 1024;
/// What the result's message adds.
const MESSAGE_MAX_LINES: usize = 12;
const MESSAGE_MAX_BYTES: usize = 1000;
/// What the host log keeps.
const LOG_MAX_LINES: usize = 80;
const LOG_MAX_BYTES: usize = 4 * 1024;
/// One line's share: the start of a line says what it is.
const LINE_MAX_BYTES: usize = 400;
/// A shorter environment value is too common a word to remove wherever it appears.
const ENV_SECRET_MIN_BYTES: usize = 8;

/// The end of what one installer printed. Each pipe has its own tail: a credential split by the other
/// pipe's text would match no rule.
pub(super) struct Output {
    pub stdout: StderrTail,
    pub stderr: StderrTail,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            stdout: StderrTail::with_max_bytes(RAW_MAX_BYTES),
            stderr: StderrTail::with_max_bytes(RAW_MAX_BYTES),
        }
    }
}

impl Output {
    /// The raw text, for classifying a failure in this process only.
    pub(super) fn raw(&self) -> String {
        format!("{}\n{}", self.stdout.text(), self.stderr.text())
    }
}

/// Reads `pipe` to its end into the tail `tail` picks.
pub(super) fn drain<R: AsyncRead + Send + Unpin + 'static>(
    pipe: Option<R>,
    output: &Arc<Mutex<Output>>,
    tail: fn(&mut Output) -> &mut StderrTail,
) -> tokio::task::JoinHandle<()> {
    let output = output.clone();
    tokio::spawn(async move {
        let Some(mut pipe) = pipe else { return };
        let mut buf = [0u8; 4096];
        while let Ok(n) = pipe.read(&mut buf).await
            && n > 0
        {
            tail(&mut output.lock().unwrap_or_else(|p| p.into_inner())).push(&buf[..n]);
        }
    })
}

/// Which run failed, for the host log.
pub(super) struct Failed<'a> {
    pub driver: &'a str,
    pub operation: Option<&'a str>,
    pub action: &'static str,
    /// None: stopped by its deadline or a signal.
    pub exit: Option<i32>,
}

/// Logs the failure with its output and returns the message its result carries: `summary`, and the end of
/// what the installer printed unless the summary already is the whole cause.
pub(super) fn report(failed: &Failed<'_>, summary: String, output: &Output) -> String {
    let secrets = env_secrets(std::env::vars_os());
    let home = goat2_engine_api::home::home_dir();
    let home = home.as_deref().and_then(std::path::Path::to_str);
    let clean = |pipe: &StderrTail| readable(&pipe.text(), pipe.is_truncated(), &secrets, home);
    // Errors last, where a tail keeps them.
    let text = format!("{}\n{}", clean(&output.stdout), clean(&output.stderr));
    let logged = last_lines(&text, LOG_MAX_LINES, LOG_MAX_BYTES);
    tracing::warn!(
        driver = failed.driver,
        operation = failed.operation.unwrap_or("-"),
        action = failed.action,
        exit_code = ?failed.exit,
        output = %logged,
        "provider installer failed: {summary}"
    );
    let shown = last_lines(&text, MESSAGE_MAX_LINES, MESSAGE_MAX_BYTES);
    if shown.is_empty() || says_it_all(failed.exit, &output.raw()) {
        return summary;
    }
    format!("{summary} Last output:\n{shown}")
}

/// Exits this host's own scripts use, with their marker: the summary names the missing tool or the
/// refused redirect.
fn says_it_all(exit: Option<i32>, raw: &str) -> bool {
    match exit {
        Some(90) => raw.contains("GOAT2_MISSING\t"),
        Some(super::install_recipes::windows::EXIT_UNSAFE_REDIRECT) => {
            raw.contains("GOAT2_UNSAFE_REDIRECT")
        }
        _ => false,
    }
}

/// Values of the credential-named variables the installer inherits from this process.
fn env_secrets(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<String> {
    vars.into_iter()
        .filter_map(|(name, value)| {
            let name = name.to_str()?.to_ascii_uppercase();
            let value = value.to_str()?.trim();
            ((is_secret_name(&name)
                || ["KEY", "_PASS", "_AUTH"]
                    .iter()
                    .any(|end| name.ends_with(end)))
                && value.len() >= ENV_SECRET_MIN_BYTES)
                .then(|| value.to_owned())
        })
        .collect()
}

/// `raw` as text without escapes, secrets and the home folder. `cut`: its front is missing.
fn readable(raw: &str, cut: bool, secrets: &[String], home: Option<&str>) -> String {
    let plain = strip_ansi(raw);
    let mut lines: Vec<String> = plain
        .split('\n')
        .map(|line| {
            // A progress line redraws itself after each carriage return: its last state counts.
            let line = line.trim_end_matches('\r');
            let line = line.rsplit('\r').next().unwrap_or(line);
            line.chars()
                .filter(|c| *c == '\t' || !c.is_control())
                .collect::<String>()
        })
        .collect();
    drop_cut_private_key(&mut lines, cut);
    let text = lines.join("\n");
    let text = redact_exact_needles(&text, secrets, replacement());
    let text = redact_url_user(&redact_npm_auth(&redact_diagnostic(&text)));
    match home.filter(|home| home.len() > 3) {
        Some(home) => text.replace(home, "~"),
        None => text,
    }
}

/// Removes the rest of a private key whose first line was cut away: no rule knows it without that line.
fn drop_cut_private_key(lines: &mut Vec<String>, cut: bool) {
    let marker = |line: &str, word: &str| line.contains(word) && line.contains("PRIVATE KEY");
    let begin = lines.iter().position(|l| marker(l, "-----BEGIN "));
    if let Some(end) = lines.iter().position(|l| marker(l, "-----END "))
        && begin.is_none_or(|begin| begin > end)
    {
        lines.drain(..=end);
    }
    if cut {
        let body = |line: &str| {
            let line = line.trim();
            line.len() >= 32
                && line
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        };
        let rest = lines.iter().take_while(|line| body(line)).count();
        lines.drain(..rest);
    }
}

/// npm config credentials the shared rules do not name: `_auth=<base64 user:password>` and `_authToken: <uuid>`.
fn redact_npm_auth(text: &str) -> String {
    const KEY: &str = "_auth";
    // ASCII only changes, so offsets hold for `text`.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    while let Some(at) = lower[done..].find(KEY) {
        let key_end = done + at + KEY.len();
        let name = lower[key_end..]
            .strip_prefix("token")
            .unwrap_or(&lower[key_end..]);
        let quoted = |c: char| matches!(c, ' ' | '\t' | '"' | '\'');
        let value = name
            .trim_start_matches(quoted)
            .strip_prefix(['=', ':'])
            .map(|value| value.trim_start_matches(quoted));
        let Some(value) = value else {
            out.push_str(&text[done..key_end]);
            done = key_end;
            continue;
        };
        let start = lower.len() - value.len();
        let len = value
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
            .unwrap_or(value.len());
        out.push_str(&text[done..start]);
        if len > 0 {
            out.push_str(replacement());
        }
        done = start + len;
    }
    out.push_str(&text[done..]);
    out
}

/// `https://<token>@host`: a user name alone can be the credential. `git@` is only SSH's account name.
fn redact_url_user(text: &str) -> String {
    const SCHEME: &str = "://";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(SCHEME) {
        let (before, after) = rest.split_at(at + SCHEME.len());
        out.push_str(before);
        rest = after;
        let authority = after
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | '<' | '>')
            })
            .map_or(after, |end| &after[..end]);
        if let Some(user) = authority.rfind('@')
            && &authority[..user] != "git"
        {
            out.push_str(replacement());
            rest = &after[user..];
        }
    }
    out.push_str(rest);
    out
}

/// The last lines that say something, at most `max_lines` and `max_bytes` in all.
fn last_lines(text: &str, max_lines: usize, max_bytes: usize) -> String {
    let mut kept: Vec<String> = Vec::new();
    let mut bytes = 0;
    for line in text.lines().rev() {
        let line = line.trim_end();
        if line.trim().is_empty() || line.contains("A complete log of this run can be found in") {
            continue;
        }
        let line = start_of(line, LINE_MAX_BYTES);
        bytes += line.len() + 1;
        if kept.len() == max_lines || bytes > max_bytes {
            break;
        }
        kept.push(line);
    }
    kept.reverse();
    kept.join("\n")
}

fn start_of(line: &str, max: usize) -> String {
    if line.len() <= max {
        return line.to_owned();
    }
    let mut end = max;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}

#[cfg(all(test, unix))]
#[path = "installer_output_tests.rs"]
mod tests;
