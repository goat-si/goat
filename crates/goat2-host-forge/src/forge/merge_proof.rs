//! Deterministic merge hazard scanner ("merge proof") over a unified diff.
//!
//! [scan] reads the patch text a pull request diff read returns and reports hazards on ADDED lines
//! (and on whole files for binary or generated content): leftover conflict markers and
//! credentials block a merge; debug leftovers, binary files, build output, generated files,
//! minified lines and very large additions warn. It is pure: no IO, no clock, no randomness, so
//! the same patch always gives the same report, with findings sorted by path, line and rule.
//!
//! Lines are classified with the hunk headers' line counts, so an added line that happens to
//! start with "+++" or "---" is never mistaken for a file header. Every excerpt is masked with
//! the token rules below and then the repository's shared secret redaction ruleset, so a report
//! never carries a credential. Work is bounded: [MAX_SCAN_BYTES] of patch, [MAX_FINDINGS]
//! findings and [MAX_EXCERPT_CHARS] per excerpt; a report that did not see everything says so
//! ("complete: false", "findingsTruncated: true").

use std::sync::LazyLock;

use goat2_contracts::{
    PullRequestDiffResult, PullRequestMergeProof, PullRequestMergeProofCategory as Category,
    PullRequestMergeProofFinding as Finding, PullRequestMergeProofSeverity as Severity,
    PullRequestMergeProofVerdict as Verdict,
};
use regex::Regex;

/// Findings a report keeps (sorted); more set "findingsTruncated".
pub const MAX_FINDINGS: usize = 200;
/// Patch bytes scanned; the rest makes the report incomplete.
pub const MAX_SCAN_BYTES: usize = 8 * 1024 * 1024;
/// Characters of a finding's excerpt (an ellipsis marks a cut).
pub const MAX_EXCERPT_CHARS: usize = 120;
/// Characters of a path a finding carries (an ellipsis marks a cut; the report is then
/// incomplete). Paths come from the diff, so without a bound one long path would be copied into
/// every finding and every added line.
pub const MAX_PATH_CHARS: usize = 1_024;
/// An added line longer than this is reported as minified or generated content.
pub const MAX_LINE_CHARS: usize = 2_000;
/// A file adding more lines than this is reported as a large addition.
pub const LARGE_FILE_ADDED_LINES: u32 = 5_000;
/// New-side lines in which an "@generated" / "DO NOT EDIT" header counts.
const GENERATED_HEADER_LINES: u32 = 20;
/// Findings collected before sorting; beyond it only the verdict still counts.
const COLLECT_LIMIT: usize = MAX_FINDINGS * 4;
const MASK: &str = "[REDACTED]";

const TOKEN_RULE_PATTERNS: [(&str, &str); 6] = [
    (
        "private-key",
        r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----",
    ),
    ("cloud-access-key", r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"),
    (
        "forge-token",
        r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,}|glpat-[A-Za-z0-9_-]{20,})",
    ),
    ("chat-token", r"\bxox[abprs]-[A-Za-z0-9-]{10,}"),
    ("api-secret-key", r"\bsk-[A-Za-z0-9_-]{20,}"),
    (
        "jwt",
        r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
    ),
];

/// Credential formats with a fixed shape: always a blocking finding.
static TOKEN_RULES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    TOKEN_RULE_PATTERNS
        .into_iter()
        .filter_map(|(id, pattern)| Regex::new(pattern).ok().map(|re| (id, re)))
        .collect()
});

/// apiKey = "...", password: '...': a long quoted literal assigned to a credential-named key.
static SECRET_ASSIGNMENT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)([A-Za-z0-9_.-]*(?:api[_-]?key|secret|token|passw(?:or)?d|access[_-]?key|private[_-]?key|credential)[A-Za-z0-9_.-]*)["']?\s*[:=]\s*["']([^"'\s]{16,})["']"#,
    )
    .ok()
});

static JS_DEBUG_PRINT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\bconsole\.(?:log|debug|trace)\s*\(").ok());
static JS_DEBUGGER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*debugger\s*;?\s*$").ok());
static JS_FOCUSED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?:\b(?:it|describe|test|context)\.only\s*\(|^\s*f(?:it|describe)\s*\()").ok()
});
static RUST_DBG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bdbg!\s*\(").ok());
static RUST_DEBUG_PRINT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\be?print(?:ln)?!\s*\(\s*"[^"]*\bDEBUG\b"#).ok());
static PY_DEBUGGER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:\bbreakpoint\(\s*\)|\bi?pdb\.set_trace\s*\()").ok());
static RB_DEBUGGER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:\bbinding\.pry\b|^\s*byebug\b)").ok());

fn optional_regex_is_match(re: &Option<Regex>, content: &str) -> bool {
    re.as_ref().is_some_and(|pattern| pattern.is_match(content))
}

fn all_rules_compiled() -> bool {
    TOKEN_RULES.len() == TOKEN_RULE_PATTERNS.len()
        && SECRET_ASSIGNMENT.is_some()
        && JS_DEBUG_PRINT.is_some()
        && JS_DEBUGGER.is_some()
        && JS_FOCUSED.is_some()
        && RUST_DBG.is_some()
        && RUST_DEBUG_PRINT.is_some()
        && PY_DEBUGGER.is_some()
        && RB_DEBUGGER.is_some()
}

/// Scan one diff page: [scan], and incomplete when the page itself is cut, withholds files or
/// continues on a next page.
pub fn scan_page(page: &PullRequestDiffResult) -> PullRequestMergeProof {
    let mut report = scan(&page.patch);
    let omitted = page
        .omitted_file_stats
        .as_ref()
        .is_some_and(|stats| !stats.is_empty());
    report.complete &= !page.truncated && page.next_cursor.is_none() && !omitted;
    report
}

/// Scan a unified diff (git or plain) for merge hazards.
pub fn scan(patch: &str) -> PullRequestMergeProof {
    let mut scan = Scan::default();
    if !all_rules_compiled() {
        scan.complete = false;
    }
    let mut consumed = 0usize;
    let mut lines = patch.split('\n').peekable();
    while let Some(raw) = lines.next() {
        if lines.peek().is_none() && raw.is_empty() {
            break;
        }
        consumed += raw.len() + 1;
        if consumed > MAX_SCAN_BYTES {
            scan.complete = false;
            break;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let next_is_new_header = lines.peek().is_some_and(|next| next.starts_with("+++ "));
        scan.line(line, next_is_new_header);
    }
    scan.finish()
}

#[derive(Default, PartialEq, Eq)]
enum State {
    /// Before the first file, or between a file header and its first hunk.
    #[default]
    Header,
    /// Inside a hunk with old/new lines still to read.
    Hunk,
    /// After a hunk ended: another hunk, or the next file.
    Between,
}

#[derive(Default)]
struct File {
    path: String,
    /// The path was longer than [MAX_PATH_CHARS] and was cut.
    path_cut: bool,
    deleted: bool,
    binary: bool,
    added: u32,
    conflict_markers: bool,
    separators: Vec<u32>,
    generated: bool,
    minified: bool,
}

impl File {
    /// Record the file's path, bounded to [MAX_PATH_CHARS].
    fn set_path(&mut self, path: &str) {
        let (path, cut) = bounded_path(path);
        self.path = path;
        self.path_cut |= cut;
    }
}

/// A path of at most [MAX_PATH_CHARS] characters and whether it was cut. The cut is in the middle
/// (an ellipsis marks it), so the leading directories and the file name with its extension, which
/// the rules read, are kept.
fn bounded_path(path: &str) -> (String, bool) {
    let count = path.chars().count();
    if count <= MAX_PATH_CHARS {
        return (path.to_owned(), false);
    }
    let half = MAX_PATH_CHARS / 2;
    let head: String = path.chars().take(half).collect();
    let tail: String = path
        .chars()
        .skip(count - (MAX_PATH_CHARS - half - 1))
        .collect();
    (format!("{head}…{tail}"), true)
}

struct Scan {
    state: State,
    file: Option<File>,
    old_left: u64,
    new_left: u64,
    new_line: u32,
    files: u32,
    added: u32,
    complete: bool,
    worst: Option<Severity>,
    findings: Vec<Finding>,
    dropped: bool,
}

impl Default for Scan {
    fn default() -> Self {
        Self {
            state: State::Header,
            file: None,
            old_left: 0,
            new_left: 0,
            new_line: 0,
            files: 0,
            added: 0,
            complete: true,
            worst: None,
            findings: Vec::new(),
            dropped: false,
        }
    }
}

/// What a finding says: its rule, category and severity.
type Rule = (&'static str, Category, Severity);

const CONFLICT: Rule = ("conflict-marker", Category::ConflictMarker, Severity::Block);

impl Scan {
    fn line(&mut self, line: &str, next_is_new_header: bool) {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            self.start_file(git_header_path(rest));
            return;
        }
        if self.state == State::Hunk {
            self.hunk_line(line);
            return;
        }
        if line.starts_with("@@") {
            if let Some((old, new, start)) = hunk_header(line) {
                self.old_left = old;
                self.new_left = new;
                self.new_line = start;
                self.state = if old == 0 && new == 0 {
                    State::Between
                } else {
                    State::Hunk
                };
            }
            return;
        }
        // A plain unified diff (no "diff --git"): "--- old" then "+++ new" starts a file.
        if line.starts_with("--- ")
            && next_is_new_header
            && (self.file.is_none() || self.state == State::Between)
        {
            self.start_file("");
        }
        let Some(file) = &mut self.file else {
            return;
        };
        if let Some(path) = line.strip_prefix("+++ ") {
            let path = path.split('\t').next().unwrap_or(path);
            if path == "/dev/null" {
                file.deleted = true;
            } else {
                file.set_path(side_path(path, "b/"));
            }
        } else if let Some(path) = line.strip_prefix("--- ") {
            let path = path.split('\t').next().unwrap_or(path);
            if file.path.is_empty() && path != "/dev/null" {
                file.set_path(side_path(path, "a/"));
            }
        } else if line.starts_with("deleted file mode") {
            file.deleted = true;
        } else if let Some(path) = line.strip_prefix("rename to ") {
            file.set_path(unquote(path));
        } else if line.starts_with("Binary files ") && line.ends_with(" differ") {
            file.binary = true;
            if line.ends_with(" and /dev/null differ") {
                file.deleted = true;
            }
        } else if line == "GIT binary patch" {
            file.binary = true;
        }
    }

    fn hunk_line(&mut self, line: &str) {
        if let Some(content) = line.strip_prefix('+') {
            let number = self.new_line;
            self.new_left = self.new_left.saturating_sub(1);
            self.new_line = self.new_line.saturating_add(1);
            self.added_line(content, number);
        } else if line.starts_with('-') {
            self.old_left = self.old_left.saturating_sub(1);
        } else if line.starts_with('\\') {
            // "\ No newline at end of file"
        } else {
            // Context (a blank context line may have lost its leading space).
            self.old_left = self.old_left.saturating_sub(1);
            self.new_left = self.new_left.saturating_sub(1);
            self.new_line = self.new_line.saturating_add(1);
        }
        if self.old_left == 0 && self.new_left == 0 {
            self.state = State::Between;
        }
    }

    fn start_file(&mut self, path: &str) {
        self.finish_file();
        self.files += 1;
        self.state = State::Header;
        let mut file = File::default();
        file.set_path(path);
        self.file = Some(file);
    }

    fn added_line(&mut self, content: &str, number: u32) {
        self.added += 1;
        let Some(mut file) = self.file.take() else {
            return;
        };
        file.added += 1;
        let path = file.path.clone();
        let line = Some(number);

        if is_marker(content, "<<<<<<<")
            || is_marker(content, ">>>>>>>")
            || is_marker(content, "|||||||")
        {
            file.conflict_markers = true;
            self.push(&path, line, CONFLICT, content);
        } else if content == "=======" {
            // A separator alone is a heading underline; it counts once the file has markers.
            file.separators.push(number);
        }

        let mut secret = false;
        for (rule, pattern) in TOKEN_RULES.iter() {
            if pattern.is_match(content) {
                secret = true;
                self.push(
                    &path,
                    line,
                    (rule, Category::Secret, Severity::Block),
                    content,
                );
            }
        }
        if !secret
            && let Some(found) = SECRET_ASSIGNMENT
                .as_ref()
                .and_then(|re| re.captures(content))
            && !is_placeholder(&found[2])
        {
            let rule = ("secret-assignment", Category::Secret, Severity::Warn);
            self.push(&path, line, rule, content);
        }
        if is_env_file(&path) && env_secret(content) {
            let rule = ("env-secret", Category::Secret, Severity::Block);
            self.push(&path, line, rule, content);
        }

        if let Some(rule) = debug_rule(&path, content) {
            self.push(
                &path,
                line,
                (rule, Category::DebugArtifact, Severity::Warn),
                content,
            );
        }

        let generated = (
            "generated-file",
            Category::BinaryOrGenerated,
            Severity::Warn,
        );
        if !file.generated
            && number <= GENERATED_HEADER_LINES
            && (content.contains("@generated") || content.contains("DO NOT EDIT"))
        {
            file.generated = true;
            self.push(&path, line, generated, content);
        }
        if !file.minified && content.chars().count() > MAX_LINE_CHARS {
            file.minified = true;
            let rule = ("minified-line", Category::BinaryOrGenerated, Severity::Warn);
            self.push(&path, line, rule, content);
        }
        self.file = Some(file);
    }

    fn finish_file(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        if file.path_cut {
            self.complete = false;
        }
        let path = file.path.as_str();
        if file.conflict_markers {
            for number in &file.separators {
                self.push(path, Some(*number), CONFLICT, "=======");
            }
        }
        if file.deleted {
            return;
        }
        let warn = |rule| (rule, Category::BinaryOrGenerated, Severity::Warn);
        if file.binary {
            self.push(path, None, warn("binary-file"), path);
        }
        if is_build_output(path) {
            self.push(path, None, warn("build-output"), path);
        }
        if is_env_file(path) {
            self.push(
                path,
                None,
                ("env-file", Category::Secret, Severity::Warn),
                path,
            );
        }
        if file.added > LARGE_FILE_ADDED_LINES {
            let note = format!("{} added lines", file.added);
            self.push(path, None, warn("large-addition"), &note);
        }
    }

    fn push(&mut self, path: &str, line: Option<u32>, rule: Rule, content: &str) {
        let (rule, category, severity) = rule;
        self.worst = self.worst.max(Some(severity));
        if self.findings.len() >= COLLECT_LIMIT {
            self.dropped = true;
            return;
        }
        self.findings.push(Finding {
            rule: rule.to_owned(),
            category,
            severity,
            path: path.to_owned(),
            line,
            excerpt: excerpt(content),
        });
    }

    fn finish(mut self) -> PullRequestMergeProof {
        self.finish_file();
        let mut findings = self.findings;
        findings.sort_by(|a, b| {
            (&a.path, a.line, &a.rule, &a.excerpt).cmp(&(&b.path, b.line, &b.rule, &b.excerpt))
        });
        findings.dedup();
        let truncated = self.dropped || findings.len() > MAX_FINDINGS;
        findings.truncate(MAX_FINDINGS);
        PullRequestMergeProof {
            verdict: match self.worst {
                None => Verdict::Clean,
                Some(Severity::Warn) => Verdict::Warn,
                Some(Severity::Block) => Verdict::Block,
            },
            findings,
            files_scanned: self.files,
            added_lines_scanned: self.added,
            complete: self.complete,
            findings_truncated: truncated,
        }
    }
}

/// "@@ -a,b +c,d @@" -> (old count, new count, first new-side line).
fn hunk_header(line: &str) -> Option<(u64, u64, u32)> {
    let mut parts = line.split(' ');
    if parts.next()? != "@@" {
        return None;
    }
    let range = |text: &str| -> Option<(u64, u64)> {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    let (_, old) = range(parts.next()?.strip_prefix('-')?)?;
    let (start, new) = range(parts.next()?.strip_prefix('+')?)?;
    Some((old, new, u32::try_from(start.max(1)).unwrap_or(u32::MAX)))
}

/// The new-side path of "diff --git a/<old> b/<new>": the split where both sides name the same
/// file (paths with spaces), else the last " b/" (renames; "+++" and "rename to" refine it).
fn git_header_path(rest: &str) -> &str {
    let rest = rest.trim();
    let mut last = None;
    for (i, _) in rest.match_indices(" b/") {
        let (a, b) = (&rest[..i], &rest[i + 1..]);
        if a.strip_prefix("a/")
            .is_some_and(|a| Some(a) == b.strip_prefix("b/"))
        {
            return &b[2..];
        }
        last = Some(i);
    }
    match last {
        Some(i) => &rest[i + 3..],
        None => side_path(rest, "b/"),
    }
}

fn side_path<'a>(path: &'a str, prefix: &str) -> &'a str {
    let path = unquote(path.trim_end());
    path.strip_prefix(prefix).unwrap_or(path)
}

fn unquote(path: &str) -> &str {
    path.strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .unwrap_or(path)
}

fn is_marker(content: &str, marker: &str) -> bool {
    content
        .strip_prefix(marker)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

fn is_placeholder(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let first = lower.chars().next();
    lower.chars().all(|c| Some(c) == first)
        || [
            "your",
            "example",
            "changeme",
            "change-me",
            "replace",
            "placeholder",
            "dummy",
            "sample",
            "xxxx",
            "****",
            "$\u{7b}",
            "{{",
            "<",
            "process.env",
            "redacted",
            "todo",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
}

/// KEY=value in an env file where KEY names a credential and the value is not empty.
fn env_secret(content: &str) -> bool {
    content.split_once('=').is_some_and(|(key, value)| {
        goat2_secret_redaction::is_secret_name(key.trim().trim_start_matches("export "))
            && !value.trim().trim_matches(['"', '\'']).is_empty()
    })
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn extension(path: &str) -> &str {
    file_name(path).rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn is_env_file(path: &str) -> bool {
    let name = file_name(path);
    (name == ".env" || name.starts_with(".env."))
        && ![
            ".example",
            ".sample",
            ".template",
            ".dist",
            ".defaults",
            ".schema",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn is_build_output(path: &str) -> bool {
    let name = file_name(path);
    let parts: Vec<&str> = path.split('/').collect();
    let dirs = &parts[..parts.len().saturating_sub(1)];
    dirs.iter().any(|dir| {
        matches!(*dir, "node_modules" | "__pycache__" | "target" | "dist") || dir.ends_with(".dSYM")
    }) || matches!(name, ".DS_Store" | "Thumbs.db")
        || [
            ".min.js", ".min.css", ".js.map", ".css.map", ".log", ".pyc", ".class",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// The debug-leftover rule an added code line breaks, if any. Prose files, docs and comment
/// lines are never flagged.
fn debug_rule(path: &str, content: &str) -> Option<&'static str> {
    if path.starts_with("docs/") || path.contains("/docs/") {
        return None;
    }
    let trimmed = content.trim_start();
    if ["//", "/*", "*", "#", "--"]
        .iter()
        .any(|comment| trimmed.starts_with(comment))
    {
        return None;
    }
    match extension(path) {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => {
            if optional_regex_is_match(&JS_FOCUSED, content) {
                Some("focused-test")
            } else if optional_regex_is_match(&JS_DEBUGGER, content) {
                Some("debugger-statement")
            } else if optional_regex_is_match(&JS_DEBUG_PRINT, content) {
                Some("debug-print")
            } else {
                None
            }
        }
        "rs" => {
            if optional_regex_is_match(&RUST_DBG, content) {
                Some("debug-macro")
            } else if optional_regex_is_match(&RUST_DEBUG_PRINT, content) {
                Some("debug-print")
            } else {
                None
            }
        }
        "py" => optional_regex_is_match(&PY_DEBUGGER, content).then_some("debugger-statement"),
        "rb" => optional_regex_is_match(&RB_DEBUGGER, content).then_some("debugger-statement"),
        _ => None,
    }
}

/// A short, masked excerpt: token rules, credential assignments, then the shared ruleset.
fn excerpt(content: &str) -> String {
    let mut text = content.trim().to_owned();
    for (_, pattern) in TOKEN_RULES.iter() {
        text = pattern.replace_all(&text, MASK).into_owned();
    }
    if let Some(secret_assignment) = SECRET_ASSIGNMENT.as_ref() {
        text = secret_assignment
            .replace_all(&text, |caps: &regex::Captures<'_>| {
                caps[0].replace(&caps[2], MASK)
            })
            .into_owned();
    }
    if env_secret(&text)
        && let Some((key, _)) = text.split_once('=')
    {
        text = format!("{key}={MASK}");
    }
    text = goat2_secret_redaction::redact_text_with_replacement(&text, MASK);
    if text.chars().count() > MAX_EXCERPT_CHARS {
        text = text.chars().take(MAX_EXCERPT_CHARS).collect::<String>() + "…";
    }
    text
}

#[cfg(test)]
#[path = "merge_proof_tests.rs"]
mod tests;
