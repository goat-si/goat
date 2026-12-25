//! Applying a snapshot to a worktree (v1 `restoreSnapshot.ts`).

use super::*;
use crate::worktree::blocking::{self, Hold, Stop};

/// Deletes the files the snapshot deleted, then the folders that became empty.
fn delete_files(cwd: &Path, names: &str, stop: &Stop) -> Result<(), String> {
    #[cfg(test)]
    blocking::step_probe::hit("delete files", cwd);
    for name in names.split('\0').filter(|s| !s.is_empty()) {
        stop.check().map_err(|e| e.to_string())?;
        let target = confined_snapshot_path(cwd, name)?;
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if e.kind() == std::io::ErrorKind::IsADirectory => {
                std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
            }
            Err(e) => return Err(e.to_string()),
        }
        let mut parent = target.parent();
        while let Some(dir) = parent {
            if dir == cwd || !dir.starts_with(cwd) {
                break;
            }
            match std::fs::remove_dir(dir) {
                Ok(()) => parent = dir.parent(),
                Err(_) => break,
            }
        }
    }
    Ok(())
}

/// Checks each name of a git listing with [confined_snapshot_path] (one lstat for each folder of each path) and
/// gives the listing back.
async fn confined_listing(cwd: &Path, listing: String) -> Result<String, String> {
    let cwd = cwd.to_path_buf();
    blocking::bulk(move |stop| {
        #[cfg(test)]
        blocking::step_probe::hit("check paths", &cwd);
        for name in listing.split('\0').filter(|s| !s.is_empty()) {
            stop.check().map_err(|e| e.to_string())?;
            confined_snapshot_path(&cwd, name)?;
        }
        Ok(listing)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Port of v1 `applySnapshotToWorktree` (`restoreSnapshot.ts:105-211`). The step that deletes files keeps `lease` until it ends.
pub async fn apply_snapshot_to_worktree(
    git: &Git,
    worktree_path: &Path,
    snapshot_sha: &str,
    lease: Hold,
) -> Result<(), String> {
    if !is_valid_oid(snapshot_sha) {
        return Err("invalid snapshot object id".into());
    }
    let cwd = std::fs::canonicalize(worktree_path)
        .map_err(|e| format!("could not resolve worktree path: {e}"))?;
    let parent1 = format!("{snapshot_sha}^1");
    let parent2 = format!("{snapshot_sha}^2");

    // 1. Remove files deleted between HEAD (^1) and the working-tree snapshot.
    let deleted_bytes = git_raw(
        git,
        &cwd,
        &[
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            "--diff-filter=D",
            "--end-of-options",
            &parent1,
            snapshot_sha,
            "--",
        ],
        vec![],
        None,
        RESTORE_GIT_TIMEOUT,
    )
    .await?;
    let deleted_text =
        String::from_utf8(deleted_bytes).map_err(|_| "non-UTF-8 snapshot path".to_string())?;
    let deleted_text: Arc<str> = deleted_text.into();
    let deleted_names: Vec<&str> = deleted_text.split('\0').filter(|s| !s.is_empty()).collect();
    if !deleted_names.is_empty() {
        let (folder, names) = (cwd.clone(), Arc::clone(&deleted_text));
        blocking::bulk(move |stop| {
            let _lease = lease;
            delete_files(&folder, &names, stop)
        })
        .await
        .map_err(|e| e.to_string())??;
    }

    // 2. Clear skip-worktree / assume-unchanged flags on deleted paths (v1 restoreSnapshot.ts:158-173).
    if !deleted_names.is_empty() {
        let removed: HashSet<&str> = deleted_names.iter().copied().collect();
        let ls_bytes = git_raw(
            git,
            &cwd,
            &["ls-files", "-v", "-z"],
            vec![],
            None,
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
        let ls_text = String::from_utf8_lossy(&ls_bytes);
        let flagged: Vec<(char, &str)> = ls_text
            .split('\0')
            .filter_map(|entry| {
                let mut chars = entry.chars();
                let tag = chars.next()?;
                let space = chars.next()?;
                if space != ' ' || !matches!(tag, 'S' | 's' | 'h') {
                    return None;
                }
                let path = &entry[2..];
                removed.contains(path).then_some((tag, path))
            })
            .collect();
        for (flag, tags) in [
            ("--no-skip-worktree", &['S', 's'][..]),
            ("--no-assume-unchanged", &['s', 'h'][..]),
        ] {
            let names: Vec<&str> = flagged
                .iter()
                .filter(|(t, _)| tags.contains(t))
                .map(|(_, p)| *p)
                .collect();
            if !names.is_empty() {
                let mut stdin = names.join("\0");
                stdin.push('\0');
                git_raw(
                    git,
                    &cwd,
                    &["update-index", flag, "-z", "--stdin"],
                    vec![],
                    Some(stdin),
                    RESTORE_GIT_TIMEOUT,
                )
                .await?;
            }
        }
    }

    // 3. Checkout added/modified/typechanged working-tree files using a private temporary index.
    let changed_bytes = git_raw(
        git,
        &cwd,
        &[
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            "--diff-filter=AMT",
            "--end-of-options",
            &parent1,
            snapshot_sha,
            "--",
        ],
        vec![],
        None,
        RESTORE_GIT_TIMEOUT,
    )
    .await?;
    if !changed_bytes.is_empty() {
        let changed_text =
            String::from_utf8(changed_bytes).map_err(|_| "non-UTF-8 snapshot path".to_string())?;
        let changed_text = confined_listing(&cwd, changed_text).await?;
        let tmp = TempIndexDir::new().map_err(|e| e.to_string())?;
        let index = tmp.index_path();
        let env = vec![(
            "GIT_INDEX_FILE".to_string(),
            index.to_string_lossy().into_owned(),
        )];
        git_raw(
            git,
            &cwd,
            &["read-tree", "--end-of-options", snapshot_sha],
            env.clone(),
            None,
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
        git_raw(
            git,
            &cwd,
            &["checkout-index", "-f", "-z", "--stdin"],
            env,
            Some(changed_text),
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
    }

    // 4. Restore staged index entries from ^2 using literal pathspecs so bracketed routes
    //    (e.g. `app/users/[id]/page.tsx`) or glob characters are never expanded as globs.
    let staged_bytes = git_raw(
        git,
        &cwd,
        &[
            "diff",
            "-z",
            "--name-only",
            "--no-renames",
            "--end-of-options",
            &parent1,
            &parent2,
            "--",
        ],
        vec![],
        None,
        RESTORE_GIT_TIMEOUT,
    )
    .await?;
    if !staged_bytes.is_empty() {
        let staged_text =
            String::from_utf8(staged_bytes).map_err(|_| "non-UTF-8 snapshot path".to_string())?;
        let staged_text = confined_listing(&cwd, staged_text).await?;
        let source_arg = format!("--source={parent2}");
        git_raw(
            git,
            &cwd,
            &[
                "--literal-pathspecs",
                "restore",
                "--staged",
                &source_arg,
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            vec![("GIT_LITERAL_PATHSPECS".to_string(), "1".to_string())],
            Some(staged_text),
            RESTORE_GIT_TIMEOUT,
        )
        .await?;
    }

    Ok(())
}
