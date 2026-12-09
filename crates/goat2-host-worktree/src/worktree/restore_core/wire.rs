//! Wire values a restore answers with, and its thread notice.

use super::*;

pub fn cleanup_path(path: &Path) -> Result<CleanupPath, RestoreError> {
    let s = path.to_string_lossy().into_owned();
    if s.encode_utf16().count() > 4096 {
        return Err(RestoreError::failed(
            RestoreErrorKind::GitFailed,
            "Worktree path exceeds protocol limit.",
        ));
    }
    Ok(CleanupPath(s))
}

pub fn cleanup_text(raw: impl Into<String>) -> Result<CleanupText, RestoreError> {
    let s = raw.into();
    if s.encode_utf16().count() > 1024 {
        return Err(RestoreError::failed(
            RestoreErrorKind::GitFailed,
            "Worktree metadata value exceeds protocol limit.",
        ));
    }
    Ok(CleanupText(s))
}

pub fn bounded_text(raw: impl Into<String>) -> CleanupText {
    let mut s = raw.into();
    while s.encode_utf16().count() > 1024 {
        s.pop();
    }
    CleanupText(s)
}

pub fn iso(ms: i64) -> IsoDateTime {
    IsoDateTime(
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )
}

pub fn wire_snapshot(row: &SnapshotRow) -> Option<WorktreeSnapshot> {
    let path = row.worktree_path.to_string_lossy().into_owned();
    if path.encode_utf16().count() > 4096 {
        return None;
    }
    Some(WorktreeSnapshot {
        thread_id: ThreadId::from(row.thread_id.as_str()),
        worktree_path: CleanupPath(path),
        branch: row.branch.clone().map(bounded_text),
        base_ref: row.base_ref.clone().map(bounded_text),
        head_sha: bounded_text(row.head_sha.clone()),
        snapshot_ref: bounded_text(row.snapshot_ref.clone()),
        snapshot_sha: bounded_text(row.snapshot_sha.clone()),
        created_at: iso(row.created_at),
        reason: bounded_text(row.reason.clone()),
    })
}

/// What a restore brought back and what it could not, in GOAT 1's words for the thread notice
/// (`describeThreadWorkspaceRestore`, packages/contracts/src/worktreeRetention.ts:109-152 @
/// 916b5ccc1b2): the summary, the setup sentence, then what is not back.
pub fn restore_notice(result: &ThreadWorkspaceRestoreResult) -> String {
    let branch = result.branch.0.as_str();
    let setup = if result.setup_script == WorkspaceSetupScript::Started {
        " The setup script is running."
    } else {
        ""
    };
    let (summary, lost): (String, Option<&str>) = match &result.restored_from {
        WorkspaceRestoredFrom::Present => ("The worktree was already in place.".to_owned(), None),
        WorkspaceRestoredFrom::Snapshot => (
            format!(
                "Restored the worktree on {branch} from the snapshot saved when it was cleaned up."
            ),
            Some(
                "Ignored files such as .env and node_modules were not saved, so they are not back.",
            ),
        ),
        WorkspaceRestoredFrom::RemoteBranch => (
            format!("Recreated the worktree from {branch} as it was last pushed."),
            Some(
                "Commits that were never pushed and changes that were never committed are not in it.",
            ),
        ),
        WorkspaceRestoredFrom::Base => (
            format!(
                "Branch {branch} no longer existed, so GOAT started it again from the project's base."
            ),
            Some("Its earlier commits and changes are not in this worktree."),
        ),
        // Branch (and a fresh start, which this path never makes).
        _ => (
            format!("Recreated the worktree from branch {branch}."),
            Some("Changes that were never committed are not in it."),
        ),
    };
    match lost {
        Some(lost) => format!("{summary}{setup} {lost}"),
        None => format!("{summary}{setup}"),
    }
}

pub fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[(value % 36) as usize] as char);
        value /= 36;
    }
    out.into_iter().rev().collect()
}
