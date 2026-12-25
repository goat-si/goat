//! `docs.read`: path validation, section jumps, cursor paging and confined workspace reads.

use super::*;

/// Validates a caller-provided documentation path strictly against traversal or OS escapes.
///
/// A backslash is refused on every OS. On Windows it is a separator (`..\x.md` would traverse), on
/// Unix it is a filename character; refusing it everywhere means one `path` names the same page on
/// every host. GOAT 1 never opened a caller path at all: `docs.read` looked the page up by exact name
/// among its bundled guides (v1 `userDocs/UserDocs.ts:219-222`), so no separator of either kind ever
/// reached the file system there.
pub(super) fn validate_doc_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty.");
    }
    if trimmed.len() > MAX_PATH_BYTES {
        return Err("path is too long.");
    }
    if trimmed.contains('\0') {
        return Err("path must not contain NUL bytes.");
    }
    if trimmed.chars().any(char::is_control) {
        return Err("path must not contain control characters.");
    }
    if trimmed.contains('\\') {
        return Err("path must use forward slashes ('/').");
    }
    if trimmed.starts_with('/') || Path::new(trimmed).is_absolute() {
        return Err("absolute paths are not allowed.");
    }
    if trimmed.starts_with('~') {
        return Err("home-relative paths are not allowed.");
    }
    if trimmed.as_bytes().get(1) == Some(&b':') && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return Err("drive-prefixed paths are not allowed.");
    }

    let mut segments: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return Err("path must not contain empty segments or leading/trailing slashes.");
        }
        if seg == "." || seg == ".." {
            return Err("path traversal segments ('.' or '..') are not allowed.");
        }
        let cleaned = seg
            .split(':')
            .next()
            .unwrap_or("")
            .trim_end_matches(['.', ' '])
            .to_ascii_uppercase();
        if cleaned == ".GIT" || cleaned == "GIT~1" {
            return Err("restricted path segment is not allowed.");
        }
        segments.push(seg);
    }

    if segments.is_empty() {
        return Err("path must not be empty.");
    }

    Ok(segments.join("/"))
}

pub(super) fn find_bundled_doc(normalized_path: &str) -> Option<&'static BundledDoc> {
    if let Some(found) = BUNDLED_DOCS.iter().find(|d| d.path == normalized_path) {
        return Some(found);
    }
    if !normalized_path.contains('/') {
        let with_prefix = format!("bundled/{normalized_path}");
        if let Some(found) = BUNDLED_DOCS.iter().find(|d| d.path == with_prefix) {
            return Some(found);
        }
        if !normalized_path.ends_with(".md") {
            let with_ext = format!("bundled/{normalized_path}.md");
            if let Some(found) = BUNDLED_DOCS.iter().find(|d| d.path == with_ext) {
                return Some(found);
            }
        }
    }
    None
}

pub(super) fn normalize_heading_key(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('#')
        .trim()
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub(super) fn find_section_line(content: &str, query: &str) -> Option<(u32, String)> {
    let target = normalize_heading_key(query);
    if target.is_empty() {
        return None;
    }
    let mut best_contains: Option<(u32, String)> = None;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if !(1..=6).contains(&hashes) {
            continue;
        }
        let rest = &trimmed[hashes..];
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let heading_text = rest.trim().trim_end_matches('#').trim();
        if heading_text.is_empty() {
            continue;
        }
        let key = normalize_heading_key(heading_text);
        let line_no = (idx + 1) as u32;
        if key == target {
            return Some((line_no, heading_text.to_owned()));
        }
        if best_contains.is_none() && key.contains(&target) {
            best_contains = Some((line_no, heading_text.to_owned()));
        }
    }
    best_contains
}

pub(super) fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[allow(clippy::too_many_arguments)] // -- one page slice needs every read bound and cursor field
pub(super) fn slice_doc_content(
    path: &str,
    source: &'static str,
    title: &str,
    content: &str,
    start_line: u32,
    start_byte_offset: usize,
    max_lines: u32,
    max_bytes: u32,
    matched_section: Option<&str>,
) -> Value {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let mut effective_start_line = start_line as usize;
    let mut first_line_offset = start_byte_offset;

    if total_lines > 0 && effective_start_line <= total_lines && first_line_offset > 0 {
        let first_line = lines[effective_start_line - 1];
        if first_line_offset >= first_line.len() {
            effective_start_line += 1;
            first_line_offset = 0;
        } else {
            while first_line_offset > 0 && !first_line.is_char_boundary(first_line_offset) {
                first_line_offset -= 1;
            }
        }
    }

    if total_lines == 0 || effective_start_line > total_lines {
        let mut response = json!({
            "path": path,
            "source": source,
            "title": title,
            "content": "",
            "totalLines": total_lines,
            "startLine": effective_start_line,
            "endLine": if total_lines == 0 { 0 } else { effective_start_line.saturating_sub(1) },
            "truncated": false,
            "nextCursor": Value::Null,
        });
        if let Some(sec) = matched_section {
            response["section"] = json!(sec);
        }
        return response;
    }

    let start_idx = effective_start_line - 1;
    let max_bytes = max_bytes as usize;
    let mut out = String::new();
    let mut lines_taken: usize = 0;
    let mut truncated_by_bytes = false;
    let mut mid_line_next: Option<(u32, usize)> = None;

    for (rel_idx, line) in lines
        .iter()
        .skip(start_idx)
        .take(max_lines as usize)
        .enumerate()
    {
        let line_slice = if rel_idx == 0 && first_line_offset > 0 {
            &line[first_line_offset..]
        } else {
            *line
        };
        let sep_len = usize::from(!out.is_empty());
        if out.len() + sep_len + line_slice.len() <= max_bytes {
            if sep_len == 1 {
                out.push('\n');
            }
            out.push_str(line_slice);
            lines_taken += 1;
        } else if out.is_empty() {
            let cut = floor_char_boundary(line_slice, max_bytes);
            out.push_str(&line_slice[..cut]);
            lines_taken = 1;
            truncated_by_bytes = true;
            let next_offset = if rel_idx == 0 {
                first_line_offset + cut
            } else {
                cut
            };
            if cut > 0 && next_offset < line.len() {
                mid_line_next = Some((effective_start_line as u32, next_offset));
            }
            break;
        } else {
            truncated_by_bytes = true;
            break;
        }
    }

    let end_line = effective_start_line + lines_taken.saturating_sub(1);
    let truncated = truncated_by_bytes || end_line < total_lines;
    let next_cursor: Option<String> = if !truncated {
        None
    } else if let Some((line_no, byte_off)) = mid_line_next {
        Some(format_read_cursor(line_no, byte_off))
    } else if end_line < total_lines {
        Some(format_read_cursor((end_line + 1) as u32, 0))
    } else {
        None
    };

    let mut response = json!({
        "path": path,
        "source": source,
        "title": title,
        "content": out,
        "totalLines": total_lines,
        "startLine": effective_start_line,
        "endLine": end_line,
        "truncated": truncated,
        "nextCursor": next_cursor,
    });
    if let Some(sec) = matched_section {
        response["section"] = json!(sec);
    }
    response
}

pub(super) enum WorkspaceReadError {
    NotFound,
    PermissionDenied(&'static str),
    Invalid(&'static str),
    Fence(FenceRule),
}

/// Safely reads a workspace documentation file strictly confined inside `<workspace>/docs/`.
/// Enforces the documentation extension allowlist, rejects symlinks in every path segment,
/// and opens files with `O_NOFOLLOW` on Unix to prevent TOCTOU symlink swaps.
/// Never includes absolute host filesystem paths in any error.
pub(super) fn read_workspace_doc(
    docs: &DocsFolder,
    rel_under_docs: &str,
) -> Result<(String, String), WorkspaceReadError> {
    let rel_path = Path::new(rel_under_docs);
    // Reject hidden segments and any non-Normal component.
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => {
                if seg.to_string_lossy().starts_with('.') {
                    return Err(WorkspaceReadError::PermissionDenied(
                        "hidden documentation files are not accessible.",
                    ));
                }
            }
            _ => {
                return Err(WorkspaceReadError::Invalid(
                    "path must stay within the workspace docs directory.",
                ));
            }
        }
    }

    if !has_allowed_doc_extension(rel_path) {
        return Err(WorkspaceReadError::Invalid(UNSUPPORTED_EXTENSION_MSG));
    }

    let file = match docs {
        DocsFolder::Path(root) => open_workspace_doc(root, rel_path)?,
        DocsFolder::Fenced(folder) => folder.read(rel_path).map_err(|refusal| match refusal {
            FolderRefusal::Missing => WorkspaceReadError::NotFound,
            // Said as for every caller, because no link is followed here.
            FolderRefusal::Link => WorkspaceReadError::PermissionDenied(
                "symlinked documentation paths are not accessible.",
            ),
            FolderRefusal::NotAFile => {
                WorkspaceReadError::Invalid("requested documentation path is not a regular file.")
            }
            refusal => FenceRule::of(&refusal).map_or(
                WorkspaceReadError::PermissionDenied("documentation path cannot be accessed."),
                WorkspaceReadError::Fence,
            ),
        })?,
    };
    read_opened_doc(file, rel_under_docs)
}

fn open_workspace_doc(
    docs_root: &Path,
    rel_path: &Path,
) -> Result<std::fs::File, WorkspaceReadError> {
    // Walk every component from docs_root rejecting any symlink before opening.
    let mut cur = docs_root.to_path_buf();
    for comp in rel_path.components() {
        let Component::Normal(seg) = comp else {
            return Err(WorkspaceReadError::Invalid(
                "path must stay within the workspace docs directory.",
            ));
        };
        cur.push(seg);
        let meta = match std::fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(WorkspaceReadError::NotFound);
            }
            Err(_) => {
                return Err(WorkspaceReadError::PermissionDenied(
                    "documentation path cannot be accessed.",
                ));
            }
        };
        if meta.file_type().is_symlink() {
            return Err(WorkspaceReadError::PermissionDenied(
                "symlinked documentation paths are not accessible.",
            ));
        }
    }

    let canonical_target = std::fs::canonicalize(&cur).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            WorkspaceReadError::NotFound
        } else {
            WorkspaceReadError::PermissionDenied("documentation path cannot be resolved.")
        }
    })?;
    if !canonical_target.starts_with(docs_root) || canonical_target == docs_root {
        return Err(WorkspaceReadError::PermissionDenied(
            "requested documentation path escapes the workspace docs root.",
        ));
    }

    open_regular_file_nofollow(&cur).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            return WorkspaceReadError::NotFound;
        }
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ELOOP) {
            return WorkspaceReadError::PermissionDenied(
                "symlinked documentation paths are not accessible.",
            );
        }
        WorkspaceReadError::PermissionDenied("documentation file cannot be opened.")
    })
}

fn read_opened_doc(
    file: std::fs::File,
    rel_under_docs: &str,
) -> Result<(String, String), WorkspaceReadError> {
    let meta = file
        .metadata()
        .map_err(|_| WorkspaceReadError::PermissionDenied("documentation file cannot be read."))?;
    if !meta.file_type().is_file() {
        return Err(WorkspaceReadError::Invalid(
            "requested documentation path is not a regular file.",
        ));
    }
    if meta.len() > MAX_READ_FILE_BYTES {
        return Err(WorkspaceReadError::Invalid(
            "documentation file exceeds maximum readable size.",
        ));
    }

    let mut buf = Vec::with_capacity(meta.len().min(MAX_READ_FILE_BYTES) as usize);
    file.take(MAX_READ_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| WorkspaceReadError::PermissionDenied("documentation file cannot be read."))?;
    if buf.len() as u64 > MAX_READ_FILE_BYTES {
        return Err(WorkspaceReadError::Invalid(
            "documentation file exceeds maximum readable size.",
        ));
    }
    if buf.contains(&0) {
        return Err(WorkspaceReadError::Invalid(
            "binary files cannot be read through docs.read.",
        ));
    }
    let content = String::from_utf8(buf)
        .map_err(|_| WorkspaceReadError::Invalid("documentation file is not valid UTF-8 text."))?;

    let display_path = format!("docs/{rel_under_docs}");
    Ok((display_path, content))
}

pub(super) struct GuideEntry {
    path: String,
    title: String,
    source: &'static str,
}

pub(super) fn list_docs(
    args: DocsReadArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
    fenced: Option<&FencedCaller>,
) -> SurfaceResult {
    if args.section.is_some() {
        return invalid_params("section requires path or page.");
    }
    if args.start_line.is_some() {
        return invalid_params("startLine requires path or page.");
    }
    let limit = match args.max_lines {
        Some(n) => {
            if !(1..=MAX_READ_MAX_LINES).contains(&n) {
                return invalid_params(format!(
                    "maxLines must be between 1 and {MAX_READ_MAX_LINES}."
                ));
            }
            n as usize
        }
        None => DEFAULT_GUIDE_LIST_LIMIT as usize,
    };
    if let Some(max_bytes) = args.max_bytes
        && !(1..=MAX_READ_MAX_BYTES).contains(&max_bytes)
    {
        return invalid_params(format!(
            "maxBytes must be between 1 and {MAX_READ_MAX_BYTES}."
        ));
    }
    let offset = match args.cursor.as_deref() {
        Some(raw) => match parse_offset_cursor(raw) {
            Ok(v) => v,
            Err(msg) => return invalid_params(msg),
        },
        None => 0,
    };

    let mut guides: Vec<GuideEntry> = BUNDLED_DOCS
        .iter()
        .map(|doc| GuideEntry {
            path: doc.path.to_owned(),
            title: doc.title.to_owned(),
            source: "bundled",
        })
        .collect();

    let docs = match workspace_root {
        Some(ws) => docs_folder(ws, data_dir, fenced),
        None => Ok(None),
    };
    let docs = match docs {
        Ok(docs) => docs,
        Err(rule) => return fence_refusal(rule),
    };
    if let Some(docs) = docs {
        let mut ws_guides: Vec<GuideEntry> = Vec::new();
        walk_workspace_docs(&docs, |doc_path, title, _content| {
            ws_guides.push(GuideEntry {
                path: doc_path.to_owned(),
                title: title.to_owned(),
                source: "workspace",
            });
        });
        ws_guides.sort_by(|a, b| a.path.cmp(&b.path));
        guides.extend(ws_guides);
    }

    let total = guides.len();
    let page_guides: Vec<Value> = guides
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|g| {
            json!({
                "path": g.path,
                "title": g.title,
                "source": g.source,
            })
        })
        .collect();
    let next_offset = offset.saturating_add(page_guides.len());
    let truncated = next_offset < total;
    let next_cursor: Option<String> = truncated.then(|| format_offset_cursor(next_offset));

    SurfaceResult::ok(json!({
        "guides": page_guides,
        "total": total,
        "truncated": truncated,
        "nextCursor": next_cursor,
    }))
}

#[allow(clippy::too_many_arguments)] // -- the docs.read response carries every page field
pub(super) fn render_doc_response(
    path: &str,
    source: &'static str,
    title: &str,
    content: &str,
    cursor: Option<ReadCursor>,
    section: Option<&str>,
    start_line_arg: Option<u32>,
    max_lines: u32,
    max_bytes: u32,
) -> SurfaceResult {
    let (start_line, start_byte_offset, matched_section) = if let Some(cur) = cursor {
        let matched = section.and_then(|q| find_section_line(content, q).map(|(_, h)| h));
        (cur.line, cur.byte_offset, matched)
    } else if let Some(sec_query) = section {
        let Some((line_no, heading)) = find_section_line(content, sec_query) else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "section_not_found",
                "Requested documentation section was not found.",
                false,
            );
        };
        (line_no, 0, Some(heading))
    } else {
        (start_line_arg.unwrap_or(1), 0, None)
    };

    SurfaceResult::ok(slice_doc_content(
        path,
        source,
        title,
        content,
        start_line,
        start_byte_offset,
        max_lines,
        max_bytes,
        matched_section.as_deref(),
    ))
}

/// Executes `docs.read` with an explicit optional workspace root and host data directory.
pub fn read_doc(
    args: DocsReadArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    read_doc_for(args, workspace_root, data_dir, None)
}

/// [read_doc] for a caller that can run behind the Vault fence.
pub fn read_doc_for(
    args: DocsReadArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
    fenced: Option<&FencedCaller>,
) -> SurfaceResult {
    // When neither `path` nor `page` is supplied, list all available bundled and workspace guides.
    if args.path.is_none() && args.page.is_none() {
        return list_docs(args, workspace_root, data_dir, fenced);
    }

    let raw_path = match (&args.path, &args.page) {
        (Some(p), Some(pg)) => {
            if p.trim() != pg.trim() {
                return invalid_params("specify either path or page, not both.");
            }
            p.as_str()
        }
        (Some(p), None) => p.as_str(),
        (None, Some(pg)) => pg.as_str(),
        (None, None) => unreachable!(),
    };

    let normalized = match validate_doc_path(raw_path) {
        Ok(p) => p,
        Err(msg) => return invalid_params(msg),
    };

    if let Some(start_line) = args.start_line
        && start_line == 0
    {
        return invalid_params("startLine must be >= 1.");
    }
    let max_lines = args.max_lines.unwrap_or(DEFAULT_READ_MAX_LINES);
    if !(1..=MAX_READ_MAX_LINES).contains(&max_lines) {
        return invalid_params(format!(
            "maxLines must be between 1 and {MAX_READ_MAX_LINES}."
        ));
    }
    let max_bytes = args.max_bytes.unwrap_or(DEFAULT_READ_MAX_BYTES);
    if !(1..=MAX_READ_MAX_BYTES).contains(&max_bytes) {
        return invalid_params(format!(
            "maxBytes must be between 1 and {MAX_READ_MAX_BYTES}."
        ));
    }

    let cursor = match args.cursor.as_deref() {
        Some(raw) => match parse_read_cursor(raw) {
            Ok(cur) => Some(cur),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };

    let section = match args.section.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return invalid_params("section must not be empty.");
            }
            if trimmed.encode_utf16().count() > MAX_SECTION_UTF16 {
                return invalid_params(format!(
                    "section must be at most {MAX_SECTION_UTF16} UTF-16 code units."
                ));
            }
            if trimmed
                .chars()
                .any(|c| c.is_control() && c != ' ' && c != '\t')
            {
                return invalid_params("section must not contain control characters.");
            }
            Some(trimmed)
        }
        None => None,
    };

    // Explicit `bundled/...` always resolves against bundled docs only.
    if normalized.starts_with("bundled/") {
        return match find_bundled_doc(&normalized) {
            Some(doc) => render_doc_response(
                doc.path,
                "bundled",
                doc.title,
                doc.content,
                cursor,
                section,
                args.start_line,
                max_lines,
                max_bytes,
            ),
            None => SurfaceResult::err(
                ErrorCode::NotFound,
                "doc_not_found",
                "Requested bundled documentation page was not found.",
                false,
            ),
        };
    }

    let explicit_workspace_prefix = normalized.starts_with("docs/");
    let rel_under_docs = normalized.strip_prefix("docs/").unwrap_or(&normalized);

    // Allow bare bundled topic lookup (e.g. `worktrees`) before enforcing workspace doc extensions.
    if !has_allowed_doc_extension(Path::new(rel_under_docs)) {
        if !explicit_workspace_prefix && let Some(doc) = find_bundled_doc(&normalized) {
            return render_doc_response(
                doc.path,
                "bundled",
                doc.title,
                doc.content,
                cursor,
                section,
                args.start_line,
                max_lines,
                max_bytes,
            );
        }
        return invalid_params(UNSUPPORTED_EXTENSION_MSG);
    }

    // Try workspace `<workspace>/docs/` first.
    let docs = match workspace_root {
        Some(ws) => docs_folder(ws, data_dir, fenced),
        None => Ok(None),
    };
    let docs = match docs {
        Ok(docs) => docs,
        Err(rule) => return fence_refusal(rule),
    };
    if let Some(docs) = docs {
        match read_workspace_doc(&docs, rel_under_docs) {
            Ok((display_path, content)) => {
                let title = extract_title(&display_path, &content);
                return render_doc_response(
                    &display_path,
                    "workspace",
                    &title,
                    &content,
                    cursor,
                    section,
                    args.start_line,
                    max_lines,
                    max_bytes,
                );
            }
            Err(WorkspaceReadError::PermissionDenied(msg)) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "doc_path_denied",
                    msg,
                    false,
                );
            }
            Err(WorkspaceReadError::Invalid(msg)) => {
                return invalid_params(msg);
            }
            Err(WorkspaceReadError::Fence(rule)) => return fence_refusal(rule),
            Err(WorkspaceReadError::NotFound) => {}
        }
    }

    // Fall back to bundled topic by bare filename when not explicitly scoped to `docs/`.
    if !explicit_workspace_prefix && let Some(doc) = find_bundled_doc(&normalized) {
        return render_doc_response(
            doc.path,
            "bundled",
            doc.title,
            doc.content,
            cursor,
            section,
            args.start_line,
            max_lines,
            max_bytes,
        );
    }

    SurfaceResult::err(
        ErrorCode::NotFound,
        "doc_not_found",
        "Requested documentation page was not found.",
        false,
    )
}
