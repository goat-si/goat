//! The preparation log of one workspace preparation.
//!
//! Ported from v1 `apps/server/src/orchestration-v2/preparationLog.ts:1-47`: what GOAT did and the
//! end of the git and setup script output, kept only to explain a failure, so it holds the last
//! lines, redacted on the way in because it ends up in the thread. Redaction is an adapted subset
//! of v1 `observability/LogTextRedaction.ts` (shapes git and setup output carry: URL userinfo,
//! Authorization / Bearer values, credential assignments, provider token shapes, PEM blocks).

/// `preparationLog.ts:12`.
pub const MAX_LINES: usize = 40;
/// `preparationLog.ts:13`.
pub const LINE_MAX_CHARS: usize = 300;
/// v1 `ORCHESTRATION_V2_PROVIDER_FAILURE_LOG_MAX_CHARS` (`orchestrationV2.ts:1341`).
pub const FAILURE_LOG_MAX_CHARS: usize = 6_000;

const MASK: &str = "***";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreparationLog {
    lines: Vec<String>,
}

impl PreparationLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// `appendPreparationLine` (`preparationLog.ts:18-29`): blank lines are dropped, long lines
    /// cut with `…`, a git progress line replaces the previous line of the same step.
    pub fn append(&mut self, raw: &str) {
        let trimmed = raw.trim_end();
        if trimmed.trim().is_empty() {
            return;
        }
        let redacted = redact_log_text(trimmed);
        let line = if redacted.chars().count() <= LINE_MAX_CHARS {
            redacted
        } else {
            let cut: String = redacted.chars().take(LINE_MAX_CHARS - 1).collect();
            format!("{cut}…")
        };
        if let Some(step) = progress_step(&line)
            && self.lines.last().and_then(|p| progress_step(p)) == Some(step)
        {
            self.lines.pop();
        }
        self.lines.push(line);
        if self.lines.len() > MAX_LINES {
            let extra = self.lines.len() - MAX_LINES;
            self.lines.drain(..extra);
        }
    }

    /// `renderPreparationLog` (`preparationLog.ts:32-38`): one text cut from the front to fit a
    /// failure; `None` when nothing was logged.
    pub fn render(&self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let text = self.lines.join("\n");
        let len = text.chars().count();
        if len <= FAILURE_LOG_MAX_CHARS {
            return Some(text);
        }
        let cut: String = text.chars().skip(len - FAILURE_LOG_MAX_CHARS + 2).collect();
        let rest = match cut.find('\n') {
            Some(i) => &cut[i + 1..],
            None => "",
        };
        Some(format!("…\n{rest}"))
    }
}

/// v1 `PROGRESS` = `/^(.{1,80}?):\s+\d{1,3}%/`: the step of a redrawn progress line such as
/// "Receiving objects:  45% (900/2000)".
fn progress_step(line: &str) -> Option<&str> {
    for (count, (i, c)) in line.char_indices().enumerate() {
        if count > 80 {
            return None;
        }
        if c != ':' || count == 0 {
            continue;
        }
        let rest = &line[i + 1..];
        let after_ws = rest.trim_start();
        if after_ws.len() == rest.len() {
            continue;
        }
        let digits = after_ws.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=3).contains(&digits) && after_ws.as_bytes().get(digits) == Some(&b'%') {
            return Some(&line[..i]);
        }
    }
    None
}

const TOKEN_PREFIXES: [&str; 10] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "sk-",
];

const CREDENTIAL_SUFFIXES: [&str; 9] = [
    "token",
    "apikey",
    "api_key",
    "api-key",
    "secret",
    "password",
    "passwd",
    "authorization",
    "cookie",
];

/// Masks credentials in one log line.
pub fn redact_log_text(line: &str) -> String {
    if line.contains("-----BEGIN") && line.contains("PRIVATE KEY") {
        return MASK.to_string();
    }
    let lower = line.to_ascii_lowercase();
    if let Some(i) = lower.find("authorization:") {
        return format!("{} {MASK}", &line[..i + "authorization:".len()]);
    }
    let mut out = String::with_capacity(line.len());
    let mut mask_next = false;
    for (n, word) in line.split(' ').enumerate() {
        if n > 0 {
            out.push(' ');
        }
        if mask_next && !word.is_empty() {
            out.push_str(MASK);
            mask_next = false;
            continue;
        }
        let lw = word.to_ascii_lowercase();
        if lw == "bearer" || lw == "token" {
            mask_next = true;
            out.push_str(word);
            continue;
        }
        out.push_str(&redact_word(word));
    }
    out
}

fn redact_word(word: &str) -> String {
    // URL userinfo: scheme://user:secret@host -> scheme://***@host
    if let Some(scheme_end) = word.find("://") {
        let rest = &word[scheme_end + 3..];
        let authority_end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..authority_end].rfind('@') {
            return format!("{}{MASK}{}", &word[..scheme_end + 3], &rest[at..]);
        }
    }
    // key=value / key:value with a credential key
    for sep in ['=', ':'] {
        if let Some(i) = word.find(sep) {
            let key = word[..i]
                .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
            let lk = key.to_ascii_lowercase();
            if !key.is_empty()
                && i + 1 < word.len()
                && CREDENTIAL_SUFFIXES.iter().any(|s| lk.ends_with(s))
            {
                return format!("{}{MASK}", &word[..=i]);
            }
        }
    }
    let bare = word.trim_matches(|c: char| "\"'()[]{}<>,;".contains(c));
    if TOKEN_PREFIXES
        .iter()
        .any(|p| bare.starts_with(p) && bare.len() >= p.len() + 16)
    {
        return word.replace(bare, MASK);
    }
    word.to_string()
}
