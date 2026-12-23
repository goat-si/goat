//! Per-file patches (`vcs_patch`), turn-range patches and file contents.

use super::*;

impl CheckpointService {
    /// MCP turn-range query over the same index and filtered patches as the Changes panel.
    /// v1 `CheckpointDiffQuery.ts:94-267`.
    pub async fn turn_range_patch(
        &self,
        thread: &ThreadId,
        cwd: &str,
        from: u32,
        to: u32,
        ignore_whitespace: bool,
    ) -> Result<(String, bool), String> {
        self.wait_for_pending_seal(thread).await;
        let cwd = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd).await {
            return Err("This thread's folder is not a git repository.".into());
        }
        let index = self.index(thread, &cwd).await;
        // A ready checkpoint of `turn` together with its commit.
        let checkpoint = |turn| {
            index
                .turns
                .iter()
                .find_map(|entry| match entry.commit.as_deref() {
                    Some(commit) if entry.turn == turn && entry.status == "ready" => {
                        Some((entry, commit))
                    }
                    _ => None,
                })
        };
        let (end, to_commit) =
            checkpoint(to).ok_or_else(|| format!("Checkpoint {to} is unavailable."))?;
        let start_turn = if from.checked_add(1) == Some(to) {
            end.start
                .ok_or_else(|| format!("The start of turn {to} is unavailable."))?
        } else {
            from
        };
        let (_, from_commit) =
            checkpoint(start_turn).ok_or_else(|| format!("Checkpoint {from} is unavailable."))?;
        if from == to {
            return Ok((String::new(), false));
        }
        let (files, filtered) =
            turn_files_with_filter(&cwd, from_commit, to_commit, ignore_whitespace)
                .await
                .map_err(|e| e.to_string())?;
        let files: Vec<TurnDiffFile> = files
            .into_iter()
            .map(|file| TurnDiffFile {
                path: file.path,
                previous_path: file.previous_path,
                additions: 0,
                deletions: 0,
                binary: false,
            })
            .collect();
        let batches: Vec<Option<Vec<String>>> = if filtered {
            batch_file_paths(&files).into_iter().map(Some).collect()
        } else {
            vec![None]
        };
        diff::capped_patch(
            &cwd,
            from_commit,
            to_commit,
            ignore_whitespace,
            &batches,
            CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        )
        .await
        .map_err(|e| e.to_string())
    }

    /// Capture (or coalesce onto a waiting capture of) a live mid-turn snapshot for `thread`,
    /// serialized under `lock_for(cwd)` and deduplicated by tree OID. A caller joins only a capture
    /// that still waits for the folder: one that reads already could miss the caller's change.
    /// `budget` bounds the wait for the folder and the capture each. A seal or a run start that wants
    /// the folder goes first: the capture waits for its end, without `place`, and tries again.
    pub(super) async fn capture_live_snapshot(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        start: u32,
        budget: Duration,
        place: &mut Place,
    ) -> Option<String> {
        enum Role<'a> {
            Leader(LiveInflightGuard<'a>),
            Waiter(LiveInflightRx),
        }

        let asked = tokio::time::Instant::now();
        let deadline = asked + 2 * budget;
        let mut folder_by = asked + budget;
        loop {
            let role = {
                let mut inflight = self.live_inflight.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(rx) = inflight.get(thread) {
                    Role::Waiter(rx.clone())
                } else {
                    let (tx, rx) = tokio::sync::watch::channel(None);
                    inflight.insert(thread.clone(), rx.clone());
                    Role::Leader(LiveInflightGuard {
                        svc: self,
                        thread: thread.clone(),
                        tx,
                        rx,
                    })
                }
            };
            let leader = match role {
                Role::Leader(leader) => leader,
                Role::Waiter(mut rx) => {
                    #[cfg(test)]
                    self.live_waiter_count
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    match tokio::time::timeout_at(deadline, rx.wait_for(|v| v.is_some())).await {
                        Ok(Ok(answer)) => {
                            return answer.as_ref().and_then(|res| res.as_ref().ok().cloned());
                        }
                        // The capturing caller left or gave way without an answer: take over.
                        Ok(Err(_)) => {
                            folder_by = deadline.min(tokio::time::Instant::now() + budget);
                            continue;
                        }
                        Err(_) => return None,
                    }
                }
            };
            let to =
                match tokio::time::timeout_at(folder_by, self.lock_for_viewer(thread, cwd)).await {
                    Err(_) => None,
                    Ok(Ok(_folder)) => {
                        leader.close();
                        tokio::time::timeout(budget, self.live_snapshot(thread, cwd, start))
                            .await
                            .ok()
                            .flatten()
                    }
                    Ok(Err(ahead)) => {
                        // Whoever waits for this capture gets the same choice.
                        drop(leader);
                        place.leave();
                        let own_seal = ahead.own_seal;
                        let retry = async {
                            ahead.ended().await;
                            place.take().await;
                        };
                        let in_time = tokio::time::timeout_at(folder_by, retry).await.is_ok();
                        if in_time && !own_seal {
                            continue;
                        }
                        // The own turn is sealed now: the list is read again and shows that. The seal's end
                        // is counted under this lock, so the list sees it.
                        drop(self.pending.lock().unwrap_or_else(|e| e.into_inner()));
                        return None;
                    }
                };
            leader.tx.send_replace(Some(to.clone().ok_or(())));
            return to;
        }
    }

    /// The folder as it is now, as a snapshot commit; the caller holds the folder's lock.
    async fn live_snapshot(&self, thread: &ThreadId, cwd: &Path, start: u32) -> Option<String> {
        #[cfg(test)]
        self.live_capture_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let live_ref = format!("{}/live", thread_refs_prefix(thread.as_str()));
        let prev = checkpoint_ref(thread.as_str(), start);
        let snapshot = capture::capture(CaptureInput {
            cwd,
            publish_ref: None,
            message_ref: &live_ref,
            previous_checkpoint_ref: Some(&prev),
            run_id: None,
            start_turn: None,
        })
        .await
        .ok()?;
        let tree = if !snapshot.tree.is_empty() {
            Some(snapshot.tree)
        } else {
            restore::commit_tree_oid(cwd, &snapshot.commit).await
        };
        let Some(tree) = tree else {
            return Some(snapshot.commit);
        };
        let mut cache = self
            .live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((prev_tree, prev_commit)) = cache.get(thread)
            && *prev_tree == tree
        {
            return Some(prev_commit.clone());
        }
        cache.insert(thread.clone(), (tree, snapshot.commit.clone()));
        Some(snapshot.commit)
    }

    /// The unified patch of `paths` between two commits a list named (v1 `getTurnDiff` patch loop).
    pub async fn patch(
        &self,
        thread: &ThreadId,
        cwd: &str,
        from: &str,
        to: &str,
        paths: &[String],
        ignore_whitespace: bool,
    ) -> Result<DiffPatch, PatchError> {
        if !is_oid(from) || !is_oid(to) {
            return Err(PatchError::Invalid("from and to must be commit ids"));
        }
        if paths.is_empty()
            || paths.len() > PATCH_PATHS_MAX
            || paths
                .iter()
                .any(|p| p.is_empty() || p.len() > PATCH_PATH_MAX_BYTES || p.contains('\0'))
        {
            return Err(PatchError::Invalid(
                "paths must hold 1 to 2000 non-empty paths of at most 4096 bytes",
            ));
        }
        // Only a range a list of this thread answered with, and only the paths it listed (review r1).
        let (exact, root) =
            self.issued_mode(thread, from, to, paths)
                .ok_or(PatchError::Invalid(
                    "ask vcs_diff first: this range or path was not listed for the thread",
                ))?;
        let _permit = self.patch_permits.acquire().await.ok();
        let cwd = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd).await {
            return Err(PatchError::NotRepository);
        }
        let files: Vec<TurnDiffFile> = paths
            .iter()
            .map(|p| TurnDiffFile {
                path: p.clone(),
                previous_path: None,
                additions: 0,
                deletions: 0,
                binary: false,
            })
            .collect();
        let batches: Vec<Option<Vec<String>>> =
            batch_file_paths(&files).into_iter().map(Some).collect();
        let (patch, truncated) = diff::capped_patch_range(
            &cwd,
            from,
            to,
            ignore_whitespace,
            &batches,
            CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
            exact,
            root,
        )
        .await?;
        Ok(DiffPatch { patch, truncated })
    }

    /// Full old/new text blobs for one diff file between two commits a list named
    /// (v1 `GitVcsDriverCore.ts:3129-3247` `getReviewDiffFileContents`, read from the immutable
    /// snapshot commits `(from, to)` so every diff scope expands without working-tree races).
    // discipline-allow: suppression-reason moved unchanged from checkpoint/mod.rs; the arguments are the call inputs.
    #[allow(clippy::too_many_arguments)]
    pub async fn file_contents(
        &self,
        thread: &ThreadId,
        cwd: &str,
        from: &str,
        to: &str,
        old_path: &str,
        new_path: &str,
        change_type: DiffFileChangeType,
    ) -> Result<DiffFileContents, DiffFileContentsError> {
        if !is_oid(from) || !is_oid(to) {
            return Err(DiffFileContentsError::Invalid(
                "from and to must be commit ids",
            ));
        }
        if !valid_relative_git_path(old_path) || !valid_relative_git_path(new_path) {
            return Err(DiffFileContentsError::Invalid(
                "oldPath and newPath must be valid repo-relative paths of at most 4096 bytes",
            ));
        }
        let required_paths: Vec<String> = match change_type {
            DiffFileChangeType::New => vec![new_path.to_owned()],
            DiffFileChangeType::Deleted => vec![old_path.to_owned()],
            DiffFileChangeType::Change
            | DiffFileChangeType::RenamePure
            | DiffFileChangeType::RenameChanged => {
                if old_path == new_path {
                    vec![new_path.to_owned()]
                } else {
                    vec![old_path.to_owned(), new_path.to_owned()]
                }
            }
        };
        if self
            .issued_mode(thread, from, to, &required_paths)
            .is_none()
        {
            return Err(DiffFileContentsError::Invalid(
                "ask vcs_diff first: this range or path was not listed for the thread",
            ));
        }
        let _permit = self.patch_permits.acquire().await.ok();
        let cwd = PathBuf::from(cwd);
        if !capture::is_work_tree(&cwd).await {
            return Err(DiffFileContentsError::NotRepository);
        }
        let (old_contents, new_contents) = match change_type {
            DiffFileChangeType::New => (
                String::new(),
                read_blob_at_commit(&cwd, to, new_path).await?,
            ),
            DiffFileChangeType::Deleted => (
                read_blob_at_commit(&cwd, from, old_path).await?,
                String::new(),
            ),
            DiffFileChangeType::Change
            | DiffFileChangeType::RenamePure
            | DiffFileChangeType::RenameChanged => tokio::try_join!(
                read_blob_at_commit(&cwd, from, old_path),
                read_blob_at_commit(&cwd, to, new_path),
            )?,
        };
        let contents = DiffFileContents {
            old_contents,
            new_contents,
        };
        if serde_json::to_string(&contents)
            .is_ok_and(|encoded| encoded.len() > HOST_FRAME_MAX_BYTES.saturating_sub(4_096))
        {
            let target = if change_type == DiffFileChangeType::Deleted {
                old_path
            } else {
                new_path
            };
            return Err(DiffFileContentsError::TooLarge(target.to_owned()));
        }
        Ok(contents)
    }
}

/// `vcs_patch` executed against an already-validated canonical workspace directory.
pub async fn serve_patch_in_cwd(
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    from: &str,
    to: &str,
    paths: &[String],
    ignore_whitespace: bool,
) -> Result<DiffPatch, (&'static str, String)> {
    svc.patch(thread_id, cwd, from, to, paths, ignore_whitespace)
        .await
        .map_err(|e| match e {
            PatchError::Invalid(m) => ("bad_frame", m.to_owned()),
            PatchError::NotRepository => ("not_repository", e.to_string()),
            PatchError::Git(e) => ("git_error", e.to_string()),
        })
}

/// `vcs_diff_file_contents` executed against an already-validated canonical workspace directory.
// discipline-allow: suppression-reason moved unchanged from checkpoint/mod.rs; the arguments are the call inputs.
#[allow(clippy::too_many_arguments)]
pub async fn serve_diff_file_contents_in_cwd(
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    from: &str,
    to: &str,
    old_path: &str,
    new_path: &str,
    change_type: DiffFileChangeType,
) -> Result<DiffFileContents, (&'static str, String)> {
    svc.file_contents(thread_id, cwd, from, to, old_path, new_path, change_type)
        .await
        .map_err(|e| match e {
            DiffFileContentsError::Invalid(m) => ("bad_frame", m.to_owned()),
            DiffFileContentsError::NotRepository => ("not_repository", e.to_string()),
            DiffFileContentsError::TooLarge(_) => ("payload_too_large", e.to_string()),
            DiffFileContentsError::Binary(_) => ("unsupported_file", e.to_string()),
            DiffFileContentsError::Git(e) => ("git_error", e.to_string()),
        })
}

async fn read_blob_at_commit(
    cwd: &Path,
    commit: &str,
    path: &str,
) -> Result<String, DiffFileContentsError> {
    let spec = format!("{commit}:{path}");
    let out = Git::new(cwd, ["cat-file", "--end-of-options", "blob", spec.as_str()])
        .max_output(DIFF_FILE_CONTENTS_MAX_BYTES, git::Overflow::Error)
        .run()
        .await
        .map_err(|err| match err {
            GitError::OutputTooLarge { .. } => DiffFileContentsError::TooLarge(path.to_owned()),
            other => DiffFileContentsError::Git(other),
        })?;
    if out.stdout.contains(&0) {
        return Err(DiffFileContentsError::Binary(path.to_owned()));
    }
    Ok(out.text())
}
