//! Full detail of one Codex item, read again on request (the host's get_turn_item): the shapes
//! v1 stored for a client, so the lifted inspector reads them unchanged.
//!
//! - [file_change_patch]: v1 apps/server/src/orchestration-v2/fileChangePatch.ts:1-140
//!   (codexFileChangePatch) @916b5ccc1b2, with packages/shared/src/path.ts:187-216
//!   (workspaceRelativeFilePath, POSIX paths).
//! - [tool_output]: v1 apps/server/src/orchestration-v2/Adapters/CodexToolOutput.ts:1-43 with
//!   packages/shared/src/toolOutput.ts:375-461 (mcpToolResultOutput, imageBlockFromDataUrl).

use serde_json::{Map, Value, json};

// ---- file changes ----

fn quote_path(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    let mut needs = false;
    for c in path.chars() {
        let code = c as u32;
        let escaped = match c {
            '"' | '\\' => format!("\\{c}"),
            '\t' => "\\t".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            _ if code < 0x20 || code == 0x7f => format!("\\{code:03o}"),
            _ => c.to_string(),
        };
        needs |= escaped.len() != c.len_utf8() || !escaped.starts_with(c);
        quoted.push_str(&escaped);
    }
    if needs {
        format!("\"{quoted}\"")
    } else {
        path.to_string()
    }
}

fn header_path(prefix: &str, path: &str) -> String {
    quote_path(&format!("{prefix}{path}"))
}

/// Repo-relative inside the workspace (no ".." escape), else None.
fn workspace_relative(path: &str, root: Option<&str>) -> Option<String> {
    let root = root.filter(|r| !r.is_empty())?.trim_end_matches('/');
    if path.trim_end_matches('/') == root {
        return Some(".".into());
    }
    let rest = path.strip_prefix(root)?.strip_prefix('/')?;
    let mut depth: i64 = 0;
    for segment in rest.split('/') {
        if segment == ".." {
            depth -= 1;
        } else if !segment.is_empty() && segment != "." {
            depth += 1;
        }
        if depth < 0 {
            return None;
        }
    }
    Some(rest.to_string())
}

fn patch_path(path: &str, root: Option<&str>) -> String {
    match workspace_relative(path, root) {
        Some(r) if r != "." => r,
        _ => path.to_string(),
    }
}

fn content_lines(content: &str, marker: char) -> String {
    let body = content.strip_suffix('\n').unwrap_or(content);
    let mut lines: Vec<String> = body.split('\n').map(|l| format!("{marker}{l}")).collect();
    if !content.ends_with('\n') {
        lines.push("\\ No newline at end of file".into());
    }
    lines.join("\n")
}

fn line_count(content: &str) -> usize {
    if content.is_empty() {
        return 0;
    }
    content.split('\n').count() - usize::from(content.ends_with('\n'))
}

fn whole_file_section(path: &str, content: &str, add: bool, root: Option<&str>) -> String {
    let name = patch_path(path, root);
    let count = line_count(content);
    let mut lines = vec![format!(
        "diff --git {} {}",
        header_path("a/", &name),
        header_path("b/", &name)
    )];
    if add {
        lines.push("new file mode 100644".into());
        lines.push("--- /dev/null".into());
        lines.push(format!("+++ {}", header_path("b/", &name)));
    } else {
        lines.push("deleted file mode 100644".into());
        lines.push(format!("--- {}", header_path("a/", &name)));
        lines.push("+++ /dev/null".into());
    }
    if count > 0 {
        lines.push(if add {
            format!("@@ -0,0 +1,{count} @@")
        } else {
            format!("@@ -1,{count} +0,0 @@")
        });
        lines.push(content_lines(content, if add { '+' } else { '-' }));
    }
    lines.join("\n")
}

fn update_section(path: &str, hunks: &str, old_path: &str, root: Option<&str>) -> String {
    let next = patch_path(path, root);
    let previous = patch_path(old_path, root);
    let mut lines = vec![format!(
        "diff --git {} {}",
        header_path("a/", &previous),
        header_path("b/", &next)
    )];
    if previous != next {
        lines.push(format!(
            "similarity index {}%",
            if hunks.is_empty() { 100 } else { 50 }
        ));
        lines.push(format!("rename from {}", quote_path(&previous)));
        lines.push(format!("rename to {}", quote_path(&next)));
    }
    if !hunks.is_empty() {
        lines.push(format!("--- {}", header_path("a/", &previous)));
        lines.push(format!("+++ {}", header_path("b/", &next)));
        lines.push(hunks.to_string());
    }
    lines.join("\n")
}

/// Whether a line starts a unified-diff hunk: "@@ -N[,N] +N[,N] @@".
fn is_hunk_header(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("@@ -") else {
        return false;
    };
    let range = |s: &str| -> Option<usize> {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let mut end = digits;
        if s[end..].starts_with(',') {
            let more = s[end + 1..].bytes().take_while(u8::is_ascii_digit).count();
            if more == 0 {
                return None;
            }
            end += 1 + more;
        }
        Some(end)
    };
    let Some(a) = range(rest) else { return false };
    let Some(rest) = rest[a..].strip_prefix(" +") else {
        return false;
    };
    let Some(b) = range(rest) else { return false };
    rest[b..].starts_with(" @@")
}

/// The hunks of unified diff text, dropping any file header before the first one.
fn hunks_of(diff: &str) -> Option<String> {
    let mut offset = 0;
    for line in diff.split_inclusive('\n') {
        if is_hunk_header(line) {
            return Some(diff[offset..].trim_end_matches('\n').to_string());
        }
        offset += line.len();
    }
    None
}

/// A Codex fileChange item's changes as one git-style patch (every file its own diff --git
/// section; paths inside `root` repo-relative). Invalid or unhunked individual entries are
/// skipped; returns `None` when no valid sections are produced.
pub fn file_change_patch(changes: &[Value], root: Option<&str>) -> Option<String> {
    let mut sections = Vec::new();
    for change in changes {
        let Some(path) = change.get("path").and_then(Value::as_str) else {
            continue;
        };
        let Some(diff) = change.get("diff").and_then(Value::as_str) else {
            continue;
        };
        let Some(kind) = change.get("kind") else {
            continue;
        };
        if let Some(section) = file_change_section(path, diff, kind, root) {
            sections.push(section);
        }
    }
    (!sections.is_empty()).then(|| format!("{}\n", sections.join("\n")))
}

/// Typed version of [file_change_patch] for `ThreadItem::FileChange.changes`.
pub fn file_change_patch_from_updates(
    changes: &[crate::protocol::server::FileUpdateChange],
    root: Option<&str>,
) -> Option<String> {
    let mut sections = Vec::new();
    for change in changes {
        let Some(diff) = change.diff.as_deref() else {
            continue;
        };
        if let Some(section) = file_change_section(&change.path, diff, &change.kind, root) {
            sections.push(section);
        }
    }
    (!sections.is_empty()).then(|| format!("{}\n", sections.join("\n")))
}

fn file_change_section(path: &str, diff: &str, kind: &Value, root: Option<&str>) -> Option<String> {
    match kind.get("type")?.as_str()? {
        "add" => Some(whole_file_section(path, diff, true, root)),
        "delete" => Some(whole_file_section(path, diff, false, root)),
        "update" => {
            let moved = kind
                .get("move_path")
                .or_else(|| kind.get("movePath"))
                .and_then(Value::as_str);
            let hunks = if diff.trim().is_empty() {
                String::new()
            } else {
                hunks_of(diff)?
            };
            if hunks.is_empty() && moved.is_none() {
                return None;
            }
            Some(update_section(moved.unwrap_or(path), &hunks, path, root))
        }
        _ => None,
    }
}

/// Parses `@@ -<start>[,<old_count>] +<start>[,<new_count>] @@` and returns
/// `(old_lines, new_lines)`, defaulting an omitted count to 1 (v1 `fileChangeLineCounts.ts:27-31`).
fn parse_hunk_counts(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let parse_range = |s: &str| -> Option<(usize, usize)> {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        if let Some(after_comma) = s[digits..].strip_prefix(',') {
            let count_digits = after_comma.bytes().take_while(u8::is_ascii_digit).count();
            if count_digits == 0 {
                return None;
            }
            let count = after_comma[..count_digits].parse::<usize>().ok()?;
            Some((digits + 1 + count_digits, count))
        } else {
            Some((digits, 1))
        }
    };
    let (a_len, old_count) = parse_range(rest)?;
    let rest = rest[a_len..].strip_prefix(" +")?;
    let (b_len, new_count) = parse_range(rest)?;
    if !rest[b_len..].starts_with(" @@") {
        return None;
    }
    Some((old_count, new_count))
}

/// Counts added and removed lines in unified diff text, returning `None` when the text has no
/// hunk header (port of v1 `countUnifiedDiffLines`, `fileChangeLineCounts.ts:20-62`).
pub fn count_unified_diff_lines(diff: &str) -> Option<(u32, u32)> {
    let mut additions = 0u32;
    let mut deletions = 0u32;
    let mut saw_hunk = false;
    let mut old_lines_remaining = 0usize;
    let mut new_lines_remaining = 0usize;
    let lines: Vec<&str> = diff.split('\n').collect();
    let mut idx = 0usize;
    while idx < lines.len() {
        let line = lines[idx];
        if line.starts_with("@@") {
            saw_hunk = true;
            let (old_count, new_count) = parse_hunk_counts(line).unwrap_or((0, 0));
            old_lines_remaining = old_count;
            new_lines_remaining = new_count;
        } else if saw_hunk && line.starts_with('-') {
            let is_file_header = old_lines_remaining == 0
                && new_lines_remaining == 0
                && line.starts_with("--- ")
                && lines
                    .get(idx + 1)
                    .is_some_and(|next| next.starts_with("+++ "));
            if is_file_header {
                idx += 2;
                continue;
            }
            deletions = deletions.saturating_add(1);
            old_lines_remaining = old_lines_remaining.saturating_sub(1);
        } else if saw_hunk && line.starts_with('+') {
            additions = additions.saturating_add(1);
            new_lines_remaining = new_lines_remaining.saturating_sub(1);
        } else if saw_hunk && line.starts_with(' ') {
            old_lines_remaining = old_lines_remaining.saturating_sub(1);
            new_lines_remaining = new_lines_remaining.saturating_sub(1);
        }
        idx += 1;
    }
    saw_hunk.then_some((additions, deletions))
}

/// Totals for a Codex `fileChange` item (port of v1 `codexFileChangeLineCounts`,
/// `fileChangeLineCounts.ts:68-95`). Codex sends whole file content for `add`/`delete` and a
/// unified diff for `update`.
pub fn file_change_line_counts(
    changes: &[crate::protocol::server::FileUpdateChange],
) -> Option<(u32, u32)> {
    if changes.is_empty() {
        return None;
    }
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for change in changes {
        let diff = change.diff.as_deref()?;
        match change.kind.get("type")?.as_str()? {
            "add" => {
                additions =
                    additions.saturating_add(u32::try_from(line_count(diff)).unwrap_or(u32::MAX));
            }
            "delete" => {
                deletions =
                    deletions.saturating_add(u32::try_from(line_count(diff)).unwrap_or(u32::MAX));
            }
            "update" => {
                // A pure rename has no hunks.
                if diff.trim().is_empty() {
                    continue;
                }
                let (a, d) = count_unified_diff_lines(diff)?;
                additions = additions.saturating_add(a);
                deletions = deletions.saturating_add(d);
            }
            _ => return None,
        }
    }
    Some((additions, deletions))
}

// ---- tool output ----

const IMAGE_TYPES: [&str; 4] = ["image/gif", "image/jpeg", "image/png", "image/webp"];
const MAX_TOOL_OUTPUT_IMAGES: usize = 8;
/// Largest local raster image read for `imageView` / `imageGeneration` items (matches v1
/// `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`, `packages/contracts/src/chatAttachment.ts:15`).
const MAX_VIEWED_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// Magic-byte sniffing for the four safe raster image formats (never SVG/HTML/arbitrary files).
fn sniff_raster_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

/// Safely open a regular non-symlink file without opening devices or blocking on FIFOs/named
/// pipes, read up to [MAX_VIEWED_IMAGE_BYTES], magic-byte sniff it as a safe raster image, and
/// return a standard `{"type": "image", "mimeType": ..., "data": ...}` block for the host to
/// persist into `blobs/`.
pub fn load_raster_image_block(path: &str, root: Option<&str>) -> Option<Value> {
    use std::io::Read as _;
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = std::path::Path::new(trimmed);
    let resolved = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        std::path::Path::new(root?).join(candidate)
    };
    #[cfg(unix)]
    if resolved.starts_with("/dev") {
        return None;
    }
    // Inspect with lstat before calling open() so symlinks, devices, sockets, and FIFOs are
    // rejected without ever opening them (matches v1 MediaFile.ts:93-150 and goat2-host
    // html_render/mod.rs:440-465).
    let pre = std::fs::symlink_metadata(&resolved).ok()?;
    if pre.file_type().is_symlink()
        || !pre.file_type().is_file()
        || pre.len() == 0
        || pre.len() > MAX_VIEWED_IMAGE_BYTES
    {
        return None;
    }
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
            .open(&resolved)
            .ok()?
    };
    #[cfg(not(unix))]
    let file = std::fs::File::open(&resolved).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_VIEWED_IMAGE_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if meta.dev() != pre.dev() || meta.ino() != pre.ino() {
            return None;
        }
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_VIEWED_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_VIEWED_IMAGE_BYTES {
        return None;
    }
    let mime = sniff_raster_image_mime(&bytes)?;
    let encoded = crate::attachments::base64(&bytes);
    Some(json!({
        "type": "image",
        "mimeType": mime,
        "data": encoded,
    }))
}

fn is_image_block(block: &Value) -> bool {
    if block.get("type").and_then(Value::as_str) != Some("image") {
        return false;
    }
    let source = block.get("source").filter(|s| s.is_object());
    if let Some(source) = source
        && source.get("type").and_then(Value::as_str) != Some("base64")
    {
        return false;
    }
    let mime = match source {
        Some(s) => s.get("media_type"),
        None => block.get("mimeType"),
    };
    mime.and_then(Value::as_str)
        .is_some_and(|m| IMAGE_TYPES.contains(&m.to_ascii_lowercase().as_str()))
}

fn has_image_blocks(value: &Value) -> bool {
    let blocks: Vec<&Value> = match value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) => match map.get("content") {
            Some(Value::Array(items)) => items.iter().collect(),
            _ => vec![value],
        },
        _ => vec![value],
    };
    blocks
        .into_iter()
        .filter(|b| is_image_block(b))
        .take(MAX_TOOL_OUTPUT_IMAGES)
        .count()
        > 0
}

fn mcp_tool_result_output(result: &Value) -> Option<Value> {
    let content = result.get("content").filter(|c| !c.is_null());
    let structured = result.get("structuredContent").filter(|s| match s {
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => true,
    });
    match structured {
        None => content.cloned(),
        Some(structured) => {
            if content.is_some_and(has_image_blocks) {
                Some(json!({"content": content, "structuredContent": structured}))
            } else {
                Some(structured.clone())
            }
        }
    }
}

fn image_block_from_data_url(url: &str) -> Option<Value> {
    let rest = url.strip_prefix("data:")?;
    let (mime, data) = rest.split_once(";base64,")?;
    if mime.is_empty() || mime.contains(',') || mime.contains(';') {
        return None;
    }
    let block = json!({"type": "image", "mimeType": mime, "data": data});
    is_image_block(&block).then_some(block)
}

/// The output v1 stored for a Codex mcpToolCall or dynamicToolCall item (raw app-server JSON).
pub fn tool_output(raw: &Value) -> Option<Value> {
    match raw.get("type").and_then(Value::as_str)? {
        "mcpToolCall" => {
            let result = raw
                .get("result")
                .filter(|r| !r.is_null())
                .and_then(mcp_tool_result_output);
            let error = raw
                .get("error")
                .filter(|e| !e.is_null())
                .map(|e| e.get("message").cloned().unwrap_or(Value::Null));
            match (error, result) {
                (None, result) => result,
                (Some(error), None) => Some(json!({"error": error})),
                (Some(error), Some(result)) => Some(json!({"error": error, "result": result})),
            }
        }
        "dynamicToolCall" => match raw.get("contentItems") {
            Some(Value::Array(items)) => Some(Value::Array(
                items
                    .iter()
                    .map(|item| {
                        if item.get("type").and_then(Value::as_str) == Some("inputImage") {
                            item.get("imageUrl")
                                .and_then(Value::as_str)
                                .and_then(image_block_from_data_url)
                                .unwrap_or_else(|| item.clone())
                        } else {
                            item.clone()
                        }
                    })
                    .collect(),
            )),
            _ => (raw.get("success") == Some(&Value::Bool(false)))
                .then(|| Value::Object(Map::from_iter([("success".into(), Value::Bool(false))]))),
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // v1 fileChangePatch.test.ts:5-38
    #[test]
    fn every_file_of_one_apply_patch_gets_its_own_git_section() {
        let changes = [
            json!({"path": "/repo/src/a.ts", "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}),
            json!({"path": "/repo/new.md", "kind": {"type": "add"}, "diff": "one\ntwo"}),
            json!({"path": "/repo/old.md", "kind": {"type": "delete"}, "diff": "gone\n"}),
        ];
        assert_eq!(
            file_change_patch(&changes, None).unwrap(),
            [
                "diff --git a//repo/src/a.ts b//repo/src/a.ts",
                "--- a//repo/src/a.ts",
                "+++ b//repo/src/a.ts",
                "@@ -1 +1 @@",
                "-a",
                "+b",
                "diff --git a//repo/new.md b//repo/new.md",
                "new file mode 100644",
                "--- /dev/null",
                "+++ b//repo/new.md",
                "@@ -0,0 +1,2 @@",
                "+one",
                "+two",
                "\\ No newline at end of file",
                "diff --git a//repo/old.md b//repo/old.md",
                "deleted file mode 100644",
                "--- a//repo/old.md",
                "+++ /dev/null",
                "@@ -1,1 +0,0 @@",
                "-gone",
                "",
            ]
            .join("\n")
        );
    }

    // v1 fileChangePatch.test.ts:40-52
    #[test]
    fn keeps_a_move_and_quotes_names_git_would_quote() {
        let changes = [
            json!({"path": "/repo/a\tb.ts", "kind": {"type": "update", "move_path": "/repo/c.ts"}, "diff": ""}),
        ];
        assert_eq!(
            file_change_patch(&changes, None).unwrap(),
            "diff --git \"a//repo/a\\tb.ts\" b//repo/c.ts\nsimilarity index 100%\nrename from \"/repo/a\\tb.ts\"\nrename to /repo/c.ts\n"
        );
    }

    // v1 fileChangePatch.test.ts:54-58
    #[test]
    fn no_patch_when_an_update_has_no_hunk() {
        let changes = [json!({"path": "/repo/a.ts", "kind": {"type": "update"}, "diff": "binary"})];
        assert_eq!(file_change_patch(&changes, None), None);
    }

    // v1 fileChangePatch.test.ts:60-104
    #[test]
    fn workspace_paths_are_relative_and_outsiders_absolute() {
        let root = "/tmp/goat-rv/localproj";
        let changes = [
            json!({"path": format!("{root}/a.txt"), "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}),
            json!({"path": format!("{root}/é quoted\"name.txt"), "kind": {"type": "add"}, "diff": "x\n"}),
            json!({"path": "/tmp/outside.txt", "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}),
        ];
        assert_eq!(
            file_change_patch(&changes, Some(root)).unwrap(),
            [
                "diff --git a/a.txt b/a.txt",
                "--- a/a.txt",
                "+++ b/a.txt",
                "@@ -1 +1 @@",
                "-a",
                "+b",
                "diff --git \"a/é quoted\\\"name.txt\" \"b/é quoted\\\"name.txt\"",
                "new file mode 100644",
                "--- /dev/null",
                "+++ \"b/é quoted\\\"name.txt\"",
                "@@ -0,0 +1,1 @@",
                "+x",
                "diff --git a//tmp/outside.txt b//tmp/outside.txt",
                "--- a//tmp/outside.txt",
                "+++ b//tmp/outside.txt",
                "@@ -1 +1 @@",
                "-a",
                "+b",
                "",
            ]
            .join("\n")
        );
    }

    #[test]
    fn multi_file_patch_skips_invalid_or_unhunked_entries_at_any_position() {
        let valid_a = json!({"path": "/repo/a.ts", "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-old\n+new\n"});
        let valid_b = json!({"path": "/repo/b.ts", "kind": {"type": "add"}, "diff": "hello\n"});
        let expected = file_change_patch(&[valid_a.clone(), valid_b.clone()], Some("/repo"))
            .expect("valid two-file patch");

        let bad_entries = [
            json!({"path": "/repo/bin.png", "kind": {"type": "update"}, "diff": "Binary files differ"}),
            json!({"path": "/repo/missing_diff.ts", "kind": {"type": "update"}}),
            json!({"kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-a\n+b\n"}),
            json!({"path": "/repo/missing_kind.ts", "diff": "@@ -1 +1 @@\n-a\n+b\n"}),
            json!({"path": "/repo/unknown_kind.ts", "kind": {"type": "chmod"}, "diff": "mode 755"}),
        ];

        for bad in bad_entries {
            // Beginning
            assert_eq!(
                file_change_patch(
                    &[bad.clone(), valid_a.clone(), valid_b.clone()],
                    Some("/repo")
                ),
                Some(expected.clone()),
                "bad entry at beginning: {bad}"
            );
            // Middle
            assert_eq!(
                file_change_patch(
                    &[valid_a.clone(), bad.clone(), valid_b.clone()],
                    Some("/repo")
                ),
                Some(expected.clone()),
                "bad entry in middle: {bad}"
            );
            // End
            assert_eq!(
                file_change_patch(
                    &[valid_a.clone(), valid_b.clone(), bad.clone()],
                    Some("/repo")
                ),
                Some(expected.clone()),
                "bad entry at end: {bad}"
            );
            // Single invalid/unhunked entry still yields None
            assert_eq!(
                file_change_patch(std::slice::from_ref(&bad), Some("/repo")),
                None,
                "single bad entry: {bad}"
            );
        }
        assert_eq!(file_change_patch(&[], Some("/repo")), None);
    }

    #[test]
    fn multi_file_patch_from_updates_skips_invalid_or_unhunked_entries() {
        use crate::protocol::server::FileUpdateChange;

        let valid_a = FileUpdateChange {
            path: "/repo/a.ts".into(),
            kind: json!({"type": "update"}),
            diff: Some("@@ -1 +1 @@\n-old\n+new\n".into()),
        };
        let valid_b = FileUpdateChange {
            path: "/repo/b.ts".into(),
            kind: json!({"type": "delete"}),
            diff: Some("gone\n".into()),
        };
        let expected =
            file_change_patch_from_updates(&[valid_a.clone(), valid_b.clone()], Some("/repo"))
                .expect("valid typed patch");

        let bad_entries = [
            FileUpdateChange {
                path: "/repo/no_diff.ts".into(),
                kind: json!({"type": "update"}),
                diff: None,
            },
            FileUpdateChange {
                path: "/repo/binary.dat".into(),
                kind: json!({"type": "update"}),
                diff: Some("binary payload".into()),
            },
            FileUpdateChange {
                path: "/repo/unknown.ts".into(),
                kind: json!({"type": "symlink"}),
                diff: Some("target".into()),
            },
            FileUpdateChange {
                path: "/repo/empty_update.ts".into(),
                kind: json!({"type": "update"}),
                diff: Some("   ".into()),
            },
        ];

        for bad in bad_entries {
            assert_eq!(
                file_change_patch_from_updates(
                    &[bad.clone(), valid_a.clone(), valid_b.clone()],
                    Some("/repo")
                ),
                Some(expected.clone())
            );
            assert_eq!(
                file_change_patch_from_updates(
                    &[valid_a.clone(), bad.clone(), valid_b.clone()],
                    Some("/repo")
                ),
                Some(expected.clone())
            );
            assert_eq!(
                file_change_patch_from_updates(
                    &[valid_a.clone(), valid_b.clone(), bad.clone()],
                    Some("/repo")
                ),
                Some(expected.clone())
            );
            assert_eq!(file_change_patch_from_updates(&[bad], Some("/repo")), None);
        }
        assert_eq!(file_change_patch_from_updates(&[], Some("/repo")), None);
    }

    #[test]
    fn tool_outputs_take_v1_shapes() {
        // MCP: structured output preferred; content kept beside it only for images.
        let mcp = |result: Value, error: Value| json!({"type": "mcpToolCall", "result": result, "error": error});
        assert_eq!(
            tool_output(&mcp(
                json!({"content": [{"type": "text", "text": "t"}], "structuredContent": {"a": 1}}),
                Value::Null
            )),
            Some(json!({"a": 1}))
        );
        assert_eq!(
            tool_output(&mcp(
                json!({"content": [{"type": "text", "text": "t"}], "structuredContent": {}}),
                Value::Null
            )),
            Some(json!([{"type": "text", "text": "t"}]))
        );
        let image = json!({"type": "image", "mimeType": "image/png", "data": "AAAA"});
        assert_eq!(
            tool_output(&mcp(
                json!({"content": [image], "structuredContent": {"a": 1}}),
                Value::Null
            )),
            Some(json!({"content": [image], "structuredContent": {"a": 1}}))
        );
        assert_eq!(
            tool_output(&mcp(Value::Null, json!({"message": "boom"}))),
            Some(json!({"error": "boom"}))
        );
        assert_eq!(
            tool_output(&mcp(json!({"content": ["x"]}), json!({"message": "boom"}))),
            Some(json!({"error": "boom", "result": ["x"]}))
        );
        // Dynamic: a data URL image becomes an image block; success false says so.
        assert_eq!(
            tool_output(
                &json!({"type": "dynamicToolCall", "contentItems": [{"type": "inputImage", "imageUrl": "data:image/png;base64,QUJD"}, {"type": "inputText", "text": "t"}]})
            ),
            Some(
                json!([{"type": "image", "mimeType": "image/png", "data": "QUJD"}, {"type": "inputText", "text": "t"}])
            )
        );
        assert_eq!(
            tool_output(
                &json!({"type": "dynamicToolCall", "contentItems": null, "success": false})
            ),
            Some(json!({"success": false}))
        );
    }

    #[test]
    fn load_raster_image_block_reads_png_and_rejects_non_raster() {
        let dir = std::env::temp_dir().join(format!("goat2-codex-img-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        let png_path = dir.join("shot.png");
        let svg_path = dir.join("bad.svg");
        let txt_path = dir.join("secret.txt");
        std::fs::write(&png_path, png).unwrap();
        std::fs::write(&svg_path, b"<svg><script>alert(1)</script></svg>").unwrap();
        std::fs::write(&txt_path, b"not an image").unwrap();

        let abs = load_raster_image_block(png_path.to_str().unwrap(), None).expect("absolute png");
        assert_eq!(abs["type"], "image");
        assert_eq!(abs["mimeType"], "image/png");
        assert_eq!(abs["data"], crate::attachments::base64(png));

        let rel =
            load_raster_image_block("shot.png", Some(dir.to_str().unwrap())).expect("relative png");
        assert_eq!(rel, abs);

        assert!(load_raster_image_block(svg_path.to_str().unwrap(), None).is_none());
        assert!(load_raster_image_block(txt_path.to_str().unwrap(), None).is_none());
        assert!(load_raster_image_block(dir.join("missing.png").to_str().unwrap(), None).is_none());
        #[cfg(unix)]
        {
            let link_path = dir.join("link.png");
            std::os::unix::fs::symlink(&png_path, &link_path).unwrap();
            assert!(load_raster_image_block(link_path.to_str().unwrap(), None).is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
