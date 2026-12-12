//! Project lifecycle scripts (`runOnSettle` and `runAsCheck`, lane P5-P): the glue that takes the
//! running host. The script registry, the observed-checks ledger and the runner moved to
//! goat2-host-projects (Wave B, v1 sources listed there); `crate::projects::scripts::...` keeps resolving.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{RunId, SettledOverride, ThreadId};

use super::paths;
use crate::core::Host;
use crate::util::now_rfc3339;
use crate::worktree::setup_script::default_shell;
pub use goat2_host_projects::scripts::*;

impl Host {
    /// Starts a configured project script for `thread_id`, tracking its owned child handle in
    /// [`ProjectScripts`] so scripts with `stop_on_settle == Some(true)` are terminated and
    /// reaped cleanly when the thread settles.
    pub async fn run_project_script(
        &self,
        thread_id: &ThreadId,
        script_id: &str,
    ) -> Result<TrackedScriptHandle, crate::core::actor::Refusal> {
        use crate::api::Reason;
        use crate::core::actor::Refusal;

        // Before the checks below: a stop, delete or settle after them refuses the start.
        let since = self.inner.forge.project_scripts().script_epochs(thread_id);
        let card = self
            .inner
            .store
            .card(thread_id)
            .ok_or_else(|| Refusal::new(Reason::ThreadNotFound, "thread not found"))?;
        if card.archived_at.is_some() {
            return Err(Refusal::new(
                Reason::NotAllowed,
                format!("Thread {thread_id} is archived."),
            ));
        }
        let project_id = card.project_id.as_ref().ok_or_else(|| {
            Refusal::new(
                Reason::NotAllowed,
                format!("Thread {thread_id} does not belong to a project."),
            )
        })?;
        let projects = self.inner.forge.projects().as_ref().map_err(|err| {
            Refusal::new(
                Reason::NotAvailable,
                format!("Projects are unavailable: {err}"),
            )
        })?;
        let project = projects.get(project_id, false).ok_or_else(|| {
            Refusal::new(
                Reason::InvalidRequest,
                format!("Project {project_id} was not found."),
            )
        })?;
        let project_root = PathBuf::from(project.workspace_root.as_str());
        let cwd = card
            .workspace
            .as_ref()
            .and_then(|w| w.worktree_path.as_deref())
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| project.workspace_root.as_str().to_owned());
        // P15-PR5: the scripts of the task folder member the thread works in, with what it inherits.
        use crate::projects::task_folder::{effective_config, member_for_path, secret_env_for};
        // #5662: a folder whose member cannot be told runs nothing (its scripts and secrets would be a guess).
        let member = member_for_path(&project, Path::new(&cwd))
            .map_err(|err| Refusal::new(Reason::NotAvailable, err.to_string()))?;
        let config = effective_config(&project, member);
        let script =
            (config.scripts.iter().find(|s| s.id.as_str() == script_id)).ok_or_else(|| {
                Refusal::new(
                    Reason::InvalidRequest,
                    format!("Project {project_id} has no script \"{script_id}\"."),
                )
            })?;
        if !Path::new(&cwd).is_dir() {
            return Err(Refusal::new(
                Reason::NotAvailable,
                format!("Script working directory {cwd} does not exist."),
            ));
        }
        let secret_env = secret_env_for(&project, Path::new(&cwd), self.secret_reader().as_ref())
            .await
            .map_err(|err| Refusal::new(Reason::NotAvailable, err.to_string()))?;
        let shell = self
            .inner
            .opts
            .project_script_shell
            .clone()
            .unwrap_or_else(default_shell);

        self.inner
            .forge
            .project_scripts()
            .spawn_tracked_script_with_env(
                since,
                thread_id.clone(),
                cwd,
                script.id.as_str(),
                &shell,
                script.command.as_str(),
                &project_root,
                script.stop_on_settle.unwrap_or(false),
                secret_env,
            )
            .await
            .map_err(|err| {
                Refusal::new(
                    Reason::Internal,
                    format!("Could not start project script \"{script_id}\": {err}"),
                )
            })
    }
}

/// Spawn settlement lifecycle actions (`stop_on_settle` and `runOnSettle`) for a thread that just
/// settled (manual or automatic). Non-blocking: never holds up settlement or rolls it back.
pub(crate) fn on_thread_settled(host: &Host, thread_id: ThreadId) {
    let host_clone = host.clone();
    let handle = tokio::spawn(async move {
        run_settle_script_for_thread(&host_clone, &thread_id).await;
    });
    host.track(&handle);
}

pub(crate) async fn run_settle_script_for_thread(host: &Host, thread_id: &ThreadId) {
    let Some(settled) = host.inner.store.card(thread_id) else {
        return;
    };
    if settled.settled_override != Some(SettledOverride::Settled) {
        return;
    }
    let Some(worktree_path) = settled
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .filter(|p| !p.trim().is_empty())
        .map(str::to_owned)
    else {
        // Shared checkout skips settle actions.
        return;
    };
    let Some(project_id) = settled.project_id.clone() else {
        return;
    };
    let Ok(projects) = host.inner.forge.projects() else {
        return;
    };
    let Some(project) = projects.get(&project_id, false) else {
        return;
    };
    // P15-PR5: the scripts of the task folder member the worktree belongs to (the primary's).
    use crate::projects::task_folder::{effective_config, member_for_path, secret_env_for};
    let member = match member_for_path(&project, Path::new(&worktree_path)) {
        Ok(member) => member,
        Err(unresolved) => {
            tracing::warn!(thread = %thread_id, reason = %unresolved, "settle scripts skipped");
            return;
        }
    };
    let config = effective_config(&project, member);
    let stop_script_ids: HashSet<String> = stop_on_settle_scripts(&config.scripts)
        .into_iter()
        .map(|s| s.id.as_str().to_owned())
        .collect();
    let has_tracked_stop = host
        .inner
        .forge
        .project_scripts()
        .has_stop_on_settle_candidates(thread_id, &worktree_path, &stop_script_ids);
    let settle_script = settle_project_script(&config.scripts).cloned();
    if !has_tracked_stop && stop_script_ids.is_empty() && settle_script.is_none() {
        return;
    }

    let worktree_exists = Path::new(&worktree_path).exists();

    // Recheck after filesystem I/O: re-engaged threads must not be cleaned up.
    let Some(thread) = host.inner.store.card(thread_id) else {
        return;
    };
    if thread.settled_override != Some(SettledOverride::Settled) {
        return;
    }
    let Some(settled_at) = thread.settled_at.clone() else {
        return;
    };

    // Worktree sharing guard: do not stop shared scripts or run settle cleanup while another
    // unsettled thread shares this worktree (and subagents skip when any sharer exists).
    let sharers: Vec<_> = host
        .inner
        .store
        .cards()
        .into_iter()
        .filter(|other| {
            other.id != *thread_id
                && other
                    .workspace
                    .as_ref()
                    .and_then(|w| w.worktree_path.as_deref())
                    .is_some_and(|p| paths::same_folder(p, &worktree_path))
        })
        .collect();
    if thread.parent.is_some() && !sharers.is_empty() {
        return;
    }
    if sharers.iter().any(|other| {
        other.archived_at.is_none() && other.settled_override != Some(SettledOverride::Settled)
    }) {
        return;
    }

    // Per-settlement dedupe.
    if !host
        .inner
        .forge
        .project_scripts()
        .begin_settle_actions(thread_id, settled_at)
    {
        return;
    }

    // Stop any tracked running scripts configured with `stop_on_settle`.
    if has_tracked_stop || !stop_script_ids.is_empty() {
        let stopped = host
            .inner
            .forge
            .project_scripts()
            .stop_scripts_on_settle(thread_id, &worktree_path, &stop_script_ids)
            .await;
        if stopped > 0 {
            tracing::info!(
                thread = %thread_id,
                project = %project_id,
                stopped,
                "stopped running scripts on thread settlement"
            );
        }
    }

    let Some(script) = settle_script else {
        return;
    };
    if !worktree_exists {
        tracing::warn!(
            thread = %thread_id,
            project = %project_id,
            script_id = %script.id.as_str(),
            worktree_path = %worktree_path,
            "settle script skipped: the thread's worktree no longer exists"
        );
        return;
    }

    let shell = host
        .inner
        .opts
        .project_script_shell
        .clone()
        .unwrap_or_else(default_shell);
    let project_root = PathBuf::from(project.workspace_root.as_str());
    let wt_path = PathBuf::from(&worktree_path);
    let secret_env = match secret_env_for(&project, &wt_path, host.secret_reader().as_ref()).await {
        Ok(secret_env) => secret_env,
        Err(not_ready) => {
            tracing::warn!(thread = %thread_id, script_id = %script.id.as_str(), reason = %not_ready, "settle script skipped");
            return;
        }
    };
    match run_shell_script_with_env(
        &shell,
        script.command.as_str(),
        &project_root,
        Some(&wt_path),
        &wt_path,
        &host.inner.opts.data_dir,
        None,
        (None, false),
        secret_env,
    )
    .await
    {
        Ok(ScriptOutcome::Completed {
            exit_code: Some(0), ..
        }) => {}
        Ok(ScriptOutcome::Completed { exit_code, .. }) => {
            tracing::warn!(
                thread = %thread_id,
                project = %project_id,
                script_id = %script.id.as_str(),
                ?exit_code,
                "runOnSettle script exited with non-zero status"
            );
        }
        Ok(ScriptOutcome::TimedOut { .. }) => {}
        Err(err) => {
            tracing::warn!(
                thread = %thread_id,
                project = %project_id,
                script_id = %script.id.as_str(),
                %err,
                "cleaning up a settled thread failed"
            );
        }
    }
}

/// Spawn `runAsCheck` observation for a run that just completed (`RunOutcome::Completed`).
/// Non-blocking: never holds the run open, and a failing check is recorded as evidence only.
pub(crate) fn on_run_completed(host: &Host, thread_id: ThreadId, run_id: RunId) {
    host.inner
        .forge
        .project_scripts()
        .mark_in_flight(&thread_id, &run_id);
    let host_clone = host.clone();
    let handle = tokio::spawn(async move {
        struct InFlightGuard {
            scripts: Arc<ProjectScripts>,
            thread_id: ThreadId,
            run_id: RunId,
        }
        impl Drop for InFlightGuard {
            fn drop(&mut self) {
                self.scripts.clear_in_flight(&self.thread_id, &self.run_id);
            }
        }
        let _guard = InFlightGuard {
            scripts: host_clone.inner.forge.project_scripts().clone(),
            thread_id: thread_id.clone(),
            run_id: run_id.clone(),
        };
        observe_completed_run(&host_clone, &thread_id, &run_id).await;
    });
    host.track(&handle);
}

struct InterruptOnDrop {
    scripts: Arc<ProjectScripts>,
    thread_id: ThreadId,
    run_id: RunId,
    armed: bool,
}

impl InterruptOnDrop {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InterruptOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.scripts.finish(
                &self.thread_id,
                &self.run_id,
                ObservedCheckStatus::Interrupted,
                None,
                None,
                None,
            );
        }
    }
}

async fn observe_completed_run(host: &Host, thread_id: &ThreadId, run_id: &RunId) {
    let scripts = host.inner.forge.project_scripts().clone();
    let claim_not_run = || {
        scripts.claim(
            thread_id,
            run_id,
            ObservedCheck {
                status: ObservedCheckStatus::NotRun,
                skip_reason: None,
                command: String::new(),
                exit_code: None,
                duration_ms: None,
                at: now_rfc3339(),
                output_tail: None,
            },
        );
    };

    let Some(card) = host.inner.store.card(thread_id) else {
        claim_not_run();
        return;
    };
    let has_active_run = host
        .runtime_of(thread_id)
        .and_then(|rt| rt.active_run)
        .is_some();
    let latest_run_matches = host
        .inner
        .store
        .latest_run_started(thread_id)
        .ok()
        .flatten()
        .as_ref()
        == Some(run_id);
    if has_active_run || !latest_run_matches {
        claim_not_run();
        return;
    }

    let Some(project_id) = card.project_id.as_ref() else {
        claim_not_run();
        return;
    };
    let Ok(projects) = host.inner.forge.projects() else {
        claim_not_run();
        return;
    };
    let Some(project) = projects.get(project_id, false) else {
        claim_not_run();
        return;
    };
    let worktree_path = card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .filter(|p| !p.trim().is_empty())
        .map(str::to_owned);
    // P15-PR5: the check script of the task folder member the run worked in.
    use crate::projects::task_folder::{effective_config, member_for_path, secret_env_for};
    let run_dir = PathBuf::from(
        worktree_path
            .as_deref()
            .unwrap_or(project.workspace_root.as_str()),
    );
    let member = match member_for_path(&project, &run_dir) {
        Ok(member) => member,
        Err(unresolved) => {
            tracing::warn!(thread = %thread_id, reason = %unresolved, "observed check not run");
            claim_not_run();
            return;
        }
    };
    let config = effective_config(&project, member);
    let Some(script) = check_project_script(&config.scripts).cloned() else {
        claim_not_run();
        return;
    };

    let skip_reason = match worktree_path.as_deref() {
        None => {
            if script.check_in_shared_checkout == Some(true) {
                None
            } else {
                Some(ObservedCheckSkipReason::SharedCheckout)
            }
        }
        Some(wt) => {
            if Path::new(wt).exists() {
                None
            } else {
                Some(ObservedCheckSkipReason::WorktreeMissing)
            }
        }
    };
    if let Some(reason) = skip_reason {
        scripts.claim(
            thread_id,
            run_id,
            ObservedCheck {
                status: ObservedCheckStatus::Skipped,
                skip_reason: Some(reason),
                command: script.command.as_str().to_owned(),
                exit_code: None,
                duration_ms: None,
                at: now_rfc3339(),
                output_tail: None,
            },
        );
        return;
    }

    let claimed = scripts.claim(
        thread_id,
        run_id,
        ObservedCheck {
            status: ObservedCheckStatus::Running,
            skip_reason: None,
            command: script.command.as_str().to_owned(),
            exit_code: None,
            duration_ms: None,
            at: now_rfc3339(),
            output_tail: None,
        },
    );
    if !claimed {
        return;
    }

    let mut interrupt_guard = InterruptOnDrop {
        scripts: scripts.clone(),
        thread_id: thread_id.clone(),
        run_id: run_id.clone(),
        armed: true,
    };

    let tail = Arc::new(Mutex::new(Vec::<String>::new()));
    let tail_sink = tail.clone();
    let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |line: &str| {
        let mut guard = tail_sink.lock().unwrap_or_else(|p| p.into_inner());
        append_output_tail(&mut guard, line.to_owned());
    });

    let project_root = PathBuf::from(project.workspace_root.as_str());
    let env_worktree = worktree_path.as_deref().map(PathBuf::from);
    let cwd = env_worktree.clone().unwrap_or_else(|| project_root.clone());
    let shell = host
        .inner
        .opts
        .project_script_shell
        .clone()
        .unwrap_or_else(default_shell);
    let timeout = host.inner.opts.observed_check_timeout;
    let timeout_after_output = host.inner.opts.observed_check_timeout_after_output;

    // A secret this machine cannot read ends the check as interrupted (the reason is value-free).
    let outcome = match secret_env_for(&project, &cwd, host.secret_reader().as_ref()).await {
        Ok(secret_env) => {
            run_shell_script_with_env(
                &shell,
                script.command.as_str(),
                &project_root,
                env_worktree.as_deref(),
                &cwd,
                &host.inner.opts.data_dir,
                Some(on_line),
                (Some(timeout), timeout_after_output),
                secret_env,
            )
            .await
        }
        Err(not_ready) => Err(std::io::Error::other(not_ready.to_string())),
    };

    let output_tail = {
        let lines = tail.lock().unwrap_or_else(|p| p.into_inner());
        let joined = lines.join("\n");
        (!joined.is_empty()).then_some(joined)
    };

    interrupt_guard.disarm();
    match outcome {
        Ok(ScriptOutcome::Completed {
            exit_code,
            duration,
        }) => {
            scripts.finish(
                thread_id,
                run_id,
                ObservedCheckStatus::Completed,
                exit_code,
                Some(duration.as_millis() as u64),
                output_tail,
            );
        }
        Ok(ScriptOutcome::TimedOut { duration }) => {
            scripts.finish(
                thread_id,
                run_id,
                ObservedCheckStatus::TimedOut,
                None,
                Some(duration.as_millis() as u64),
                output_tail,
            );
        }
        Err(err) => {
            tracing::warn!(
                thread = %thread_id,
                run = %run_id,
                script_id = %script.id.as_str(),
                %err,
                "observed check failed to run"
            );
            scripts.finish(
                thread_id,
                run_id,
                ObservedCheckStatus::Interrupted,
                None,
                None,
                output_tail,
            );
        }
    }
}
