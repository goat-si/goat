//! Promotes a thread's worktree branch into a target branch: the Git steps, moved out of goat2-host-core's
//! `thread_actions`. The host passes in the two checks that read its live threads.

use std::path::Path;

use goat2_contracts::ThreadCard;

use super::{
    PromoteMode, PromoteOutcome, PromoteRequest, ensure_clean_checkout, promote_lock_for, refuse,
    validate_branch_name, validate_promote_card,
};
use crate::api::{Reason, Refusal};
use crate::worktree::git::{Git, GitOptions};

/// Promotes the branch of `card`'s worktree without switching the project root's checked-out branch.
///
/// `is_running` says whether the thread runs right now and `has_active_local_thread` whether another local thread
/// runs in a project root. Both are asked again right before the target branch moves.
pub async fn promote_worktree_branch(
    data_dir: &Path,
    card: &ThreadCard,
    req: PromoteRequest,
    is_running: impl Fn() -> bool,
    has_active_local_thread: impl Fn(&Path) -> bool,
) -> Result<PromoteOutcome, Refusal> {
    let id = &card.id;
    let plan = validate_promote_card(card, is_running(), &req)?;

    // Serialize all promotions against the same repository.
    let _project_lock = promote_lock_for(&plan.workspace_root).lock_owned().await;
    let git = Git::default();

    ensure_clean_checkout(&git, &plan.worktree_path, "Worktree").await?;
    if !plan.workspace_root.is_dir() {
        return Err(refuse(format!(
            "Project root checkout directory {} does not exist.",
            plan.workspace_root.display()
        )));
    }

    // Reject detached HEAD in workspace.root fail-closed.
    let root_branch_out = git
        .run(
            "thread.promote",
            &plan.workspace_root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Could not inspect project root HEAD: {}",
                err.detail
            ))
        })?;
    let root_branch = root_branch_out.stdout.trim().to_owned();
    if !root_branch_out.success() || root_branch.is_empty() {
        return Err(refuse(
            "Project root checkout is in detached HEAD state. Check out a branch before promoting."
                .into(),
        ));
    }

    let target_branch = match plan.requested_target_branch {
        Some(explicit) => explicit,
        None => {
            let candidate = plan
                .fallback_base_ref
                .as_deref()
                .and_then(|raw| raw.strip_prefix("refs/heads/").or(Some(raw)))
                .filter(|b| !b.starts_with("refs/remotes/"));
            let mut resolved = None;
            if let Some(base) = candidate
                && let Ok(clean) = validate_branch_name("Target", base)
            {
                let exists = git
                    .lenient(
                        "thread.promote",
                        &plan.workspace_root,
                        &[
                            "rev-parse",
                            "--verify",
                            "--quiet",
                            "--end-of-options",
                            &format!("refs/heads/{clean}^{{commit}}"),
                        ],
                    )
                    .await
                    .is_ok_and(|s| !s.trim().is_empty());
                if exists {
                    resolved = Some(clean);
                }
            }
            match resolved {
                Some(b) => b,
                None => validate_branch_name("Target", &root_branch)?,
            }
        }
    };
    if target_branch == plan.source_branch {
        return Err(Refusal::new(
            Reason::InvalidRequest,
            format!("Source and target branch cannot both be \"{target_branch}\"."),
        ));
    }

    let updating_checked_out_root = root_branch == target_branch;
    if updating_checked_out_root {
        if has_active_local_thread(&plan.workspace_root) {
            return Err(refuse(format!(
                "Another active local thread is running in {}. Stop it before promoting into \"{target_branch}\".",
                plan.workspace_root.display()
            )));
        }
        ensure_clean_checkout(&git, &plan.workspace_root, "Project root checkout").await?;
    }

    let source_ref = format!("refs/heads/{}", plan.source_branch);
    let target_ref = format!("refs/heads/{target_branch}");
    let source_oid = git
        .stdout(
            "thread.promote",
            &plan.workspace_root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{source_ref}^{{commit}}"),
            ],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Source branch \"{}\" does not exist: {}",
                plan.source_branch, err.detail
            ))
        })?
        .trim()
        .to_owned();
    let previous_target_oid = git
        .stdout(
            "thread.promote",
            &plan.workspace_root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{target_ref}^{{commit}}"),
            ],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Target branch \"{target_branch}\" does not exist: {}",
                err.detail
            ))
        })?
        .trim()
        .to_owned();

    let ahead_count: u64 = git
        .stdout(
            "thread.promote",
            &plan.workspace_root,
            &[
                "rev-list",
                "--count",
                "--end-of-options",
                &format!("{previous_target_oid}..{source_oid}"),
            ],
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Could not inspect commits to promote: {}",
                err.detail
            ))
        })?
        .trim()
        .parse()
        .unwrap_or(0);
    if ahead_count == 0 {
        return Err(refuse(format!(
            "Source branch \"{}\" has no commits ahead of \"{target_branch}\".",
            plan.source_branch
        )));
    }

    // Refuse if any linked worktree (other than workspace.root itself) has `target_branch`
    // checked out: updating refs/heads/<target_branch> via update-ref would otherwise move
    // that worktree's HEAD underneath its working tree.
    let worktrees =
        crate::worktree::list::list_worktrees(&git, "thread.promote", &plan.workspace_root)
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not inspect repository worktrees before promotion: {}",
                    err.detail
                ))
            })?;
    for wt in &worktrees {
        if wt.branch.as_deref() == Some(target_branch.as_str())
            && !crate::worktree::directory::same_real_path(&wt.path, &plan.workspace_root)
        {
            return Err(refuse(format!(
                "Target branch \"{target_branch}\" is checked out in another worktree ({}) and cannot be updated in place.",
                wt.path.display()
            )));
        }
    }

    let commit_msg = req
        .commit_message
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Promote thread {} ({})", id, plan.source_branch));

    let candidate_oid = match req.mode {
        PromoteMode::FastForward => {
            let ancestor = git
                .run(
                    "thread.promote",
                    &plan.workspace_root,
                    &[
                        "merge-base",
                        "--is-ancestor",
                        &previous_target_oid,
                        &source_oid,
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| {
                    refuse(format!(
                        "Fast-forward promote of \"{}\" into \"{target_branch}\" failed: {}",
                        plan.source_branch, err.detail
                    ))
                })?;
            if !ancestor.success() {
                return Err(refuse(format!(
                    "Fast-forward promote of \"{}\" into \"{target_branch}\" failed: target branch is not an ancestor of source branch.",
                    plan.source_branch
                )));
            }
            source_oid.clone()
        }
        PromoteMode::MergeNoFf | PromoteMode::Squash => {
            let scratch_parent = data_dir.join("scratch");
            std::fs::create_dir_all(&scratch_parent).map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("Could not prepare scratch directory for promotion: {err}"),
                )
            })?;
            let tmp_wt = scratch_parent.join(format!("promote-{}", uuid::Uuid::new_v4().simple()));
            let tmp_wt_str = tmp_wt.to_string_lossy().into_owned();

            git.run(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "worktree",
                    "add",
                    "--quiet",
                    "--detach",
                    &tmp_wt_str,
                    &previous_target_oid,
                ],
                GitOptions::default(),
            )
            .await
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!(
                        "Could not create temporary promotion worktree: {}",
                        err.detail
                    ),
                )
            })?;

            let merge_result: Result<String, Refusal> = async {
                match req.mode {
                    PromoteMode::MergeNoFf => {
                        git.run(
                            "thread.promote",
                            &tmp_wt,
                            &["merge", "--no-ff", "-m", &commit_msg, &source_oid],
                            GitOptions::default(),
                        )
                        .await
                        .map_err(|err| {
                            refuse(format!(
                                "Merge promote of \"{}\" into \"{target_branch}\" failed: {}",
                                plan.source_branch, err.detail
                            ))
                        })?;
                    }
                    PromoteMode::Squash => {
                        git.run(
                            "thread.promote",
                            &tmp_wt,
                            &["merge", "--squash", &source_oid],
                            GitOptions::default(),
                        )
                        .await
                        .map_err(|err| {
                            refuse(format!(
                                "Squash promote of \"{}\" into \"{target_branch}\" failed: {}",
                                plan.source_branch, err.detail
                            ))
                        })?;
                        git.run(
                            "thread.promote",
                            &tmp_wt,
                            &["commit", "-m", &commit_msg],
                            GitOptions::default(),
                        )
                        .await
                        .map_err(|err| {
                            refuse(format!(
                                "Squash commit for \"{}\" into \"{target_branch}\" failed: {}",
                                plan.source_branch, err.detail
                            ))
                        })?;
                    }
                    PromoteMode::FastForward => unreachable!(),
                }
                let oid = git
                    .stdout("thread.promote", &tmp_wt, &["rev-parse", "HEAD"])
                    .await
                    .map_err(|err| {
                        Refusal::new(
                            Reason::Internal,
                            format!("Could not read promoted commit OID: {}", err.detail),
                        )
                    })?
                    .trim()
                    .to_owned();
                Ok(oid)
            }
            .await;

            // Always remove temporary detached worktree on both success and failure.
            let _ = git
                .run(
                    "thread.promote",
                    &plan.workspace_root,
                    &["worktree", "remove", "--force", &tmp_wt_str],
                    GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await;
            if tmp_wt.exists() {
                let _ = std::fs::remove_dir_all(&tmp_wt);
            }
            let _ = git
                .run(
                    "thread.promote",
                    &plan.workspace_root,
                    &["worktree", "prune"],
                    GitOptions {
                        allow_non_zero_exit: true,
                        ..Default::default()
                    },
                )
                .await;

            merge_result?
        }
    };

    // Re-verify source thread did not start running before updating the target ref (TOCTOU guard).
    if is_running() {
        return Err(refuse(format!(
            "Thread {id} started running before promotion completed."
        )));
    }

    if updating_checked_out_root {
        if has_active_local_thread(&plan.workspace_root) {
            return Err(refuse(format!(
                "Another active local thread started in {} before promotion completed.",
                plan.workspace_root.display()
            )));
        }
        ensure_clean_checkout(&git, &plan.workspace_root, "Project root checkout").await?;
        let current_target_oid = git
            .stdout(
                "thread.promote",
                &plan.workspace_root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{target_ref}^{{commit}}"),
                ],
            )
            .await
            .map_err(|err| {
                refuse(format!(
                    "Could not re-verify target branch \"{target_branch}\": {}",
                    err.detail
                ))
            })?
            .trim()
            .to_owned();
        if current_target_oid != previous_target_oid {
            return Err(refuse(format!(
                "Target branch \"{target_branch}\" moved concurrently during promotion."
            )));
        }
        git.run(
            "thread.promote",
            &plan.workspace_root,
            &[
                "merge",
                "--ff-only",
                "--no-overwrite-ignore",
                "--quiet",
                &candidate_oid,
            ],
            GitOptions::default(),
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Could not fast-forward project root on \"{target_branch}\": {}",
                err.detail
            ))
        })?;
    } else {
        // Target branch is not checked out in workspace.root: update ref atomically via CAS
        // without touching workspace.root's checked-out branch or working tree.
        git.run(
            "thread.promote",
            &plan.workspace_root,
            &[
                "update-ref",
                &target_ref,
                &candidate_oid,
                &previous_target_oid,
            ],
            GitOptions::default(),
        )
        .await
        .map_err(|err| {
            refuse(format!(
                "Atomic ref update for \"{target_branch}\" failed: {}",
                err.detail
            ))
        })?;
    }

    Ok(PromoteOutcome {
        thread_id: id.clone(),
        source_branch: plan.source_branch,
        target_branch,
        previous_target_oid,
        promoted_oid: candidate_oid,
        mode: req.mode,
    })
}
