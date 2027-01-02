//! Safe, approval-gated stale-line cleanup for workspace instruction files.
//!
//! Removes only lines marked `auto_removable` outside `AuditedWorkspace::protected_lines`,
//! enforces workspace root confinement (no symlink traversal), binds optional `--plan-hash`
//! approvals to the exact preview, and re-verifies confinement and BLAKE3 content hashes right
//! before `durable_fs::write_file_atomic_observed`'s rename step.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;

use goat2_host_kit::durable_fs::{AtomicWriteStage, write_file_atomic_observed};
use serde::{Deserialize, Serialize};

use super::paths::{is_confined_regular_file, read_confined_regular_text};
use super::stale::{AuditTarget, AuditedWorkspace, StaleFinding, StaleKind};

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
    /// Deterministic BLAKE3 digest binding this exact preview to `--apply --plan-hash <digest>`.
    pub plan_hash: String,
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
                "Cleanup preview (dry-run, no files changed): would update {} file(s) and remove {} line(s) [plan {}].",
                self.files_modified, self.lines_removed, self.plan_hash
            ));
        } else {
            out.push(format!(
                "Cleanup applied: updated {} file(s) and removed {} line(s) [plan {}].",
                self.files_modified, self.lines_removed, self.plan_hash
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
            out.push(format!(
                "Run again with `--apply --plan-hash {}` to apply this exact preview (or `--apply`).",
                self.plan_hash
            ));
        }
        out.join("\n")
    }
}

struct PendingWrite {
    root: PathBuf,
    path: PathBuf,
    display: String,
    expected_hash: String,
    updated_content: String,
}

/// Planned cleanup before writing any bytes to disk.
pub struct PlannedCleanup {
    pub report: CleanupReport,
    writes: Vec<PendingWrite>,
}

/// Computes a safe, read-only cleanup plan and unified diff preview against an audited snapshot.
pub fn plan_cleanup(
    targets: &[AuditTarget],
    audited: &AuditedWorkspace,
) -> Result<PlannedCleanup, String> {
    let target_by_display: BTreeMap<&str, &AuditTarget> = targets
        .iter()
        .map(|t| (t.display_path.as_str(), t))
        .collect();

    let mut removals_by_file: BTreeMap<&str, BTreeMap<usize, Vec<&StaleFinding>>> = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut skipped_seen: BTreeSet<(&str, usize, StaleKind)> = BTreeSet::new();

    for finding in &audited.findings {
        let is_protected = audited
            .protected_lines
            .contains(&(finding.file.clone(), finding.line));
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
    let mut plan_hasher = blake3::Hasher::new();

    for (display, line_map) in removals_by_file {
        let target = target_by_display[display];
        let Some((content, current_hash)) = read_confined_regular_text(&target.root, &target.path)
        else {
            return Err(format!(
                "cannot read confined regular instruction file `{display}` for cleanup"
            ));
        };
        let Some(audited_hash) = audited.file_hashes.get(display) else {
            return Err(format!(
                "missing audit snapshot hash for `{display}`; re-run audit"
            ));
        };
        if &current_hash != audited_hash {
            return Err(format!(
                "instruction file `{display}` changed after audit; re-run audit before applying"
            ));
        }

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

        plan_hasher.update(display.as_bytes());
        plan_hasher.update(b"\0");
        plan_hasher.update(current_hash.as_bytes());
        plan_hasher.update(b"\0");
        for &idx in &remove_indices {
            plan_hasher.update(&(idx as u64).to_le_bytes());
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
            root: target.root.clone(),
            path: target.path.clone(),
            display: display.to_owned(),
            expected_hash: current_hash,
            updated_content,
        });
    }

    let plan_hash = plan_hasher.finalize().to_hex()[..16].to_owned();
    let report = CleanupReport {
        applied: false,
        dry_run: true,
        plan_hash,
        files_modified: file_plans.len(),
        lines_removed: total_removed,
        files: file_plans,
        skipped,
    };
    Ok(PlannedCleanup { report, writes })
}

/// Applies the safe cleanup plan atomically via `durable_fs`, optionally verifying `expected_plan_hash`
/// from a prior `--dry-run` preview and re-checking file hashes right before rename.
pub fn apply_cleanup(
    targets: &[AuditTarget],
    audited: &AuditedWorkspace,
    expected_plan_hash: Option<&str>,
) -> Result<CleanupReport, String> {
    let mut plan = plan_cleanup(targets, audited)?;
    if let Some(expected) = expected_plan_hash
        && plan.report.plan_hash != expected
    {
        return Err(format!(
            "cleanup plan changed since preview (expected `{expected}`, got `{}`); re-run `--dry-run` to review the updated diff",
            plan.report.plan_hash
        ));
    }
    for write in &plan.writes {
        write_confined_atomic(write)?;
    }
    plan.report.applied = true;
    plan.report.dry_run = false;
    Ok(plan.report)
}

fn verify_target_unchanged(write: &PendingWrite) -> io::Result<()> {
    if !is_confined_regular_file(&write.root, &write.path) {
        return Err(io::Error::other(format!(
            "refusing to overwrite unconfined or non-regular file `{}`",
            write.display
        )));
    }
    let Some((_, current_hash)) = read_confined_regular_text(&write.root, &write.path) else {
        return Err(io::Error::other(format!(
            "cannot verify `{}` before atomic write",
            write.display
        )));
    };
    if current_hash != write.expected_hash {
        return Err(io::Error::other(format!(
            "instruction file `{}` changed concurrently; aborting write",
            write.display
        )));
    }
    Ok(())
}

fn write_confined_atomic(write: &PendingWrite) -> Result<(), String> {
    verify_target_unchanged(write).map_err(|e| e.to_string())?;
    let meta = std::fs::symlink_metadata(&write.path)
        .map_err(|e| format!("failed to inspect `{}`: {e}", write.display))?;
    let mode: Option<u32> = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            Some(meta.permissions().mode() & 0o777)
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            None
        }
    };
    write_file_atomic_observed(
        &write.path,
        write.updated_content.as_bytes(),
        mode,
        &mut |stage| {
            if stage == AtomicWriteStage::Rename {
                verify_target_unchanged(write)?;
            }
            Ok(())
        },
    )
    .map_err(|e| format!("failed to atomically write `{}`: {e}", write.display))
}

fn skip_reason(finding: &StaleFinding, is_protected: bool) -> String {
    match finding.kind {
        StaleKind::Contradiction => {
            "Contradictory directives require explicit human choice; neither line was removed."
                .to_owned()
        }
        StaleKind::DuplicateLine => {
            "Cross-file or case-distinct duplicate requires explicit human review.".to_owned()
        }
        StaleKind::MissingPath if is_protected => {
            "Line requires explicit human review (prohibition, compound rule, or paired finding)."
                .to_owned()
        }
        StaleKind::MissingPath => {
            "Line is a prohibition, compound rule, or structural markdown; edit manually."
                .to_owned()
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
    use crate::doctor::prompt_audit::stale::audit_workspace_with_hashes;

    #[test]
    fn dry_run_and_apply_remove_only_unambiguous_stale_lines_and_preserve_contradictions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let agents_path = root.join("AGENTS.md");
        let original = "# Rules\n\
            - Run `scripts/check-old.sh` before every commit.\n\
            - Always squash merge.\n\
            - Read docs/setup-2024.md first.\n\
            - Never squash merge; use merge commits.\n\
            - Run `scripts/check-old.sh` before every commit.\n";
        std::fs::write(&agents_path, original).unwrap();

        let targets = vec![AuditTarget {
            root: root.clone(),
            path: agents_path.clone(),
            display_path: "AGENTS.md".to_owned(),
        }];
        let audited = audit_workspace_with_hashes(&root, Some(&root), &targets);

        let dry = plan_cleanup(&targets, &audited).unwrap();
        assert!(dry.report.dry_run && !dry.report.applied);
        assert_eq!(dry.report.files_modified, 1);
        assert_eq!(dry.report.lines_removed, 3);
        assert_eq!(dry.report.skipped.len(), 1);
        assert_eq!(dry.report.skipped[0].kind, StaleKind::Contradiction);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), original);

        // Mismatched plan hash is refused without modifying disk.
        assert!(apply_cleanup(&targets, &audited, Some("0000000000000000")).is_err());
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), original);

        let applied = apply_cleanup(&targets, &audited, Some(&dry.report.plan_hash)).unwrap();
        assert!(applied.applied && !applied.dry_run);
        assert_eq!(applied.files_modified, 1);
        assert_eq!(applied.lines_removed, 3);

        assert_eq!(
            std::fs::read_to_string(&agents_path).unwrap(),
            "# Rules\n\
             - Always squash merge.\n\
             - Never squash merge; use merge commits.\n"
        );
    }

    #[test]
    fn protects_mixed_lines_cross_file_first_copy_and_detects_concurrent_edits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/real.md"), "# Real\n").unwrap();
        let agents_path = root.join("AGENTS.md");
        let claude_path = root.join("CLAUDE.md");
        let agents_text = "# Rules\r\n\
            - Compare docs/real.md with docs/missing.md.\r\n\
            - Keep crates/foo/bar.rs updated.\r\n\
            - Read docs/old.md.\r\n";
        std::fs::write(&agents_path, agents_text).unwrap();
        std::fs::write(&claude_path, "- Keep crates/foo/bar.rs updated.\r\n").unwrap();

        let targets = vec![
            AuditTarget {
                root: root.clone(),
                path: agents_path.clone(),
                display_path: "AGENTS.md".to_owned(),
            },
            AuditTarget {
                root: root.clone(),
                path: claude_path.clone(),
                display_path: "CLAUDE.md".to_owned(),
            },
        ];
        let audited = audit_workspace_with_hashes(&root, Some(&root), &targets);

        std::fs::write(&agents_path, "# Modified concurrently\r\n").unwrap();
        assert!(apply_cleanup(&targets, &audited, None).is_err());

        std::fs::write(&agents_path, agents_text).unwrap();
        let applied = apply_cleanup(&targets, &audited, None).unwrap();
        assert_eq!(applied.lines_removed, 1);
        assert_eq!(
            std::fs::read_to_string(&agents_path).unwrap(),
            "# Rules\r\n- Compare docs/real.md with docs/missing.md.\r\n- Keep crates/foo/bar.rs updated.\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(&claude_path).unwrap(),
            "- Keep crates/foo/bar.rs updated.\r\n"
        );

        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let outside_claude = outside.path().join("CLAUDE.md");
            std::fs::write(&outside_claude, "- Read docs/old.md.\n").unwrap();
            std::os::unix::fs::symlink(outside.path(), root.join(".claude")).unwrap();
            assert!(!is_confined_regular_file(
                &root,
                &root.join(".claude/CLAUDE.md")
            ));
        }
    }
}
