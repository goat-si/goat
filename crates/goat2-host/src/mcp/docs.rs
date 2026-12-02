//! `docs.search` (`goat_docs_search`) and `docs.read` (`goat_docs_read`) MCP handlers.
//!
//! Serves embedded built-in GOAT documentation alongside safe, strictly-bounded reads of
//! Markdown and plain-text documentation files under the caller's `<workspace>/docs/` folder.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::mcp::workspace_path::PrivateData;

const DEFAULT_SEARCH_LIMIT: u32 = 10;
const MAX_SEARCH_LIMIT: u32 = 50;
const MAX_QUERY_UTF16: usize = 256;

const DEFAULT_READ_MAX_LINES: u32 = 200;
const MAX_READ_MAX_LINES: u32 = 500;
const DEFAULT_READ_MAX_BYTES: u32 = 32_768;
const MAX_READ_MAX_BYTES: u32 = 65_536;
const MAX_PATH_BYTES: usize = 512;

/// Maximum per-file size read when scanning workspace docs (256 KiB).
const MAX_SEARCH_FILE_BYTES: u64 = 256 * 1024;
/// Maximum per-file size read when serving a direct `docs.read` call (1 MiB).
const MAX_READ_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum number of workspace files scanned during a single `docs.search` call.
const MAX_WORKSPACE_FILES_SCANNED: usize = 500;
/// Maximum snippet length in Unicode scalar values.
const MAX_SNIPPET_CHARS: usize = 240;

const ALLOWED_DOC_EXTENSIONS: &[&str] = &["md", "markdown", "txt", "mdx", "rst"];

/// Scope filter for `docs.search`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocsScope {
    #[default]
    All,
    Bundled,
    Workspace,
}

impl DocsScope {
    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Bundled => "bundled",
            Self::Workspace => "workspace",
        }
    }
}

/// `docs.search` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsSearchArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub scope: Option<DocsScope>,
}

/// `docs.read` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsReadArgs {
    pub path: String,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub max_lines: Option<u32>,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
struct BundledDoc {
    path: &'static str,
    title: &'static str,
    content: &'static str,
}

const BUNDLED_DOCS: &[BundledDoc] = &[
    BundledDoc {
        path: "bundled/getting-started.md",
        title: "Getting Started with GOAT",
        content: r#"# Getting Started with GOAT

GOAT coordinates coding threads, isolated git worktrees, and host-managed tools from a single local or fleet host.

## Core Concepts

- **Projects**: Each project points to a local repository workspace root and may carry a checked-in `goat.json` configuration file.
- **Threads**: Conversations run either in the shared project checkout or in an isolated managed git worktree.
- **Agent MCP Surface**: Agents discover capabilities with `goat_describe` (`surface.describe`) and invoke paths with `goat_call` (`surface.call`).

## First Steps

1. Inspect projects with `project.list` or `project.read`.
2. Check host readiness with `environment.read` and `host.status`.
3. Search built-in and workspace guides with `docs.search`, then open full pages with `docs.read`.
"#,
    },
    BundledDoc {
        path: "bundled/worktrees.md",
        title: "Worktrees and Project Configuration (goat.json)",
        content: r#"# Worktrees and Project Configuration (`goat.json`)

GOAT can prepare an isolated git worktree for each thread so parallel runs do not collide on uncommitted files or build folders.

## `goat.json` Fields

Place `goat.json` at the repository root to share worktree defaults with your team:

- `defaultThreadEnvMode`: Choose `"local"` or `"worktree"` as the default execution mode.
- `worktreeSubmodules`: Control submodule updates (`"recursive"`, `"top-level"`, or `"none"`).
- `worktreeSparseExclude`: List up to 32 repository-relative directories omitted via sparse checkout.
- `symlinkDirectories`: List up to 32 repository-relative directories to symlink from the project checkout into each new worktree. GOAT validates that every source path stays inside the project root and never overwrites an existing path in the new worktree.
- `buildOutputs`: List up to 32 repository-relative build output paths. Configured build outputs are recognized as regenerable artifacts, excluded from `.worktreeinclude` copying, and accounted for during worktree cleanup.
- `scripts`: Project run/check/setup scripts, including `runOnWorktreeCreate`.

## `.worktreeinclude`

A repository may also carry `.worktreeinclude` (gitignore pattern syntax) to copy untracked ignored configuration files into new worktrees. Built-in build folders (`target`, `node_modules`, `dist`, `build`, etc.) and configured `buildOutputs` are always skipped.
"#,
    },
    BundledDoc {
        path: "bundled/mcp-surface.md",
        title: "Agent MCP Surface",
        content: r#"# Agent MCP Surface

Every agent session connects to the host over an authenticated MCP endpoint exposing two core tools:

- `goat_describe` (`surface.describe`): Search capabilities by query or inspect full schemas, guides, and examples for specific paths.
- `goat_call` (`surface.call`): Invoke any registered host capability path with typed JSON arguments.

## Read vs Write Effects

- **Read paths** (such as `docs.search`, `docs.read`, `environment.read`, `project.list`, `thread.read`, `host.status`) have no side effects and never consume idempotency keys.
- **Write and destructive paths** declare required capabilities and idempotency semantics (`clientRequestId`) so retries safely replay recorded outcomes instead of duplicating mutations.

## Documentation and Environment Inspection

- Use `docs.search` to locate relevant topics across bundled GOAT guides and `<workspace>/docs/`.
- Use `docs.read` with `startLine`, `maxLines`, and `maxBytes` to read bounded sections safely.
- Use `environment.read` to inspect OS, CPU count, runtime version, and available developer toolchains without exposing environment secrets.
"#,
    },
    BundledDoc {
        path: "bundled/threads-and-tasks.md",
        title: "Threads, Delegated Tasks, and Queues",
        content: r#"# Threads, Delegated Tasks, and Queues

GOAT supports both top-level threads and delegated child tasks with structured lifecycle reporting.

## Launching and Waiting

- `thread.launch`: Starts a new top-level thread (locally or on a peer host).
- `task.create`: Delegates scoped work to a child task owned by the calling thread.
- `task.read` / `task.cancel`: Inspect status or cancel an active delegated child task.
- `thread.wait` / `thread.unwatch`: Wait for completion or stop completion notifications.
- `thread.report_result` / `origin.report`: Report structured completion or progress back to the caller.

## Thread Queues and Decisions

- `queue.list`, `queue.read`, `queue.edit`, `queue.reorder`, `queue.cancel`, `queue.resume`: Inspect and manage queued follow-up runs on an owned thread.
- `decision.request`: Ask the person or parent thread to choose among concrete options. Silence never approves a decision.
"#,
    },
    BundledDoc {
        path: "bundled/permissions-and-security.md",
        title: "Permissions, Approvals, and Secret Safety",
        content: r#"# Permissions, Approvals, and Secret Safety

GOAT enforces fail-closed boundaries across workspace paths, host settings, credentials, and process execution.

## Workspace and Docs Boundaries

- Relative paths with `..` traversal, absolute roots, drive prefixes, NUL bytes, or symlinks escaping the allowed root are rejected before reading or writing.
- Host private data directories are excluded from workspace file access.

## Secret Hygiene

- Sensitive credentials and environment variables are never dumped by read endpoints such as `environment.read` or `environment.settings_read`.
- When a workflow needs a secret or sensitive approval, use `handoff.create` or `decision.request` so the person handles it explicitly.
"#,
    },
    BundledDoc {
        path: "bundled/fleet-and-remote.md",
        title: "Fleet Hosts and Remote Dispatch",
        content: r#"# Fleet Hosts and Remote Dispatch

GOAT can inspect and dispatch work across bound peer machines in a fleet.

## Inspecting Fleet Capacity

- `host.status`: Returns local and peer reachability, pressure levels, CPU/memory/disk metrics, and optional placement rankings when `placement` filters are provided.
- `machine.status`: Lists bound fleet machines and identity trust status.

## Remote Execution

- Pass `host` to supported dispatch paths such as `thread.launch` or `ssh.thread_launch` to launch work on a bound peer host.
- Identity changes always require explicit person approval through `machine.trust`.
"#,
    },
    BundledDoc {
        path: "bundled/settings-and-environment.md",
        title: "Settings, Usage, and Environment Inspection",
        content: r#"# Settings, Usage, and Environment Inspection

Agents can inspect host runtime characteristics and allowlisted configuration without accessing secrets.

## Endpoints

- `environment.read`: Reports OS family/name/arch, safe machine hostname, host crate version, CPU count, workspace status, and bounded `--version` probes for allowlisted toolchains (`git`, `rustc`, `cargo`, `node`, `pnpm`, `python3`).
- `environment.settings_read`: Reads allowlisted non-secret host settings.
- `environment.settings_update`: Applies allowlisted settings patches with `clientRequestId` and `settings.write` authorization.
- `environment.usage`: Reads aggregated token and estimated cost usage buckets (`today`, `week7d`, `month30d`, `all`).
"#,
    },
];

#[derive(Debug, Clone)]
struct SearchCandidate {
    path: String,
    title: String,
    source: &'static str,
    score: u32,
    snippet: String,
    line: u32,
}

fn invalid_params(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

/// Resolves the caller's workspace root directory from their thread card, if any.
pub(crate) fn caller_workspace_root(host: &Host, caller: &Caller) -> Option<PathBuf> {
    let card = host.store().card(&caller.thread_id)?;
    let raw = card
        .workspace
        .as_ref()
        .and_then(|ws| {
            ws.worktree_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!ws.root.trim().is_empty()).then_some(ws.root.as_str()))
        })
        .or_else(|| (!card.engine.cwd.trim().is_empty()).then_some(card.engine.cwd.as_str()))?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

/// Resolves and validates `<workspace>/docs/` so it must exist as a real directory inside the
/// canonical workspace root and outside the host private data directory.
fn resolve_workspace_docs_root(workspace_root: &Path, data_dir: Option<&Path>) -> Option<PathBuf> {
    let canonical_workspace = std::fs::canonicalize(workspace_root).ok()?;
    let docs_candidate = canonical_workspace.join("docs");
    let meta = std::fs::symlink_metadata(&docs_candidate).ok()?;
    if meta.file_type().is_symlink() {
        let target = std::fs::canonicalize(&docs_candidate).ok()?;
        if !target.starts_with(&canonical_workspace) || target == canonical_workspace {
            return None;
        }
    }
    let canonical_docs = std::fs::canonicalize(&docs_candidate).ok()?;
    if !canonical_docs.is_dir() || !canonical_docs.starts_with(&canonical_workspace) {
        return None;
    }
    if let Some(dir) = data_dir
        && let Ok(private) = PrivateData::new(dir)
        && private.contains(&canonical_workspace, &canonical_docs)
    {
        return None;
    }
    Some(canonical_docs)
}

fn extract_title(path: &str, content: &str) -> String {
    for line in content.lines().take(20) {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("# ") {
            let clean = heading.trim();
            if !clean.is_empty() {
                return clean.to_owned();
            }
        }
    }
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn tokenize_query(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    for raw in query.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.') {
        let lower = raw.trim_matches('.').to_ascii_lowercase();
        if !lower.is_empty() && seen.insert(lower.clone()) {
            tokens.push(lower);
        }
    }
    if tokens.is_empty() {
        let trimmed = query.trim().to_ascii_lowercase();
        if !trimmed.is_empty() {
            tokens.push(trimmed);
        }
    }
    tokens
}

fn clamp_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn score_document(
    path: &str,
    title: &str,
    source: &'static str,
    content: &str,
    query_lower: &str,
    tokens: &[String],
) -> Option<SearchCandidate> {
    let title_lower = title.to_ascii_lowercase();
    let path_lower = path.to_ascii_lowercase();
    let content_lower = content.to_ascii_lowercase();

    let mut score: u32 = 0;
    let mut matched_tokens: u32 = 0;

    if title_lower.contains(query_lower) {
        score += 100;
    }
    if path_lower.contains(query_lower) {
        score += 60;
    }
    if content_lower.contains(query_lower) {
        score += 40;
    }

    for token in tokens {
        let in_title = title_lower.contains(token.as_str());
        let in_path = path_lower.contains(token.as_str());
        let in_body = content_lower.contains(token.as_str());
        if in_title || in_path || in_body {
            matched_tokens += 1;
            if in_title {
                score += 25;
            }
            if in_path {
                score += 15;
            }
            if in_body {
                score += 5;
            }
        }
    }

    if score == 0 || matched_tokens == 0 {
        return None;
    }

    // Strongly boost documents matching all query terms.
    if matched_tokens as usize == tokens.len() {
        score += 50 * matched_tokens;
    }

    // Find best matching line for snippet & 1-based line number.
    let mut best_line_num: u32 = 1;
    let mut best_line_score: u32 = 0;
    let mut best_line_text = "";
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let mut line_score: u32 = 0;
        if lower.contains(query_lower) {
            line_score += 40;
        }
        if trimmed.starts_with('#') {
            line_score += 4;
        }
        for token in tokens {
            if lower.contains(token.as_str()) {
                line_score += 10;
            }
        }
        if line_score > best_line_score {
            best_line_score = line_score;
            best_line_num = (idx + 1) as u32;
            best_line_text = trimmed;
        }
    }

    if best_line_text.is_empty() {
        best_line_text = content
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(title);
    }

    Some(SearchCandidate {
        path: path.to_owned(),
        title: title.to_owned(),
        source,
        score,
        snippet: clamp_chars(best_line_text, MAX_SNIPPET_CHARS),
        line: best_line_num,
    })
}

fn has_allowed_doc_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ALLOWED_DOC_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn read_safe_utf8_file(path: &Path, max_bytes: u64) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes || buf.contains(&0) {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn collect_workspace_doc_matches(
    docs_root: &Path,
    query_lower: &str,
    tokens: &[String],
    out: &mut Vec<SearchCandidate>,
) {
    let mut stack: Vec<PathBuf> = vec![docs_root.to_path_buf()];
    let mut scanned_files: usize = 0;

    while let Some(dir) = stack.pop() {
        if scanned_files >= MAX_WORKSPACE_FILES_SCANNED {
            break;
        }
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
        children.sort();

        // Push subdirectories in reverse so sorted order is visited first.
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for child in children {
            if scanned_files >= MAX_WORKSPACE_FILES_SCANNED {
                break;
            }
            let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Ignore hidden files and hidden directories.
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&child) else {
                continue;
            };
            // Never follow symlinks during workspace docs walk.
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.file_type().is_dir() {
                subdirs.push(child);
                continue;
            }
            if !meta.file_type().is_file() || !has_allowed_doc_extension(&child) {
                continue;
            }
            scanned_files += 1;
            let Some(content) = read_safe_utf8_file(&child, MAX_SEARCH_FILE_BYTES) else {
                continue;
            };
            let Ok(rel) = child.strip_prefix(docs_root) else {
                continue;
            };
            let rel_str = rel
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            let doc_path = format!("docs/{rel_str}");
            let title = extract_title(&doc_path, &content);
            if let Some(candidate) = score_document(
                &doc_path,
                &title,
                "workspace",
                &content,
                query_lower,
                tokens,
            ) {
                out.push(candidate);
            }
        }

        for subdir in subdirs.into_iter().rev() {
            stack.push(subdir);
        }
    }
}

/// Executes `docs.search` with an explicit optional workspace root and host data directory.
pub(crate) fn search_docs(
    args: DocsSearchArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    let query_trimmed = args.query.trim();
    if query_trimmed.is_empty() {
        return invalid_params("query must not be empty.");
    }
    if query_trimmed.encode_utf16().count() > MAX_QUERY_UTF16 {
        return invalid_params(format!(
            "query must be at most {MAX_QUERY_UTF16} UTF-16 code units."
        ));
    }
    if query_trimmed
        .chars()
        .any(|c| c.is_control() && c != ' ' && c != '\t')
    {
        return invalid_params("query must not contain control characters.");
    }

    let limit = args.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return invalid_params(format!("limit must be between 1 and {MAX_SEARCH_LIMIT}."));
    }

    let scope = args.scope.unwrap_or_default();
    let query_lower = query_trimmed.to_ascii_lowercase();
    let tokens = tokenize_query(query_trimmed);
    if tokens.is_empty() {
        return invalid_params("query must contain searchable text.");
    }

    let mut matches: Vec<SearchCandidate> = Vec::new();

    if matches!(scope, DocsScope::All | DocsScope::Bundled) {
        for doc in BUNDLED_DOCS {
            if let Some(candidate) = score_document(
                doc.path,
                doc.title,
                "bundled",
                doc.content,
                &query_lower,
                &tokens,
            ) {
                matches.push(candidate);
            }
        }
    }

    if matches!(scope, DocsScope::All | DocsScope::Workspace)
        && let Some(ws) = workspace_root
        && let Some(docs_root) = resolve_workspace_docs_root(ws, data_dir)
    {
        collect_workspace_doc_matches(&docs_root, &query_lower, &tokens, &mut matches);
    }

    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| match (a.source, b.source) {
                ("bundled", "workspace") => Ordering::Less,
                ("workspace", "bundled") => Ordering::Greater,
                _ => Ordering::Equal,
            })
            .then_with(|| a.path.cmp(&b.path))
    });

    let total = matches.len();
    let truncated = total > limit as usize;
    matches.truncate(limit as usize);

    let items: Vec<Value> = matches
        .into_iter()
        .map(|m| {
            json!({
                "path": m.path,
                "title": m.title,
                "source": m.source,
                "snippet": m.snippet,
                "line": m.line,
            })
        })
        .collect();

    SurfaceResult::ok(json!({
        "query": query_trimmed,
        "scope": scope.as_str(),
        "matches": items,
        "total": total,
        "truncated": truncated,
    }))
}

/// Validates a caller-provided documentation path strictly against traversal or OS escapes.
fn validate_doc_path(raw: &str) -> Result<String, &'static str> {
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

fn find_bundled_doc(normalized_path: &str) -> Option<&'static BundledDoc> {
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

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn slice_doc_content(
    path: &str,
    source: &'static str,
    title: &str,
    content: &str,
    start_line: u32,
    max_lines: u32,
    max_bytes: u32,
) -> Value {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    if total_lines == 0 || (start_line as usize) > total_lines {
        return json!({
            "path": path,
            "source": source,
            "title": title,
            "content": "",
            "totalLines": total_lines,
            "startLine": start_line,
            "endLine": if total_lines == 0 { 0 } else { start_line.saturating_sub(1) },
            "truncated": false,
        });
    }

    let start_idx = (start_line - 1) as usize;
    let max_bytes = max_bytes as usize;
    let mut out = String::new();
    let mut lines_taken: usize = 0;
    let mut truncated_by_bytes = false;

    for line in lines.iter().skip(start_idx).take(max_lines as usize) {
        let sep_len = usize::from(!out.is_empty());
        if out.len() + sep_len + line.len() <= max_bytes {
            if sep_len == 1 {
                out.push('\n');
            }
            out.push_str(line);
            lines_taken += 1;
        } else if out.is_empty() {
            let cut = floor_char_boundary(line, max_bytes);
            out.push_str(&line[..cut]);
            lines_taken = 1;
            truncated_by_bytes = true;
            break;
        } else {
            truncated_by_bytes = true;
            break;
        }
    }

    let end_line = start_line as usize + lines_taken.saturating_sub(1);
    let truncated = truncated_by_bytes || end_line < total_lines;

    json!({
        "path": path,
        "source": source,
        "title": title,
        "content": out,
        "totalLines": total_lines,
        "startLine": start_line,
        "endLine": end_line,
        "truncated": truncated,
    })
}

enum WorkspaceReadError {
    NotFound,
    PermissionDenied(&'static str),
    Invalid(&'static str),
}

/// Safely reads a workspace documentation file strictly confined inside `<workspace>/docs/`.
/// Never includes absolute host filesystem paths in any error.
fn read_workspace_doc(
    docs_root: &Path,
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

    // Walk every component from docs_root checking symlink escapes before opening.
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
            let target = std::fs::canonicalize(&cur).map_err(|_| {
                WorkspaceReadError::PermissionDenied(
                    "symlinked documentation path escapes docs root or is dangling.",
                )
            })?;
            if !target.starts_with(docs_root) || target == docs_root {
                return Err(WorkspaceReadError::PermissionDenied(
                    "symlinked documentation path escapes the workspace docs root.",
                ));
            }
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

    let meta = std::fs::metadata(&canonical_target)
        .map_err(|_| WorkspaceReadError::PermissionDenied("documentation file cannot be read."))?;
    if !meta.is_file() {
        return Err(WorkspaceReadError::Invalid(
            "requested documentation path is not a regular file.",
        ));
    }
    if meta.len() > MAX_READ_FILE_BYTES {
        return Err(WorkspaceReadError::Invalid(
            "documentation file exceeds maximum readable size.",
        ));
    }

    let file = std::fs::File::open(&canonical_target).map_err(|_| {
        WorkspaceReadError::PermissionDenied("documentation file cannot be opened.")
    })?;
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

/// Executes `docs.read` with an explicit optional workspace root and host data directory.
pub(crate) fn read_doc(
    args: DocsReadArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    let normalized = match validate_doc_path(&args.path) {
        Ok(p) => p,
        Err(msg) => return invalid_params(msg),
    };

    let start_line = args.start_line.unwrap_or(1);
    if start_line == 0 {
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

    // Explicit `bundled/...` always resolves against bundled docs only.
    if normalized.starts_with("bundled/") {
        return match find_bundled_doc(&normalized) {
            Some(doc) => SurfaceResult::ok(slice_doc_content(
                doc.path,
                "bundled",
                doc.title,
                doc.content,
                start_line,
                max_lines,
                max_bytes,
            )),
            None => SurfaceResult::err(
                ErrorCode::NotFound,
                "doc_not_found",
                "Requested bundled documentation page was not found.",
                false,
            ),
        };
    }

    // Try workspace `<workspace>/docs/` first.
    let explicit_workspace_prefix = normalized.starts_with("docs/");
    let rel_under_docs = normalized.strip_prefix("docs/").unwrap_or(&normalized);

    if let Some(ws) = workspace_root
        && let Some(docs_root) = resolve_workspace_docs_root(ws, data_dir)
    {
        match read_workspace_doc(&docs_root, rel_under_docs) {
            Ok((display_path, content)) => {
                let title = extract_title(&display_path, &content);
                return SurfaceResult::ok(slice_doc_content(
                    &display_path,
                    "workspace",
                    &title,
                    &content,
                    start_line,
                    max_lines,
                    max_bytes,
                ));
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
            Err(WorkspaceReadError::NotFound) => {}
        }
    }

    // Fall back to bundled topic by bare filename/topic when not explicitly scoped to `docs/`.
    if !explicit_workspace_prefix && let Some(doc) = find_bundled_doc(&normalized) {
        return SurfaceResult::ok(slice_doc_content(
            doc.path,
            "bundled",
            doc.title,
            doc.content,
            start_line,
            max_lines,
            max_bytes,
        ));
    }

    SurfaceResult::err(
        ErrorCode::NotFound,
        "doc_not_found",
        "Requested documentation page was not found.",
        false,
    )
}

/// Host entrypoint for `docs.search`.
pub(crate) async fn handle_search(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: DocsSearchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let workspace_root = caller_workspace_root(host, caller);
    let data_dir = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || {
        search_docs(args, workspace_root.as_deref(), Some(&data_dir))
    })
    .await
    .unwrap_or_else(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "docs_search_failed",
            "Documentation search failed unexpectedly.",
            true,
        )
    })
}

/// Host entrypoint for `docs.read`.
pub(crate) async fn handle_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: DocsReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let workspace_root = caller_workspace_root(host, caller);
    let data_dir = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || read_doc(args, workspace_root.as_deref(), Some(&data_dir)))
        .await
        .unwrap_or_else(|_| {
            SurfaceResult::err(
                ErrorCode::Internal,
                "docs_read_failed",
                "Documentation read failed unexpectedly.",
                true,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_docs_search_ranks_and_truncates() {
        let res = search_docs(
            DocsSearchArgs {
                query: "symlinkDirectories buildOutputs".into(),
                limit: Some(5),
                scope: Some(DocsScope::Bundled),
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("expected ok: {res:?}");
        };
        let matches = value["matches"].as_array().unwrap();
        assert!(!matches.is_empty());
        assert_eq!(matches[0]["path"], "bundled/worktrees.md");
        assert_eq!(matches[0]["source"], "bundled");
        assert!(matches[0]["line"].as_u64().unwrap() >= 1);

        // Limit=1 triggers truncation when multiple bundled docs match "GOAT".
        let limited = search_docs(
            DocsSearchArgs {
                query: "GOAT".into(),
                limit: Some(1),
                scope: Some(DocsScope::Bundled),
            },
            None,
            None,
        );
        let SurfaceResult::Ok { value: lv, .. } = limited else {
            panic!("expected ok: {limited:?}");
        };
        assert_eq!(lv["matches"].as_array().unwrap().len(), 1);
        assert!(lv["total"].as_u64().unwrap() > 1);
        assert_eq!(lv["truncated"], true);
    }

    #[test]
    fn search_rejects_empty_and_invalid_queries() {
        for bad in ["", "   ", "hello\0world", "line1\nline2"] {
            let res = search_docs(
                DocsSearchArgs {
                    query: bad.into(),
                    limit: None,
                    scope: None,
                },
                None,
                None,
            );
            assert!(
                matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
                "expected invalid request for {bad:?}, got {res:?}"
            );
        }
        let bad_limit = search_docs(
            DocsSearchArgs {
                query: "worktree".into(),
                limit: Some(0),
                scope: None,
            },
            None,
            None,
        );
        assert!(matches!(
            bad_limit,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
        ));
    }

    #[test]
    fn workspace_docs_search_and_read_with_utf8_byte_and_line_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("guides")).unwrap();
        std::fs::write(
            docs.join("guides/deploy.md"),
            "# Deployment Guide\nLine 2: alpha 😀 beta\nLine 3: gamma\nLine 4: delta\n",
        )
        .unwrap();
        // Hidden file and binary file must be ignored by search.
        std::fs::write(docs.join(".secret.md"), "Deployment Guide secret").unwrap();
        std::fs::write(docs.join("binary.md"), b"Deployment\0Guide").unwrap();

        let search = search_docs(
            DocsSearchArgs {
                query: "Deployment Guide".into(),
                limit: Some(10),
                scope: Some(DocsScope::Workspace),
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: sv, .. } = search else {
            panic!("expected ok: {search:?}");
        };
        let matches = sv["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["path"], "docs/guides/deploy.md");
        assert_eq!(matches[0]["source"], "workspace");
        assert_eq!(matches[0]["title"], "Deployment Guide");

        // Read bounded by startLine + maxLines.
        let read = read_doc(
            DocsReadArgs {
                path: "guides/deploy.md".into(),
                start_line: Some(2),
                max_lines: Some(2),
                max_bytes: Some(1024),
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: rv, .. } = read else {
            panic!("expected ok: {read:?}");
        };
        assert_eq!(rv["path"], "docs/guides/deploy.md");
        assert_eq!(rv["source"], "workspace");
        assert_eq!(rv["totalLines"], 4);
        assert_eq!(rv["startLine"], 2);
        assert_eq!(rv["endLine"], 3);
        assert_eq!(rv["truncated"], true);
        assert_eq!(rv["content"], "Line 2: alpha 😀 beta\nLine 3: gamma");

        // Read bounded by maxBytes in the middle of a multi-byte UTF-8 emoji!
        let tiny = read_doc(
            DocsReadArgs {
                path: "docs/guides/deploy.md".into(),
                start_line: Some(2),
                max_lines: Some(10),
                max_bytes: Some(16), // lands inside the 4-byte emoji
            },
            Some(dir.path()),
            None,
        );
        let SurfaceResult::Ok { value: tv, .. } = tiny else {
            panic!("expected ok: {tiny:?}");
        };
        let content = tv["content"].as_str().unwrap();
        assert!(content.len() <= 16);
        assert_eq!(content, "Line 2: alpha ");
        assert_eq!(tv["truncated"], true);
    }

    #[cfg(unix)]
    #[test]
    fn docs_read_rejects_traversal_and_symlink_escapes_without_leaking_paths() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let docs = workspace.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let outside_secret = dir.path().join("outside-secret.txt");
        std::fs::write(&outside_secret, "TOP_SECRET_OUTSIDE_FILE").unwrap();

        // Symlink inside docs/ pointing outside docs/.
        std::os::unix::fs::symlink(&outside_secret, docs.join("escape.md")).unwrap();
        // Dangling symlink inside docs/.
        std::os::unix::fs::symlink(dir.path().join("missing.md"), docs.join("dangling.md"))
            .unwrap();
        // Subdirectory (non-regular file).
        std::fs::create_dir_all(docs.join("subdir")).unwrap();

        let traversal_cases = [
            "../outside-secret.txt",
            "docs/../../outside-secret.txt",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
            "guides\\..\\secret.md",
            "foo\0bar.md",
            "~/.ssh/id_rsa",
            ".git/config",
            "escape.md",
            "docs/escape.md",
            "dangling.md",
            "subdir",
        ];

        let dir_str = dir.path().display().to_string();
        for bad in traversal_cases {
            let res = read_doc(
                DocsReadArgs {
                    path: bad.into(),
                    start_line: None,
                    max_lines: None,
                    max_bytes: None,
                },
                Some(&workspace),
                None,
            );
            let SurfaceResult::Error { error } = res else {
                panic!("expected rejection for {bad:?}, got {res:?}");
            };
            assert!(
                matches!(
                    error.code,
                    ErrorCode::InvalidRequest | ErrorCode::PermissionDenied
                ),
                "unexpected error code for {bad:?}: {error:?}"
            );
            assert!(
                !error.message.contains(&dir_str)
                    && !error.message.contains("TOP_SECRET_OUTSIDE_FILE"),
                "error leaked host path or secret for {bad:?}: {}",
                error.message
            );
        }
    }
}
