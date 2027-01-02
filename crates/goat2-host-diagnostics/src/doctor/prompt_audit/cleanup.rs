//! Safe, approval-gated stale-line cleanup for workspace instruction files.
//!
//! Only removes lines explicitly marked `auto_removable` (unambiguous same-file duplicate rules and
//! standalone lines referencing only missing local paths). Contradictions and mixed-content lines
//! are never deleted automatically. File rewrites use `goat2_host_kit::durable_fs` atomically.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::stale::{AuditTarget, StaleFinding, StaleKind, read_regular_text};

/// One removed line in a planned or applied cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupLineChange {
    pub line: usize,
    pub reason: String,
    pub text: String,
}

/// Cleanup diff and removed lines for one workspace instruction file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCleanupPlan {
    pub file: String,
    pub removed_lines: Vec<CleanupLineChange>,
    pub diff: String,
}

/// A finding intentionally skipped by automatic cleanup because human judgment is required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFinding {
    pub file: String,
    pub line: usize,
    pub kind: StaleKind,
    pub reason: String,
}

/// Summary of a dry-run preview or applied stale-line cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupReport {
    pub applied: bool,
    pub dry_run: bool,
    pub files_modified: usize,
    pub lines_removed: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileCleanupPlan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedFinding>,
}

impl CleanupReport {
    /// Human-readable preview or applied summary with per-file unified diffs.
    pub fn render_details(&self) -> String {
        let mut out = Vec::new();
        if self.dry_run {
            out.push(format!(
                "Cleanup preview (dry-run, no files changed): would update {} file(s) and remove {} line(s).",
                self.files_modified, self.lines_removed
            ));
        } else {
            out.push(format!(
                "Cleanup applied: updated {} file(s) and removed {} line(s).",
                self.files_modified, self.lines_removed
            ));
        }
        for file in &self.files {
            out.push(String::new());
            out.push(file.diff.clone());
        }
        if !self.skipped.is_empty() {
            out.push(String::new());
            out.push("Skipped (requires explicit human choice):".to_owned());
            for item in &self.skipped {
                out.push(format!(
                    "  {}:{} [{}] {}",
                    item.file,
                    item.line,
                    item.kind.label(),
                    item.reason
                ));
            }
        }
        if self.dry_run && self.lines_removed > 0 {
            out.push(String::new());
            out.push("Run again with `--apply` to write these changes.".to_owned());
        }
        out.join("\n")
    }
}

struct PendingWrite {
    path: PathBuf,
    updated_content: String,
}

/// Planned cleanup before writing any bytes to disk.
pub struct PlannedCleanup {
    pub report: CleanupReport,
    writes: Vec<PendingWrite>,
}

/// Computes a safe, read-only cleanup plan and unified diff preview.
pub fn plan_cleanup(
    targets: &[AuditTarget],
    findings: &[StaleFinding],
) -> Result<PlannedCleanup, String> {
    let target_by_display: BTreeMap<&str, &Path> = targets
        .iter()
        .map(|t| (t.display_path.as_str(), t.path.as_path()))
        .collect();

    let mut protected_lines: BTreeSet<(&str, usize)> = BTreeSet::new();
    for finding in findings {
        if !finding.auto_removable {
            protected_lines.insert((finding.file.as_str(), finding.line));
        }
        if finding.kind == StaleKind::Contradiction
            && let (Some(other_file), Some(other_line)) =
                (finding.other_file.as_deref(), finding.other_line)
        {
            protected_lines.insert((other_file, other_line));
        }
    }

    let mut removals_by_file: BTreeMap<&str, BTreeMap<usize, Vec<&StaleFinding>>> = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut skipped_seen: BTreeSet<(&str, usize, StaleKind)> = BTreeSet::new();

    for finding in findings {
        let is_protected = protected_lines.contains(&(finding.file.as_str(), finding.line));
        if finding.auto_removable
            && !is_protected
            && target_by_display.contains_key(finding.file.as_str())
        {
            removals_by_file
                .entry(finding.file.as_str())
                .or_default()
                .entry(finding.line)
                .or_default()
                .push(finding);
        } else if skipped_seen.insert((finding.file.as_str(), finding.line, finding.kind)) {
            skipped.push(SkippedFinding {
                file: finding.file.clone(),
                line: finding.line,
                kind: finding.kind,
                reason: skip_reason(finding, is_protected),
            });
        }
    }

    let mut file_plans = Vec::new();
    let mut writes = Vec::new();
    let mut total_removed = 0usize;

    for (display, line_map) in removals_by_file {
        let path = target_by_display[display];
        let Some(content) = read_regular_text(path) else {
            return Err(format!(
                "cannot read regular instruction file `{display}` for cleanup"
            ));
        };
        let (lines, eol, had_trailing_newline) = split_preserving_eol(&content);
        let mut removed_lines = Vec::new();
        let mut remove_indices = BTreeSet::new();

        for (line_no, line_findings) in line_map {
            if line_no == 0 || line_no > lines.len() {
                continue;
            }
            remove_indices.insert(line_no - 1);
            let reason = summarize_reasons(&line_findings);
            removed_lines.push(CleanupLineChange {
                line: line_no,
                reason,
                text: lines[line_no - 1].to_owned(),
            });
        }
        if remove_indices.is_empty() {
            continue;
        }

        let updated_lines: Vec<&str> = lines
            .iter()
            .enumerate()
            .filter(|(idx, _)| !remove_indices.contains(idx))
            .map(|(_, line)| *line)
            .collect();

        let mut updated_content = updated_lines.join(eol);
        if had_trailing_newline && !updated_lines.is_empty() {
            updated_content.push_str(eol);
        }

        let diff = render_unified_diff(display, &lines, &remove_indices);
        total_removed += removed_lines.len();
        file_plans.push(FileCleanupPlan {
            file: display.to_owned(),
            removed_lines,
            diff,
        });
        writes.push(PendingWrite {
            path: path.to_path_buf(),
            updated_content,
        });
    }

    let report = CleanupReport {
        applied: false,
        dry_run: true,
        files_modified: file_plans.len(),
        lines_removed: total_removed,
        files: file_plans,
        skipped,
    };
    Ok(PlannedCleanup { report, writes })
}

/// Applies the safe cleanup plan atomically via `durable_fs`, never modifying skipped findings.
pub fn apply_cleanup(
    targets: &[AuditTarget],
    findings: &[StaleFinding],
) -> Result<CleanupReport, String> {
    let mut plan = plan_cleanup(targets, findings)?;
    for write in &plan.writes {
        write_regular_atomic(&write.path, write.updated_content.as_bytes())?;
    }
    plan.report.applied = true;
    plan.report.dry_run = false;
    Ok(plan.report)
}

fn write_regular_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("failed to inspect {}: {e}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "refusing to overwrite non-regular file {}",
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = meta.permissions().mode() & 0o777;
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, bytes, mode)
            .map_err(|e| format!("failed to atomically write {}: {e}", path.display()))
    }
    #[cfg(not(unix))]
    {
        goat2_host_kit::durable_fs::write_file_atomic(path, bytes)
            .map_err(|e| format!("failed to atomically write {}: {e}", path.display()))
    }
}

fn skip_reason(finding: &StaleFinding, is_protected: bool) -> String {
    match finding.kind {
        StaleKind::Contradiction => {
            "Contradictory directives require explicit human choice; neither line was removed."
                .to_owned()
        }
        StaleKind::DuplicateLine => {
            "Cross-file duplicate requires human choice of which instruction file owns the rule."
                .to_owned()
        }
        StaleKind::MissingPath if is_protected && finding.auto_removable => {
            "Line participates in a contradiction; resolve it explicitly before removing."
                .to_owned()
        }
        StaleKind::MissingPath => {
            "Line also references valid content or structural markdown; edit manually.".to_owned()
        }
    }
}

fn summarize_reasons(findings: &[&StaleFinding]) -> String {
    let mut labels: Vec<&str> = findings.iter().map(|f| f.kind.label()).collect();
    labels.sort_unstable();
    labels.dedup();
    labels.join(", ")
}

fn split_preserving_eol(content: &str) -> (Vec<&str>, &'static str, bool) {
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let had_trailing = content.ends_with('\n');
    let lines: Vec<&str> = content.lines().collect();
    (lines, eol, had_trailing)
}

fn render_unified_diff(display: &str, lines: &[&str], removed: &BTreeSet<usize>) -> String {
    let mut out = vec![format!("--- a/{display}"), format!("+++ b/{display}")];
    let mut hunk_ranges: Vec<(usize, usize)> = Vec::new();
    for &idx in removed {
        let start = idx.saturating_sub(1);
        let end = (idx + 1).min(lines.len().saturating_sub(1));
        if let Some(last) = hunk_ranges.last_mut()
            && start <= last.1 + 1
        {
            last.1 = last.1.max(end);
        } else {
            hunk_ranges.push((start, end));
        }
    }

    let mut removed_before = 0usize;
    for (start, end) in hunk_ranges {
        let old_count = end - start + 1;
        let removed_in_hunk = (start..=end).filter(|i| removed.contains(i)).count();
        let new_count = old_count - removed_in_hunk;
        let old_start = start + 1;
        let new_start = (start + 1).saturating_sub(removed_before);
        out.push(format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));
        for (idx, line) in lines.iter().enumerate().take(end + 1).skip(start) {
            if removed.contains(&idx) {
                out.push(format!("-{line}"));
            } else {
                out.push(format!(" {line}"));
            }
        }
        removed_before += removed_in_hunk;
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::prompt_audit::stale::audit_workspace_files;

    #[test]
    fn dry_run_and_apply_remove_only_unambiguous_stale_lines_and_preserve_contradictions() {
        let dir = tempfile::tempdir().unwrap();
        let agents_path = dir.path().join("AGENTS.md");
        let original = "# Rules\n\
            - Run `scripts/check-old.sh` before every commit.\n\
            - Always squash merge.\n\
            - Read docs/setup-2024.md first.\n\
            - Never squash merge; use merge commits.\n\
            - Run `scripts/check-old.sh` before every commit.\n";
        std::fs::write(&agents_path, original).unwrap();

        let targets = vec![AuditTarget {
            path: agents_path.clone(),
            display_path: "AGENTS.md".to_owned(),
        }];
        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &targets);

        let dry = plan_cleanup(&targets, &findings).unwrap();
        assert!(dry.report.dry_run);
        assert!(!dry.report.applied);
        assert_eq!(dry.report.files_modified, 1);
        assert_eq!(dry.report.lines_removed, 3);
        assert_eq!(dry.report.skipped.len(), 1);
        assert_eq!(dry.report.skipped[0].kind, StaleKind::Contradiction);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), original);

        let applied = apply_cleanup(&targets, &findings).unwrap();
        assert!(applied.applied);
        assert!(!applied.dry_run);
        assert_eq!(applied.files_modified, 1);
        assert_eq!(applied.lines_removed, 3);

        let after = std::fs::read_to_string(&agents_path).unwrap();
        assert_eq!(
            after,
            "# Rules\n\
             - Always squash merge.\n\
             - Never squash merge; use merge commits.\n"
        );
    }

    #[test]
    fn apply_preserves_mixed_line_with_valid_existing_file_and_crlf() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/real.md"), "# Real\n").unwrap();
        let agents_path = dir.path().join("AGENTS.md");
        std::fs::write(
            &agents_path,
            "# Rules\r\n- Compare docs/real.md with docs/missing.md.\r\n- Read docs/old.md.\r\n",
        )
        .unwrap();

        let targets = vec![AuditTarget {
            path: agents_path.clone(),
            display_path: "AGENTS.md".to_owned(),
        }];
        let findings = audit_workspace_files(dir.path(), Some(dir.path()), &targets);
        let applied = apply_cleanup(&targets, &findings).unwrap();

        assert_eq!(applied.lines_removed, 1);
        assert_eq!(applied.skipped.len(), 1);
        assert_eq!(applied.skipped[0].line, 2);
        let after = std::fs::read_to_string(&agents_path).unwrap();
        assert_eq!(
            after,
            "# Rules\r\n- Compare docs/real.md with docs/missing.md.\r\n"
        );
    }
}
