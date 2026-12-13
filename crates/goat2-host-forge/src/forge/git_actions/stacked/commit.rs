//! Commit step of a stacked action: atomic private-index staging (`[P1 B3]`) and commit.

use super::*;

pub(super) async fn run_commit_step(
    ctx: &StackedContext<'_>,
    input: &StackedActionInput,
    parsed_commit_message: Option<(String, String)>,
    steps: &mut StackedSteps,
) -> Result<(), GitActionFailure> {
    let StackedContext { git, repo_root, .. } = *ctx;
    let current = match read_git_status(git, repo_root).await {
        Ok(s) => s,
        Err(err) => {
            return Err(steps.fail(err));
        }
    };
    if !current.has_working_tree_changes {
        steps.commit_step = GitCommitStep {
            status: GitCommitStepStatus::SkippedNoChanges,
            commit_sha: None,
            subject: None,
        };
        return Ok(());
    }

    let (subject, body) = match parsed_commit_message {
        Some(parsed) => parsed,
        None => {
            let raw = input.commit_message.as_deref().unwrap_or("");
            match parse_commit_message(raw) {
                Ok(p) => p,
                Err(err) => {
                    return Err(steps.fail(err));
                }
            }
        }
    };
    progress::emit(GitActionProgressEvent::PhaseStarted {
        phase: GitActionProgressPhase::Commit,
        label: "Committing...".to_owned(),
    });

    // Check unselected conflicts before acquiring the atomic index session (read-only).
    // v1 @ 064e2b2814d GitVcsDriverCore.ts:1893-1903: a conflicted path outside the selection
    // keeps the index as it is (reset would drop its conflict stages) and the commit takes
    // only the selected paths (`commit --only`, :2041-2056).
    let keep_unselected_conflicts = if let Some(paths) = &input.file_paths {
        match partial_commit::has_unselected_conflicts(git, repo_root, paths).await {
            Ok(keep) => keep,
            Err(err) => {
                return Err(steps.fail(err));
            }
        }
    } else {
        false
    };

    // `[P1 B3]` Hold `.git/index.lock` and perform ALL staging, staged-diff checks, and
    // commit against a private `GIT_INDEX_FILE` copy with split-index disabled. On any
    // locked-file or hook failure before HEAD advances, dropping `session` leaves `.git/index`
    // and all previously staged user hunks 100% atomically preserved (`mutated` stays false).
    let session = match partial_commit::AtomicIndexSession::prepare(git, repo_root).await {
        Ok(session) => session,
        Err(err) => {
            return Err(steps.fail(err));
        }
    };
    let candidate_paths: &[String] = input.file_paths.as_deref().unwrap_or(&[]);

    if let Some(paths) = &input.file_paths {
        if !keep_unselected_conflicts {
            let has_head = match git
                .run(
                    "git_actions.has_head",
                    repo_root,
                    &["rev-parse", "--verify", "--quiet", "HEAD"],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            {
                Ok(out) => out.success(),
                Err(err) => return Err(steps.fail(err)),
            };
            let reset_args = if has_head {
                session.with_config(&["reset", "--quiet", "HEAD", "--", "."])
            } else {
                session.with_config(&["read-tree", "--empty"])
            };
            if let Err(err) = git
                .run(
                    "git_actions.reset_index_for_selected",
                    repo_root,
                    &reset_args,
                    GitOptions {
                        env: session.env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(|err| session.map_error(err, paths))
            {
                return Err(steps.fail(err));
            }
        }
        if let Err(err) = stage_paths_in_session(git, repo_root, &session, paths).await {
            return Err(steps.fail(err));
        }
    } else {
        let add_args = session.with_config(&["add", "-A"]);
        if let Err(err) = git
            .run(
                "git_actions.stage_all",
                repo_root,
                &add_args,
                GitOptions {
                    env: session.env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(|err| session.map_error(err, candidate_paths))
        {
            return Err(steps.fail(err));
        }
    }

    let check_args = session.with_config(&["diff", "--cached", "--quiet"]);
    let staged = match git
        .run(
            "git_actions.check_staged",
            repo_root,
            &check_args,
            GitOptions {
                allow_non_zero_exit: true,
                env: session.env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| session.map_error(err, candidate_paths))
    {
        Ok(out) => out,
        Err(err) => {
            return Err(steps.fail(err));
        }
    };
    if staged.exit_code == Some(0) {
        steps.commit_step = GitCommitStep {
            status: GitCommitStepStatus::SkippedNoChanges,
            commit_sha: None,
            subject: None,
        };
        return Ok(());
    }

    // v1 GitVcsDriverCore.ts:2041-2056: `--only` with NUL-delimited literal pathspecs.
    let only_paths = input
        .file_paths
        .as_ref()
        .filter(|_| keep_unselected_conflicts)
        .map(|paths| paths.join("\0"));
    let mut commit_args = session.with_config(&[]);
    if only_paths.is_some() {
        commit_args.push("--literal-pathspecs");
    }
    commit_args.extend(["commit", "-m", subject.as_str()]);
    if !body.is_empty() {
        commit_args.push("-m");
        commit_args.push(body.as_str());
    }
    if only_paths.is_some() {
        commit_args.extend(["--only", "--pathspec-from-file=-", "--pathspec-file-nul"]);
    }
    if let Err(err) = trace2::run_git_with_hook_progress(
        git,
        "git_actions.commit",
        repo_root,
        &commit_args,
        GitOptions {
            env: session.env(),
            stdin: only_paths,
            timeout: Some(COMMIT_TIMEOUT),
            ..Default::default()
        },
        true,
    )
    .await
    .map_err(|err| session.map_error(err, candidate_paths))
    {
        return Err(steps.fail(err));
    }

    // HEAD has now advanced; publish the updated index immediately before reading HEAD so a
    // `rev-parse HEAD` error can never drop the session with an unpublished index.
    steps.mutated = true;
    let publish_res = session.publish().await;

    let rev_parse_res = git
        .stdout(
            "git_actions.rev_parse_head",
            repo_root,
            &["rev-parse", "HEAD"],
        )
        .await
        .map_err(map_git_error);

    let short_sha = match &rev_parse_res {
        Ok(sha) => {
            steps.commit_step = GitCommitStep {
                status: GitCommitStepStatus::Created,
                commit_sha: Some(sha.clone()),
                subject: Some(subject),
            };
            Some(sha.chars().take(12).collect::<String>())
        }
        Err(_) => None,
    };

    if let Err(err) = publish_res {
        let prefix = match short_sha {
            Some(short) => format!("Commit {short} was created"),
            None => "Commit was created".to_owned(),
        };
        let recovery = if keep_unselected_conflicts {
            "Check `git status` and resync only the committed paths with `git reset --mixed HEAD -- <committed paths>` (do not run a blanket `git reset --mixed HEAD`, which would clear unselected conflicts or staged changes)."
        } else {
            "Run `git reset --mixed HEAD` to resync the index without losing working-tree changes."
        };
        return Err(steps.fail(GitActionError::GitFailed(format!(
            "{prefix}, but publishing the updated Git index failed ({err}). {recovery}"
        ))));
    }

    if let Err(err) = rev_parse_res {
        return Err(steps.fail(err));
    }
    Ok(())
}

async fn stage_paths_in_session(
    git: &Git,
    repo_root: &Path,
    session: &partial_commit::AtomicIndexSession,
    paths: &[String],
) -> Result<(), GitActionError> {
    let args = session.with_config(&[
        "--literal-pathspecs",
        "add",
        "-A",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ]);
    git.run(
        "git_actions.stage_paths",
        repo_root,
        &args,
        GitOptions {
            env: session.env(),
            stdin: Some(paths.join("\0")),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(|err| session.map_error(err, paths))?;
    Ok(())
}
