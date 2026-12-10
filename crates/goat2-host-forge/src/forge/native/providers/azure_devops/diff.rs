//! Unified diffs built from whole files (`packages/v1/source-control-azure-devops/src/server/azureDevOpsDiff.ts`):
//! Azure states no patch, so each file's two sides are read and diffed here, within byte, edit and
//! time budgets. The provider cursor pins the iteration so a push cannot renumber files mid-page.

use std::time::Duration;

use super::super::v1_wire::quote_git_patch_path;
use super::jsdiff::structured_patch;
use super::json::Change;

/// `AzureDevOpsDiffCursor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DiffCursor {
    pub iteration_id: i64,
    pub file_index: usize,
}

pub(super) fn format_cursor(cursor: DiffCursor) -> String {
    format!("{}:{}", cursor.iteration_id, cursor.file_index)
}

/// `parseAzureDevOpsDiffCursor`.
pub(super) fn parse_cursor(raw: Option<&str>) -> Option<DiffCursor> {
    let mut parts = raw?.split(':');
    let (Some(iteration), Some(file), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(iteration) || !digits(file) {
        return None;
    }
    let safe = |s: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|v| *v <= 9_007_199_254_740_991.0)
    };
    let iteration_id = safe(iteration)? as i64;
    let file_index = safe(file)? as usize;
    (iteration_id > 0).then_some(DiffCursor {
        iteration_id,
        file_index,
    })
}

/// Both sides of one file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct FileTexts {
    pub old_contents: String,
    pub new_contents: String,
    pub binary: bool,
}

/// One file's section of the slice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FilePatch {
    pub section: String,
    pub truncated: bool,
    pub abandoned: bool,
    pub edits: usize,
}

/// Azure returns whole files; oversized files cost both reads before diffing.
const MAX_FILE_BYTES: usize = 512 * 1024;
const PATCH_CONTEXT_LINES: usize = 3;
/// Edit distance bounds quadratic work independently of machine speed.
pub(super) const MAX_FILE_DIFF_EDITS: usize = 2_000;
const MAX_FILE_DIFF_MILLIS: u64 = 2_000;
pub(super) const MAX_DIFF_SLICE_EDITS: usize = 6_000;
pub(super) const MAX_DIFF_SLICE_BYTES: usize = 256 * 1024;
/// Header-only entries can evade the byte and edit budgets.
pub(super) const MAX_DIFF_SLICE_FILES: usize = 300;
const NO_NEWLINE_MARKER: &str = "\\ No newline at end of file";

fn content_lines(contents: &str) -> Vec<&str> {
    if contents.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = contents.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// Git anchors an empty range at the preceding line, which may be zero.
fn hunk_range(start: usize, lines: usize) -> String {
    match lines {
        0 => format!("{},0", start as i64 - 1),
        1 => start.to_string(),
        _ => format!("{start},{lines}"),
    }
}

/// Azure omits modes; quoted prefixed paths keep tabs and newlines.
fn patch_header(change: &Change) -> String {
    let old_side = quote_git_patch_path(&format!("a/{}", change.old_path));
    let new_side = quote_git_patch_path(&format!("b/{}", change.path));
    let mut lines = vec![format!("diff --git {old_side} {new_side}")];
    match change.kind {
        "new" => lines.push("new file mode 100644".to_owned()),
        "deleted" => lines.push("deleted file mode 100644".to_owned()),
        "rename-pure" | "rename-changed" => lines.extend([
            format!(
                "similarity index {}%",
                if change.kind == "rename-pure" { 100 } else { 0 }
            ),
            format!("rename from {}", quote_git_patch_path(&change.old_path)),
            format!("rename to {}", quote_git_patch_path(&change.path)),
        ]),
        _ => {}
    }
    lines.push(format!(
        "--- {}",
        if change.kind == "new" {
            "/dev/null"
        } else {
            old_side.as_str()
        }
    ));
    lines.push(format!(
        "+++ {}",
        if change.kind == "deleted" {
            "/dev/null"
        } else {
            new_side.as_str()
        }
    ));
    lines.join("\n")
}

fn replacement_section(header: &str, texts: &FileTexts) -> String {
    let old_lines = content_lines(&texts.old_contents);
    let new_lines = content_lines(&texts.new_contents);
    let no_newline = |contents: &str, lines: &[&str]| {
        (!lines.is_empty() && !contents.ends_with('\n')).then_some(NO_NEWLINE_MARKER)
    };
    let mut out = vec![
        header.to_owned(),
        format!(
            "@@ -{} +{} @@",
            hunk_range(1, old_lines.len()),
            hunk_range(1, new_lines.len())
        ),
    ];
    out.extend(old_lines.iter().map(|line| format!("-{line}")));
    out.extend(no_newline(&texts.old_contents, &old_lines).map(str::to_owned));
    out.extend(new_lines.iter().map(|line| format!("+{line}")));
    out.extend(no_newline(&texts.new_contents, &new_lines).map(str::to_owned));
    out.push(String::new());
    out.join("\n")
}

fn header_only(header: &str, edits: usize, abandoned: bool) -> FilePatch {
    FilePatch {
        section: format!("{header}\n"),
        truncated: true,
        abandoned,
        edits,
    }
}

/// `azureDevOpsFilePatch`.
pub(super) fn file_patch(change: &Change, texts: &FileTexts) -> FilePatch {
    let header = patch_header(change);
    let (old, new) = (&texts.old_contents, &texts.new_contents);
    if texts.binary || old.contains('\0') || new.contains('\0') {
        let old_side = quote_git_patch_path(&format!("a/{}", change.old_path));
        let new_side = quote_git_patch_path(&format!("b/{}", change.path));
        return FilePatch {
            section: format!("{header}\nBinary files {old_side} and {new_side} differ\n"),
            truncated: true,
            abandoned: false,
            edits: 0,
        };
    }
    if old.len() > MAX_FILE_BYTES || new.len() > MAX_FILE_BYTES {
        return header_only(&header, 0, false);
    }
    let created = old.is_empty() && !new.is_empty();
    let deleted = new.is_empty() && !old.is_empty();
    if created || deleted {
        let contents = if created { new } else { old };
        let lines = content_lines(contents).len();
        // Per-line markers count against the byte budget.
        if contents.len() + lines > MAX_FILE_BYTES {
            return header_only(&header, lines, false);
        }
        let section = replacement_section(&header, texts);
        if section.len() > MAX_FILE_BYTES {
            return header_only(&header, lines, false);
        }
        return FilePatch {
            section,
            truncated: false,
            abandoned: false,
            edits: lines,
        };
    }
    let Some(hunks) = structured_patch(
        old,
        new,
        PATCH_CONTEXT_LINES,
        MAX_FILE_DIFF_EDITS,
        Duration::from_millis(MAX_FILE_DIFF_MILLIS),
    ) else {
        // A full replacement could bury a small change that hit the edit limit.
        return header_only(&header, MAX_FILE_DIFF_EDITS, true);
    };
    let mut edits = 0;
    let rendered: Vec<String> = hunks
        .iter()
        .map(|hunk| {
            edits += hunk
                .lines
                .iter()
                .filter(|line| line.starts_with('+') || line.starts_with('-'))
                .count();
            let mut lines = vec![format!(
                "@@ -{} +{} @@",
                hunk_range(hunk.old_start, hunk.old_lines),
                hunk_range(hunk.new_start, hunk.new_lines)
            )];
            lines.extend(hunk.lines.iter().cloned());
            lines.join("\n")
        })
        .collect();
    let section = if rendered.is_empty() {
        format!("{header}\n")
    } else {
        format!("{header}\n{}\n", rendered.join("\n"))
    };
    // Long lines can pass the byte budget even within the edit budget.
    if section.len() > MAX_FILE_BYTES {
        return header_only(&header, edits, false);
    }
    FilePatch {
        section,
        truncated: false,
        abandoned: false,
        edits,
    }
}

/// `azureDevOpsUnreadableFilePatch`.
pub(super) fn unreadable_file_patch(change: &Change) -> FilePatch {
    header_only(&patch_header(change), 0, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(kind: &'static str, old: &str, new: &str) -> Change {
        Change {
            path: new.to_owned(),
            old_path: old.to_owned(),
            kind,
            object_id: None,
            original_object_id: None,
        }
    }

    #[test]
    fn cursors_round_trip_and_refuse_junk() {
        let cursor = DiffCursor {
            iteration_id: 3,
            file_index: 0,
        };
        assert_eq!(parse_cursor(Some(&format_cursor(cursor))), Some(cursor));
        for junk in ["0:1", "1", "1:2:3", "a:1", "1:-1", "", "1:"] {
            assert_eq!(parse_cursor(Some(junk)), None, "{junk}");
        }
    }

    #[test]
    fn edits_new_files_and_binaries_render_like_v1() {
        let edit = file_patch(
            &change("change", "a.txt", "a.txt"),
            &FileTexts {
                old_contents: "old\n".into(),
                new_contents: "new\n".into(),
                binary: false,
            },
        );
        assert_eq!(
            edit.section,
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n"
        );
        assert_eq!(edit.edits, 2);
        let created = file_patch(
            &change("new", "n.txt", "n.txt"),
            &FileTexts {
                old_contents: String::new(),
                new_contents: "a\nb".into(),
                binary: false,
            },
        );
        assert_eq!(
            created.section,
            "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\n"
        );
        let binary = file_patch(
            &change("change", "x", "x"),
            &FileTexts {
                old_contents: "a\0".into(),
                new_contents: "b".into(),
                binary: false,
            },
        );
        assert!(
            binary
                .section
                .ends_with("Binary files a/x and b/x differ\n")
                && binary.truncated
        );
        let renamed = unreadable_file_patch(&change("rename-pure", "o", "n"));
        assert_eq!(
            renamed.section,
            "diff --git a/o b/n\nsimilarity index 100%\nrename from o\nrename to n\n--- a/o\n+++ b/n\n"
        );
    }
}
