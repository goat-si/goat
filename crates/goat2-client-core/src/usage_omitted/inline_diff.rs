// Parity-Pair: packages/goat2-client/src/work-log/fileChangeDiff.ts
//! R-20F bounded 400-line `file_change` inline diff extractor (iOS `ThreadInlineFileDiffExtractor`
//! & Android `FileChangeInlineDiffExtractor` / RN `fileChangeDiff.ts` parity).

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::omitted_parsers::{bool_any, non_empty_str_any, u32_opt_any, unwrap_turn_item_objects};
use super::{INLINE_DIFF_MAX_LINES, UsageOmittedError};

/// Resolution status of `file_change` inline diff extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeInlineDiffStatus {
    Loaded,
    OmittedNeedsFetch,
    Failed,
    Empty,
}

/// Extracted and bounded `file_change` inline diff record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChangeInlineDiffResult {
    pub status: FileChangeInlineDiffStatus,
    pub display_path: String,
    pub changed_paths: Vec<String>,
    pub patch: Option<String>,
    pub rendered_lines: Vec<String>,
    pub total_lines: u32,
    pub hunk_line_count: u32,
    pub truncated: bool,
    pub exceeds_inline_limit: bool,
    pub patch_omitted: bool,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    pub failure_detail: Option<String>,
    pub empty_note: Option<String>,
}

/// Sections of a multi-file patch chosen by [`extract_file_patch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatchExtraction {
    /// `true` only when a requested path matched a section, so `patch` holds the matching files.
    pub matched: bool,
    /// The matching sections, or the whole patch when `matched` is `false`.
    pub patch: String,
}

/// Counts diff lines inside `@@` hunks (or total lines when no `@@` hunk header exists),
/// mirroring RN `inlineDiffLineCount` (`packages/goat2-client/src/work-log/fileChangeDiff.ts:19-21`).
pub fn inline_diff_line_count(patch: &str) -> u32 {
    if patch.trim().is_empty() {
        return 0;
    }
    let normalized = normalize_line_endings(patch);
    let cleaned = strip_trailing_newlines(&normalized);
    let (mut saw_hunk, mut in_hunk) = (false, false);
    let (mut hunk_lines, mut total_lines): (u32, u32) = (0, 0);

    for line in cleaned.split('\n') {
        total_lines = total_lines.saturating_add(1);
        if line.starts_with("diff --git ") {
            in_hunk = false;
        } else if line.starts_with("@@") {
            saw_hunk = true;
            in_hunk = true;
        } else if in_hunk {
            hunk_lines = hunk_lines.saturating_add(1);
        }
    }
    if saw_hunk { hunk_lines } else { total_lines }
}

/// Extracts the git diff section(s) of `target_paths` from a multi-file git patch in patch order,
/// preserving trailing blank context lines (`" "`) and decoding git C-style quoted paths. A path
/// with several sections (a git type change) yields all of them.
///
/// When nothing matches, or no path is requested, `patch` is the whole input and `matched` is
/// `false`. That text is right only for a patch known to hold one edit's own files. A caller that
/// searches a turn or checkpoint diff must drop it, or it shows another file's changes.
///
/// Patch paths start at the repository root, which this function does not know. An absolute path
/// inside `workspace_root` therefore matches its workspace-relative path, or that path below a folder
/// the workspace path ends with. If the patch holds both files, neither is reported as a match. A
/// relative path, or an absolute one when the root is unknown or elsewhere, matches by its trailing
/// components.
pub fn extract_file_patch(
    patch: &str,
    target_paths: &[String],
    workspace_root: Option<&str>,
) -> FilePatchExtraction {
    let unmatched = |patch: String| FilePatchExtraction {
        matched: false,
        patch,
    };
    if patch.trim().is_empty() {
        return unmatched(String::new());
    }
    let normalized = normalize_line_endings(patch);
    let sections = parse_git_sections(&normalized);
    if sections.is_empty() {
        return unmatched(strip_trailing_newlines(&normalized).to_owned());
    }

    let matched_indices: BTreeSet<usize> = target_paths
        .iter()
        .map(|target| target.trim())
        .filter(|target| !target.is_empty())
        .flat_map(|target| matching_section_indices(&sections, target, workspace_root))
        .collect();
    let join = |chosen: Vec<&str>| chosen.join("\n");
    if matched_indices.is_empty() {
        return unmatched(join(
            sections.iter().map(|s| s.raw_section.as_str()).collect(),
        ));
    }
    FilePatchExtraction {
        matched: true,
        patch: join(
            matched_indices
                .into_iter()
                .filter_map(|i| sections.get(i).map(|s| s.raw_section.as_str()))
                .collect(),
        ),
    }
}

/// Parses a `file_change` wire item or `get_turn_item` reply and extracts a bounded (400-line
/// default) unified diff, handling `patchOmitted`, failed edits, `changes[].diff`, git-quoted
/// paths, and workspace-relative display paths.
pub fn parse_file_change_inline_diff_json(
    raw_json: &str,
    target_paths: &[String],
    fallback_display_path: Option<&str>,
    workspace_root: Option<&str>,
    max_lines: Option<u32>,
    is_fetched_turn_item: bool,
) -> Result<FileChangeInlineDiffResult, UsageOmittedError> {
    UsageOmittedError::check_payload_len(raw_json)?;
    let cap = max_lines.unwrap_or(INLINE_DIFF_MAX_LINES).max(1);
    let trimmed = raw_json.trim();

    if trimmed.is_empty() {
        return Ok(empty_diff_result(
            fallback_display_path,
            target_paths,
            workspace_root,
            "Diff unavailable for this edit.",
        ));
    }

    let root_obj = match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(obj)) => obj,
        Ok(Value::String(text)) if is_fetched_turn_item && !text.trim().is_empty() => {
            return Ok(build_loaded_diff_result(
                &text,
                target_paths,
                fallback_display_path,
                workspace_root,
                cap,
                None,
                None,
            ));
        }
        Ok(_) => {
            return Ok(empty_diff_result(
                fallback_display_path,
                target_paths,
                workspace_root,
                "Diff unavailable for this edit.",
            ));
        }
        Err(_) => {
            if !is_fetched_turn_item {
                return Err(UsageOmittedError::invalid_json(
                    "file_change item must be a JSON object",
                ));
            }
            return Ok(build_loaded_diff_result(
                raw_json,
                target_paths,
                fallback_display_path,
                workspace_root,
                cap,
                None,
                None,
            ));
        }
    };

    let (item_obj, body_obj) = unwrap_turn_item_objects(&root_obj);
    let changed_paths = extract_file_change_paths(body_obj, item_obj);
    let effective_targets = if target_paths.is_empty() {
        changed_paths.clone()
    } else {
        target_paths.to_vec()
    };
    let additions =
        u32_opt_any(body_obj, &["additions"]).or_else(|| u32_opt_any(item_obj, &["additions"]));
    let deletions =
        u32_opt_any(body_obj, &["deletions"]).or_else(|| u32_opt_any(item_obj, &["deletions"]));

    let status_raw = non_empty_str_any(body_obj, &["status"])
        .or_else(|| non_empty_str_any(item_obj, &["status"]))
        .unwrap_or("")
        .to_ascii_lowercase();
    let failed = matches!(status_raw.as_str(), "failed" | "error")
        || bool_any(body_obj, &["isError", "is_error"])
        || bool_any(item_obj, &["isError", "is_error"]);
    let display_path =
        resolve_display_path(&effective_targets, fallback_display_path, workspace_root);

    if failed {
        return Ok(FileChangeInlineDiffResult {
            status: FileChangeInlineDiffStatus::Failed,
            display_path,
            changed_paths,
            patch: None,
            rendered_lines: Vec::new(),
            total_lines: 0,
            hunk_line_count: 0,
            truncated: false,
            exceeds_inline_limit: false,
            patch_omitted: false,
            additions,
            deletions,
            failure_detail: extract_file_change_failure_detail(body_obj)
                .or_else(|| extract_file_change_failure_detail(item_obj)),
            empty_note: None,
        });
    }

    let raw_patch_omitted = bool_any(body_obj, &["patchOmitted", "patch_omitted"])
        || bool_any(item_obj, &["patchOmitted", "patch_omitted"]);
    let honor_omitted = !is_fetched_turn_item && raw_patch_omitted;

    let raw_patch = extract_inline_file_patch_from_obj(
        body_obj,
        honor_omitted,
        &effective_targets,
        workspace_root,
    )
    .or_else(|| {
        (!std::ptr::eq(body_obj, item_obj))
            .then(|| {
                extract_inline_file_patch_from_obj(
                    item_obj,
                    honor_omitted,
                    &effective_targets,
                    workspace_root,
                )
            })
            .flatten()
    });

    let Some(patch_str) = raw_patch else {
        return Ok(FileChangeInlineDiffResult {
            status: if honor_omitted {
                FileChangeInlineDiffStatus::OmittedNeedsFetch
            } else {
                FileChangeInlineDiffStatus::Empty
            },
            display_path,
            changed_paths,
            patch: None,
            rendered_lines: Vec::new(),
            total_lines: 0,
            hunk_line_count: 0,
            truncated: false,
            exceeds_inline_limit: false,
            patch_omitted: honor_omitted,
            additions,
            deletions,
            failure_detail: None,
            empty_note: (!honor_omitted).then(|| "Diff unavailable for this edit.".to_owned()),
        });
    };

    let mut result = build_loaded_diff_result(
        &patch_str,
        &effective_targets,
        fallback_display_path,
        workspace_root,
        cap,
        additions,
        deletions,
    );
    if !changed_paths.is_empty() {
        result.changed_paths = changed_paths;
    }
    Ok(result)
}

pub(crate) fn extract_file_change_failure_detail(obj: &Map<String, Value>) -> Option<String> {
    ["diffStr", "diff_str", "diff", "patch", "error", "message"]
        .iter()
        .find_map(|&k| {
            obj.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
        })
}

pub(crate) fn extract_inline_file_patch_from_obj(
    obj: &Map<String, Value>,
    patch_omitted: bool,
    target_paths: &[String],
    workspace_root: Option<&str>,
) -> Option<String> {
    if let Some(patch) = obj
        .get("patch")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return Some(patch.to_owned());
    }
    if !patch_omitted {
        for key in ["diffStr", "diff_str", "diff"] {
            if let Some(d) = obj
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                return Some(d.to_owned());
            }
        }
    }
    if let Some(changes) = obj.get("changes").and_then(Value::as_array) {
        let root = workspace_root
            .map(normalize_diff_path)
            .filter(|r| !r.is_empty());
        let normalized_targets: Vec<String> = target_paths
            .iter()
            .map(|t| {
                let norm = normalize_diff_path(t);
                if let Some(ref r) = root {
                    let prefix = format!("{}/", workspace_prefix_key(r));
                    if workspace_prefix_key(&norm).starts_with(&prefix) {
                        return norm[r.len() + 1..].to_owned();
                    }
                }
                norm
            })
            .filter(|t| !t.is_empty())
            .collect();

        let mut matched = Vec::new();
        let mut all = Vec::new();
        for change in changes {
            let Some(co) = change.as_object() else {
                continue;
            };
            let diff_text = if let Some(p) = co
                .get("patch")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                Some(strip_trailing_newlines(p).to_owned())
            } else if !patch_omitted {
                ["diff", "diffStr", "diff_str"].iter().find_map(|key| {
                    co.get(*key)
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|d| strip_trailing_newlines(d).to_owned())
                })
            } else {
                None
            };
            let Some(cleaned) = diff_text else {
                continue;
            };
            if !normalized_targets.is_empty()
                && let Some(raw_path) = non_empty_str_any(co, &["path"])
            {
                let mut norm_path = normalize_diff_path(raw_path);
                if let Some(ref r) = root {
                    let prefix = format!("{}/", workspace_prefix_key(r));
                    if workspace_prefix_key(&norm_path).starts_with(&prefix) {
                        norm_path = norm_path[r.len() + 1..].to_owned();
                    }
                }
                if !norm_path.is_empty()
                    && normalized_targets.iter().any(|t| {
                        t == &norm_path
                            || t.ends_with(&format!("/{norm_path}"))
                            || norm_path.ends_with(&format!("/{t}"))
                    })
                {
                    matched.push(cleaned.clone());
                }
            }
            all.push(cleaned);
        }
        let chosen = if !matched.is_empty() { matched } else { all };
        if !chosen.is_empty() {
            return Some(chosen.join("\n"));
        }
    }
    None
}

fn build_loaded_diff_result(
    raw_patch: &str,
    target_paths: &[String],
    fallback_display_path: Option<&str>,
    workspace_root: Option<&str>,
    cap: u32,
    additions: Option<u32>,
    deletions: Option<u32>,
) -> FileChangeInlineDiffResult {
    // An edit's own patch holds only its files, so the unmatched fallback is still this edit.
    let extracted = extract_file_patch(raw_patch, target_paths, workspace_root).patch;
    let display_path = resolve_display_path(target_paths, fallback_display_path, workspace_root);
    if extracted.trim().is_empty() {
        return FileChangeInlineDiffResult {
            status: FileChangeInlineDiffStatus::Empty,
            display_path,
            changed_paths: target_paths.to_vec(),
            patch: None,
            rendered_lines: Vec::new(),
            total_lines: 0,
            hunk_line_count: 0,
            truncated: false,
            exceeds_inline_limit: false,
            patch_omitted: false,
            additions,
            deletions,
            failure_detail: None,
            empty_note: Some("No line changes.".to_owned()),
        };
    }

    let all_lines: Vec<&str> = extracted.split('\n').collect();
    let total_lines = u32::try_from(all_lines.len()).unwrap_or(u32::MAX);
    let hunk_line_count = inline_diff_line_count(&extracted);
    let cap_usize = usize::try_from(cap).unwrap_or(INLINE_DIFF_MAX_LINES as usize);
    let truncated = all_lines.len() > cap_usize;
    let exceeds_inline_limit = hunk_line_count > cap;
    let rendered_lines = all_lines
        .into_iter()
        .take(cap_usize)
        .map(ToOwned::to_owned)
        .collect();

    FileChangeInlineDiffResult {
        status: FileChangeInlineDiffStatus::Loaded,
        display_path,
        changed_paths: target_paths.to_vec(),
        patch: Some(extracted),
        rendered_lines,
        total_lines,
        hunk_line_count,
        truncated,
        exceeds_inline_limit,
        patch_omitted: false,
        additions,
        deletions,
        failure_detail: None,
        empty_note: None,
    }
}

fn empty_diff_result(
    fallback_display_path: Option<&str>,
    target_paths: &[String],
    workspace_root: Option<&str>,
    note: &str,
) -> FileChangeInlineDiffResult {
    FileChangeInlineDiffResult {
        status: FileChangeInlineDiffStatus::Empty,
        display_path: resolve_display_path(target_paths, fallback_display_path, workspace_root),
        changed_paths: target_paths.to_vec(),
        patch: None,
        rendered_lines: Vec::new(),
        total_lines: 0,
        hunk_line_count: 0,
        truncated: false,
        exceeds_inline_limit: false,
        patch_omitted: false,
        additions: None,
        deletions: None,
        failure_detail: None,
        empty_note: Some(note.to_owned()),
    }
}

struct ParsedPatchSection {
    old_path: Option<String>,
    new_path: Option<String>,
    raw_section: String,
}

fn extract_file_change_paths(
    body_obj: &Map<String, Value>,
    item_obj: &Map<String, Value>,
) -> Vec<String> {
    let (mut paths, mut seen) = (Vec::new(), BTreeSet::new());
    let mut push = |raw: &str| {
        let t = raw.trim();
        if !t.is_empty() && seen.insert(t.to_owned()) {
            paths.push(t.to_owned());
        }
    };
    for obj in [body_obj, item_obj] {
        if let Some(f) = non_empty_str_any(obj, &["fileName", "file_name"]) {
            push(f);
        }
        if let Some(files) = obj.get("files").and_then(Value::as_array) {
            files.iter().filter_map(Value::as_str).for_each(&mut push);
        }
        if let Some(changes) = obj.get("changes").and_then(Value::as_array) {
            for c in changes {
                if let Some(p) = c.as_object().and_then(|o| non_empty_str_any(o, &["path"])) {
                    push(p);
                }
            }
        }
    }
    paths
}

fn parse_git_sections(normalized_patch: &str) -> Vec<ParsedPatchSection> {
    let lines: Vec<&str> = normalized_patch.split('\n').collect();
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.starts_with("diff --git ").then_some(i))
        .collect();
    let starts = if starts.is_empty() {
        plain_section_starts(&lines)
    } else {
        starts
    };

    let mut sections = Vec::with_capacity(starts.len());
    for i in 0..starts.len() {
        let end = starts.get(i + 1).copied().unwrap_or(lines.len());
        let slice = &lines[starts[i]..end];
        let joined = slice.join("\n");
        let raw = strip_trailing_newlines(&joined);
        if raw.trim().is_empty() {
            continue;
        }
        let (old_path, new_path) = parse_header_paths(slice);
        sections.push(ParsedPatchSection {
            old_path,
            new_path,
            raw_section: raw.to_owned(),
        });
    }
    sections
}

/// Section starts of a patch without `diff --git` lines. Hunk line counts tell a file header from
/// changed lines that look like one. Empty when the patch names no file.
fn plain_section_starts(lines: &[&str]) -> Vec<usize> {
    let mut starts: Vec<usize> = Vec::new();
    let (mut old_left, mut new_left) = (0_u32, 0_u32);
    for (idx, line) in lines.iter().enumerate() {
        if old_left > 0 || new_left > 0 {
            match line.as_bytes().first() {
                Some(b'+') => new_left = new_left.saturating_sub(1),
                Some(b'-') => old_left = old_left.saturating_sub(1),
                Some(b'\\') => {}
                _ => {
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
            }
        } else if line.starts_with("@@") {
            (old_left, new_left) = hunk_line_counts(line);
        } else if line.starts_with("--- ")
            && lines.get(idx + 1).is_some_and(|l| l.starts_with("+++ "))
            && lines.get(idx + 2).is_some_and(|l| l.starts_with("@@"))
        {
            // `Index:` and its ruler belong to the file they introduce.
            let preamble = lines[..idx]
                .iter()
                .rev()
                .take_while(|l| l.starts_with("Index: ") || l.starts_with("====="))
                .count();
            starts.push(idx - preamble);
        }
    }
    match starts.first_mut() {
        Some(first) => *first = 0,
        None => {
            let (old_path, new_path) = parse_header_paths(lines);
            if old_path.is_some() || new_path.is_some() {
                starts.push(0);
            }
        }
    }
    starts
}

/// Old and new line counts of an `@@ -a,b +c,d @@` header, or zeros when it has none.
fn hunk_line_counts(header: &str) -> (u32, u32) {
    let count = |sign: char| {
        header
            .split_whitespace()
            .skip(1)
            .take(2)
            .find_map(|range| range.strip_prefix(sign))
            .map_or(0, |range| {
                let lines = range.split_once(',').map_or("1", |(_, lines)| lines);
                lines.parse().unwrap_or(0)
            })
    };
    (count('-'), count('+'))
}

fn parse_header_paths(lines: &[&str]) -> (Option<String>, Option<String>) {
    let (mut old_path, mut new_path) = (None, None);
    let mut header_pair: Option<(Option<String>, Option<String>)> = None;
    for &line in lines {
        if line.starts_with("@@") {
            break;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let tokens = split_git_header_tokens(rest.trim());
            if tokens.len() >= 2 {
                header_pair = Some((
                    clean_git_header_path(&tokens[0], Some("a/")),
                    clean_git_header_path(&tokens[1], Some("b/")),
                ));
            }
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            if let Some(p) = clean_git_header_path(rest, None) {
                old_path = Some(p);
            }
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            if let Some(p) = clean_git_header_path(rest, None) {
                new_path = Some(p);
            }
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if let Some(p) = clean_git_header_path(rest, Some("a/")) {
                old_path = Some(p);
            }
        } else if let Some(rest) = line.strip_prefix("+++ ")
            && let Some(p) = clean_git_header_path(rest, Some("b/"))
        {
            new_path = Some(p);
        }
    }
    (
        old_path.or_else(|| header_pair.as_ref().and_then(|p| p.0.clone())),
        new_path.or_else(|| header_pair.and_then(|p| p.1)),
    )
}

fn split_git_header_tokens(raw: &str) -> Vec<String> {
    let mut tokens = Vec::with_capacity(2);
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() && tokens.len() < 2 {
        while i < chars.len() && chars[i] == ' ' {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let start = i;
        if chars[i] == '"' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                let done = chars[i] == '"';
                i += 1;
                if done {
                    break;
                }
            }
        } else {
            while i < chars.len() && chars[i] != ' ' {
                i += 1;
            }
        }
        tokens.push(chars[start..i.min(chars.len())].iter().collect());
    }
    tokens
}

fn clean_git_header_path(raw: &str, strip_prefix: Option<&str>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/dev/null" {
        return None;
    }
    let without_tab = if trimmed.starts_with('"') {
        let bytes = trimmed.as_bytes();
        let (mut i, mut end) = (1, None);
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                end = Some(i);
                break;
            }
            i += 1;
        }
        end.map_or(trimmed, |e| &trimmed[..=e])
    } else {
        trimmed.split('\t').next().unwrap_or(trimmed).trim()
    };
    let decoded = unquote_git_path(without_tab);
    if decoded.is_empty() || decoded == "/dev/null" {
        return None;
    }
    let stripped = strip_prefix.map_or(decoded.as_str(), |p| {
        decoded.strip_prefix(p).unwrap_or(&decoded)
    });
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

fn unquote_git_path(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return raw.to_owned();
    };
    let mut out: Vec<u8> = Vec::with_capacity(inner.len());
    let chars: Vec<char> = inner.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                'r' => {
                    out.push(b'\r');
                    i += 2;
                    continue;
                }
                't' => {
                    out.push(b'\t');
                    i += 2;
                    continue;
                }
                '\\' => {
                    out.push(b'\\');
                    i += 2;
                    continue;
                }
                '"' => {
                    out.push(b'"');
                    i += 2;
                    continue;
                }
                '0'..='7' => {
                    let (mut val, mut count, mut j) = (0u16, 0, i + 1);
                    while j < chars.len() && count < 3 && ('0'..='7').contains(&chars[j]) {
                        val = (val << 3) | u16::from((chars[j] as u8) - b'0');
                        j += 1;
                        count += 1;
                    }
                    out.push((val & 0xFF) as u8);
                    i = j;
                    continue;
                }
                other => {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                    i += 2;
                    continue;
                }
            }
        }
        let mut buf = [0u8; 4];
        out.extend_from_slice(chars[i].encode_utf8(&mut buf).as_bytes());
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Every section of the file that best matches `target_path`, in patch order.
fn matching_section_indices(
    sections: &[ParsedPatchSection],
    target_path: &str,
    workspace_root: Option<&str>,
) -> Vec<usize> {
    let target = normalize_diff_path(target_path);
    if target.is_empty() {
        return Vec::new();
    }
    let root = workspace_root
        .map(normalize_diff_path)
        .filter(|r| !r.is_empty());
    let inside_root = root.as_deref().filter(|r| {
        workspace_prefix_key(&target).starts_with(&format!("{}/", workspace_prefix_key(r)))
    });
    let relative = match inside_root {
        Some(r) => Some(target[r.len() + 1..].to_owned()),
        None => (!is_absolute_diff_path(&target)).then(|| target.clone()),
    };

    let matches = |cand: &str| -> bool {
        if cand.is_empty() {
            return false;
        }
        let Some(ref rel) = relative else {
            return target == cand || target.ends_with(&format!("/{cand}"));
        };
        if cand == rel {
            return true;
        }
        let Some(folder) = cand.strip_suffix(&format!("/{rel}")) else {
            return false;
        };
        // Git paths start at the repository, which can be above the workspace. The folder in
        // front of the file must then be the end of the workspace path.
        inside_root.is_none_or(|r| {
            workspace_prefix_key(r) == workspace_prefix_key(folder)
                || r.ends_with(&format!("/{folder}"))
        })
    };

    let mut best: Option<(String, isize)> = None;
    for section in sections {
        for raw in [section.new_path.as_deref(), section.old_path.as_deref()]
            .into_iter()
            .flatten()
        {
            let cand = normalize_diff_path(raw);
            if !matches(&cand) {
                continue;
            }
            if inside_root.is_some() && best.as_ref().is_some_and(|(path, _)| *path != cand) {
                return Vec::new();
            }
            let len_i = isize::try_from(cand.len()).unwrap_or(isize::MAX);
            let score = if relative.is_some() { -len_i } else { len_i };
            if best.as_ref().is_none_or(|(_, s)| score > *s) {
                best = Some((cand, score));
            }
        }
    }
    let Some((path, _)) = best else {
        return Vec::new();
    };
    let sections_with = |side: fn(&ParsedPatchSection) -> Option<&str>| -> Vec<usize> {
        sections
            .iter()
            .enumerate()
            .filter(|(_, s)| side(s).is_some_and(|raw| normalize_diff_path(raw) == path))
            .map(|(idx, _)| idx)
            .collect()
    };
    // The old path counts only when the patch holds the file under no other name (a rename).
    let by_new_path = sections_with(|s| s.new_path.as_deref());
    if by_new_path.is_empty() {
        sections_with(|s| s.old_path.as_deref())
    } else {
        by_new_path
    }
}

fn resolve_display_path(
    target_paths: &[String],
    fallback_display_path: Option<&str>,
    workspace_root: Option<&str>,
) -> String {
    let raw = target_paths
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
        .or_else(|| {
            fallback_display_path
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("file");
    let normalized = normalize_diff_path(raw);
    if let Some(root) = workspace_root
        .map(normalize_diff_path)
        .filter(|r| !r.is_empty())
    {
        let prefix = format!("{}/", workspace_prefix_key(&root));
        if workspace_prefix_key(&normalized).starts_with(&prefix) {
            let rel = &normalized[root.len() + 1..];
            if !rel.is_empty() {
                return rel.to_owned();
            }
        }
    }
    if normalized.is_empty() {
        "file".to_owned()
    } else {
        normalized
    }
}

fn normalize_diff_path(path: &str) -> String {
    let mut s = path.replace('\\', "/");
    while let Some(stripped) = s.strip_prefix("./") {
        s = stripped.to_owned();
    }
    while s.ends_with('/') {
        s.pop();
    }
    s
}

fn workspace_prefix_key(path: &str) -> String {
    let b = path.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        format!("{}{}", (b[0] as char).to_ascii_uppercase(), &path[1..])
    } else {
        path.to_owned()
    }
}

fn is_absolute_diff_path(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/')
}

fn normalize_line_endings(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    }
}

fn strip_trailing_newlines(text: &str) -> &str {
    text.trim_end_matches(['\n', '\r'])
}
