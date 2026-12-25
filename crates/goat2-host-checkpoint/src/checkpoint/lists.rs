//! The Changes tab's file lists (`vcs_diff`) for every scope.

use super::*;

/// Reads of one run's list at once for other machines, as many as the host serves them.
pub(super) const PEER_RUN_LISTS_AT_ONCE: usize = 4;
/// The same for this machine's own windows: as many as git processes run at once.
pub(super) const LOCAL_RUN_LISTS_AT_ONCE: usize = 8;

/// Who asks for a list: each has its own places, so slow lists of one never hold up the other's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListCaller {
    Local,
    Peer,
}

/// Everything the answer of one run's list depends on besides the repository itself. The thread is
/// in it because `vcs_patch` serves only the ranges its own thread was given.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct RunListKey {
    /// Never shared between them: a local caller must not wait for a peer's place.
    pub(super) caller: ListCaller,
    pub(super) thread: ThreadId,
    pub(super) cwd: String,
    pub(super) scope: DiffScope,
    pub(super) run: RunId,
    pub(super) ignore_whitespace: bool,
    pub(super) base_ref: Option<String>,
    pub(super) active: Option<RunId>,
    pub(super) latest: Option<RunId>,
}

impl CheckpointService {
    pub(super) fn issue(&self, thread: &ThreadId, list: &DiffList) {
        self.issue_range(thread, list, false, false);
    }

    pub(super) fn issue_range(
        &self,
        thread: &ThreadId,
        list: &DiffList,
        commit_range: bool,
        root: bool,
    ) {
        let (Some(from), Some(to)) = (&list.from, &list.to) else {
            return;
        };
        let paths = list
            .files
            .iter()
            .flat_map(|f| std::iter::once(f.path.clone()).chain(f.previous_path.clone()))
            .collect();
        let mut issued = self.issued.lock().unwrap_or_else(|e| e.into_inner());
        let ranges = issued.entry(thread.clone()).or_default();
        ranges.retain(|r| !(r.from == *from && r.to == *to));
        ranges.push_back(IssuedRange {
            from: from.clone(),
            to: to.clone(),
            paths,
            commit_range,
            root,
        });
        while ranges.len() > ISSUED_RANGES_KEPT {
            ranges.pop_front();
        }
    }

    pub(super) fn issued_mode(
        &self,
        thread: &ThreadId,
        from: &str,
        to: &str,
        paths: &[String],
    ) -> Option<(bool, bool)> {
        let issued = self.issued.lock().unwrap_or_else(|e| e.into_inner());
        issued.get(thread).and_then(|ranges| {
            ranges
                .iter()
                .find(|r| r.from == from && r.to == to && paths.iter().all(|p| r.paths.contains(p)))
                .map(|r| (r.commit_range, r.root))
        })
    }

    /// The Changes tab list for one scope. `active_run` is the thread's running run, if any.
    pub async fn diff_list(
        self: &Arc<Self>,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        active_run: Option<&RunId>,
    ) -> DiffList {
        self.diff_list_with(
            thread,
            cwd,
            scope,
            run_id,
            ignore_whitespace,
            active_run,
            None,
            None,
        )
        .await
    }

    /// `latest_run`: the thread's latest `run.started` from its durable log; a run there with no
    /// turn entry (the host stopped before reserving it) reads unavailable as itself (final review r2).
    ///
    /// Identical lists of one run asked at the same time share one read. A list without `run_id` is
    /// read for every caller: the restore dialog decides from its undo state and restore safety.
    // discipline-allow: suppression-reason moved unchanged from checkpoint/mod.rs; the arguments are the call inputs.
    #[allow(clippy::too_many_arguments)]
    pub async fn diff_list_with(
        self: &Arc<Self>,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        active_run: Option<&RunId>,
        latest_run: Option<&RunId>,
        base_ref: Option<&str>,
    ) -> DiffList {
        self.diff_list_for(
            ListCaller::Local,
            thread,
            cwd,
            scope,
            run_id,
            ignore_whitespace,
            active_run,
            latest_run,
            base_ref,
        )
        .await
    }

    /// [Self::diff_list_with] for `caller`.
    // discipline-allow: suppression-reason the arguments are the call inputs, as in diff_list_with.
    #[allow(clippy::too_many_arguments)]
    pub async fn diff_list_for(
        self: &Arc<Self>,
        caller: ListCaller,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        active_run: Option<&RunId>,
        latest_run: Option<&RunId>,
        base_ref: Option<&str>,
    ) -> DiffList {
        let Some(run) = run_id else {
            return self
                .diff_list_settled(
                    thread,
                    cwd,
                    scope,
                    None,
                    ignore_whitespace,
                    (active_run, latest_run),
                    base_ref,
                    Place::not_needed(),
                )
                .await;
        };
        let key = RunListKey {
            caller,
            thread: thread.clone(),
            cwd: cwd.to_owned(),
            scope: scope.clone(),
            run: run.clone(),
            ignore_whitespace,
            base_ref: base_ref.map(str::to_owned),
            active: active_run.cloned(),
            latest: latest_run.cloned(),
        };
        let (svc, asked) = (Arc::clone(self), key.clone());
        // Taken before any folder lock or git permit, and by nothing that holds one.
        let places = match caller {
            ListCaller::Local => &self.run_list_places,
            ListCaller::Peer => &self.peer_run_list_places,
        };
        let place = Arc::clone(places).acquire_owned();
        self.run_lists
            .run_admitted(key, place, move |place| async move {
                svc.diff_list_settled(
                    &asked.thread,
                    &asked.cwd,
                    &asked.scope,
                    Some(&asked.run),
                    asked.ignore_whitespace,
                    (asked.active.as_ref(), asked.latest.as_ref()),
                    asked.base_ref.as_deref(),
                    Place::held(place.ok()),
                )
                .await
            })
            .await
    }

    /// Moves when a list of `thread` read before and after it would not fit together.
    fn list_version(&self, thread: &ThreadId) -> (u64, u64) {
        let seals = self.seals_ended.lock().unwrap_or_else(|e| e.into_inner());
        (
            self.restore_seq.load(std::sync::atomic::Ordering::SeqCst),
            seals.get(thread).copied().unwrap_or(0),
        )
    }

    // discipline-allow: suppression-reason the arguments are the call inputs, as in diff_list_with.
    #[allow(clippy::too_many_arguments)]
    async fn diff_list_settled(
        &self,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        runs: (Option<&RunId>, Option<&RunId>),
        base_ref: Option<&str>,
        mut place: Place,
    ) -> DiffList {
        // A seal that ends while the list is read can leave it with the refs before the seal and
        // the pending run after it; such a read is done again (review r2).
        let mut attempt = 0;
        loop {
            place.take().await;
            let before = self.list_version(thread);
            let list = self
                .diff_list_once(
                    thread,
                    cwd,
                    scope,
                    run_id,
                    ignore_whitespace,
                    runs,
                    base_ref,
                    &mut place,
                )
                .await;
            attempt += 1;
            if attempt >= 3 || self.list_version(thread) == before {
                return list;
            }
        }
    }

    // discipline-allow: suppression-reason moved unchanged from checkpoint/mod.rs; the arguments are the call inputs.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn diff_list_once(
        &self,
        thread: &ThreadId,
        cwd: &str,
        scope: &DiffScope,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        runs: (Option<&RunId>, Option<&RunId>),
        base_ref: Option<&str>,
        place: &mut Place,
    ) -> DiffList {
        let cwd = PathBuf::from(cwd);
        let mut list = DiffList {
            scope: scope.clone(),
            state: DiffListState::Ready,
            run_id: None,
            turn: None,
            from: None,
            to: None,
            files: Vec::new(),
            totals: CheckpointFileTotals {
                count: 0,
                additions: 0,
                deletions: 0,
            },
            base_ref: None,
            head_ref: None,
            turns: Vec::new(),
            message: None,
            has_undo: None,
            restore_safety: None,
            redo_id: None,
            redo_phase: None,
        };
        // A folder that is no repository answers through the private git folder an earlier run made (#5909).
        if !shadow::is_shadowed(&cwd)
            && shadow::exists(&self.data_dir, &cwd)
            && capture::work_tree_answer(&cwd).await == Some(false)
        {
            shadow::attach_existing(&self.data_dir, &cwd);
        }
        if !capture::is_work_tree(&cwd).await {
            list.state = DiffListState::NotRepository;
            list.message = Some("This thread's folder is not a git repository.".into());
            return list;
        }
        // Undo and Redo belong to the thread: clients take them from the list without a run, which is
        // never shared.
        if run_id.is_none() {
            list.has_undo = Some(matches!(
                capture::resolve_commit(&cwd, &undo_ref(thread.as_str())).await,
                Ok(Some(_))
            ));
            if let Some((redo_id, redo_phase)) =
                restore_apply::read_redo_slot(&cwd, &redo_ref(thread.as_str())).await
            {
                list.redo_id = Some(redo_id);
                list.redo_phase = Some(redo_phase);
            }
        }
        let index = self.index(thread, &cwd).await;
        let markers = self.read_reverts(thread);
        list.turns = index
            .turns
            .iter()
            .map(|t| TurnCheckpoint {
                turn: t.turn,
                run_id: t.run_id.clone(),
                status: t.status.clone(),
                captured_at: t.captured_at.clone(),
                files: t.totals,
                reverted: markers.is_reverted(t.turn),
            })
            .collect();
        let result = match scope {
            DiffScope::Turn => {
                self.turn_list(
                    thread,
                    &cwd,
                    &index,
                    run_id,
                    ignore_whitespace,
                    runs,
                    &mut list,
                    place,
                )
                .await
            }
            DiffScope::Thread => {
                thread_list(thread, &cwd, &index, ignore_whitespace, &mut list).await
            }
            DiffScope::Uncommitted => uncommitted_list(&cwd, ignore_whitespace, &mut list).await,
            DiffScope::Staged | DiffScope::Unstaged => {
                index_scope_list(
                    &cwd,
                    matches!(scope, DiffScope::Unstaged),
                    ignore_whitespace,
                    &mut list,
                )
                .await
            }
            DiffScope::Branch => branch_list(&cwd, base_ref, ignore_whitespace, &mut list).await,
            DiffScope::Pr => {
                let linked = self
                    .linked_pull_requests
                    .get()
                    .map(|linked| linked(thread))
                    .unwrap_or_default();
                pr_scope::pr_list(&cwd, &linked, ignore_whitespace, &mut list).await
            }
            _ => {
                list.state = DiffListState::Unavailable;
                list.message = Some(format!(
                    "This host does not support the {} diff scope.",
                    scope.as_str()
                ));
                Ok(())
            }
        };
        if let Err(e) = result {
            let raw = e.to_string();
            let reason = classify_checkpoint_error(&raw);
            tracing::warn!(
                target: "goat2_host_checkpoint::checkpoint",
                thread = %thread.as_str(),
                scope = %scope.as_str(),
                reason,
                error = %raw,
                "checkpoint diff list failed"
            );
            list.state = DiffListState::Unavailable;
            list.message = Some(format!("{raw} ({reason})"));
            list.files.clear();
            list.from = None;
            list.to = None;
        } else if list.state == DiffListState::Unavailable {
            let detail = list.message.as_deref().unwrap_or("unavailable");
            let reason = classify_checkpoint_error(detail);
            tracing::warn!(
                target: "goat2_host_checkpoint::checkpoint",
                thread = %thread.as_str(),
                scope = %scope.as_str(),
                reason,
                message = %detail,
                "checkpoint diff list unavailable"
            );
        }
        // Only the restore dialog and the timeline's checkpoint list use it, and they ask without a run.
        if *scope == DiffScope::Turn
            && run_id.is_none()
            && runs.0.is_none()
            && self.pending_run(thread).is_none()
            && list.state != DiffListState::WaitingForCheckpoint
        {
            let budget = *self
                .baseline_budget
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            list.restore_safety =
                tokio::time::timeout(budget, self.restore_safety_in_work_tree(thread, &cwd))
                    .await
                    .ok()
                    .and_then(Result::ok);
        }
        list.totals = totals(&list.files);
        // The pr scope's range is two ordinary commits: its patches read it exactly, as a commit's.
        if *scope == DiffScope::Pr {
            self.issue_range(thread, &list, true, false);
        } else {
            self.issue(thread, &list);
        }
        list
    }

    // discipline-allow: suppression-reason moved unchanged from checkpoint/mod.rs; the arguments are the call inputs.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn turn_list(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        index: &ThreadIndex,
        run_id: Option<&RunId>,
        ignore_whitespace: bool,
        (active_run, latest_run): (Option<&RunId>, Option<&RunId>),
        list: &mut DiffList,
        place: &mut Place,
    ) -> Result<(), GitError> {
        // Every run that ended has an entry (its reservation is written before run.finished), so a
        // turn is found by its run and never stands in for another (v1 resolveDiffPanelTurn,
        // DiffPanel.logic.ts:6-34; reviews r1-r4).
        let ended: Vec<&IndexTurn> = index
            .turns
            .iter()
            .filter(|t| t.turn > 0 && t.run_id.is_some())
            .collect();
        let find = |id: &RunId| {
            ended
                .iter()
                .find(|t| t.run_id.as_ref() == Some(id))
                .copied()
        };
        // The latest run by the durable log; with no entry of its own it reads unavailable as
        // itself, never as an earlier turn (final review r2).
        let unindexed_latest =
            latest_run.filter(|id| find(id).is_none() && active_run != Some(*id));
        if let Some(id) = unindexed_latest
            && ((run_id.is_none() && active_run.is_none()) || run_id == Some(id))
        {
            list.run_id = Some(id.clone());
            // Its seal is still alive in this host: the index this read took predates the run's
            // reservation (run.finished is on disk, active_run is gone). It reads as waiting, the
            // same as a reserved entry whose seal runs, never as a turn with no checkpoint.
            if self.pending_run(thread).as_ref() == Some(id) {
                list.state = DiffListState::WaitingForCheckpoint;
                list.message = Some("This turn's changes appear here when it finishes.".into());
                return Ok(());
            }
            list.state = DiffListState::Unavailable;
            list.message = Some("This turn has no checkpoint.".into());
            return Ok(());
        }
        let entry = match run_id {
            Some(id) => match find(id) {
                Some(t) => Some(t),
                None if active_run == Some(id) || ended.is_empty() => None,
                // A run this thread never checkpointed (v1 falls back to the newest summary).
                None => ended.last().copied(),
            },
            None if active_run.is_some() => active_run.and_then(find),
            None => match latest_run.and_then(find) {
                Some(t) => Some(t),
                // The newest run by its reservation (durable run order), else by turn (review r5).
                None => ended.iter().copied().max_by_key(|t| (run_order(t), t.turn)),
            },
        };
        let Some(entry) = entry else {
            if active_run.is_some() && (run_id.is_none() || run_id == active_run) {
                list.state = DiffListState::WaitingForCheckpoint;
                list.run_id = active_run.cloned();
                list.message = Some("This turn's changes appear here when it finishes.".into());
            } else {
                list.state = DiffListState::NoCheckpoint;
                list.message = Some("No turn has a checkpoint yet.".into());
            }
            return Ok(());
        };
        list.run_id = entry.run_id.clone();
        list.turn = Some(entry.turn);
        if (entry.status == "pending" || entry.status == "running") && entry.commit.is_none() {
            // Waiting while its run runs or its seal runs in this host; a reservation whose run and
            // seal are gone (cancelled, refused, or a host that stopped) never gets a checkpoint.
            let is_active_running =
                entry.status == "running" && entry.run_id.as_ref() == active_run;
            let live_timeouts = *self
                .baseline_timeouts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(cwd)
                .unwrap_or(&0);
            if is_active_running
                && live_timeouts < BASELINE_TIMEOUTS_BEFORE_SKIP
                && let Some(start) = entry.start
                && let Ok(Some(from)) =
                    capture::resolve_commit(cwd, &checkpoint_ref(thread.as_str(), start)).await
            {
                let budget = *self
                    .baseline_budget
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(to) = self
                    .capture_live_snapshot(thread, cwd, start, budget, place)
                    .await
                    && let Ok(files) = turn_files(cwd, &from, &to, ignore_whitespace).await
                    && !files.is_empty()
                {
                    list.state = DiffListState::Ready;
                    list.files = files;
                    list.from = Some(from);
                    list.to = Some(to);
                    return Ok(());
                }
            }
            let live = entry.run_id.is_some()
                && (self.pending_run(thread) == entry.run_id
                    || entry.run_id.as_ref() == active_run);
            if live {
                list.state = DiffListState::WaitingForCheckpoint;
                list.message = Some("This turn's changes appear here when it finishes.".into());
            } else {
                list.state = DiffListState::Unavailable;
                list.message = Some(checkpoint_unavailable_message(
                    entry.error_reason.as_deref(),
                ));
            }
            return Ok(());
        }
        let Some(to) = entry.commit.clone() else {
            list.state = DiffListState::Unavailable;
            list.message = Some(checkpoint_unavailable_message(
                entry.error_reason.as_deref(),
            ));
            return Ok(());
        };
        // The folder the run started from (its recorded start), never just the number before it:
        // a run whose start is unknown has no list (final review r5).
        let from = match entry.start {
            Some(start) => {
                capture::resolve_commit(cwd, &checkpoint_ref(thread.as_str(), start)).await?
            }
            None => None,
        };
        let Some(from) = from else {
            list.state = DiffListState::Unavailable;
            let baseline_reason = index
                .turns
                .iter()
                .rev()
                .find(|t| t.run_id.is_none() && t.turn < entry.turn && t.error_reason.is_some())
                .and_then(|t| t.error_reason.as_deref());
            list.message = Some(match baseline_reason {
                Some(reason) => checkpoint_unavailable_message(Some(reason)),
                None => "The checkpoint before this turn is missing.".into(),
            });
            return Ok(());
        };
        list.files = match (&entry.files, &entry.files_ws, ignore_whitespace) {
            (Some(files), _, false) | (_, Some(files), true)
                if entry.binary_stats
                    || !files
                        .iter()
                        .any(|f| f.binary.is_none() && f.additions == 0 && f.deletions == 0) =>
            {
                files.clone()
            }
            _ => {
                let files = turn_files(cwd, &from, &to, ignore_whitespace).await?;
                if files.len() <= INDEX_FILES_MAX {
                    self.update_index(thread, |index| {
                        // `index()` reconstructs missing entries from refs without writing them.
                        // Preserve concurrent reservations instead of overwriting a different turn.
                        if !index.turns.iter().any(|current| {
                            current.run_id == entry.run_id || current.turn == entry.turn
                        }) {
                            index.turns.push(entry.clone());
                        }
                        if let Some(current) = index.turns.iter_mut().find(|current| {
                            current.run_id == entry.run_id
                                && current.commit.as_deref() == Some(&to)
                                && current.start == entry.start
                        }) {
                            // A single version flag covers both variants; discard any legacy
                            // sibling before marking this entry upgraded.
                            if !current.binary_stats {
                                current.files = None;
                                current.files_ws = None;
                            }
                            current.binary_stats = true;
                            if ignore_whitespace {
                                current.files_ws = Some(files.clone());
                            } else {
                                if current.totals.is_none() {
                                    current.totals = Some(totals(&files));
                                }
                                current.files = Some(files.clone());
                            }
                        }
                    });
                }
                files
            }
        };
        list.from = Some(from);
        list.to = Some(to);
        Ok(())
    }
}

/// The files a range changed, without git imports (v1 `CheckpointService.ts:534-566` and
/// `CheckpointDiffQuery.ts:225-235`).
pub(super) async fn turn_files(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
) -> Result<Vec<DiffFileStat>, GitError> {
    Ok(turn_files_with_filter(cwd, from, to, ignore_whitespace)
        .await?
        .0)
}

pub(super) async fn turn_files_with_filter(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
) -> Result<(Vec<DiffFileStat>, bool), GitError> {
    let start = turn_start::resolve_turn_start(cwd, from, to).await;
    let authored = authored::list_authored_paths(cwd, &start, to)
        .await
        .unwrap_or(None);
    let (out, _) = diff::diff_range(
        cwd,
        &start,
        to,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
        true,
        false,
    )
    .await?;
    let files = parse_raw_numstat(&out);
    let original_count = files.len();
    let retained: Vec<_> = files
        .into_iter()
        .filter(|f| {
            let file = TurnDiffFile {
                path: f.path.clone(),
                previous_path: f.previous_path.clone(),
                additions: 0,
                deletions: 0,
                binary: false,
            };
            !is_git_import(&file, authored.as_ref())
        })
        .collect();
    let filtered = retained.len() != original_count;
    Ok((retained, filtered))
}

/// `thread` scope (PRD part3/diff.md decision 2): the first turn's start checkpoint to the folder
/// now, one diff (turn diffs are not added up).
pub(super) async fn thread_list(
    thread: &ThreadId,
    cwd: &Path,
    index: &ThreadIndex,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    // Turn 0 is the folder before the first run; without it the first run's changes would be lost
    // (final review r1), so the scope is unavailable rather than starting later.
    let Some(first) = index
        .turns
        .iter()
        .find(|t| t.turn == 0 && t.commit.is_some())
    else {
        if index.turns.iter().any(|t| t.run_id.is_some()) {
            list.state = DiffListState::Unavailable;
            let baseline_reason = index
                .turns
                .iter()
                .find(|t| t.turn == 0 && t.error_reason.is_some())
                .and_then(|t| t.error_reason.as_deref());
            list.message = Some(match baseline_reason {
                Some(reason) => checkpoint_unavailable_message(Some(reason)),
                None => "The folder before this thread's first run was not checkpointed.".into(),
            });
        } else {
            list.state = DiffListState::NoCheckpoint;
            list.message = Some("No turn has a checkpoint yet.".into());
        }
        return Ok(());
    };
    let from = first.commit.clone().unwrap_or_default();
    let latest = index
        .last_turn()
        .map(|t| checkpoint_ref(thread.as_str(), t));
    let now_ref = format!("{}/now", thread_refs_prefix(thread.as_str()));
    let snapshot = capture::capture(CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: &now_ref,
        previous_checkpoint_ref: latest.as_deref(),
        run_id: None,
        start_turn: None,
    })
    .await
    .map_err(capture_to_git)?;
    list.files = turn_files(cwd, &from, &snapshot.commit, ignore_whitespace).await?;
    list.from = Some(from);
    list.to = Some(snapshot.commit);
    Ok(())
}

pub(super) async fn index_scope_list(
    cwd: &Path,
    worktree: bool,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let (root, from, to) = capture::review_snapshots(cwd, worktree)
        .await
        .map_err(capture_to_git)?;
    let (out, _) = diff_checkpoints(
        &root,
        &from,
        &to,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    list.files = parse_raw_numstat(&out);
    list.from = Some(from);
    list.to = Some(to);
    Ok(())
}

/// `uncommitted` scope: HEAD to the folder now, untracked files included (v1 `working-tree`
/// review source), as a snapshot commit so the list and its patches read the same state.
pub(super) async fn uncommitted_list(
    cwd: &Path,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let snapshot = capture::capture(CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: "uncommitted",
        previous_checkpoint_ref: None,
        run_id: None,
        start_turn: None,
    })
    .await
    .map_err(capture_to_git)?;
    let from = match &snapshot.head {
        Some(head) => head.clone(),
        None => empty_commit(cwd).await?,
    };
    let (out, _) = diff_checkpoints(
        cwd,
        &from,
        &snapshot.commit,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    list.files = parse_raw_numstat(&out);
    list.from = Some(from);
    list.to = Some(snapshot.commit);
    Ok(())
}

/// `branch` scope ("Branch vs base", PRD part3/diff.md section 3; v1 `branch` review source): the merge
/// base of the branch and its base to the folder now, untracked files included, as v1's branch review
/// diff (readBranchChangeTotals: `diff-index <mergeBase>` over the working tree). No base: HEAD, as v1.
pub(super) async fn branch_list(
    cwd: &Path,
    explicit_base: Option<&str>,
    ignore_whitespace: bool,
    list: &mut DiffList,
) -> Result<(), GitError> {
    let branch = branch_base::head_branch(cwd).await;
    let base = match branch_base::review_merge_base(cwd, branch.as_deref(), explicit_base).await {
        Ok(base) => base,
        Err(message) => {
            list.state = DiffListState::Unavailable;
            list.message = Some(message);
            list.head_ref = branch;
            return Ok(());
        }
    };
    let snapshot = capture::capture(CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: "branch",
        previous_checkpoint_ref: None,
        run_id: None,
        start_turn: None,
    })
    .await
    .map_err(capture_to_git)?;
    let from = match (base.merge_base, &snapshot.head) {
        (Some(merge_base), _) => merge_base,
        (None, Some(head)) => head.clone(),
        (None, None) => empty_commit(cwd).await?,
    };
    let (out, _) = diff_checkpoints(
        cwd,
        &from,
        &snapshot.commit,
        ignore_whitespace,
        DiffFormat::RawNumstat,
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
        None,
    )
    .await?;
    list.files = parse_raw_numstat(&out);
    list.from = Some(from);
    list.to = Some(snapshot.commit);
    list.base_ref = base.base_ref;
    list.head_ref = branch;
    Ok(())
}
