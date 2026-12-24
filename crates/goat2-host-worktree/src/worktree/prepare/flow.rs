//! The preparation flow: worktree creation, carried snapshots and resuming a created checkout.

use super::*;

/// `snapshot`: called by [super::snapshot] for the worktree of a snapshot.
pub(super) async fn prepare_with_approval_inner(
    git: &Git,
    req: &PrepareRequest,
    approval: &SetupScriptApproval,
    on_progress: OnProgress<'_>,
    cancel: Cancel,
    defer_setup: bool,
    snapshot: bool,
) -> Result<Prepared, PreparationFailure> {
    let log = Log(Arc::new(Mutex::new(PreparationLog::new())));
    if req.extras.carry_snapshot.is_some()
        && !matches!(req.strategy, WorkspaceStrategy::Worktree { .. })
    {
        return Err(PreparationFailure {
            error: "Carrying uncommitted changes requires a new worktree.".into(),
            can_retry: false,
            reason: PreparationFailureReason::InvalidInput,
            log: None,
            created: None,
            setup_script_approval: None,
        });
    }
    if req.extras.carry_snapshot.is_some() && req.extras.carry_snapshot_oid.is_none() {
        return Err(PreparationFailure {
            error: "This fork's snapshot identity is missing; its ref was kept.".into(),
            can_retry: false,
            reason: PreparationFailureReason::InvalidInput,
            log: None,
            created: None,
            setup_script_approval: None,
        });
    }
    match &req.strategy {
        WorkspaceStrategy::Root { .. } => Ok(Prepared {
            workspace: initial_workspace(&req.project_root, &req.strategy),
            started_from_origin: false,
        }),
        WorkspaceStrategy::Snapshot {} => {
            Box::pin(super::snapshot::prepare_snapshot(
                git,
                req,
                approval,
                on_progress,
                cancel,
                defer_setup,
            ))
            .await
        }
        WorkspaceStrategy::ExistingWorktree {
            worktree_path,
            branch,
        } => {
            let data_dir = req.default_dir.parent().unwrap_or(&req.default_dir);
            let scoped_git = crate::worktree::managed_repo::git_for_verified_root(
                git,
                data_dir,
                &req.project_root,
            );
            let roots = managed_worktrees_directories(
                &req.worktrees_directory,
                &[],
                &req.default_dir,
                req.home.as_deref(),
            );
            let check = check_worktree_path(
                &scoped_git,
                &req.project_root,
                Path::new(worktree_path),
                &roots,
            )
            .await
            .map_err(|e| {
                fail(
                    &log,
                    PreparationFailureReason::InvalidInput,
                    false,
                    e.detail,
                )
            })?;
            let ownership_root = crate::worktree::managed_repo::managed_common_bare_root(
                data_dir,
                &req.project_root,
            )
            .or_else(|| {
                crate::worktree::managed_repo::managed_common_bare_root(
                    data_dir,
                    &check.worktree_root,
                )
            })
            .unwrap_or_else(|| req.project_root.clone());
            let mut workspace = initial_workspace(&ownership_root, &req.strategy);
            workspace.worktree_path = Some(check.worktree_root.to_string_lossy().into_owned());
            workspace.branch = branch.as_ref().map(ref_text).or(check.branch.clone());
            workspace.managed = !check.outside_managed_root;
            workspace.preparation = Some(WorktreePreparation::Ready);
            workspace.note = check.note.clone().map(|n| WorkspaceNote(clip(&n, 2000)));
            if !check.same_repository {
                workspace.repository = Some(check.repository.to_string_lossy().into_owned());
                workspace.same_repository = Some(false);
            }
            Ok(Prepared {
                workspace,
                started_from_origin: false,
            })
        }
        WorkspaceStrategy::Worktree {
            base_ref,
            branch,
            start_from_origin,
            submodules,
            repo_url: _,
            github_repo: _,
        } => {
            let data_dir = req.default_dir.parent().unwrap_or(&req.default_dir);
            let repo_source = req.strategy.repo_source_url().map_err(|msg| {
                fail(
                    &log,
                    PreparationFailureReason::InvalidInput,
                    false,
                    msg.to_owned(),
                )
            })?;
            // Phase A: never infer bare-repo authorization from arbitrary cwd contents (P0-3).
            let map_managed_err = |err: crate::worktree::managed_repo::ManagedRepoError| match err {
                crate::worktree::managed_repo::ManagedRepoError::DiskSpace(detail) => {
                    fail(&log, PreparationFailureReason::DiskSpace, true, detail)
                }
                crate::worktree::managed_repo::ManagedRepoError::Stopped(_) => {
                    stopped(&log, PreparationFailureReason::Fetch)
                }
                crate::worktree::managed_repo::ManagedRepoError::InvalidInput(detail)
                | crate::worktree::managed_repo::ManagedRepoError::UnsafePath(detail) => {
                    fail(&log, PreparationFailureReason::InvalidInput, false, detail)
                }
                crate::worktree::managed_repo::ManagedRepoError::Fetch(detail) => {
                    fail(&log, PreparationFailureReason::Fetch, true, detail)
                }
            };
            // Only bootstrapped or verified managed bare roots under `<data_dir>/repos` get `GIT_DIR`,
            // and linked checkouts belonging to a managed bare repo inherit ALL managed restrictions
            // (no hooks, no setup scripts, no submodules, no unguarded fetches) (P0-3, P1-1).
            let (
                effective_root,
                durable_root,
                effective_git,
                bootstrapped_default_branch,
                managed_bare_repo,
            ) = if let Some(https_url) = repo_source {
                let sink = |l: &str| log.note(l);
                let ready = crate::worktree::managed_repo::ensure_managed_bare_repo(
                    git,
                    data_dir,
                    &https_url,
                    Some(&sink),
                    cancel.clone(),
                )
                .await
                .map_err(map_managed_err)?;
                let bare_git = git.for_bare_repo(&ready.repo_path);
                let root = ready.repo_path;
                (root.clone(), root, bare_git, ready.default_branch, true)
            } else if crate::worktree::managed_repo::is_verified_managed_bare_repo(
                data_dir,
                &req.project_root,
            ) {
                let probe_git = git.for_bare_repo(&req.project_root);
                let canonical_url = crate::worktree::managed_repo::read_managed_canonical_url(
                    &probe_git,
                    &req.project_root,
                )
                .await
                .ok_or_else(|| {
                    fail(
                        &log,
                        PreparationFailureReason::InvalidInput,
                        false,
                        "Managed bare repository is missing its verified canonical URL identity."
                            .into(),
                    )
                })?;
                let sink = |l: &str| log.note(l);
                let ready = crate::worktree::managed_repo::ensure_managed_bare_repo(
                    git,
                    data_dir,
                    &canonical_url,
                    Some(&sink),
                    cancel.clone(),
                )
                .await
                .map_err(map_managed_err)?;
                let bare_git = git.for_bare_repo(&ready.repo_path);
                let root = ready.repo_path;
                (root.clone(), root, bare_git, ready.default_branch, true)
            } else if let Some(common_bare) =
                crate::worktree::managed_repo::managed_common_bare_root(data_dir, &req.project_root)
            {
                let mut durable = common_bare.clone();
                if *start_from_origin != Some(false) {
                    let probe_git = git.for_bare_repo(&common_bare);
                    let canonical_url = crate::worktree::managed_repo::read_managed_canonical_url(
                        &probe_git,
                        &common_bare,
                    )
                    .await
                    .ok_or_else(|| {
                        fail(
                            &log,
                            PreparationFailureReason::InvalidInput,
                            false,
                            "Managed bare repository is missing its verified canonical URL identity."
                                .into(),
                        )
                    })?;
                    let sink = |l: &str| log.note(l);
                    let ready = crate::worktree::managed_repo::ensure_managed_bare_repo(
                        git,
                        data_dir,
                        &canonical_url,
                        Some(&sink),
                        cancel.clone(),
                    )
                    .await
                    .map_err(map_managed_err)?;
                    durable = ready.repo_path;
                }
                // R4 P1-5: preserve current-checkout branch selection for source-free linked
                // launches (`bootstrapped_default_branch = None`) instead of overriding with the
                // upstream default branch.
                (req.project_root.clone(), durable, git.clone(), None, true)
            } else if crate::worktree::managed_repo::is_managed_repo_or_linked_worktree(
                data_dir,
                &req.project_root,
            ) {
                return Err(fail(
                    &log,
                    PreparationFailureReason::InvalidInput,
                    false,
                    "Managed repository path failed identity verification.".into(),
                ));
            } else {
                (
                    req.project_root.clone(),
                    req.project_root.clone(),
                    git.clone(),
                    None,
                    false,
                )
            };
            let bootstrapped_origin = managed_bare_repo && *start_from_origin != Some(false);
            let git = &effective_git;
            let mut effective_req = req.clone();
            effective_req.project_root = effective_root.clone();
            let req = &effective_req;
            let base_ref = match base_ref {
                Some(explicit) => ref_text(explicit),
                None if bootstrapped_default_branch.is_some() => {
                    format!(
                        "origin/{}",
                        bootstrapped_default_branch.as_deref().unwrap_or("HEAD")
                    )
                }
                None if *start_from_origin == Some(true) => {
                    let current = git
                        .lenient(
                            "worktree.prepare",
                            &req.project_root,
                            &["symbolic-ref", "--quiet", "--short", "HEAD"],
                        )
                        .await
                        .unwrap_or_default();
                    if !current.is_empty() {
                        current
                    } else {
                        "HEAD".to_owned()
                    }
                }
                None => "HEAD".to_owned(),
            };
            let start_from_origin = start_from_origin.unwrap_or(START_FROM_ORIGIN_DEFAULT);
            let mut requested_branch = branch.as_ref().map(ref_text);
            // An attempt that stopped between asking git and recording the checkout: the branch
            // it planned leads to the checkout (a creation lock its dead process left is
            // recovered); without one the same branch is made again.
            //
            // Only a checkout recorded as created (after create_worktree returned: .worktreeinclude
            // and scratch done, and known to be this thread's; a stopped or failed submodule
            // update is finished below) is continued. A checkout found only by the planned branch
            // may be unfinished or another process's: it is never adopted; the Retry fails with
            // where it is.
            let resume = req.resume.clone();
            // inspect_existing_branch recovers a creation lock a dead process left (a crash
            // between recording the checkout and releasing its lock) and refuses a live one.
            let branch_to_inspect = resume
                .as_ref()
                .map(|r| r.branch.clone())
                .or_else(|| req.planned_branch.clone());
            if let Some(inspect) = &branch_to_inspect {
                // A recorded checkout is inspected against its own branch: only its lock and
                // checkout matter, so a base renamed or deleted since does not block it.
                let against = if resume.is_some() {
                    format!("refs/heads/{inspect}")
                } else {
                    base_ref.clone()
                };
                let state = inspect_existing_branch(git, &req.project_root, inspect, &against)
                    .await
                    .map_err(|e| {
                        let (reason, can_retry) = git_reason(e.reason);
                        fail(&log, reason, can_retry, e.detail)
                    })?;
                if resume.is_none()
                    && let Some(path) = state.and_then(|s| s.worktree_path)
                {
                    return Err(fail(
                        &log,
                        PreparationFailureReason::BranchConflict,
                        true,
                        format!(
                            "An earlier attempt stopped while it was making the worktree for {inspect}; {inspect} is now checked out at {}, which GOAT did not finish preparing. Remove that worktree (git worktree remove) or open it as an existing worktree, then Retry.",
                            path.display()
                        ),
                    ));
                }
                if resume.is_none() {
                    requested_branch = Some(inspect.clone());
                }
            }
            // A Retry after a failed setup continues in the worktree that attempt made, when it
            // is still there on its branch; otherwise the same branch is made again, never a new
            // generated one.
            if let Some(resume) = &resume {
                if resumable(git, req, resume).await {
                    if let (Some(reference), Some(oid)) =
                        (&req.extras.carry_snapshot, &req.extras.carry_snapshot_oid)
                    {
                        // The checkout can come from the failure card when the previous Created
                        // write failed. Persist it before consuming the snapshot ref.
                        on_progress(PrepareProgress::Created(resume.clone())).map_err(|e| {
                            let mut f = fail(
                                &log,
                                PreparationFailureReason::Add,
                                true,
                                format!("Could not record the existing worktree: {e}"),
                            );
                            f.created = Some(Box::new(resume.clone()));
                            f
                        })?;
                        cleanup_carried_snapshot(git, &req.project_root, reference, oid, true)
                            .await
                            .map_err(|e| {
                                let mut f =
                                    fail(&log, PreparationFailureReason::Add, true, e.detail);
                                f.created = Some(Box::new(resume.clone()));
                                f
                            })?;
                        on_progress(PrepareProgress::SnapshotConsumed {
                            reference: reference.clone(),
                            oid: oid.clone(),
                        })
                        .map_err(|e| {
                            let mut f = fail(
                                &log,
                                PreparationFailureReason::Add,
                                true,
                                format!("Could not record snapshot consumption: {e}"),
                            );
                            f.created = Some(Box::new(resume.clone()));
                            f
                        })?;
                    }
                    log.note(&format!(
                        "Continuing in the worktree {} made earlier.",
                        resume.path
                    ));
                    let path = PathBuf::from(&resume.path);
                    // An earlier attempt stopped (or failed) during the submodule update: finish
                    // it before setup, so the thread does not start with empty submodules.
                    let sink = |l: &str| log.note(l);
                    // P0-2: managed bare repos never fetch untrusted recursive submodules on retry.
                    let retry_submodules = if managed_bare_repo {
                        Some(SubmoduleMode::None)
                    } else {
                        submodule_mode(*submodules)
                    };
                    finish_submodules(git, &path, retry_submodules, &sink, cancel.clone()).await;
                    if stop_requested(&cancel) {
                        let mut failure = stopped(&log, PreparationFailureReason::Add);
                        failure.created = Some(Box::new(resume.clone()));
                        return Err(failure);
                    }
                    // P0-4: explicit managed provenance disables repository setup scripts.
                    if !defer_setup && !managed_bare_repo {
                        run_setup(&path, req, None, approval, &log, cancel.clone())
                            .await
                            .map_err(|mut f| {
                                f.created = Some(Box::new(resume.clone()));
                                f
                            })?;
                    }
                    let mut workspace = initial_workspace(&durable_root, &req.strategy);
                    workspace.worktree_path = Some(resume.path.clone());
                    workspace.branch = Some(resume.branch.clone());
                    workspace.preparation = Some(WorktreePreparation::Ready);
                    return Ok(Prepared {
                        workspace,
                        started_from_origin: false,
                    });
                }
                requested_branch = Some(resume.branch.clone());
            }
            if req.extras.skip_setup {
                return Err(fail(&log, PreparationFailureReason::Add, true,
                    "The failed setup worktree is no longer available on its recorded branch; retry without skipping.".into()));
            }
            // The branch of an earlier attempt exists by design: only a person's own branch goes
            // through the existing-branch check.
            let checked_branch = if resume.is_some() || req.planned_branch.is_some() {
                None
            } else {
                requested_branch.clone()
            };
            log.note(&format!("Preparing a worktree from {base_ref}."));
            // The checks v1 runs before acceptance run here, after it (preflight.rs).
            if let Err(e) = check_worktree_base(
                git,
                &WorktreeLaunch {
                    project_title: &req.project_title,
                    workspace_root: &req.project_root,
                    base_ref: &base_ref,
                    branch: checked_branch.as_deref(),
                    start_from_origin,
                },
            )
            .await
            {
                let (reason, can_retry) = match &e {
                    PreflightError::NotRepository {
                        check_failed: None, ..
                    } => (PreparationFailureReason::InvalidInput, false),
                    PreflightError::NotRepository { .. } => (PreparationFailureReason::Add, true),
                    PreflightError::FolderUnavailable { problem, .. } => {
                        (problem.problem.failure_reason(), true)
                    }
                    PreflightError::BranchConflict { .. } | PreflightError::Branch { .. } => {
                        (PreparationFailureReason::BranchConflict, true)
                    }
                    PreflightError::BaseRef { .. } => (PreparationFailureReason::Fetch, true),
                };
                return Err(fail(&log, reason, can_retry, e.to_string()));
            }
            // v1 ThreadLaunchService.ts:383-104: a generated name; flat when a parent ref exists.
            let mut branch = requested_branch.clone().unwrap_or_else(temporary_branch);
            if requested_branch.is_none()
                && let Some((parent, token)) = branch.split_once('/')
                && git
                    .lenient(
                        "worktree.prepare",
                        &req.project_root,
                        &[
                            "rev-parse",
                            "--verify",
                            "--quiet",
                            &format!("refs/heads/{parent}"),
                        ],
                    )
                    .await
                    .is_ok_and(|s| !s.is_empty())
            {
                branch = format!("{parent}-{token}");
            }
            let mut start_ref = base_ref.clone();
            let mut base_ref_name = base_ref.clone();
            let mut started_from_origin = bootstrapped_origin;
            let mut remote_branch_missing = false;
            if start_from_origin {
                let remote = resolve_worktree_base_remote(git, &req.project_root, &base_ref)
                    .await
                    .map_err(|e| fail(&log, PreparationFailureReason::Fetch, true, e.detail))?;
                if let Some(remote) = remote {
                    let tracking =
                        format!("refs/remotes/{}/{}", remote.remote_name, remote.branch_name);
                    if managed_bare_repo {
                        // P0-2: managed repos already fetched `origin` via HttpsConnectGuard;
                        // never fall through to unguarded `fetch_worktree_base_commit`.
                        if remote.remote_name == "origin"
                            && has_local_commit(git, &req.project_root, &tracking)
                                .await
                                .unwrap_or(false)
                        {
                            let sha = git
                                .lenient(
                                    "worktree.prepare",
                                    &req.project_root,
                                    &[
                                        "rev-parse",
                                        "--verify",
                                        "--quiet",
                                        &format!("{tracking}^{{commit}}"),
                                    ],
                                )
                                .await
                                .unwrap_or_default();
                            if !sha.is_empty() {
                                start_ref = sha;
                                base_ref_name = tracking;
                                started_from_origin = true;
                            }
                        } else {
                            // Authoritative remote-missing answer after guarded origin fetch:
                            // allow a genuine local branch (e.g. a local-only branch checked out
                            // in a linked worktree) without any unguarded fetch, else fail closed.
                            remote_branch_missing = true;
                            started_from_origin = false;
                            let symbolic = git
                                .lenient(
                                    "worktree.prepare",
                                    &req.project_root,
                                    &[
                                        "rev-parse",
                                        "--verify",
                                        "--quiet",
                                        "--symbolic-full-name",
                                        "--end-of-options",
                                        &base_ref,
                                    ],
                                )
                                .await
                                .unwrap_or_default();
                            let has_local_non_remote = !symbolic.starts_with("refs/remotes/")
                                && !base_ref.starts_with("refs/remotes/")
                                && has_local_commit(git, &req.project_root, &base_ref)
                                    .await
                                    .unwrap_or(false);
                            if !has_local_non_remote {
                                return Err(fail(
                                    &log,
                                    PreparationFailureReason::Fetch,
                                    true,
                                    format!(
                                        "Base ref \"{base_ref}\" was not found on origin for managed repository \"{}\".",
                                        req.project_title
                                    ),
                                ));
                            }
                            log.note(&format!(
                                "{}/{} is not on origin; starting from the local {base_ref}.",
                                remote.remote_name, remote.branch_name
                            ));
                        }
                    } else {
                        log.note(&format!("Fetching {base_ref} from its remote."));
                        let sink = |l: &str| log.note(l);
                        let fetch = fetch_worktree_base_commit(
                            git,
                            &req.project_root,
                            &remote,
                            Some(&sink),
                        );
                        // A stop drops the fetch, which kills git's process group; nothing was made.
                        let fetched = tokio::select! {
                            biased;
                            () = stop_signal(cancel.clone()) => {
                                return Err(stopped(&log, PreparationFailureReason::Fetch));
                            }
                            fetched = fetch => fetched,
                        };
                        match fetched {
                            Ok(Some(fetched)) => {
                                started_from_origin = true;
                                log.note(&format!(
                                    "Fetched {} at {}.",
                                    fetched.remote_ref_name,
                                    &fetched.commit_sha[..fetched.commit_sha.len().min(12)]
                                ));
                                start_ref = fetched.commit_sha;
                                base_ref_name = format!("refs/remotes/{}", fetched.remote_ref_name);
                            }
                            Ok(None) => {
                                remote_branch_missing = true;
                                // Preserve the authoritative remote-missing answer: allow a genuine
                                // local branch, tag, or commit OID fallback, but never silently reuse
                                // a stale remote-tracking ref (`refs/remotes/<remote>/<branch>`).
                                let symbolic = git
                                    .lenient(
                                        "worktree.prepare",
                                        &req.project_root,
                                        &[
                                            "rev-parse",
                                            "--verify",
                                            "--quiet",
                                            "--symbolic-full-name",
                                            "--end-of-options",
                                            &base_ref,
                                        ],
                                    )
                                    .await
                                    .unwrap_or_default();
                                let has_local_non_remote = !symbolic.starts_with("refs/remotes/")
                                    && !base_ref.starts_with("refs/remotes/")
                                    && has_local_commit(git, &req.project_root, &base_ref)
                                        .await
                                        .unwrap_or(false);
                                if !has_local_non_remote {
                                    return Err(fail(
                                        &log,
                                        PreparationFailureReason::Fetch,
                                        true,
                                        format!(
                                            "Remote branch {}/{} was not found on the remote and no local ref \"{base_ref}\" exists.",
                                            remote.remote_name, remote.branch_name
                                        ),
                                    ));
                                }
                                log.note(&format!(
                                    "{}/{} is not on the remote; starting from the local {base_ref}.",
                                    remote.remote_name, remote.branch_name
                                ));
                            }
                            Err(e) => {
                                return Err(fail(
                                    &log,
                                    PreparationFailureReason::Fetch,
                                    true,
                                    format!("Could not fetch {base_ref}: {}", e.detail),
                                ));
                            }
                        }
                    }
                }
            }
            if !remote_branch_missing
                && start_ref != "-"
                && !start_ref.starts_with(':')
                && start_ref != "HEAD"
                && !has_local_commit(git, &req.project_root, &start_ref)
                    .await
                    .unwrap_or(false)
            {
                // P0-1: managed bare repos already fetched origin via HttpsConnectGuard; never
                // invoke an unguarded fallback `git fetch` outside the destination guard.
                if managed_bare_repo {
                    return Err(fail(
                        &log,
                        PreparationFailureReason::Fetch,
                        true,
                        format!(
                            "Base ref \"{base_ref}\" does not resolve to a commit in managed repository \"{}\" ({}).",
                            req.project_title,
                            req.project_root.display()
                        ),
                    ));
                }
                let sink = |l: &str| log.note(l);
                let fetch = ensure_worktree_base_commit(
                    git,
                    &req.project_root,
                    &start_ref,
                    !start_from_origin,
                    Some(&sink),
                );
                let resolved = tokio::select! {
                    biased;
                    () = stop_signal(cancel.clone()) => {
                        return Err(stopped(&log, PreparationFailureReason::Fetch));
                    }
                    resolved = fetch => resolved,
                };
                match resolved {
                    Ok(Some(resolved)) => {
                        start_ref = resolved.start_ref;
                        base_ref_name = resolved.base_ref_name;
                        started_from_origin |= resolved.fetched;
                    }
                    Ok(None) => {
                        if has_local_commit(git, &req.project_root, "HEAD")
                            .await
                            .unwrap_or(false)
                        {
                            return Err(fail(
                                &log,
                                PreparationFailureReason::Fetch,
                                true,
                                format!(
                                    "Base ref \"{base_ref}\" does not resolve to a commit in project \"{}\" ({}).",
                                    req.project_title,
                                    req.project_root.display()
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(fail(
                            &log,
                            PreparationFailureReason::Fetch,
                            true,
                            format!("Could not fetch {base_ref}: {}", e.detail),
                        ));
                    }
                }
            }
            let input = CreateWorktreeInput {
                cwd: req.project_root.clone(),
                ref_name: start_ref,
                new_branch: Some(branch.clone()),
                base_ref_name: Some(base_ref_name),
                path: None,
                worktrees_directory: req.worktrees_directory.clone(),
                default_dir: req.default_dir.clone(),
                home: req.home.clone(),
                submodules: if managed_bare_repo {
                    Some(SubmoduleMode::None)
                } else {
                    submodule_mode(*submodules)
                },
                // GOAT runs the setup step itself (v1 skipSetupHook for thread launches).
                skip_setup_hook: true,
                // A thread's refusal card lets the person approve the hook; a deferred-setup
                // checkout or an agent's handoff (opt-in policy) has no card, so it gates only
                // when opted in.
                gate_post_checkout_hook: if defer_setup
                    || matches!(approval, SetupScriptApproval::FromDataDirOptIn)
                {
                    crate::worktree::setup_script::worktree_hook_digest_enforcement_env_opted_in()
                } else {
                    crate::worktree::setup_script::worktree_hook_digest_enforcement_env_enabled()
                },
                // A Retry continues what an earlier attempt left when that loses nothing.
                reuse_existing_branch: true,
                // ...but never a checkout of it: only one recorded as made is continued (above).
                adopt_existing_checkout: false,
                link_project_directories: !snapshot,
                carry_snapshot: req.extras.carry_snapshot.clone(),
                carry_snapshot_oid: req.extras.carry_snapshot_oid.clone(),
            };
            let sink = |l: &str| log.note(l);
            // Durable before git runs: a stop from here on leaves a branch Retry can find.
            on_progress(PrepareProgress::Planned {
                branch: branch.clone(),
            })
            .map_err(|e| {
                fail(
                    &log,
                    PreparationFailureReason::Add,
                    true,
                    format!("Could not record the new worktree before making it: {e}"),
                )
            })?;
            if stop_requested(&cancel) {
                return Err(stopped(&log, PreparationFailureReason::Add));
            }
            let created =
                match create_worktree_cancellable(git, &input, &sink, cancel.clone()).await {
                    Ok(created) => created,
                    Err(e) if e.reason == crate::worktree::git::GitFailureReason::HookApproval => {
                        return Err(hook_refusal(git, req, &log, &e.detail).await);
                    }
                    Err(e) => {
                        let (reason, can_retry) = git_reason(e.reason);
                        return Err(fail(&log, reason, can_retry, e.detail));
                    }
                };
            let checkout = CreatedCheckout {
                path: created.path.to_string_lossy().into_owned(),
                branch: branch.clone(),
            };
            // Recorded before the lock goes, so the checkout is never unowned; the creation lock
            // is released before the setup script, so cancelling a long setup leaves no lock.
            let recorded = on_progress(PrepareProgress::Created(checkout.clone()));
            release_worktree(git, &req.project_root, &created).await;
            if let Err(e) = recorded {
                // Not continued unrecorded: the failure carries the checkout to the card, where
                // a Retry finds it.
                let mut f = fail(
                    &log,
                    PreparationFailureReason::Add,
                    true,
                    format!("Could not record the new worktree {}: {e}", checkout.path),
                );
                f.created = Some(Box::new(checkout));
                return Err(f);
            }
            // A stop during creation took effect only now, with the checkout recorded and
            // unlocked: Retry continues in it. Setup never ran.
            if stop_requested(&cancel) {
                let mut failure = stopped(&log, PreparationFailureReason::Add);
                failure.created = Some(Box::new(checkout));
                return Err(failure);
            }
            if let (Some(reference), Some(oid)) =
                (&req.extras.carry_snapshot, &created.carry_snapshot_oid)
            {
                cleanup_carried_snapshot(git, &req.project_root, reference, oid, false)
                    .await
                    .map_err(|e| {
                        let mut f = fail(&log, PreparationFailureReason::Add, true, e.detail);
                        f.created = Some(Box::new(checkout.clone()));
                        f
                    })?;
                #[cfg(any(test, feature = "test-support"))]
                {
                    let pause = test_hooks::AFTER_DELETE
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(reference);
                    if let Some(pause) = pause {
                        pause.ready.notify_one();
                        pause.release.notified().await;
                    }
                }
                on_progress(PrepareProgress::SnapshotConsumed {
                    reference: reference.clone(),
                    oid: oid.clone(),
                })
                .map_err(|e| {
                    let mut f = fail(
                        &log,
                        PreparationFailureReason::Add,
                        true,
                        format!("Could not record snapshot consumption: {e}"),
                    );
                    f.created = Some(Box::new(checkout.clone()));
                    f
                })?;
            }
            // P0-4: explicit managed provenance disables repository setup scripts.
            if !defer_setup && !managed_bare_repo {
                run_setup(
                    &created.path,
                    req,
                    created.scratch.as_deref(),
                    approval,
                    &log,
                    cancel.clone(),
                )
                .await
                .map_err(|mut f| {
                    f.created = Some(Box::new(checkout));
                    f
                })?;
            }
            let mut workspace = initial_workspace(&durable_root, &req.strategy);
            workspace.worktree_path = Some(created.path.to_string_lossy().into_owned());
            workspace.branch = Some(branch);
            workspace.base_ref = Some(base_ref);
            workspace.managed = !created.outside_managed_root;
            workspace.preparation = Some(WorktreePreparation::Ready);
            Ok(Prepared {
                workspace,
                started_from_origin,
            })
        }
    }
}

pub(super) async fn cleanup_carried_snapshot(
    git: &Git,
    root: &Path,
    reference: &str,
    oid: &str,
    allow_missing: bool,
) -> Result<(), crate::worktree::git::GitCommandError> {
    #[cfg(any(test, feature = "test-support"))]
    if test_hooks::FAIL_CLEANUP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(reference)
    {
        return Err(crate::worktree::git::GitCommandError::new(
            "fork snapshot cleanup",
            root,
            GitFailureReason::Carry,
            "Injected snapshot cleanup failure",
        ));
    }
    let result = git
        .run(
            "fork snapshot cleanup",
            root,
            &["update-ref", "-d", reference, oid],
            crate::worktree::git::GitOptions::default(),
        )
        .await;
    match result {
        Ok(_) => Ok(()),
        Err(error) if allow_missing => {
            let symbolic = git
                .run(
                    "fork snapshot inspection",
                    root,
                    &["symbolic-ref", "--quiet", reference],
                    crate::worktree::git::GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await?;
            if symbolic.exit_code != Some(1) {
                return Err(error);
            }
            let exists = git
                .run(
                    "fork snapshot inspection",
                    root,
                    &["show-ref", "--verify", "--quiet", reference],
                    crate::worktree::git::GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await?;
            if exists.exit_code == Some(1) {
                Ok(())
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

/// Whether a Retry can continue in the worktree an earlier attempt made: it is still a checkout
/// of this project's repository at that path, on that branch.
pub(super) async fn resumable(git: &Git, req: &PrepareRequest, resume: &CreatedCheckout) -> bool {
    let roots = managed_worktrees_directories(
        &req.worktrees_directory,
        &[],
        &req.default_dir,
        req.home.as_deref(),
    );
    let path = Path::new(&resume.path);
    let Ok(check) = check_worktree_path(git, &req.project_root, path, &roots).await else {
        return false;
    };
    let same_path = match (path.canonicalize(), check.worktree_root.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    same_path && check.same_repository && check.branch.as_deref() == Some(resume.branch.as_str())
}
