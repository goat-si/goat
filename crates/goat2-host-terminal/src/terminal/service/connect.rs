//! Finding, adopting and restarting the machine's herdr-core (hc) connection for the terminal service.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::super::client::{HcClient, HcError};
use super::super::paths;
use super::attach::watch_labels;
use super::hc_process::{
    COUNT_TIMEOUT, connect_after_start, keep_staged, run_core_command, running_terminals,
    stable_program, start_core, started_after,
};
use super::{
    HcDaemonDiagnostics, LABEL_DATA, TerminalError, TerminalInfo, TerminalService, check_address,
};

impl TerminalService {
    fn record_daemon_diagnostics(&self, client: &HcClient) {
        let status = client.version_status().clone();
        let snapshot = HcDaemonDiagnostics {
            expected_version: super::super::HC_PINNED_VERSION.to_owned(),
            running_version: client.server_version().map(str::to_owned),
            stale: status.is_stale(),
            warning: status.warning_message(),
            version_status: Some(status),
            connected: !client.is_closed(),
        };
        let mut state = self
            .daemon_diagnostics
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.snapshot = snapshot;
        state.client = Some(client.downgrade());
    }

    async fn connect_client(&self, spawn_if_missing: bool) -> Result<Option<HcClient>, HcError> {
        let mut connection = self.connection.lock().await;
        let mut restarted = None;
        if let Some(client) = connection.as_ref().filter(|c| !c.is_closed()) {
            // A connection a never-start caller made is checked by the first caller that may
            // start a core, once; a restart ends the connection, so it waits until only the cache
            // holds it.
            if !spawn_if_missing
                || !(self.adoption_pending.load(Ordering::SeqCst) || self.adoption_due())
                || client.handles() > 1
            {
                return Ok(Some(client.clone()));
            }
            self.adoption_pending.store(false, Ordering::SeqCst);
            let Some(cached) = connection.take() else {
                return Err(HcError::Closed);
            };
            match self.adopt_core(cached).await? {
                (client, false) => {
                    *connection = Some(client.clone());
                    return Ok(Some(client));
                }
                (client, true) => restarted = Some(client),
            }
        }
        let client = match restarted {
            // The core restarted onto this host's hc: a new connection, set up below.
            Some(client) => client,
            None => match self.connect_or_start(spawn_if_missing).await? {
                Some(client) => client,
                None => return Ok(None),
            },
        };
        self.install_connection(&mut connection, client)
            .await
            .map(Some)
    }

    /// A core [Self::adopt_core] kept while terminals ran in it is due for another look (#4766: a
    /// kept core was never looked at again for the host's lifetime).
    fn adoption_due(&self) -> bool {
        self.adoption_deferred
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some_and(|at| at.elapsed() >= self.adoption_recheck)
    }

    /// Sets a new core connection up (diagnostics, the label watcher) and caches it.
    async fn install_connection(
        &self,
        connection: &mut Option<HcClient>,
        client: HcClient,
    ) -> Result<HcClient, HcError> {
        self.record_daemon_diagnostics(&client);
        // Follow label changes before anything is attached on this connection.
        let reply = client
            .call(
                "events.subscribe",
                json!({"labels": {LABEL_DATA: &*self.owner.data_label}}),
            )
            .await?;
        let channel = reply
            .get("channel")
            .and_then(Value::as_u64)
            .and_then(|c| u32::try_from(c).ok())
            .ok_or_else(|| {
                HcError::Protocol(format!("events.subscribe without a channel: {reply}"))
            })?;
        tokio::spawn(watch_labels(
            client.open_stream(channel),
            channel,
            client.downgrade(),
            self.owner.clone(),
            Arc::downgrade(&self.registry),
            Arc::clone(&self.finished),
        ));
        *connection = Some(client.clone());
        self.connected.send_replace(());
        Ok(client)
    }

    /// A new connection to the core: the one that answers (checked by [Self::adopt_core] for a
    /// caller that may start a core), or, when none answers and `spawn_if_missing`, one started
    /// from this host's hc. Called under [Self::connection].
    async fn connect_or_start(&self, spawn_if_missing: bool) -> Result<Option<HcClient>, HcError> {
        match HcClient::connect(&self.config.socket).await {
            Ok((client, _)) if spawn_if_missing => {
                self.adoption_pending.store(false, Ordering::SeqCst);
                Ok(Some(self.adopt_core(client).await?.0))
            }
            // Only a caller that may start a core may restart one: the close and reap paths
            // (`try_existing_client`) run under short timeouts and must never start the core.
            // The next caller that may start one checks this connection.
            Ok((client, _)) => {
                self.adoption_pending.store(
                    !self.older_core_restart_tried.load(Ordering::SeqCst),
                    Ordering::SeqCst,
                );
                Ok(Some(client))
            }
            Err(HcError::Unavailable(first)) => {
                if !spawn_if_missing {
                    return Ok(None);
                }
                let Some(program) = &self.config.hc_program else {
                    return Err(HcError::Unavailable(format!(
                        "{first}; no hc program to start it"
                    )));
                };
                let staged = self.program_to_start(program).await;
                start_core(&staged.program, &self.config.socket).await?;
                self.adoption_pending.store(false, Ordering::SeqCst);
                let client = connect_after_start(&self.config.socket).await?;
                keep_staged(staged).await;
                Ok(Some(client))
            }
            Err(e) => Err(e),
        }
    }

    /// A core that answered on the socket, for a caller that may start a core. It moves to this
    /// host's `hc` with `hc server restart` (a new connection is returned, `true`: set it up
    /// again) when this host has not tried yet since it started, no terminal runs in it, and
    /// either it runs an older `hc` than this host's (an app update left the previous release's
    /// core running), or it started before this host, is not newer, and has no current holder
    /// (#4756: the next open must start a holder from the core's file, and after an update that
    /// file is another build, which the core refuses). Otherwise the same connection is returned
    /// (`false`); a core kept only because terminals ran in it is looked at again once none does
    /// ([Self::adoption_deferred], #4766); when the restart fails the core is kept (a new connection to it) and its
    /// version drift stays in [Self::daemon_diagnostics]. A count that fails or times out keeps the
    /// core and uses up the attempt, so a core that hangs on it is asked once per host start.
    ///
    /// `server restart` (hc 0.1.22, measured from a 0.1.21 core) keeps running programs in their
    /// holder and finished terminals in the core, so a terminal opened by another client between
    /// the count below and the restart keeps running; the count only narrows the restart to a
    /// core nobody is using. `server.stop` would end such a terminal, so it is never used.
    pub(super) async fn adopt_core(&self, client: HcClient) -> Result<(HcClient, bool), HcError> {
        // Looked at now; set again below when terminals still run.
        *self
            .adoption_deferred
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
        let status = client.version_status().clone();
        let Some(program) = self.config.hc_program.as_deref() else {
            return Ok((client, false));
        };
        if self.older_core_restart_tried.load(Ordering::SeqCst) {
            return Ok((client, false));
        }
        if !status.is_older() {
            if !status.is_not_newer() {
                return Ok((client, false));
            }
            match self.predates_host_without_holder(&client).await {
                Ok(true) => {}
                Ok(false) => return Ok((client, false)),
                Err(error) => {
                    self.older_core_restart_tried.store(true, Ordering::SeqCst);
                    tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "keeping herdr-core (hc): could not read its status");
                    return Ok((client, false));
                }
            }
        }
        let running = status.running_version().unwrap_or("unknown").to_owned();
        match running_terminals(&client).await {
            Ok(0) => {}
            Ok(running_terminals) => {
                tracing::info!(
                    target: "goat2_host_terminal::terminal::service",
                    running_version = %running,
                    expected_version = super::super::HC_PINNED_VERSION,
                    running_terminals,
                    "keeping herdr-core (hc) on its own hc while terminals run in it; checking again once none does"
                );
                *self
                    .adoption_deferred
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
                return Ok((client, false));
            }
            Err(error) => {
                self.older_core_restart_tried.store(true, Ordering::SeqCst);
                tracing::warn!(
                    target: "goat2_host_terminal::terminal::service",
                    running_version = %running,
                    %error,
                    "keeping herdr-core (hc) on its own hc: could not count its running terminals"
                );
                return Ok((client, false));
            }
        }
        self.older_core_restart_tried.store(true, Ordering::SeqCst);
        let staged = self.program_to_start(program).await;
        tracing::info!(
            target: "goat2_host_terminal::terminal::service",
            running_version = %running,
            expected_version = super::super::HC_PINNED_VERSION,
            program = %staged.program.display(),
            "restarting herdr-core (hc) on this host's hc: no terminal runs in it"
        );
        // The restart ends this connection; only this call holds it (a fresh connection, or the
        // cached one once nobody else held it).
        drop(client);
        let client = self.restart_core(staged).await?;
        if let Some(warning) = client.version_status().warning_message() {
            tracing::warn!(target: "goat2_host_terminal::terminal::service", %warning, "herdr-core (hc) is still not this host's version after one restart; keeping it");
        }
        Ok((client, true))
    }

    /// Whether the core started before this host and has no current holder (`server.status`
    /// `uptime_ms` and `holder`; either missing reads as no).
    async fn predates_host_without_holder(&self, client: &HcClient) -> Result<bool, HcError> {
        let status = client
            .call_within("server.status", json!({}), COUNT_TIMEOUT)
            .await?;
        let uptime = status.get("uptime_ms").and_then(Value::as_u64);
        let host_age = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(uptime.is_some_and(|uptime| uptime > host_age)
            && status.get("holder").is_some_and(Value::is_null))
    }

    /// `hc server restart` from `staged`, then a connection to the core that answers (one
    /// started from `staged` when the restart left none). When the restart failed, the file `staged`
    /// replaced is put back (#4766: the core that still runs starts its holders from that path, and
    /// would refuse every one of another build) unless the core that answers is known to have
    /// started after the attempt (`server.status` `uptime_ms`); a restart that worked keeps the new
    /// file.
    async fn restart_core(&self, staged: paths::StagedHc) -> Result<HcClient, HcError> {
        let program = staged.program.clone();
        let began = std::time::Instant::now();
        let restarted = run_core_command(&program, "restart", &self.config.socket).await;
        if let Err(error) = &restarted {
            tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "herdr-core (hc) restart failed; keeping the running core");
        }
        match connect_after_start(&self.config.socket).await {
            Ok(client) => {
                if restarted.is_err() && staged.replaced() && !started_after(&client, began).await {
                    match tokio::task::spawn_blocking(move || staged.restore()).await {
                        Ok(Ok(())) => tracing::info!(
                            target: "goat2_host_terminal::terminal::service",
                            program = %program.display(),
                            "put the running herdr-core (hc)'s own hc back after its restart failed"
                        ),
                        Ok(Err(error)) => {
                            tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "could not put the running herdr-core (hc)'s own hc back")
                        }
                        Err(error) => {
                            tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "could not put the running herdr-core (hc)'s own hc back")
                        }
                    }
                } else {
                    keep_staged(staged).await;
                }
                Ok(client)
            }
            // The restart stopped the core and did not bring one up: start it as for a stopped core.
            Err(HcError::Unavailable(error)) => {
                tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "no herdr-core (hc) answered after the restart; starting it");
                start_core(&program, &self.config.socket).await?;
                let client = connect_after_start(&self.config.socket).await?;
                keep_staged(staged).await;
                Ok(client)
            }
            Err(error) => Err(error),
        }
    }

    /// `terminal.run` on `used` was refused because the core has no holder of its own build
    /// (#4756, [is_holder_refusal](super::hc_process::is_holder_refusal)): the core restarts onto this host's `hc` (`hc server
    /// restart`, herdr-core's own hand-over: running programs stay in their holder) and the
    /// caller may run once more (`true`). Single flight under [Self::connection]: when the cached
    /// connection is no longer `used`, another caller already restarted or reconnected, and the
    /// caller only runs again on the new one. At most one restart per
    /// [Self::holder_restart_window]: inside it the refusal stands (`false`). The restart is
    /// done whatever version the core runs: it cannot open anything in this state (a newer
    /// channel's host moves it back by the older-core rule).
    pub(super) async fn recover_refused_holder(&self, used: &HcClient) -> Result<bool, HcError> {
        let mut connection = self.connection.lock().await;
        if connection
            .as_ref()
            .is_some_and(|cached| !cached.is_closed() && !cached.same_connection(used))
        {
            return Ok(true);
        }
        let Some(program) = self.config.hc_program.as_deref() else {
            return Ok(false);
        };
        let previous = {
            let mut last = self
                .holder_restart_at
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if last.is_some_and(|at| at.elapsed() < self.holder_restart_window) {
                return Ok(false);
            }
            last.replace(std::time::Instant::now())
        };
        // A caller dropped before the restart was done (its open was cancelled) leaves the window as
        // it was, so the next refused open restarts again instead of waiting out the window.
        struct Unfinished<'a>(
            &'a Mutex<Option<std::time::Instant>>,
            Option<std::time::Instant>,
            bool,
        );
        impl Drop for Unfinished<'_> {
            fn drop(&mut self) {
                if !self.2 {
                    *self.0.lock().unwrap_or_else(|p| p.into_inner()) = self.1;
                }
            }
        }
        let mut unfinished = Unfinished(&self.holder_restart_at, previous, false);
        connection.take();
        let staged = self.program_to_start(program).await;
        tracing::warn!(
            target: "goat2_host_terminal::terminal::service",
            program = %staged.program.display(),
            "herdr-core (hc) refused a holder of another build (its hc file was replaced); restarting it on this host's hc"
        );
        let client = self.restart_core(staged).await?;
        unfinished.2 = true;
        self.adoption_pending.store(false, Ordering::SeqCst);
        self.install_connection(&mut connection, client).await?;
        Ok(true)
    }

    /// The `hc` that starts or restarts a core: the data dir's copy when [Self::stable_hc]
    /// (refreshed now; the caller keeps or restores what it replaced, see [paths::StagedHc]), else
    /// `program`. A copy that cannot be made leaves `program`, as before.
    async fn program_to_start(&self, program: &Path) -> paths::StagedHc {
        if !self.stable_hc {
            return paths::StagedHc::as_is(program.to_path_buf());
        }
        stable_program(program, &self.config.data_dir).await
    }

    pub(super) async fn client(&self) -> Result<HcClient, HcError> {
        self.connect_client(true).await.and_then(|client| {
            client.ok_or_else(|| HcError::Unavailable("herdr-core is unavailable".into()))
        })
    }

    /// Reuses an existing live core connection or connects to an already-running herdr-core socket
    /// without ever spawning `hc server start`. Returns `Ok(None)` when no core is listening.
    pub(super) async fn try_existing_client(&self) -> Result<Option<HcClient>, HcError> {
        self.connect_client(false).await
    }

    pub(super) async fn owned_record(
        &self,
        client: &HcClient,
        address: &str,
    ) -> Result<TerminalInfo, TerminalError> {
        check_address(address)?;
        let record = client
            .call("terminal.get", json!({"terminal": address}))
            .await?;
        match self.owner.info(&record) {
            Some(info) if info.address == address => Ok(info),
            _ => Err(TerminalError::NotOwned(address.to_string())),
        }
    }
}
