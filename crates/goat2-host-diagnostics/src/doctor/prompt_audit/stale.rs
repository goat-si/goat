//! Static, model-free stale-line detection for workspace instruction files (`AGENTS.md`,
//! `CLAUDE.md`, `GEMINI.md`, and overrides).
//!
//! Runs on files of any size, skips fenced code blocks, and flags missing relative local paths,
//! duplicate directive lines, and obvious contradictory directive pairs without leaking instruction
//! body content or modifying files.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::paths::{extract_path_candidates, path_exists_in_workspace, read_confined_regular_text};

/// Minimum normalized length for duplicate-line detection to avoid boilerplate false positives.
const MIN_DUPLICATE_CHARS: usize = 12;

const NEGATIVE_PREFIXES: &[(&str, &str, &str)] = &[
    ("do not ", "", "do not"),
    ("don't ", "", "don't"),
    ("must not ", "", "must not"),
    ("mustn't ", "", "mustn't"),
    ("should not ", "", "should not"),
    ("shouldn't ", "", "shouldn't"),
    ("never ", "", "never"),
    ("avoid using ", "use ", "avoid using"),
    ("avoid ", "", "avoid"),
    ("forbid ", "", "forbid"),
    ("disallow ", "allow ", "disallow"),
    ("disable ", "enable ", "disable"),
];

const POSITIVE_PREFIXES: &[(&str, &str, &str)] = &[
    ("always ", "", "always"),
    ("must ", "", "must"),
    ("should ", "", "should"),
    ("prefer ", "", "prefer"),
    ("only use ", "use ", "only use"),
    ("use ", "use ", "use"),
    ("allow ", "allow ", "allow"),
    ("enable ", "enable ", "enable"),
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
    /// Confining workspace/project root that `path` must remain strictly within.
    pub root: PathBuf,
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

/// Stale findings paired with per-file content hashes so cleanup detects concurrent edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditedWorkspace {
    pub findings: Vec<StaleFinding>,
    pub file_hashes: BTreeMap<String, String>,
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
    verb_label: &'static str,
}

/// Audits workspace instruction files and returns findings without file hashes.
pub fn audit_workspace_files(
    cwd: &Path,
    project_root: Option<&Path>,
    targets: &[AuditTarget],
) -> Vec<StaleFinding> {
    audit_workspace_with_hashes(cwd, project_root, targets).findings
}

/// Audits workspace instruction files and records content hashes for safe TOCTOU-checked cleanup.
pub fn audit_workspace_with_hashes(
    cwd: &Path,
    project_root: Option<&Path>,
    targets: &[AuditTarget],
) -> AuditedWorkspace {
    let mut findings = Vec::new();
    let mut file_hashes = BTreeMap::new();
    let mut seen_rules: HashMap<String, (usize, usize)> = HashMap::new();
    let mut seen_directives: HashMap<String, Vec<DirectiveHit>> = HashMap::new();

    for (file_idx, target) in targets.iter().enumerate() {
        let Some((text, hash)) = read_confined_regular_text(&target.root, &target.path) else {
            continue;
        };
        file_hashes.insert(target.display_path.clone(), hash);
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

    AuditedWorkspace {
        findings,
        file_hashes,
    }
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
    if missing.is_empty() {
        return;
    }
    let removable = !has_existing
        && !is_heading(trimmed)
        && !is_table_row(trimmed)
        && is_single_stale_rule_line(trimmed, &missing);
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

/// Returns true only when the line is a single clause/sentence whose actionable content is tied
/// solely to the missing path(s), never a compound rule mixing a valid directive with a stale path.
fn is_single_stale_rule_line(trimmed: &str, missing: &[String]) -> bool {
    let body = strip_list_prefix(trimmed);
    let masked = mask_inline_code(body);
    if masked.contains(';') || has_multiple_sentences(&masked) {
        return false;
    }
    for sep in [", ", " and ", " && ", " or ", " || "] {
        if body.contains(sep) {
            let has_unrelated_clause = body.split(sep).any(|part| {
                let words = part.split_whitespace().count();
                let mentions_missing = missing.iter().any(|p| part.contains(p.as_str()));
                words >= 3 && !mentions_missing
            });
            if has_unrelated_clause {
                return false;
            }
        }
    }
    true
}

fn mask_inline_code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_code = false;
    for ch in line.chars() {
        if ch == '`' {
            in_code = !in_code;
            out.push(' ');
        } else if !in_code {
            out.push(ch);
        }
    }
    out
}

fn has_multiple_sentences(masked: &str) -> bool {
    for sep in [". ", "! ", "? "] {
        if let Some((_, after)) = masked.split_once(sep)
            && !after.trim().is_empty()
        {
            return true;
        }
    }
    false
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

/// Normalizes whitespace, casing, and trailing sentence punctuation while preserving syntax tokens
/// such as `*` globs and inline backticks so distinct rules cannot collide.
fn collapse_lossless(input: &str) -> String {
    let collapsed = input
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
    let norm = collapse_lossless(body);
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
        let Some((polarity, verb_label, subject)) = parse_directive_clause(raw_clause) else {
            continue;
        };
        let hits = seen.entry(subject).or_default();
        let mut reported_opposing: BTreeSet<(usize, usize)> = BTreeSet::new();
        for earlier in hits.iter().filter(|hit| {
            hit.polarity != polarity && (hit.file_idx != file_idx || hit.line != line_no)
        }) {
            if !reported_opposing.insert((earlier.file_idx, earlier.line)) {
                continue;
            }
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
                    "Contradicts {location} ('{}' vs '{}' on the same rule).",
                    earlier.verb_label, verb_label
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
            verb_label,
        });
    }
}

fn parse_directive_clause(raw_clause: &str) -> Option<(Polarity, &'static str, String)> {
    let norm = collapse_lossless(raw_clause);
    if norm.len() < 6 {
        return None;
    }
    let norm = norm.replace("**", "");
    for &(prefix, canonical_verb, verb_label) in NEGATIVE_PREFIXES {
        if let Some(rest) = norm.strip_prefix(prefix) {
            return canonical_subject(Polarity::Negative, verb_label, canonical_verb, rest);
        }
    }
    for &(prefix, canonical_verb, verb_label) in POSITIVE_PREFIXES {
        if let Some(rest) = norm.strip_prefix(prefix) {
            return canonical_subject(Polarity::Positive, verb_label, canonical_verb, rest);
        }
    }
    None
}

fn canonical_subject(
    polarity: Polarity,
    verb_label: &'static str,
    canonical_verb: &str,
    rest: &str,
) -> Option<(Polarity, &'static str, String)> {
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
    Some((polarity, verb_label, subject))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(dir: &Path, rel: &str, content: &str) -> AuditTarget {
        let root = dir.canonicalize().unwrap();
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, content).unwrap();
        AuditTarget {
            root,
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
    fn avoids_false_positives_and_lossy_collisions() {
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
             - Never match *.rs files here.\n\
             - Never match .rs files here.\n\
             ```md\n\
             - Run `scripts/fictional-example.sh` here.\n\
             - Always use tabs.\n\
             - Never use tabs.\n\
             ```\n",
        );

        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &[agents]);
        assert!(findings.is_empty(), "unexpected findings: {findings:?}");
    }

    #[test]
    fn detects_cross_file_duplicates_all_opposing_directives_and_mixed_lines() {
        let dir = tempfile::tempdir().unwrap();
        let agents = target(
            dir.path(),
            "AGENTS.md",
            "- Always use pnpm for package installs.\n\
             - Must use pnpm for package installs.\n\
             - Keep crates/foo/bar.rs updated.\n\
             - Never force push; also run scripts/old.sh.\n",
        );
        let claude = target(
            dir.path(),
            "CLAUDE.md",
            "- Do not use pnpm for package installs.\n\
             - Keep crates/foo/bar.rs updated.\n",
        );

        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &[agents, claude]);

        let contradictions: Vec<usize> = findings
            .iter()
            .filter(|f| f.file == "CLAUDE.md" && f.kind == StaleKind::Contradiction)
            .filter_map(|f| f.other_line)
            .collect();
        assert_eq!(contradictions, vec![1, 2]);
        assert!(findings.iter().any(|f| {
            f.file == "AGENTS.md"
                && f.line == 4
                && f.kind == StaleKind::MissingPath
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
