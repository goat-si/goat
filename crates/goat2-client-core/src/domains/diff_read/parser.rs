//! Unified diff parser with binary detection, per-file truncation budgets, and syntax hints.

use super::git_path::{decode_rename_path, parse_git_diff_header, parse_minus_plus_path};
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
///
/// Every section becomes one entry in patch order, so a git type change (a delete section plus an
/// add section) yields two entries with the same path. A payload over
/// [`DiffParseConfig::max_total_bytes`] is refused.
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
    // The whole payload fits, so only the per-file budgets can truncate.
    parse_sections(raw, config, u64::MAX)
}

/// Same as [`parse_unified_diff`], but a payload over [`DiffParseConfig::max_total_bytes`] is
/// truncated: hunk headers and lines past that budget are dropped and their files are marked
/// truncated. Every file is listed and its addition and deletion counts stay exact.
pub fn parse_unified_diff_truncated(
    raw: &str,
    config: &DiffParseConfig,
) -> Result<Vec<DiffFile>, DiffReadError> {
    let total_budget = if raw.len() as u64 > config.max_total_bytes {
        config.max_total_bytes
    } else {
        u64::MAX
    };
    parse_sections(raw, config, total_budget)
}

fn parse_sections(
    raw: &str,
    config: &DiffParseConfig,
    total_budget: u64,
) -> Result<Vec<DiffFile>, DiffReadError> {
    let mut budget = TotalBudget {
        max_bytes: total_budget,
        used_bytes: 0,
    };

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

        // Plain unified diffs without `diff --git`: start a new file whenever `--- ` appears
        // outside an open hunk after we have already seen `+++ ` or a hunk on the current file.
        if line.starts_with("--- ") {
            let starts_new_plain_file = match current.as_ref() {
                None => true,
                Some(b) => !b.in_hunk_body() && b.has_file_body_or_plus(),
            };
            if starts_new_plain_file {
                if let Some(builder) = current.take() {
                    files.push(builder.finish());
                }
                let mut builder = FileBuilder::new(None, None);
                builder.push_line(line, config, &mut budget)?;
                current = Some(builder);
                continue;
            }
        }

        let Some(builder) = current.as_mut() else {
            continue;
        };

        builder.push_line(line, config, &mut budget)?;
    }

    if let Some(builder) = current.take() {
        files.push(builder.finish());
    }

    Ok(files)
}

/// Hunk bytes retained so far across every file of one payload.
struct TotalBudget {
    max_bytes: u64,
    used_bytes: u64,
}

impl TotalBudget {
    fn fits(&self, cost: u64) -> bool {
        self.used_bytes.saturating_add(cost) <= self.max_bytes
    }

    fn truncation_reason(&self) -> String {
        format!("diff exceeded total byte budget ({} bytes)", self.max_bytes)
    }
}

struct FileBuilder {
    old_path: Option<String>,
    new_path: Option<String>,
    saw_plus_header: bool,
    saw_any_hunk: bool,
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
    hunk: Option<DiffHunk>,
    next_old: u32,
    next_new: u32,
    remaining_old: u32,
    remaining_new: u32,
}

impl FileBuilder {
    fn new(old_path: Option<String>, new_path: Option<String>) -> Self {
        Self {
            old_path,
            new_path,
            saw_plus_header: false,
            saw_any_hunk: false,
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

    fn in_hunk_body(&self) -> bool {
        self.active_hunk
            .as_ref()
            .is_some_and(|c| c.remaining_old > 0 || c.remaining_new > 0)
    }

    fn has_file_body_or_plus(&self) -> bool {
        self.saw_plus_header || self.saw_any_hunk || self.is_binary
    }

    fn flush_hunk(&mut self) {
        if let Some(cursor) = self.active_hunk.take()
            && let Some(hunk) = cursor.hunk
        {
            self.hunks.push(hunk);
        }
    }

    fn push_line(
        &mut self,
        line: &str,
        config: &DiffParseConfig,
        budget: &mut TotalBudget,
    ) -> Result<(), DiffReadError> {
        if !self.in_hunk_body() {
            if let Some(rest) = line.strip_prefix("rename from ") {
                self.old_path = Some(decode_rename_path(rest)?);
                self.is_renamed = true;
                return Ok(());
            }
            if let Some(rest) = line.strip_prefix("rename to ") {
                self.new_path = Some(decode_rename_path(rest)?);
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
                self.flush_hunk();
                self.is_binary = true;
                self.hunks.clear();
                return Ok(());
            }
            if let Some(rest) = line.strip_prefix("--- ") {
                match parse_minus_plus_path(rest, "a/")? {
                    None => self.is_new_file = true,
                    Some(path) => self.old_path = Some(path),
                }
                return Ok(());
            }
            if let Some(rest) = line.strip_prefix("+++ ") {
                self.saw_plus_header = true;
                match parse_minus_plus_path(rest, "b/")? {
                    None => self.is_deleted_file = true,
                    Some(path) => self.new_path = Some(path),
                }
                return Ok(());
            }
        }

        if self.is_binary {
            return Ok(());
        }

        if line.starts_with("@@ ") && !self.in_hunk_body() {
            self.flush_hunk();
            self.saw_any_hunk = true;
            let hunk = parse_hunk_header(line)?;
            let next_old = hunk.old_start;
            let next_new = hunk.new_start;
            let remaining_old = hunk.old_count;
            let remaining_new = hunk.new_count;

            let header_cost = line.len() as u64 + 1;
            let retain_hunk = if self.is_truncated {
                false
            } else if self.bytes_used.saturating_add(header_cost) > config.max_file_bytes {
                self.mark_truncated(format!(
                    "file diff exceeded byte budget ({} bytes)",
                    config.max_file_bytes
                ));
                false
            } else if !budget.fits(header_cost) {
                self.mark_truncated(budget.truncation_reason());
                false
            } else {
                self.bytes_used = self.bytes_used.saturating_add(header_cost);
                budget.used_bytes = budget.used_bytes.saturating_add(header_cost);
                true
            };

            self.active_hunk = Some(HunkCursor {
                hunk: retain_hunk.then_some(hunk),
                next_old,
                next_new,
                remaining_old,
                remaining_new,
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
            DiffLineKind::Addition => {
                self.additions = self.additions.saturating_add(1);
                cursor.remaining_new = cursor.remaining_new.saturating_sub(1);
            }
            DiffLineKind::Deletion => {
                self.deletions = self.deletions.saturating_add(1);
                cursor.remaining_old = cursor.remaining_old.saturating_sub(1);
            }
            DiffLineKind::Context => {
                cursor.remaining_old = cursor.remaining_old.saturating_sub(1);
                cursor.remaining_new = cursor.remaining_new.saturating_sub(1);
            }
            DiffLineKind::NoNewline => {}
        }

        if self.is_truncated || cursor.hunk.is_none() {
            return Ok(());
        }

        let line_cost = line.len() as u64 + 1;
        let next_bytes = self.bytes_used.saturating_add(line_cost);
        let next_lines = self.lines_used.saturating_add(1);
        if next_bytes > config.max_file_bytes {
            self.mark_truncated(format!(
                "file diff exceeded byte budget ({} bytes)",
                config.max_file_bytes
            ));
            return Ok(());
        }
        if next_lines > config.max_lines_per_file {
            self.mark_truncated(format!(
                "file diff exceeded line budget ({} lines)",
                config.max_lines_per_file
            ));
            return Ok(());
        }
        if !budget.fits(line_cost) {
            self.mark_truncated(budget.truncation_reason());
            return Ok(());
        }

        budget.used_bytes = budget.used_bytes.saturating_add(line_cost);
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

        if let Some(hunk) = cursor.hunk.as_mut() {
            hunk.lines.push(DiffLine {
                kind,
                old_line,
                new_line,
                content: body.to_owned(),
            });
        }
        Ok(())
    }

    fn mark_truncated(&mut self, reason: String) {
        if !self.is_truncated {
            self.is_truncated = true;
            self.truncation_reason = Some(reason);
        }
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
