//! `FleetBackend` for the live backend: discovery, probes and applies.

use super::*;

mod apply;
mod probe;
mod sync;

#[cfg(test)]
pub(crate) use apply::remote_update_prepare_config;
#[cfg(test)]
pub(super) use probe::resolve_local_desktop_snapshot;

#[async_trait]
impl FleetBackend for LiveFleetBackend {
    async fn ssh_route_configured(&self, host: &str) -> bool {
        if !is_valid_ssh_host_alias(host) {
            return false;
        }
        if crate::ssh::pin::secure_all_in(None).is_err() {
            return false;
        }
        let Ok(ssh) = crate::ssh::host_key::openssh_program("ssh") else {
            return false;
        };
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut cmd = Command::new(ssh);
        cmd.no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.env("SSH_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .args(["-G", "--", host])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            goat2_host_kit::fenced_start::output_behind_fence(&mut cmd),
        )
        .await;
        matches!(
            output,
            Ok(Ok(out)) if out.status.success() && ssh_has_route(host, &String::from_utf8_lossy(&out.stdout))
        )
    }

    fn close_installs(&self) -> bool {
        let running = self
            .running_updates
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if running.is_empty() {
            self.installs_closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        running.is_empty()
    }

    async fn discover_targets(&self, hosts_filter: Option<&[String]>) -> Vec<FleetTarget> {
        self.discover_targets_impl(hosts_filter).await
    }

    async fn probe_server(&self, target: &FleetTarget) -> Result<Vec<ServerProbeSnapshot>, String> {
        self.probe_server_impl(target).await
    }

    async fn probe_runtimes(
        &self,
        target: &FleetTarget,
    ) -> Result<Vec<RuntimeProbeSnapshot>, String> {
        self.probe_runtimes_impl(target).await
    }

    async fn apply_server_update(
        &self,
        target: &FleetTarget,
        entry: &FleetServerUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.apply_server_update_impl(target, entry).await
    }

    async fn apply_runtime_update(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> Result<ApplyStepOutcome, String> {
        self.apply_runtime_update_impl(target, entry).await
    }

    async fn sync_opencodex(
        &self,
        target: &FleetTarget,
        role: OpenCodexRole,
    ) -> Result<u32, String> {
        self.sync_opencodex_impl(target, role).await
    }

    async fn latest_server_release(&self) -> Option<String> {
        self.fetch_latest_server_version().await
    }

    fn forget_failed_feeds(&self) {
        LiveFleetBackend::forget_failed_feeds(self);
    }

    async fn start_staged_server_update(&self, interrupt_running: bool) -> Result<(), String> {
        self.start_own_server_update(interrupt_running).await
    }

    async fn local_updates_settled(&self) {
        let step = Duration::from_secs(1);
        let started = tokio::time::Instant::now();
        loop {
            let installing = self
                .running_updates
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .any(|(target, _)| target == "local");
            // While this machine's server updater may still stop this server: until it ended or its
            // fence was revoked, bounded by its deadline and grace (service::updater_fence).
            let server = crate::service::auto_update::server_stop_possible();
            let waited = started.elapsed();
            if !installing && !server {
                return;
            }
            // An installer is never killed (run_update_child); one that hangs this long would otherwise keep
            // this machine from starting any run until GOAT restarts.
            if installing && waited >= INSTALLER_HOLD_MAX {
                tracing::warn!(
                    "an update command still runs after {} min; new runs are admitted again",
                    INSTALLER_HOLD_MAX.as_secs() / 60
                );
                return;
            }
            tokio::time::sleep(step).await;
        }
    }

    async fn local_home_links(&self) -> crate::service::opencodex_home_links::HomeLinksRead {
        self.local_home_links_read().await
    }

    async fn local_home_link_revoke(&self, link_id: &str) -> bool {
        self.local_home_link_revoke_run(link_id).await
    }

    async fn home_link_status(&self, home: &FleetTarget) -> Result<String, String> {
        self.home_link_status_impl(home).await
    }

    async fn start_bound_child_sync(
        &self,
        link_id: &str,
    ) -> Result<
        tokio::sync::oneshot::Receiver<Result<BoundSyncEnd, String>>,
        OpenCodexChildSyncOutcome,
    > {
        self.start_bound_child_sync_impl(link_id).await
    }
}

#[cfg(test)]
mod budget_tests {
    #[test]
    fn a_remote_update_fits_inside_the_apply_timeout() {
        let cfg = super::remote_update_prepare_config();
        let apply = super::super::FleetUpdaterConfig::default().apply_timeout;
        let worst = cfg.worst_case_release_upgrade();
        assert!(worst < apply, "{worst:?} >= {apply:?}");
    }
}
