//! Project scripts behind the Vault fence. The files a script runs decide, whoever asked for it.

use std::ffi::OsStr;

use goat2_engine_api::vault_fence::{FenceRequest, FencedCommand};
use tokio::sync::Notify;

use super::super::script_lifecycle::PendingStart;
use super::*;

/// A tracked script that waits for the launcher. Its entry holds no child until the launcher answered, and no child
/// otherwise means that it ended.
#[derive(Default)]
pub(super) struct Launching {
    is_over: AtomicBool,
    stop: Notify,
}

impl Launching {
    pub(super) fn is_over(&self) -> bool {
        self.is_over.load(Ordering::SeqCst)
    }

    /// End the wait, and the launcher with it.
    pub(super) fn stop(&self) {
        self.stop.notify_one();
    }
}

/// What a tracked start behind the fence is made of.
pub(super) struct FencedScript<'a> {
    pub request: FenceRequest,
    pub since: ScriptEpochs,
    pub thread_id: ThreadId,
    pub worktree_path: String,
    pub script_id: String,
    pub shell: &'a Path,
    pub command: &'a str,
    pub project_root: &'a Path,
    pub data_dir: &'a Path,
    pub stop_on_settle: bool,
    pub file_script: Option<&'a crate::worktree::setup_script::ProjectScriptSpec>,
    pub vars: ZeroSecretVars,
    pub live_secrets: goat2_host_secrets::LiveSecrets,
}

fn stopped() -> std::io::Error {
    std::io::Error::other("its thread was stopped, deleted or settled while it was starting")
}

/// `shell` with `args` behind the fence, in `folder`.
pub(super) fn prepared<'v>(
    mut fenced: FencedCommand,
    args: &[&str],
    folder: &Path,
    vars: impl IntoIterator<Item = (&'v OsStr, &'v OsStr)>,
) -> FencedCommand {
    fenced = fenced.args(args);
    let command = fenced.as_std_mut();
    command.current_dir(folder).envs(vars);
    goat2_engine_api::node_inspector::remove_inspector_node_options(command, true);
    fenced
}

impl ProjectScripts {
    /// Registered under the lock when the launcher starts, so that a stop finds it, and confirmed outside of it. Then it
    /// asks again under the lock whether the thread still wants the script.
    pub(super) async fn spawn_behind_the_fence(
        &self,
        script: FencedScript<'_>,
    ) -> std::io::Result<TrackedScriptHandle> {
        let (since, stop_on_settle) = (script.since, script.stop_on_settle);
        let (thread_id, script_id) = (script.thread_id.clone(), script.script_id.clone());
        let folder = PathBuf::from(&script.worktree_path);
        let vars = (script.vars.vars.iter()).map(|(key, value)| (key.as_ref(), value.as_ref()));
        let fenced = prepared(
            FencedCommand::discarded(script.request, script.shell),
            &["-c", script.command],
            &folder,
            vars,
        );
        let child: super::super::script_lifecycle::ChildSlot = Arc::default();
        let (reaped, was_stopped) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        let launching = Arc::new(Launching::default());
        let launcher = {
            let mut guard = self
                .running_scripts
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !since.still_valid(self.script_epochs(&thread_id), stop_on_settle) {
                return Err(stopped());
            }
            let launcher = match script.file_script {
                Some(file_script) => crate::worktree::setup_script::with_repository_action_spawn(
                    script.data_dir,
                    script.project_root,
                    &folder,
                    file_script,
                    || fenced.spawn(),
                ),
                None => fenced.spawn(),
            }?;
            guard.retain(|entry| !entry.try_reap_if_exited());
            guard.push(TrackedScriptProcess {
                thread_id: script.thread_id,
                worktree_path: script.worktree_path,
                script_id: script.script_id,
                pgid: launcher.id(),
                stop_on_settle,
                child: child.clone(),
                reaped: reaped.clone(),
                stopped: was_stopped.clone(),
                launching: Some(launching.clone()),
                _sandbox_temp_dir: None,
                _live_secrets: script.live_secrets,
            });
            launcher
        };
        let pgid = launcher.id();
        // Dropped armed, it ends what runs and forgets the entry.
        let mut pending = PendingStart {
            registry: &self.running_scripts,
            entry_child: |entry: &TrackedScriptProcess| &entry.child,
            child: child.clone(),
            reaped: reaped.clone(),
            pgid,
            armed: true,
        };
        let running = tokio::select! {
            biased;
            () = launching.stop.notified() => Err(stopped()),
            running = launcher.confirm() => running,
        };
        let running = running.inspect_err(|error| {
            goat2_host_kit::fenced_start::log_refusal("project script", error);
            tracing::warn!(script = %script_id, %error, "project script did not start behind the Vault fence");
        })?;
        {
            let _guard = self
                .running_scripts
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *child.lock().unwrap_or_else(|p| p.into_inner()) = Some(running);
            launching.is_over.store(true, Ordering::SeqCst);
            pending.armed = was_stopped.load(Ordering::SeqCst)
                || !since.still_valid(self.script_epochs(&thread_id), stop_on_settle);
        }
        if pending.armed {
            return Err(stopped());
        }
        Ok(TrackedScriptHandle {
            pid: pgid,
            pgid,
            child,
            reaped,
        })
    }
}

#[cfg(test)]
#[path = "fenced_tests.rs"]
mod tests;
