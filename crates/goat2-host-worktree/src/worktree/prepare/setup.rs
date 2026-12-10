//! Running the setup script during or after preparation.

use super::*;

/// Runs the worktree's setup script after checking the SHA-256 approval policy and wiring
/// `GOAT_SCRATCH` plus the shared `pnpm` store into its environment.
pub(super) async fn run_setup(
    worktree: &Path,
    req: &PrepareRequest,
    scratch: Option<&Path>,
    approval: &SetupScriptApproval,
    log: &Log,
    cancel: Cancel,
) -> Result<(), PreparationFailure> {
    run_setup_outcome(worktree, req, scratch, approval, log, cancel, false)
        .await
        .map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupOutcome {
    NoScript,
    Skipped,
    StartedInBackground {
        script_name: String,
    },
    Completed {
        script_name: String,
        exit_code: i32,
        output_tail: String,
    },
}

/// Run the normal approved setup policy after the caller has bound the checkout.
pub async fn run_deferred_setup(
    worktree: &Path,
    req: &PrepareRequest,
) -> Result<SetupOutcome, PreparationFailure> {
    let log = Log(Arc::new(Mutex::new(PreparationLog::new())));
    run_setup_outcome(
        worktree,
        req,
        None,
        &SetupScriptApproval::StrictFromDataDir,
        &log,
        None,
        true,
    )
    .await
}

pub(super) async fn run_setup_outcome(
    worktree: &Path,
    req: &PrepareRequest,
    scratch: Option<&Path>,
    approval: &SetupScriptApproval,
    log: &Log,
    cancel: Cancel,
    report_exit: bool,
) -> Result<SetupOutcome, PreparationFailure> {
    // Stopped before setup began: not a setup failure.
    if stop_requested(&cancel) {
        return Err(stopped(log, PreparationFailureReason::Add));
    }
    if req.extras.skip_setup {
        return Ok(SetupOutcome::NoScript);
    }
    let data_dir = req.default_dir.parent().unwrap_or(&req.default_dir);
    let (script, file_origin) = match select_project_setup(data_dir, &req.project_root, worktree) {
        Ok(Some(selected)) => selected,
        Ok(None) => return Ok(SetupOutcome::NoScript),
        Err(e) if crate::worktree::setup_script::repository_action_is_disabled(&e) => {
            return Ok(SetupOutcome::Skipped);
        }
        Err(e) => {
            return Err(fail(
                log,
                PreparationFailureReason::SetupScript,
                true,
                format!("Could not read repository action policy: {e}"),
            ));
        }
    };
    if report_exit && goat2_contracts::ProjectText::parse(&script.name).is_err() {
        return Err(fail(
            log,
            PreparationFailureReason::SetupScript,
            false,
            "Setup script has an invalid name.".into(),
        ));
    }
    let gate_err = |mut err| {
        // Script names are untrusted too: only a plain label reaches the error, log, or
        // persisted approval item.
        let safe_name = crate::worktree::redact::setup_name_preview(&script.name);
        match &mut err {
            crate::worktree::setup_script::ScriptDigestError::Unapproved {
                script_name, ..
            }
            | crate::worktree::setup_script::ScriptDigestError::DigestMismatch {
                script_name,
                ..
            } => {
                *script_name = safe_name.to_string();
            }
            _ => {}
        }
        let approval_digest = match &err {
            crate::worktree::setup_script::ScriptDigestError::Unapproved { digest, .. } => {
                Some(digest.clone())
            }
            crate::worktree::setup_script::ScriptDigestError::DigestMismatch { actual, .. } => {
                Some(actual.clone())
            }
            _ => None,
        };
        let mut failure = fail(
            log,
            PreparationFailureReason::SetupScript,
            approval_digest.is_some(),
            crate::worktree::redact::redact_preview(&format!(
                "Setup script refused by SHA-256 verification gate: {err}"
            )),
        );
        failure.setup_script_approval = approval_digest.map(|digest| {
            Box::new(goat2_contracts::SetupScriptApproval {
                name: safe_name.to_string(),
                command: crate::worktree::redact::setup_command_preview(&script.command)
                    .to_string(),
                digest,
            })
        });
        failure
    };
    let verified_digest = match approval {
        SetupScriptApproval::FromDataDir | SetupScriptApproval::FromDataDirOptIn => {
            let enforce = if matches!(approval, SetupScriptApproval::FromDataDirOptIn) {
                crate::worktree::setup_script::setup_script_digest_enforcement_env_opted_in()
            } else {
                setup_script_digest_enforcement_env_enabled()
            };
            if !enforce {
                None
            } else {
                let approved =
                    ApprovedScriptDigests::load_from_data_dir(data_dir).map_err(gate_err)?;
                Some(
                    verify_setup_script_digest_for_project(
                        &req.project_root,
                        worktree,
                        &script,
                        &approved,
                    )
                    .map_err(gate_err)?,
                )
            }
        }
        SetupScriptApproval::StrictFromDataDir => {
            let approved = ApprovedScriptDigests::load_from_data_dir(data_dir).map_err(gate_err)?;
            Some(
                verify_setup_script_digest_for_project(
                    &req.project_root,
                    worktree,
                    &script,
                    &approved,
                )
                .map_err(gate_err)?,
            )
        }
        SetupScriptApproval::Explicit(approved) => Some(
            verify_setup_script_digest_for_project(&req.project_root, worktree, &script, approved)
                .map_err(gate_err)?,
        ),
    };
    let resolved_scratch = match scratch {
        Some(existing) => Some(existing.to_path_buf()),
        None => resolve_worktree_scratch_dir(req.home.as_deref(), &req.default_dir, worktree).ok(),
    };
    // The setup script uses the checkout: a cleanup removing it holds it exclusively, so the
    // script never runs in a folder that is being moved.
    let hold = crate::worktree::lease::try_share(worktree).map_err(|reason| {
        fail(
            log,
            PreparationFailureReason::SetupScript,
            true,
            reason.to_string(),
        )
    })?;
    if let Some(digest) = verified_digest {
        log.note(&format!(
            "Running verified setup script \"{}\" (sha256:{}): {}",
            crate::worktree::redact::setup_name_preview(&script.name),
            &digest[..12],
            crate::worktree::redact::setup_command_preview(&script.command)
        ));
    } else {
        log.note(&format!(
            "Running setup script \"{}\": {}",
            crate::worktree::redact::setup_name_preview(&script.name),
            crate::worktree::redact::setup_command_preview(&script.command)
        ));
    }
    let lines = log.0.clone();
    let output = Arc::new(Mutex::new(PreparationLog::new()));
    let output_lines = output.clone();
    let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |l: &str| {
        crate::worktree::prep_log::append_shared(&lines, l);
        crate::worktree::prep_log::append_shared(&output_lines, l);
    });
    #[cfg(any(test, feature = "test-support"))]
    if let Some(contents) = test_hooks::REPLACE_SETUP_BEFORE_SPAWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&req.project_root)
    {
        std::fs::write(worktree.join("goat.json"), contents).map_err(|error| {
            fail(
                log,
                PreparationFailureReason::SetupScript,
                true,
                error.to_string(),
            )
        })?;
    }
    if script.is_async() {
        // Last point a stop prevents it: once handed off, an async script runs on its own.
        if stop_requested(&cancel) {
            return Err(stopped(log, PreparationFailureReason::SetupScript));
        }
        let script_name = script.name.clone();
        let (shell, script, root, wt, home, scratch_dir) = (
            req.shell.clone(),
            script.clone(),
            req.project_root.clone(),
            worktree.to_path_buf(),
            req.home.clone(),
            resolved_scratch,
        );
        let policy_dir = file_origin.then(|| data_dir.to_path_buf());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            // Held for as long as the script runs.
            let _hold = hold;
            let env_opts = SetupScriptEnvOptions {
                scratch_dir: scratch_dir.as_deref(),
                home: home.as_deref(),
            };
            match run_setup_script_guarded_with_started(
                &shell,
                &script,
                &root,
                &wt,
                &env_opts,
                on_line,
                SetupScriptGuardOptions {
                    cancel: None,
                    file_policy_data_dir: policy_dir.as_deref(),
                    started_tx: Some(started_tx),
                },
            )
            .await
            {
                Ok(done) if done.exit_code == Some(0) => {}
                Ok(done) => {
                    tracing::warn!(target: "goat2_host_worktree::worktree::prepare", worktree = %wt.display(), exit = ?done.exit_code, "async setup script failed")
                }
                Err(e) => {
                    tracing::warn!(target: "goat2_host_worktree::worktree::prepare", worktree = %wt.display(), error = %e, "async setup script did not start")
                }
            }
        });
        match tokio::time::timeout(std::time::Duration::from_secs(30), started_rx).await {
            Ok(Ok(Ok(()))) => return Ok(SetupOutcome::StartedInBackground { script_name }),
            Ok(Ok(Err(e)))
                if file_origin
                    && crate::worktree::setup_script::repository_action_is_disabled(&e) =>
            {
                return Ok(SetupOutcome::Skipped);
            }
            Ok(Ok(Err(e))) => {
                return Err(fail(
                    log,
                    PreparationFailureReason::SetupScript,
                    true,
                    format!("Setup script did not start: {e}"),
                ));
            }
            Ok(Err(_)) => {
                return Err(fail(
                    log,
                    PreparationFailureReason::SetupScript,
                    true,
                    "Setup script did not start".to_owned(),
                ));
            }
            Err(_) => {
                task.abort();
                return Err(fail(
                    log,
                    PreparationFailureReason::SetupScript,
                    true,
                    "Setup script start timed out".to_owned(),
                ));
            }
        }
    }
    let _hold = hold;
    let env_opts = SetupScriptEnvOptions {
        scratch_dir: resolved_scratch.as_deref(),
        home: req.home.as_deref(),
    };
    let stop = cancel.clone();
    match run_setup_script_guarded(
        &req.shell,
        &script,
        &req.project_root,
        worktree,
        &env_opts,
        on_line,
        SetupScriptGuardOptions {
            cancel,
            file_policy_data_dir: file_origin.then_some(data_dir),
            started_tx: None,
        },
    )
    .await
    {
        Ok(crate::worktree::setup_script::SetupCompletion {
            exit_code: Some(exit_code),
            ..
        }) if exit_code == 0 || report_exit => {
            log.note(&format!("Setup script exited with {}.", exit_code));
            let output_tail = crate::worktree::prep_log::render_shared(&output)
                .unwrap_or_default()
                .lines()
                .map(|l| clip(l, 300))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(SetupOutcome::Completed {
                script_name: script.name,
                exit_code,
                output_tail: clip(&output_tail, 6000),
            })
        }
        Ok(done) => {
            let code = done
                .exit_code
                .map_or_else(|| "no exit code".to_owned(), |c| c.to_string());
            Err(fail(
                log,
                PreparationFailureReason::SetupScript,
                true,
                format!("Setup script exited with {code}."),
            ))
        }
        Err(e)
            if file_origin && crate::worktree::setup_script::repository_action_is_disabled(&e) =>
        {
            Ok(SetupOutcome::Skipped)
        }
        Err(e) if e.kind() == std::io::ErrorKind::Interrupted && stop_requested(&stop) => {
            Err(stopped(log, PreparationFailureReason::SetupScript))
        }
        Err(e) => Err(fail(
            log,
            PreparationFailureReason::SetupScript,
            true,
            format!("Setup script did not start: {e}"),
        )),
    }
}
