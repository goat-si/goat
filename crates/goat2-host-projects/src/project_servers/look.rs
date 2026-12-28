//! The looks at running servers: whether they still run, where they listen, what they use and when they were used last.

use std::sync::Arc;

use goat2_contracts::ProjectServerStatus::{Crashed, Running, Starting, Stopped};
use goat2_host_kit::util::GatedInterval;
use goat2_host_store::project_servers::ProjectServerRow;
use goat2_host_terminal::service::{Programs, SeenProcess, ServerTerminal};

use super::{ProjectServerError, ProjectServers, Result, belongs, locked, now_ms, policy, port};

/// Looks in a row that could not tell where a server listens before it is ended.
const MAX_UNKNOWN: u8 = 3;
const MEMORY_STRIKES: u8 = 2;

impl ProjectServers {
    /// Starts the looks: every [super::Tuning::look] while a server runs, and when a terminal ends or a project goes. While
    /// no server runs nothing wakes up on its own.
    pub fn start_looks(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut finished = self.terminals.watch_finished();
        let mut connected = self.terminals.watch_connected();
        let mut projects = self.projects.as_ref().map(|projects| projects.subscribe());
        let mut interval = GatedInterval::new(self.tuning.look, self.wake.clone());
        let task = tokio::spawn(async move {
            let mut sampled = tokio::time::Instant::now();
            loop {
                let Some(servers) = weak.upgrade() else {
                    return;
                };
                let samples = sampled.elapsed() >= servers.tuning.memory_sample;
                if samples {
                    sampled = tokio::time::Instant::now();
                }
                if let Err(error) = servers.look(samples).await {
                    tracing::warn!(%error, "project servers could not be looked at");
                }
                // The wait must not keep the service alive.
                drop(servers);
                let has_work = || weak.upgrade().is_some_and(|servers| servers.has_work());
                let project_change = async {
                    let is_open = match &mut projects {
                        Some(projects) => projects.changed().await.is_ok(),
                        None => false,
                    };
                    if !is_open {
                        std::future::pending::<()>().await;
                    }
                };
                tokio::select! {
                    () = interval.tick(has_work) => {}
                    Ok(()) = finished.changed() => {}
                    Ok(()) = connected.changed() => {}
                    () = project_change => {}
                }
            }
        });
        if let Some(old) = locked(&self.task).replace(task) {
            old.abort();
        }
    }

    pub(super) fn has_work(&self) -> bool {
        let is_away_long = (*locked(&self.core_away))
            .is_some_and(|since| since.elapsed() >= self.tuning.away_looks_for);
        if locked(&self.sweep_until).is_some() && !is_away_long {
            return true;
        }
        (self.store.list(None)).is_ok_and(|rows| rows.iter().any(ProjectServerRow::is_active))
    }

    /// Looks often at one that just started, until it listens or ends.
    pub(super) fn look_at_first(self: &Arc<Self>, server_id: String) {
        let servers = Arc::downgrade(self);
        let (every, until) = (
            self.tuning.first_look,
            tokio::time::Instant::now() + self.tuning.first_looks_for,
        );
        tokio::spawn(async move {
            while tokio::time::Instant::now() < until {
                tokio::time::sleep(every).await;
                let Some(servers) = servers.upgrade() else {
                    return;
                };
                let Ok(Some(row)) = servers.store.get(&server_id) else {
                    return;
                };
                if row.status != Starting {
                    return;
                }
                if let Err(error) = servers
                    .look_at(std::slice::from_ref(&row), false, false)
                    .await
                {
                    tracing::warn!(%error, "a new project server could not be looked at");
                }
            }
        });
    }

    async fn look(self: &Arc<Self>, sample_memory: bool) -> Result<()> {
        if let Err(error) = self.sweep().await {
            tracing::warn!(%error, "forgotten project servers could not be ended yet");
        }
        let rows = self.store.list(None)?;
        if rows.is_empty() {
            return Ok(());
        }
        let is_gone = |row: &ProjectServerRow| {
            (self.projects.as_ref())
                .is_some_and(|projects| projects.get(&row.project_id, false).is_none())
        };
        let (gone, rows): (Vec<_>, Vec<_>) = rows.into_iter().partition(is_gone);
        for row in gone {
            // The project was deleted for good, and its servers go with it.
            if let Err(error) = self.remove(&row.server_id).await {
                tracing::warn!(%error, "a server of a deleted project could not be ended");
            }
        }
        let active: Vec<_> = rows
            .into_iter()
            .filter(ProjectServerRow::is_active)
            .collect();
        if active.is_empty() {
            return Ok(());
        }
        self.look_at(&active, true, sample_memory).await
    }

    /// Ends programs that no row counts as running: of a host that ended in the middle of a stop or a start, and of a start
    /// that was given up before herdr-core was done with it.
    pub(super) async fn sweep(&self) -> Result<()> {
        let Some(until) = *locked(&self.sweep_until) else {
            return Ok(());
        };
        // One that cannot be ended keeps nobody else's from being ended, and is tried again.
        let mut failed = Ok(());
        // Without the file there was never a server.
        if self.store.exists() {
            for row in self.store.list(None)? {
                failed = failed.and(self.end_if_inactive(&row.server_id).await);
            }
            let terminals = self.terminals.server_terminals().await?;
            {
                let mut away = locked(&self.core_away);
                *away = match terminals {
                    Some(_) => None,
                    None => away.or_else(|| Some(tokio::time::Instant::now())),
                };
            }
            // Its programs may run on without it.
            let Some(terminals) = terminals else {
                return failed;
            };
            for terminal in terminals {
                failed = failed.and(self.end_if_inactive(&terminal.server_id).await);
            }
        }
        failed?;
        let mut pending = locked(&self.sweep_until);
        if *pending == Some(until) && until <= tokio::time::Instant::now() {
            *pending = None;
        }
        Ok(())
    }

    async fn end_if_inactive(&self, server_id: &str) -> Result<()> {
        let is_active = || {
            Ok::<_, ProjectServerError>(
                self.store
                    .get(server_id)?
                    .is_some_and(|row| row.is_active()),
            )
        };
        if is_active()? {
            return Ok(());
        }
        let _server = match self.store.get(server_id)? {
            Some(row) => Some(self.lock(&row.dedup_key).await),
            None => None,
        };
        // It may have been started while this waited.
        if !is_active()? {
            self.end_leftovers(server_id).await?;
        }
        Ok(())
    }

    /// is_regular is false for the looks at a new server, which come too close together to count.
    pub(super) async fn look_at(
        self: &Arc<Self>,
        rows: &[ProjectServerRow],
        is_regular: bool,
        sample_memory: bool,
    ) -> Result<()> {
        let terminals = self.terminals.server_terminals().await?;
        let is_core_away = terminals.is_none();
        let mine: Vec<ServerTerminal> = (terminals.into_iter().flatten())
            .filter(|terminal| rows.iter().any(|row| row.server_id == terminal.server_id))
            .collect();
        let programs = self.terminals.server_programs(&mine).await;
        for row in rows {
            // Somebody starts or ends it right now, and knows more than this look.
            let Ok(_server) = self.key_lock(&row.dedup_key).try_lock_owned() else {
                continue;
            };
            let current = self.store.get(&row.server_id)?;
            let Some(current) =
                current.filter(|now| now.is_active() && now.terminal == row.terminal)
            else {
                continue;
            };
            let terminal = mine.iter().find(|terminal| belongs(terminal, &current));
            // Its start was given up while herdr-core worked on it. The terminal may still come.
            let age = now_ms().saturating_sub(current.last_used_at_ms);
            if terminal.is_none()
                && current.terminal.is_none()
                && u128::try_from(age)
                    .is_ok_and(|age| age < self.tuning.first_looks_for.as_millis())
            {
                continue;
            }
            let looked = match terminal {
                Some(terminal) if terminal.live => {
                    let programs = programs.get(&row.server_id);
                    self.look_at_live(&current, terminal, programs, is_regular, sample_memory)
                        .await
                }
                None if is_core_away && self.may_run(&current).await => Ok(()),
                terminal => self.record_end(&current, terminal).await.map(|_| ()),
            };
            // The others are looked at all the same.
            if let Err(error) = looked {
                tracing::warn!(%error, server = %row.server_id, "a project server could not be looked at");
            }
        }
        if sample_memory {
            self.check_total_memory().await?;
        }
        Ok(())
    }

    /// An active row whose program has ended gets its end. The caller holds the server's lock.
    pub(super) async fn settle(&self, row: ProjectServerRow) -> Result<ProjectServerRow> {
        if !row.is_active() {
            return Ok(row);
        }
        let terminals = self.terminals.server_terminals().await?;
        let is_core_away = terminals.is_none();
        let terminal = (terminals.into_iter().flatten()).find(|terminal| belongs(terminal, &row));
        match terminal {
            Some(terminal) if terminal.live => Ok(row),
            // It is only cut off from herdr-core, which finds its programs again when it is back.
            None if is_core_away && self.may_run(&row).await => Ok(row),
            terminal => self.record_end(&row, terminal.as_ref()).await,
        }
    }

    /// Without herdr-core: whether anything speaks for it that the server still runs. The marker alone is not enough, since
    /// macOS hides the environment of its own programs.
    async fn may_run(&self, row: &ProjectServerRow) -> bool {
        let is_seen = (locked(&self.watched).get(&row.server_id))
            .is_some_and(|watched| watched.seen.iter().any(SeenProcess::is_running));
        if is_seen || self.terminals.server_has_process(&row.server_id).await {
            return true;
        }
        let port = row.url.trim_end_matches('/').rsplit(':').next();
        let port = port
            .and_then(|port| port.parse().ok())
            .unwrap_or(row.assigned_port);
        let is_free = tokio::task::spawn_blocking(move || port::is_free(port)).await;
        !is_free.unwrap_or(false)
    }

    async fn record_end(
        &self,
        row: &ProjectServerRow,
        terminal: Option<&ServerTerminal>,
    ) -> Result<ProjectServerRow> {
        let ended = match terminal {
            Some(terminal) if terminal.exit_code == Some(0) => (Stopped, "exited"),
            Some(terminal) if terminal.signal.is_some() => (Crashed, "signaled"),
            Some(_) => (Crashed, "exited"),
            // The machine started again, or herdr-core forgot it.
            None => (Crashed, "terminal_lost"),
        };
        self.end(row, terminal, ended).await
    }

    async fn look_at_live(
        &self,
        row: &ProjectServerRow,
        terminal: &ServerTerminal,
        programs: Option<&Programs>,
        is_regular: bool,
        sample_memory: bool,
    ) -> Result<()> {
        let limits = self.limits();
        let listeners = programs.and_then(|programs| programs.listeners.as_ref());
        let rss = programs.map(|programs| programs.rss_bytes);
        let (unknown, strikes) = {
            let mut watched = locked(&self.watched);
            let watched = watched.entry(row.server_id.clone()).or_default();
            // One that leaves the terminal later is still known.
            watched.seen.retain(SeenProcess::is_running);
            watched
                .seen
                .extend(programs.iter().flat_map(|programs| &programs.processes));
            match listeners {
                Some(_) => watched.unknown_listeners = 0,
                None if is_regular => watched.unknown_listeners += 1,
                None => {}
            }
            if sample_memory {
                let is_over = rss.is_some_and(|rss| rss > limits.memory);
                watched.memory_strikes = if is_over {
                    watched.memory_strikes + 1
                } else {
                    0
                };
            }
            (watched.unknown_listeners, watched.memory_strikes)
        };
        let is_external = |address: &std::net::SocketAddr| !policy::is_loopback(address.ip());
        let idle = now_ms().saturating_sub(row.last_used_at_ms);
        let ended = if listeners.is_some_and(|all| all.iter().any(is_external)) {
            Some((Crashed, "loopback_violation"))
        } else if unknown >= MAX_UNKNOWN {
            Some((Crashed, "loopback_unverified"))
        } else if strikes >= MEMORY_STRIKES {
            Some((Crashed, "memory_limit_exceeded"))
        } else if !row.keep_running
            && u128::try_from(idle).is_ok_and(|idle| idle > limits.idle.as_millis())
        {
            Some((Stopped, "idle_timeout"))
        } else {
            None
        };
        if let Some(ended) = ended {
            tracing::info!(server = %row.server_id, reason = ended.1, "ending a project server");
            self.end(row, Some(terminal), ended).await?;
            return Ok(());
        }
        let address = port::best(listeners.map_or(&[], Vec::as_slice), row.assigned_port);
        let url = address.map_or_else(|| row.url.clone(), port::url_of);
        let status = if address.is_some() {
            Running
        } else {
            row.status
        };
        let is_new = status != row.status || url != row.url || row.terminal.is_none();
        if is_new || sample_memory {
            self.change(&row.server_id, |row| {
                row.status = status;
                row.url = url;
                row.terminal = Some(terminal.address.clone());
                row.rss_bytes = rss;
            })?;
        }
        Ok(())
    }

    /// All servers together over their limit twice in a row: the largest is ended.
    async fn check_total_memory(&self) -> Result<()> {
        const TOTAL: &str = "";
        let rows: Vec<_> = self
            .store
            .list(None)?
            .into_iter()
            .filter(ProjectServerRow::is_active)
            .collect();
        let used: u64 = rows.iter().filter_map(|row| row.rss_bytes).sum();
        let strikes = {
            let mut watched = locked(&self.watched);
            let all = watched.entry(TOTAL.to_owned()).or_default();
            let is_over = used > self.limits().memory_total;
            all.memory_strikes = if is_over { all.memory_strikes + 1 } else { 0 };
            all.memory_strikes
        };
        let largest = rows.into_iter().max_by_key(|row| row.rss_bytes);
        let Some(row) = largest.filter(|_| strikes >= MEMORY_STRIKES) else {
            return Ok(());
        };
        locked(&self.watched).remove(TOTAL);
        let _server = self.lock(&row.dedup_key).await;
        let Some(row) = self
            .store
            .get(&row.server_id)?
            .filter(ProjectServerRow::is_active)
        else {
            return Ok(());
        };
        let terminal = self.terminal_of(&row).await?;
        self.end(&row, terminal.as_ref(), (Crashed, "memory_limit_exceeded"))
            .await?;
        Ok(())
    }
}
