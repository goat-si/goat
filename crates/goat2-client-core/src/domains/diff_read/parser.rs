//! Unified diff parser with binary detection, per-file truncation budgets, and syntax hints.

use super::{
    DiffFile, DiffFileStatus, DiffFileSummary, DiffHunk, DiffLine, DiffLineKind, DiffParseConfig,
    DiffReadError,
};

/// Infer a normalized syntax highlighting language hint from a repository-relative path.
pub fn syntax_hint_for_path(path: &str) -> &'static str {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let lower_name = file_name.to_ascii_lowercase();
    match lower_name.as_str() {
        "dockerfile" | "containerfile" => return "dockerfile",
        "makefile" | "gnumakefile" => return "makefile",
        "cmakelists.txt" => return "cmake",
        "cargo.lock" | "cargo.toml" => return "toml",
        "gemfile" | "podfile" => return "ruby",
        _ => {}
    }

    let ext = match file_name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => return "text",
    };

    match ext.as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "swift" => "swift",
        "kt" | "kts" => "kotlin",
        "java" => "java",
        "py" | "pyi" => "python",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "mm" => "cpp",
        "m" => "objc",
        "cs" => "csharp",
        "rb" => "ruby",
        "php" => "php",
        "sh" | "bash" | "zsh" | "fish" => "shell",
        "json" | "jsonc" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "xml" | "plist" | "svg" => "xml",
        "html" | "htm" => "html",
        "css" => "css",
        "scss" | "sass" => "scss",
        "md" | "markdown" | "mdx" => "markdown",
        "sql" => "sql",
        "proto" => "protobuf",
        "graphql" | "gql" => "graphql",
        "gradle" => "groovy",
        "tf" | "tfvars" => "hcl",
        _ => "text",
    }
}

/// Parse a unified diff payload into deterministic per-file structures while enforcing byte/line caps.
pub fn parse_unified_diff(
    raw: &str,
    config: &DiffParseConfig,
) -> Result<Vec<DiffFile>, DiffReadError> {
    let total_bytes = raw.len() as u64;
    if total_bytes > config.max_total_bytes {
        return Err(DiffReadError::DiffTooLarge {
            bytes: total_bytes,
            max_bytes: config.max_total_bytes,
        });
    }

    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }

    let mut files: Vec<DiffFile> = Vec::new();
    let mut current: Option<FileBuilder> = None;

    for raw_line in raw.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if line.starts_with("diff --git ") {
            if let Some(builder) = current.take() {
                files.push(builder.finish());
            }
            let (old_path, new_path) = parse_git_diff_header(line)?;
            current = Some(FileBuilder::new(old_path, new_path));
            continue;
        }

        // Support plain unified diffs that begin with `--- ` without a `diff --git` header.
        if current.is_none() && line.starts_with("--- ") {
            let old_path = normalize_diff_header_path(line.trim_start_matches("--- "));
            current = Some(FileBuilder::new(old_path, None));
            continue;
        }

        let Some(builder) = current.as_mut() else {
            continue;
        };

        builder.push_line(line, config)?;
    }

    if let Some(builder) = current.take() {
        files.push(builder.finish());
    }

    Ok(files)
}

struct FileBuilder {
    old_path: Option<String>,
    new_path: Option<String>,
    is_new_file: bool,
    is_deleted_file: bool,
    is_renamed: bool,
    is_binary: bool,
    is_truncated: bool,
    truncation_reason: Option<String>,
    additions: u32,
    deletions: u32,
    bytes_used: u64,
    lines_used: u32,
    hunks: Vec<DiffHunk>,
    active_hunk: Option<HunkCursor>,
}

struct HunkCursor {
    hunk: DiffHunk,
    next_old: u32,
    next_new: u32,
}

impl FileBuilder {
    fn new(old_path: Option<String>, new_path: Option<String>) -> Self {
        Self {
            old_path,
            new_path,
            is_new_file: false,
            is_deleted_file: false,
            is_renamed: false,
            is_binary: false,
            is_truncated: false,
            truncation_reason: None,
            additions: 0,
            deletions: 0,
            bytes_used: 0,
            lines_used: 0,
            hunks: Vec::new(),
            active_hunk: None,
        }
    }

    fn flush_hunk(&mut self) {
        if let Some(cursor) = self.active_hunk.take() {
            self.hunks.push(cursor.hunk);
        }
    }

    fn push_line(&mut self, line: &str, config: &DiffParseConfig) -> Result<(), DiffReadError> {
        if self.active_hunk.is_none() {
            if let Some(rest) = line.strip_prefix("rename from ") {
                self.old_path = Some(unquote_git_path(rest));
                self.is_renamed = true;
                return Ok(());
            }
            if let Some(rest) = line.strip_prefix("rename to ") {
                self.new_path = Some(unquote_git_path(rest));
                self.is_renamed = true;
                return Ok(());
            }
            if line.starts_with("new file mode ") {
                self.is_new_file = true;
                return Ok(());
            }
            if line.starts_with("deleted file mode ") {
                self.is_deleted_file = true;
                return Ok(());
            }
            if line.starts_with("Binary files ") || line == "GIT binary patch" {
                self.is_binary = true;
                self.hunks.clear();
                return Ok(());
            }
            if let Some(rest) = line.strip_prefix("--- ") {
                if rest.trim() == "/dev/null" {
                    self.is_new_file = true;
                } else if let Some(path) = normalize_diff_header_path(rest) {
                    self.old_path = Some(path);
                }
                return Ok(());
            }
            if let Some(rest) = line.strip_prefix("+++ ") {
                if rest.trim() == "/dev/null" {
                    self.is_deleted_file = true;
                } else if let Some(path) = normalize_diff_header_path(rest) {
                    self.new_path = Some(path);
                }
                return Ok(());
            }
        }

        if self.is_binary {
            return Ok(());
        }

        if line.starts_with("@@ ") {
            self.flush_hunk();
            if self.is_truncated {
                return Ok(());
            }
            let hunk = parse_hunk_header(line)?;
            let next_old = hunk.old_start;
            let next_new = hunk.new_start;
            self.active_hunk = Some(HunkCursor {
                hunk,
                next_old,
                next_new,
            });
            return Ok(());
        }

        let Some(cursor) = self.active_hunk.as_mut() else {
            return Ok(());
        };

        let (kind, body) = if let Some(rest) = line.strip_prefix('+') {
            (DiffLineKind::Addition, rest)
        } else if let Some(rest) = line.strip_prefix('-') {
            (DiffLineKind::Deletion, rest)
        } else if let Some(rest) = line.strip_prefix(' ') {
            (DiffLineKind::Context, rest)
        } else if line.starts_with("\\ No newline") {
            (DiffLineKind::NoNewline, line)
        } else {
            return Ok(());
        };

        match kind {
            DiffLineKind::Addition => self.additions = self.additions.saturating_add(1),
            DiffLineKind::Deletion => self.deletions = self.deletions.saturating_add(1),
            DiffLineKind::Context | DiffLineKind::NoNewline => {}
        }

        if self.is_truncated {
            return Ok(());
        }

        let next_bytes = self.bytes_used.saturating_add(line.len() as u64 + 1);
        let next_lines = self.lines_used.saturating_add(1);
        if next_bytes > config.max_file_bytes {
            self.is_truncated = true;
            self.truncation_reason = Some(format!(
                "file diff exceeded byte budget ({} bytes)",
                config.max_file_bytes
            ));
            return Ok(());
        }
        if next_lines > config.max_lines_per_file {
            self.is_truncated = true;
            self.truncation_reason = Some(format!(
                "file diff exceeded line budget ({} lines)",
                config.max_lines_per_file
            ));
            return Ok(());
        }

        self.bytes_used = next_bytes;
        self.lines_used = next_lines;

        let (old_line, new_line) = match kind {
            DiffLineKind::Context => {
                let o = cursor.next_old;
                let n = cursor.next_new;
                cursor.next_old = cursor.next_old.saturating_add(1);
                cursor.next_new = cursor.next_new.saturating_add(1);
                (Some(o), Some(n))
            }
            DiffLineKind::Addition => {
                let n = cursor.next_new;
                cursor.next_new = cursor.next_new.saturating_add(1);
                (None, Some(n))
            }
            DiffLineKind::Deletion => {
                let o = cursor.next_old;
                cursor.next_old = cursor.next_old.saturating_add(1);
                (Some(o), None)
            }
            DiffLineKind::NoNewline => (None, None),
        };

        cursor.hunk.lines.push(DiffLine {
            kind,
            old_line,
            new_line,
            content: body.to_owned(),
        });
        Ok(())
    }

    fn finish(mut self) -> DiffFile {
        self.flush_hunk();
        let path = self
            .new_path
            .clone()
            .or_else(|| self.old_path.clone())
            .unwrap_or_default();
        let old_path = match (&self.old_path, &self.new_path) {
            (Some(old), Some(new)) if old != new => Some(old.clone()),
            _ => None,
        };
        let status = if self.is_binary {
            DiffFileStatus::Binary
        } else if self.is_renamed || old_path.is_some() {
            DiffFileStatus::Renamed
        } else if self.is_new_file {
            DiffFileStatus::Added
        } else if self.is_deleted_file {
            DiffFileStatus::Deleted
        } else {
            DiffFileStatus::Modified
        };
        let syntax_hint = syntax_hint_for_path(&path).to_owned();
        DiffFile {
            summary: DiffFileSummary {
                path,
                old_path,
                status,
                additions: self.additions,
                deletions: self.deletions,
                is_binary: self.is_binary,
                is_truncated: self.is_truncated,
                reviewed: false,
                syntax_hint,
            },
            truncation_reason: self.truncation_reason,
            hunks: self.hunks,
        }
    }
}

fn parse_git_diff_header(line: &str) -> Result<(Option<String>, Option<String>), DiffReadError> {
    let rest = line
        .strip_prefix("diff --git ")
        .ok_or_else(|| DiffReadError::MalformedDiff {
            reason: "missing `diff --git ` prefix".into(),
        })?;
    let (first, second) =
        split_two_git_paths(rest).ok_or_else(|| DiffReadError::MalformedDiff {
            reason: format!("unable to parse diff header paths: `{line}`"),
        })?;
    Ok((
        normalize_diff_header_path(&first),
        normalize_diff_header_path(&second),
    ))
}

fn split_two_git_paths(input: &str) -> Option<(String, String)> {
    let trimmed = input.trim();
    if trimmed.starts_with('"') {
        let (first, rem) = parse_quoted_token(trimmed)?;
        let rem = rem.trim_start();
        let (second, _) = if rem.starts_with('"') {
            parse_quoted_token(rem)?
        } else {
            (rem.to_owned(), "")
        };
        return Some((first, second));
    }
    let idx = trimmed.find(" b/")?;
    let first = trimmed[..idx].to_owned();
    let second = trimmed[idx + 1..].to_owned();
    Some((first, second))
}

fn parse_quoted_token(input: &str) -> Option<(String, &str)> {
    let mut chars = input.char_indices();
    if chars.next()?.1 != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (idx, ch) in chars {
        if escaped {
            match ch {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return Some((out, &input[idx + 1..]));
        }
        out.push(ch);
    }
    None
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"')
        && let Some((unquoted, _)) = parse_quoted_token(trimmed)
    {
        return unquoted;
    }
    trimmed.to_owned()
}

fn normalize_diff_header_path(raw: &str) -> Option<String> {
    let no_tab = raw.split('\t').next().unwrap_or(raw).trim();
    if no_tab.is_empty() || no_tab == "/dev/null" {
        return None;
    }
    let unquoted = unquote_git_path(no_tab);
    let stripped = unquoted
        .strip_prefix("a/")
        .or_else(|| unquoted.strip_prefix("b/"))
        .unwrap_or(&unquoted);
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

fn parse_hunk_header(line: &str) -> Result<DiffHunk, DiffReadError> {
    let rest = line
        .strip_prefix("@@ ")
        .ok_or_else(|| DiffReadError::MalformedDiff {
            reason: format!("invalid hunk header `{line}`"),
        })?;
    let end_idx = rest
        .find(" @@")
        .ok_or_else(|| DiffReadError::MalformedDiff {
            reason: format!("missing closing `@@` in hunk header `{line}`"),
        })?;
    let ranges = &rest[..end_idx];
    let heading_raw = rest[end_idx + 3..].trim();
    let heading = (!heading_raw.is_empty()).then(|| heading_raw.to_owned());

    let mut parts = ranges.split_whitespace();
    let old_part = parts.next().ok_or_else(|| DiffReadError::MalformedDiff {
        reason: format!("missing old range in hunk header `{line}`"),
    })?;
    let new_part = parts.next().ok_or_else(|| DiffReadError::MalformedDiff {
        reason: format!("missing new range in hunk header `{line}`"),
    })?;

    let (old_start, old_count) = parse_hunk_range(old_part, '-')?;
    let (new_start, new_count) = parse_hunk_range(new_part, '+')?;

    Ok(DiffHunk {
        header: line.to_owned(),
        heading,
        old_start,
        old_count,
        new_start,
        new_count,
        lines: Vec::new(),
    })
}

fn parse_hunk_range(part: &str, prefix: char) -> Result<(u32, u32), DiffReadError> {
    let rest = part
        .strip_prefix(prefix)
        .ok_or_else(|| DiffReadError::MalformedDiff {
            reason: format!("expected `{prefix}` prefix in range `{part}`"),
        })?;
    if let Some((start_s, count_s)) = rest.split_once(',') {
        let start = start_s
            .parse::<u32>()
            .map_err(|_| DiffReadError::MalformedDiff {
                reason: format!("invalid line number `{start_s}`"),
            })?;
        let count = count_s
            .parse::<u32>()
            .map_err(|_| DiffReadError::MalformedDiff {
                reason: format!("invalid line count `{count_s}`"),
            })?;
        Ok((start, count))
    } else {
        let start = rest
            .parse::<u32>()
            .map_err(|_| DiffReadError::MalformedDiff {
                reason: format!("invalid line number `{rest}`"),
            })?;
        Ok((start, 1))
    }
}
