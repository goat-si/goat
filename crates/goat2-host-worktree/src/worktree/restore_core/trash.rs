//! Interrupted rename-to-trash recovery (GOAT 2 `removal.rs` interop) and archiving an incomplete
//! restore (v1 `restoreThreadWorkspace.ts` `archiveIncomplete`).

use super::*;

/// Parse the UTC move timestamp from a `removal.rs` trash folder name:
/// `<base_name>-<YYYYMMDDTHHMMSSZ>-<8 hex>`.
pub fn trash_moved_at_ms(base_name: &str, entry_name: &str) -> Option<i64> {
    let rest = entry_name.strip_prefix(base_name)?.strip_prefix('-')?;
    let (stamp, id) = rest.rsplit_once('-')?;
    if id.len() != 8 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let at = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    Some(at.and_utc().timestamp_millis())
}

/// If a prior `removal.rs` run moved `worktree_path` to `<data_dir>/trash/worktrees/<name>-<stamp>-<id>`
/// and stopped before removing its git admin dir (so git's admin entry still points to `worktree_path/.git`
/// and exactly one trash folder unambiguously matches both that admin entry and branch, without
/// predating the admin entry), atomically move the trash folder back to `worktree_path` under the
/// repository's admin lock with a `RestorePending` marker written before the rename.
pub async fn try_recover_from_trash(
    git: &Git,
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
) -> Result<Option<String>, String> {
    if worktree_path.exists() {
        if inspect_folder_contents(worktree_path) != FolderContents::Empty {
            return Ok(None);
        }
        if std::fs::remove_dir(worktree_path).is_err() {
            return Ok(None);
        }
    }
    let trash_root = data_dir.join("trash").join("worktrees");
    if !trash_root.is_dir() {
        return Ok(None);
    }
    let Some(common) = common_git_dir(git, worktree_path, Some(project_root)).await else {
        return Ok(None);
    };
    let Ok(common_real) = std::fs::canonicalize(&common) else {
        return Ok(None);
    };
    let registrations = common_real.join("worktrees");
    let Some(base_name) = worktree_path.file_name().and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    let Ok(entries) = std::fs::read_dir(&trash_root) else {
        return Ok(None);
    };
    let expected_dotgit = worktree_path.join(".git");
    let mut candidates: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(moved_at_ms) = trash_moved_at_ms(base_name, &name) else {
            continue;
        };
        let path = entry.path();
        if is_symlink(&path) || !path.is_dir() {
            continue;
        }
        // `.git` inside a linked worktree must be a regular file, never a symlink.
        let dotgit_path = path.join(".git");
        if !std::fs::symlink_metadata(&dotgit_path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Some(admin) = worktree_admin_from_dotgit(&path) else {
            continue;
        };
        let Ok(admin_real) = std::fs::canonicalize(&admin) else {
            continue;
        };
        if admin_real.parent() != Some(registrations.as_path()) {
            continue;
        }
        if admin_real.join("locked").exists() {
            continue;
        }
        let gitdir_file = admin_real.join("gitdir");
        // Reject retained trash entries from an earlier lifecycle whose move stamp predates the
        // current admin entry's `gitdir` file (2 s tolerance for filesystem timestamp granularity).
        let Ok(gitdir_meta) = std::fs::metadata(&gitdir_file) else {
            continue;
        };
        if let Ok(mtime) = gitdir_meta.modified()
            && let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH)
        {
            let gitdir_ms = dur.as_millis() as i64;
            if moved_at_ms + 2_000 < gitdir_ms {
                continue;
            }
        }
        let Ok(backlink_raw) = std::fs::read_to_string(&gitdir_file) else {
            continue;
        };
        let backlink = normalize(&admin_real.join(backlink_raw.trim()));
        if !same_real_path(&backlink, &expected_dotgit) {
            continue;
        }
        let seeing = git.with_private_folders(&[&path]);
        let Ok(sym) = git_text(&seeing, &path, &["symbolic-ref", "HEAD"], QUICK_TIMEOUT).await
        else {
            continue;
        };
        if sym != format!("refs/heads/{branch}") {
            continue;
        }
        candidates.push((path, admin_real));
    }
    // Refuse ambiguity: only recover from trash when a single candidate matches unambiguously.
    if candidates.len() != 1 {
        return Ok(None);
    }
    let Some((candidate, admin_real)) = candidates.into_iter().next() else {
        return Ok(None);
    };

    // Serialize with `removal.rs::forget_entry` under the repository's admin lock, re-verifying
    // that the admin entry is still intact and the destination is still absent.
    let _admin = crate::worktree::admin::lock(git, project_root)
        .await
        .map_err(|e| {
            format!(
                "could not lock the repository's worktree list: {}",
                e.detail
            )
        })?;
    if worktree_path.exists() || admin_real.join("locked").exists() {
        return Ok(None);
    }
    let Ok(backlink_raw) = std::fs::read_to_string(admin_real.join("gitdir")) else {
        return Ok(None);
    };
    let backlink = normalize(&admin_real.join(backlink_raw.trim()));
    if !same_real_path(&backlink, &expected_dotgit) {
        return Ok(None);
    }
    let git = &git.with_private_folders(&[&candidate]);
    let head_sha = git_text(git, &candidate, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
    if !is_valid_oid(&head_sha) {
        return Err("invalid HEAD in trash worktree".into());
    }

    // Write RestorePending before renaming so any failure after rename never leaves an unmarked
    // checkout that status would misreport as `present`.
    let pending_before = RestorePendingState {
        restored_from: PendingRestoredFrom::Branch,
        head_sha: head_sha.clone(),
        snapshot_sha: None,
        snapshot_ref: None,
        applied: Some(false),
    };
    write_pending(
        git,
        data_dir,
        worktree_path,
        Some(project_root),
        &pending_before,
    )
    .await?;

    if let Some(parent) = worktree_path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        let _ = clear_pending(git, data_dir, worktree_path, Some(project_root)).await;
        return Err(e.to_string());
    }
    if let Err(e) = std::fs::rename(&candidate, worktree_path) {
        let _ = clear_pending(git, data_dir, worktree_path, Some(project_root)).await;
        return Err(format!("could not restore worktree from trash: {e}"));
    }
    drop(_admin);

    verify_worktree_registration(git, project_root, worktree_path).await?;
    let verified_head = git_text(git, worktree_path, &["rev-parse", "HEAD"], QUICK_TIMEOUT).await?;
    if verified_head != head_sha {
        return Err("head".into());
    }
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&head_sha),
        None,
    )
    .await?;
    Ok(Some(head_sha))
}

// ---------------------------------------------------------------------------
// Archive incomplete checkout (v1 restoreThreadWorkspace.ts:104-139)
// ---------------------------------------------------------------------------

pub async fn archive_incomplete(
    git: &Git,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    state: &RestorePendingState,
    before_move: impl AsyncFnOnce() -> Result<(), String>,
) -> Result<Option<PathBuf>, String> {
    if !worktree_path.join(".git").exists() {
        return Ok(None);
    }
    verify_worktree_registration(git, project_root, worktree_path).await?;
    verify_restored_worktree(
        git,
        worktree_path,
        worktree_path,
        branch,
        Some(&state.head_sha),
        None,
    )
    .await?;
    let parent = worktree_path
        .parent()
        .ok_or_else(|| "worktree has no parent directory".to_string())?;
    let base = worktree_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worktree".into());
    let folder = parent.join(format!(
        "{base}-set-aside-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    ));
    // GOAT 1 #3690: only now, with the checks passed and the move next.
    before_move().await?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let archived = folder.join("checkout");
    let wt_s = worktree_path.to_string_lossy().into_owned();
    let archived_s = archived.to_string_lossy().into_owned();
    if let Err(err) = git_text(
        git,
        project_root,
        &["worktree", "move", "--", &wt_s, &archived_s],
        RESTORE_GIT_TIMEOUT,
    )
    .await
    {
        let _ = std::fs::remove_dir(&folder);
        return Err(format!(
            "Git could not move the checkout at {}: {err}. Back up the checkout and each initialized submodule, including uncommitted files and local commits. Then remove the old worktree using GOAT and retry the restore.",
            worktree_path.display()
        ));
    }
    // Detach HEAD only (never checkout, which would overwrite preserved files).
    if !is_valid_oid(&state.head_sha) {
        return Err("detach the preserved checkout".into());
    }
    git_text(
        git,
        &archived,
        &[
            "update-ref",
            "--no-deref",
            "HEAD",
            &state.head_sha,
            &state.head_sha,
        ],
        QUICK_TIMEOUT,
    )
    .await
    .map_err(|_| "detach the preserved checkout".to_string())?;
    Ok(Some(archived))
}

pub async fn handle_post_apply_failure(
    git: &Git,
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    branch: &str,
    state: &RestorePendingState,
    archived_path: &mut Option<PathBuf>,
) {
    // This restore made the checkout moments ago under its exclusive lease, which no terminal open
    // passes (TerminalService open guard): nothing to close before it moves.
    match archive_incomplete(
        git,
        project_root,
        worktree_path,
        branch,
        state,
        async || Ok(()),
    )
    .await
    {
        Ok(archived) => {
            if archived.is_some() {
                *archived_path = archived;
            }
            let mut reset = state.clone();
            reset.applied = Some(false);
            if let Err(e) =
                write_pending(git, data_dir, worktree_path, Some(project_root), &reset).await
            {
                tracing::warn!(path = %worktree_path.display(), error = %e, "could not reset restore marker");
            }
        }
        Err(e) => {
            tracing::warn!(path = %worktree_path.display(), error = %e, "kept the failed restore checkout");
        }
    }
}
