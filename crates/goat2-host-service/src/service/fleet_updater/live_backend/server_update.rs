//! Local server staging (`--stage-only`), detached updater handoff (`--go-file`), and restart
//! fence enforcement.

use super::super::*;

/// How long after an apply started this machine's own server updater (its last step) the updater is
/// let go (`update --go-file`): the apply's answer is handed to its writer as the apply returns, and
/// the writers bound a stalled write (a `/mesh/rpc` answer gets 10 s), so the restart never begins
/// while that answer may still be going out.
pub(in crate::service::fleet_updater) const REPLY_HANDOFF: Duration = Duration::from_secs(15);

/// The longest an update command GOAT stopped waiting for keeps this machine's admission closed
/// ([FleetBackend::local_updates_settled]).
pub(in crate::service::fleet_updater) const INSTALLER_HOLD_MAX: Duration =
    Duration::from_secs(2 * 60 * 60);

impl LiveFleetBackend {
    /// Stages GOAT 2 server release `version` from `base_url` for this machine with this host's own
    /// binary (`update --stage-only`: download, signature and checksum checks, unpack and publish,
    /// leaving launchers and the running server alone) and keeps it for
    /// [FleetBackend::start_staged_server_update].
    ///
    /// Running `update --yes` here instead would restart the service from a child of this host: the
    /// restart ends that child with the host (systemd's cgroup, launchd's process group, the Windows
    /// scheduled task's job) before it switches launchers, this host never answers the apply, and on
    /// Windows a bare `goat2-host` is often not on PATH at all.
    pub(in crate::service::fleet_updater) async fn stage_own_server(
        &self,
        base_url: &str,
        version: &str,
        timeout: Duration,
    ) -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("cannot find this host's own binary: {e}"))?;
        let mut args: Vec<std::ffi::OsString> = [
            "update",
            "--stage-only",
            "--base-url",
            base_url,
            "--version",
            version,
        ]
        .into_iter()
        .map(Into::into)
        .collect();
        if let Some(dir) = &self.data_dir {
            args.push("--data-dir".into());
            args.push(dir.clone().into_os_string());
        }
        let (ok, _stdout, stderr) = self
            .run_local_command(exe.as_os_str(), &args, timeout)
            .await?;
        if !ok {
            return Err(format!(
                "local server update failed: {}",
                failure_detail(&stderr)
            ));
        }
        *self.staged_server.lock().unwrap_or_else(|p| p.into_inner()) = Some(version.to_owned());
        Ok(())
    }

    /// Starts the detached updater for the release [Self::stage_own_server] staged: `update --yes
    /// --restart-unmanaged` from this host's own binary, the same replacement automatic updates use
    /// ([crate::service::auto_update::start_detached_server_update_from]: its own systemd unit or
    /// process group, or on Windows a process outside the scheduled task's job), so it outlives the
    /// restart it causes. It switches, stops or restarts nothing until `<data dir>/server-update.go`
    /// exists (`--go-file`); this host writes it [REPLY_HANDOFF] after this call returned, which is
    /// the apply's last step, so the apply's answer has been handed to its writer and that writer's own
    /// bound has passed. Until the updater's end is confirmed this machine starts no other server
    /// updater and no other update (the claim automatic updates share,
    /// [crate::service::auto_update::server_updater_running]); an end that cannot be confirmed keeps
    /// it so until this host restarts. Its output goes to `<data dir>/server-update.log`.
    pub(in crate::service::fleet_updater) async fn start_own_server_update(
        &self,
        interrupt_running: bool,
    ) -> Result<(), String> {
        let Some(version) = self
            .staged_server
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        else {
            return Ok(());
        };
        let data_dir = self
            .data_dir
            .clone()
            .ok_or("this host's data directory is unknown")?;
        let exe = std::env::current_exe()
            .map_err(|e| format!("cannot find this host's own binary: {e}"))?;
        let base_url = self.release_base_url.clone();
        let deadline = crate::service::auto_update::UPDATER_DEADLINE;
        let not_after_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .saturating_add(u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX));
        let go = data_dir.join("server-update.go");
        // A go left by an earlier start must not release this one.
        match std::fs::remove_file(&go) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot clear {}: {e}", go.display())),
        }
        let go_arg = go.clone();
        // It may wait for systemd-run to confirm its unit (up to 15 s): off the async workers.
        // The release --stage-only kept beside its signed checksums is verified again offline; it is
        // not downloaded a second time (#4768). Without it, the release source is read again.
        let kept = crate::update::default_prefix()
            .ok()
            .and_then(|prefix| crate::update::activation::kept_release(&prefix, &version));
        tokio::task::spawn_blocking(move || {
            use crate::service::auto_update::UpdateSource;
            let source = match (&kept, &base_url) {
                (Some(archive), _) => Some(UpdateSource::Archive(archive)),
                (None, Some(base)) => Some(UpdateSource::BaseUrl(base)),
                (None, None) => None,
            };
            crate::service::auto_update::start_detached_server_update_with(
                &exe,
                &data_dir,
                &version,
                source,
                &data_dir.join("server-update.log"),
                not_after_ms,
                Some(crate::service::auto_update::DialogRelease {
                    go_file: Some(&go_arg),
                    interrupt_running,
                }),
            )
        })
        .await
        .map_err(|e| format!("the server updater could not start: {e}"))??;
        // The claim the updater holds is released by its own watcher; nothing here waits for its end.
        tokio::spawn(async move {
            tokio::time::sleep(REPLY_HANDOFF).await;
            if let Err(e) = std::fs::write(&go, b"go\n") {
                // The updater goes on by itself after its own bound (update::GO_FILE_MAX_WAIT).
                tracing::warn!(error = %e, "could not release the server updater");
            }
        });
        Ok(())
    }

    /// Refuses an update while this machine's own server updater may still restart it.
    pub(in crate::service::fleet_updater) fn refuse_while_restarting(&self) -> Result<(), String> {
        if self.updater_fence && crate::service::auto_update::server_updater_running() {
            return Err(
                "a GOAT 2 server update is still running on this machine and will restart it; check again once it is back"
                    .to_owned(),
            );
        }
        Ok(())
    }
}
