//! Static, model-free stale-line detection for workspace instruction files (`AGENTS.md`,
//! `CLAUDE.md`, `GEMINI.md`, and overrides).
//!
//! Runs on files of any size, skips fenced code blocks, and flags missing relative local paths,
//! duplicate directive lines, and obvious contradictory directive pairs without modifying files.

use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Instruction files larger than this are skipped by content scanning to keep audits bounded.
const MAX_SCAN_BYTES: u64 = 2 * 1024 * 1024;
/// Minimum normalized length for duplicate-line detection to avoid boilerplate false positives.
const MIN_DUPLICATE_CHARS: usize = 12;
/// Maximum snippet characters included in a finding's detail string.
const MAX_SNIPPET_CHARS: usize = 80;

const FILE_EXTENSIONS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "cmd",
    "md",
    "mdx",
    "txt",
    "rst",
    "rs",
    "ts",
    "tsx",
    "js",
    "jsx",
    "mjs",
    "cjs",
    "py",
    "rb",
    "go",
    "java",
    "kt",
    "kts",
    "swift",
    "c",
    "cc",
    "cpp",
    "h",
    "hpp",
    "json",
    "jsonc",
    "toml",
    "yaml",
    "yml",
    "xml",
    "html",
    "css",
    "scss",
    "sql",
    "lock",
    "cfg",
    "conf",
    "ini",
    "proto",
    "graphql",
    "mk",
    "gradle",
    "plist",
    "dockerfile",
];

const WORKSPACE_PREFIXES: &[&str] = &[
    "scripts/",
    "docs/",
    "crates/",
    "apps/",
    "packages/",
    "src/",
    "tests/",
    "bin/",
    "tools/",
    "config/",
    ".github/",
    ".agents/",
    ".claude/",
    ".codex/",
];

const EXTENSIONLESS_NAMES: &[&str] = &[
    "Makefile",
    "Dockerfile",
    "Justfile",
    "Procfile",
    "LICENSE",
    "README",
];

const DOMAIN_TLDS: &[&str] = &[
    "com", "org", "net", "io", "dev", "ai", "co", "app", "edu", "gov", "gg", "me", "xyz",
];

const IGNORED_PATH_ROOTS: &[&str] = &["target/", "node_modules/", ".git/"];

const NEGATIVE_PREFIXES: &[(&str, &str)] = &[
    ("do not ", ""),
    ("don't ", ""),
    ("must not ", ""),
    ("mustn't ", ""),
    ("should not ", ""),
    ("shouldn't ", ""),
    ("never ", ""),
    ("avoid using ", "use "),
    ("avoid ", ""),
    ("forbid ", ""),
    ("disallow ", "allow "),
    ("disable ", "enable "),
];

const POSITIVE_PREFIXES: &[(&str, &str)] = &[
    ("always ", ""),
    ("must ", ""),
    ("should ", ""),
    ("prefer ", ""),
    ("only use ", "use "),
    ("use ", "use "),
    ("allow ", "allow "),
    ("enable ", "enable "),
];

/// Category of stale-line finding in a workspace instruction file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StaleKind {
    MissingPath,
    DuplicateLine,
    Contradiction,
}

impl StaleKind {
    pub fn check_id(self) -> &'static str {
        match self {
            Self::MissingPath => "prompt.stale.missingPath",
            Self::DuplicateLine => "prompt.stale.duplicateLine",
            Self::Contradiction => "prompt.stale.contradiction",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MissingPath => "missing-path",
            Self::DuplicateLine => "duplicate-line",
            Self::Contradiction => "contradiction",
        }
    }
}

/// One workspace instruction file selected for content auditing and optional cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditTarget {
    pub path: PathBuf,
    pub display_path: String,
}

/// A structured stale-line finding inside a workspace instruction file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleFinding {
    pub file: String,
    pub line: usize,
    pub kind: StaleKind,
    pub detail: String,
    pub suggested_fix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_line: Option<usize>,
    /// True only when removing this single line is unambiguous and preserves valid rules.
    pub auto_removable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Polarity {
    Positive,
    Negative,
}

#[derive(Debug, Clone)]
struct DirectiveHit {
    file_idx: usize,
    line: usize,
    polarity: Polarity,
    clause: String,
}

/// Audits workspace instruction files for missing local paths, duplicate rules, and contradictions.
pub fn audit_workspace_files(
    cwd: &Path,
    project_root: Option<&Path>,
    targets: &[AuditTarget],
) -> Vec<StaleFinding> {
    let mut findings = Vec::new();
    let mut seen_rules: HashMap<String, (usize, usize)> = HashMap::new();
    let mut seen_directives: HashMap<String, Vec<DirectiveHit>> = HashMap::new();

    for (file_idx, target) in targets.iter().enumerate() {
        let Some(text) = read_regular_text(&target.path) else {
            continue;
        };
        let file_dir = target.path.parent().unwrap_or(cwd);
        let mut fence: Option<(char, usize)> = None;

        for (zero_idx, raw_line) in text.lines().enumerate() {
            let line_no = zero_idx + 1;
            if update_fence(raw_line, &mut fence) || fence.is_some() {
                continue;
            }
            let trimmed = raw_line.trim();
            if trimmed.is_empty()
                || is_html_comment(trimmed)
                || is_horizontal_rule(trimmed)
                || is_table_separator(trimmed)
            {
                continue;
            }

            if is_heading(trimmed) || is_table_row(trimmed) {
                check_missing_paths(
                    &target.display_path,
                    line_no,
                    trimmed,
                    file_dir,
                    cwd,
                    project_root,
                    &mut findings,
                );
                continue;
            }

            if let Some(norm) = normalize_rule_line(trimmed) {
                if let Some(&(first_file, first_line)) = seen_rules.get(&norm) {
                    let same_file = first_file == file_idx;
                    let other_file = targets[first_file].display_path.clone();
                    let detail = if same_file {
                        format!("Duplicate rule line (already stated on line {first_line}).")
                    } else {
                        format!(
                            "Duplicate rule line (already stated in {other_file}:{first_line})."
                        )
                    };
                    let suggested_fix = if same_file {
                        "Remove the duplicate line.".to_owned()
                    } else {
                        format!("Consolidate the duplicate rule with {other_file}:{first_line}.")
                    };
                    findings.push(StaleFinding {
                        file: target.display_path.clone(),
                        line: line_no,
                        kind: StaleKind::DuplicateLine,
                        detail,
                        suggested_fix,
                        missing_path: None,
                        other_file: Some(other_file),
                        other_line: Some(first_line),
                        auto_removable: same_file,
                    });
                    continue;
                }
                seen_rules.insert(norm, (file_idx, line_no));
            }

            check_missing_paths(
                &target.display_path,
                line_no,
                trimmed,
                file_dir,
                cwd,
                project_root,
                &mut findings,
            );

            check_contradictions(
                targets,
                file_idx,
                line_no,
                trimmed,
                &mut seen_directives,
                &mut findings,
            );
        }
    }

    findings
}

/// Reads a bounded regular UTF-8 file; refuses symlinks, FIFOs, directories, and oversized files.
pub(crate) fn read_regular_text(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_SCAN_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn update_fence(line: &str, fence: &mut Option<(char, usize)>) -> bool {
    let trimmed = line.trim_start();
    let Some(first) = trimmed.chars().next().filter(|&c| c == '`' || c == '~') else {
        return false;
    };
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return false;
    }
    match *fence {
        None => {
            *fence = Some((first, count));
            true
        }
        Some((open_char, open_len))
            if open_char == first && count >= open_len && trimmed[count..].trim().is_empty() =>
        {
            *fence = None;
            true
        }
        _ => false,
    }
}

fn is_heading(trimmed: &str) -> bool {
    trimmed.starts_with('#')
}

fn is_html_comment(trimmed: &str) -> bool {
    trimmed.starts_with("<!--") && trimmed.ends_with("-->")
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let chars: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3 && chars.iter().all(|&c| c == '-' || c == '*' || c == '_')
}

fn is_table_separator(trimmed: &str) -> bool {
    trimmed.contains('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn is_table_row(trimmed: &str) -> bool {
    trimmed.starts_with('|') && trimmed.ends_with('|')
}

fn check_missing_paths(
    display_path: &str,
    line_no: usize,
    trimmed: &str,
    file_dir: &Path,
    cwd: &Path,
    project_root: Option<&Path>,
    findings: &mut Vec<StaleFinding>,
) {
    let candidates = extract_path_candidates(trimmed);
    if candidates.is_empty() {
        return;
    }
    let mut missing = Vec::new();
    let mut has_existing = false;
    for candidate in candidates {
        if path_exists_in_workspace(&candidate, file_dir, cwd, project_root) {
            has_existing = true;
        } else {
            missing.push(candidate);
        }
    }
    let removable = !has_existing && !is_heading(trimmed) && !is_table_row(trimmed);
    for path in missing {
        findings.push(StaleFinding {
            file: display_path.to_owned(),
            line: line_no,
            kind: StaleKind::MissingPath,
            detail: format!("Referenced local path `{path}` does not exist."),
            suggested_fix: format!("Update or remove the stale reference to `{path}`."),
            missing_path: Some(path),
            other_file: None,
            other_line: None,
            auto_removable: removable,
        });
    }
}

fn path_exists_in_workspace(
    rel: &str,
    file_dir: &Path,
    cwd: &Path,
    project_root: Option<&Path>,
) -> bool {
    let rel_path = Path::new(rel);
    if file_dir.join(rel_path).exists() || cwd.join(rel_path).exists() {
        return true;
    }
    project_root.is_some_and(|root| root.join(rel_path).exists())
}

fn extract_path_candidates(line: &str) -> Vec<String> {
    let mut raw_tokens = Vec::new();
    let mut outside_code = String::with_capacity(line.len());

    let mut rest = line;
    while let Some(start) = rest.find('`') {
        outside_code.push_str(&rest[..start]);
        outside_code.push(' ');
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            outside_code.push_str(after);
            rest = "";
            break;
        };
        let span = &after[..end];
        for token in span.split_whitespace() {
            raw_tokens.push(token.to_owned());
        }
        rest = &after[end + 1..];
    }
    outside_code.push_str(rest);

    // Extract markdown link targets `[text](target)` before tokenizing plain prose.
    let mut plain = String::with_capacity(outside_code.len());
    let mut cursor = outside_code.as_str();
    while let Some(mid) = cursor.find("](") {
        plain.push_str(&cursor[..mid]);
        plain.push(' ');
        let after = &cursor[mid + 2..];
        let Some(close) = after.find(')') else {
            plain.push_str(after);
            cursor = "";
            break;
        };
        let target = after[..close].trim().trim_matches(|c| c == '<' || c == '>');
        if let Some(first) = target.split_whitespace().next() {
            raw_tokens.push(first.to_owned());
        }
        cursor = &after[close + 1..];
    }
    plain.push_str(cursor);

    for token in plain.split_whitespace() {
        raw_tokens.push(token.to_owned());
    }

    let mut unique = BTreeSet::new();
    let mut ordered = Vec::new();
    for raw in raw_tokens {
        if let Some(candidate) = normalize_local_path_candidate(&raw)
            && unique.insert(candidate.clone())
        {
            ordered.push(candidate);
        }
    }
    ordered
}

fn normalize_local_path_candidate(raw: &str) -> Option<String> {
    let stripped = raw.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '"' | '\'' | '`'
        )
    });
    let stripped = stripped.trim_end_matches(['.', ':']);
    if stripped.is_empty() {
        return None;
    }

    // Reject URLs, schemes, scoped packages, email/git refs, flags, and absolute/home paths.
    let lower = stripped.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("mailto:")
        || lower.starts_with("www.")
        || stripped.starts_with('-')
        || stripped.starts_with('/')
        || stripped.starts_with('\\')
        || stripped.starts_with('~')
        || stripped.contains('@')
    {
        return None;
    }

    // Strip markdown anchor (`#...`) and optional `:line[:col]` suffix.
    let no_anchor = stripped.split('#').next().unwrap_or(stripped);
    let no_line = strip_line_col_suffix(no_anchor);
    if no_line.is_empty() {
        return None;
    }

    // Reject globs, template placeholders, shell variables, ellipses, and Windows drive paths.
    if no_line.contains("...")
        || no_line.contains(':')
        || no_line.chars().any(|c| {
            matches!(
                c,
                '<' | '>' | '{' | '}' | '$' | '*' | '?' | '[' | ']' | '|' | '~' | '%' | '\\'
            )
        })
    {
        return None;
    }

    let explicit_dot_slash = no_line.starts_with("./");
    let rel = no_line.strip_prefix("./").unwrap_or(no_line);
    if rel.is_empty()
        || (!explicit_dot_slash && !rel.contains('/'))
        || rel.contains("//")
        || rel.ends_with('/')
        || !rel
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
    {
        return None;
    }

    // Skip parent traversal and generated build/cache roots.
    if Path::new(rel).components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    if IGNORED_PATH_ROOTS.iter().any(|root| rel.starts_with(root)) {
        return None;
    }

    // Reject schemeless URLs like `github.com/org/repo/file.rs`.
    let first_seg = rel.split('/').next().unwrap_or_default();
    if looks_like_domain(first_seg) {
        return None;
    }

    let file_name = rel.rsplit('/').next().unwrap_or_default();
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return None;
    }

    let has_known_ext = has_recognized_extension(file_name);
    let is_known_workspace_file = WORKSPACE_PREFIXES.iter().any(|p| rel.starts_with(p))
        && (has_known_ext || EXTENSIONLESS_NAMES.contains(&file_name));

    if explicit_dot_slash || has_known_ext || is_known_workspace_file {
        Some(rel.to_owned())
    } else {
        None
    }
}

fn strip_line_col_suffix(s: &str) -> &str {
    let mut cur = s;
    for _ in 0..2 {
        let Some((prefix, tail)) = cur.rsplit_once(':') else {
            break;
        };
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
            cur = prefix;
        } else {
            break;
        }
    }
    cur
}

fn looks_like_domain(seg: &str) -> bool {
    if seg.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Some((_, tld)) = seg.rsplit_once('.') else {
        return false;
    };
    DOMAIN_TLDS
        .iter()
        .any(|known| tld.eq_ignore_ascii_case(known))
}

fn has_recognized_extension(file_name: &str) -> bool {
    let Some((stem, ext)) = file_name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || !ext.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    FILE_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

fn strip_list_prefix(trimmed: &str) -> &str {
    let mut s = trimmed;
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
    {
        s = rest.trim_start();
    } else {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Some(after) = s[digits..]
                .strip_prefix(". ")
                .or_else(|| s[digits..].strip_prefix(") "))
        {
            s = after.trim_start();
        }
    }
    if let Some(rest) = s
        .strip_prefix("[ ] ")
        .or_else(|| s.strip_prefix("[x] "))
        .or_else(|| s.strip_prefix("[X] "))
    {
        s = rest.trim_start();
    }
    s
}

fn collapse_normalized(input: &str) -> String {
    let cleaned: String = input.chars().filter(|&c| c != '`' && c != '*').collect();
    let collapsed = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    collapsed
        .trim_end_matches(['.', ';', ':'])
        .trim()
        .to_owned()
}

fn normalize_rule_line(trimmed: &str) -> Option<String> {
    let body = strip_list_prefix(trimmed);
    let norm = collapse_normalized(body);
    let word_count = norm.split_whitespace().count();
    if norm.chars().count() < MIN_DUPLICATE_CHARS || word_count < 2 {
        return None;
    }
    Some(norm)
}

fn check_contradictions(
    targets: &[AuditTarget],
    file_idx: usize,
    line_no: usize,
    trimmed: &str,
    seen: &mut HashMap<String, Vec<DirectiveHit>>,
    findings: &mut Vec<StaleFinding>,
) {
    let body = strip_list_prefix(trimmed);
    for raw_clause in body.split(';') {
        let raw_clause = raw_clause.trim();
        let Some((polarity, subject)) = parse_directive_clause(raw_clause) else {
            continue;
        };
        let clause_snippet = truncate_snippet(raw_clause);
        let hits = seen.entry(subject).or_default();
        if let Some(earlier) = hits.iter().find(|hit| {
            hit.polarity != polarity && (hit.file_idx != file_idx || hit.line != line_no)
        }) {
            let other_file = targets[earlier.file_idx].display_path.clone();
            let location = if earlier.file_idx == file_idx {
                format!("line {}", earlier.line)
            } else {
                format!("{other_file}:{}", earlier.line)
            };
            findings.push(StaleFinding {
                file: targets[file_idx].display_path.clone(),
                line: line_no,
                kind: StaleKind::Contradiction,
                detail: format!(
                    "Contradicts {location}: '{}' vs '{}'.",
                    earlier.clause, clause_snippet
                ),
                suggested_fix: format!(
                    "Resolve the contradiction between {location} and line {line_no} explicitly; auto-cleanup will not delete either line."
                ),
                missing_path: None,
                other_file: Some(other_file),
                other_line: Some(earlier.line),
                auto_removable: false,
            });
        }
        hits.push(DirectiveHit {
            file_idx,
            line: line_no,
            polarity,
            clause: clause_snippet,
        });
    }
}

fn parse_directive_clause(raw_clause: &str) -> Option<(Polarity, String)> {
    let norm = collapse_normalized(raw_clause);
    if norm.len() < 6 {
        return None;
    }
    for &(prefix, canonical_verb) in NEGATIVE_PREFIXES {
        if let Some(rest) = norm.strip_prefix(prefix) {
            return canonical_subject(Polarity::Negative, canonical_verb, rest);
        }
    }
    for &(prefix, canonical_verb) in POSITIVE_PREFIXES {
        if let Some(rest) = norm.strip_prefix(prefix) {
            return canonical_subject(Polarity::Positive, canonical_verb, rest);
        }
    }
    None
}

fn canonical_subject(
    polarity: Polarity,
    canonical_verb: &str,
    rest: &str,
) -> Option<(Polarity, String)> {
    let rest = rest.trim();
    if rest.chars().count() < 4 {
        return None;
    }
    if matches!(rest, "it" | "this" | "that" | "them" | "those") {
        return None;
    }
    let subject = if canonical_verb.is_empty() {
        rest.to_owned()
    } else {
        format!("{canonical_verb}{rest}")
    };
    Some((polarity, subject))
}

fn truncate_snippet(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_end_matches('.');
    if trimmed.chars().count() <= MAX_SNIPPET_CHARS {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(MAX_SNIPPET_CHARS - 1).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(dir: &Path, rel: &str, content: &str) -> AuditTarget {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, content).unwrap();
        AuditTarget {
            path,
            display_path: rel.to_owned(),
        }
    }

    #[test]
    fn detects_issue_7395_example_on_small_file() {
        let dir = tempfile::tempdir().unwrap();
        let agents = target(
            dir.path(),
            "AGENTS.md",
            "# Rules\n\
             - Run `scripts/check-old.sh` before every commit.\n\
             - Always squash merge.\n\
             - Read docs/setup-2024.md first.\n\
             - Never squash merge; use merge commits.\n\
             - Run `scripts/check-old.sh` before every commit.\n",
        );

        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &[agents]);

        assert_eq!(findings.len(), 4, "expected 4 findings: {findings:?}");
        assert!(findings.iter().any(|f| {
            f.line == 2
                && f.kind == StaleKind::MissingPath
                && f.missing_path.as_deref() == Some("scripts/check-old.sh")
                && f.auto_removable
        }));
        assert!(findings.iter().any(|f| {
            f.line == 4
                && f.kind == StaleKind::MissingPath
                && f.missing_path.as_deref() == Some("docs/setup-2024.md")
                && f.auto_removable
        }));
        assert!(findings.iter().any(|f| {
            f.line == 5
                && f.kind == StaleKind::Contradiction
                && f.other_line == Some(3)
                && !f.auto_removable
        }));
        assert!(findings.iter().any(|f| {
            f.line == 6
                && f.kind == StaleKind::DuplicateLine
                && f.other_line == Some(2)
                && f.auto_removable
        }));
    }

    #[test]
    fn avoids_false_positives_on_urls_globs_placeholders_fences_and_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
        std::fs::write(dir.path().join("scripts/real.sh"), "#!/bin/sh\n").unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/guide.md"), "# Guide\n").unwrap();

        let agents = target(
            dir.path(),
            "AGENTS.md",
            "# Valid Rules\n\
             - Run `scripts/real.sh` and read [guide](docs/guide.md#section-1).\n\
             - See https://example.com/docs/missing.md and github.com/org/repo/blob/main/a.rs.\n\
             - Keep `docs/<topic>.md`, `crates/*/Cargo.toml`, and `src/{a,b}.rs` tidy.\n\
             - Support iOS/Android and Light/Dark themes across P0/P1 reviews.\n\
             - Use `scripts/real.sh` for checks.\n\
             ```md\n\
             - Run `scripts/fictional-example.sh` here.\n\
             - Always use tabs.\n\
             - Never use tabs.\n\
             - Run `scripts/fictional-example.sh` here.\n\
             ```\n",
        );

        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &[agents]);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");
    }

    #[test]
    fn detects_cross_file_duplicates_and_use_contradictions() {
        let dir = tempfile::tempdir().unwrap();
        let agents = target(
            dir.path(),
            "AGENTS.md",
            "- Use pnpm for all package installs.\n\
             - Keep crates/foo/bar.rs updated.\n",
        );
        let claude = target(
            dir.path(),
            "CLAUDE.md",
            "- Do not use pnpm for all package installs.\n\
             - Keep crates/foo/bar.rs updated.\n",
        );

        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &[agents, claude]);

        assert!(findings.iter().any(|f| {
            f.file == "CLAUDE.md"
                && f.line == 1
                && f.kind == StaleKind::Contradiction
                && f.other_file.as_deref() == Some("AGENTS.md")
                && f.other_line == Some(1)
                && !f.auto_removable
        }));
        assert!(findings.iter().any(|f| {
            f.file == "CLAUDE.md"
                && f.line == 2
                && f.kind == StaleKind::DuplicateLine
                && f.other_file.as_deref() == Some("AGENTS.md")
                && !f.auto_removable
        }));
    }
}
