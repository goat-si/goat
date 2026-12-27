//! The local servers of projects: development servers and the like that an agent starts and that go on after its turn, its
//! thread and this host end.
//!
//! herdr-core keeps the programs. This service keeps the list ([ProjectServerStore]), gives each server its port, allows
//! loopback addresses only, and ends what is idle, too large or breaks a rule. A server belongs to a project. Nothing here
//! signals a process that is not the server's own.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_contracts::{ProjectId, ProjectServer, ProjectServerStatus, ThreadId};
use goat2_host_kit::settings::SettingsStore;
use goat2_host_store::project_servers::{
    LOG_TAIL_BYTES, ProjectServerRow, ProjectServerStore, ProjectServerStoreError,
};
use goat2_host_terminal::service::{SeenProcess, ServerTerminal};
use goat2_host_terminal::{TerminalError, TerminalService};
use goat2_secret_redaction::redact_text;

use crate::projects::Projects;

mod command;
mod look;
mod policy;
mod port;
mod start;

pub use policy::check_command;

/// All project servers together may use this much memory.
const MEMORY_TOTAL_BYTES: u64 = 6144 << 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ProjectServerError {
    /// The reason on the wire.
    pub code: &'static str,
    pub message: String,
}

impl ProjectServerError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { code, message }
    }

    pub fn not_found() -> Self {
        Self::new("not_found", "This project has no such server.")
    }
}

impl From<ProjectServerStoreError> for ProjectServerError {
    fn from(error: ProjectServerStoreError) -> Self {
        Self::new("unavailable", error.to_string())
    }
}

impl From<TerminalError> for ProjectServerError {
    fn from(error: TerminalError) -> Self {
        let code = match error {
            TerminalError::Cwd(_) => "invalid_workspace_path",
            _ => "unavailable",
        };
        Self::new(code, redact_text(&error.to_string()))
    }
}

type Result<T, E = ProjectServerError> = std::result::Result<T, E>;

/// What a person allows, from the host settings.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub idle: Duration,
    pub per_project: usize,
    pub global: usize,
    pub memory: u64,
    pub memory_total: u64,
}

#[derive(Debug, Clone)]
pub struct Tuning {
    /// Between two looks at running servers. There are none while no server runs.
    pub look: Duration,
    /// Between two looks at one that just started.
    pub first_look: Duration,
    pub first_looks_for: Duration,
    /// How long the timer goes on when only forgotten programs are looked for and herdr-core is away. It covers a restart.
    pub away_looks_for: Duration,
    /// How long a start waits for the server to listen before it answers.
    pub start_wait: Duration,
    /// How long a server that starts again waits for its port. macOS no longer lists a program that ends while its sockets are
    /// still being closed.
    pub port_wait: Duration,
    /// Between two samples of the memory. Two in a row over the limit end a server.
    pub memory_sample: Duration,
    /// Instead of the settings (tests).
    pub limits: Option<Limits>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            look: Duration::from_secs(10),
            first_look: Duration::from_millis(250),
            first_looks_for: Duration::from_secs(30),
            away_looks_for: Duration::from_secs(300),
            start_wait: Duration::from_secs(10),
            port_wait: Duration::from_secs(2),
            memory_sample: Duration::from_secs(30),
            limits: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StartRequest {
    pub project_id: ProjectId,
    pub thread_id: ThreadId,
    /// The work folder of the thread. The server runs in it or below it.
    pub workspace: PathBuf,
    /// Relative to the workspace, or absolute.
    pub cwd: Option<String>,
    pub command: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Started {
    pub server: ProjectServer,
    /// It was running already.
    pub deduplicated: bool,
}

#[derive(Debug, Default)]
pub struct StoppedAll {
    pub stopped: Vec<ProjectServer>,
    pub skipped_keep_running: Vec<String>,
}

/// What the looks at a running server remember.
#[derive(Debug, Default)]
struct Watched {
    seen: HashSet<SeenProcess>,
    memory_strikes: u8,
    unknown_listeners: u8,
}

pub struct ProjectServers {
    store: ProjectServerStore,
    terminals: Arc<TerminalService>,
    settings: Arc<SettingsStore>,
    /// None when projects.json could not be read. Then no server starts, and none is taken for one of a deleted project.
    projects: Option<Arc<Projects>>,
    tuning: Tuning,
    /// Held while the limits are checked and a port is given out, until the row that takes both is stored.
    admission: tokio::sync::Mutex<()>,
    /// One lock per server, by the key of its folder and command. Everything that starts or ends it holds it.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    watched: Mutex<HashMap<String, Watched>>,
    /// While set, programs that no row counts as running are looked for, until it worked after this time.
    sweep_until: Mutex<Option<tokio::time::Instant>>,
    /// Since when the sweeps find no herdr-core. After [Tuning::away_looks_for] the next one waits for a new connection
    /// without a timer.
    core_away: Mutex<Option<tokio::time::Instant>>,
    /// A server started: the looks begin.
    wake: Arc<tokio::sync::Notify>,
    changes: tokio::sync::watch::Sender<u64>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn view(row: &ProjectServerRow) -> ProjectServer {
    row.view(redact_text)
}

/// Redacted first and cut then, so that no half of a secret is left at the start.
fn log_tail(raw: &str) -> String {
    let text = redact_text(raw);
    let mut start = text.len().saturating_sub(LOG_TAIL_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

impl ProjectServers {
    pub fn new(
        data_dir: &std::path::Path,
        terminals: &Arc<TerminalService>,
        settings: &Arc<SettingsStore>,
        projects: &Result<Arc<Projects>, String>,
    ) -> Arc<Self> {
        Self::with_tuning(
            data_dir,
            terminals.clone(),
            settings.clone(),
            projects.as_ref().ok().cloned(),
            Tuning::default(),
        )
    }

    pub fn with_tuning(
        data_dir: &std::path::Path,
        terminals: Arc<TerminalService>,
        settings: Arc<SettingsStore>,
        projects: Option<Arc<Projects>>,
        tuning: Tuning,
    ) -> Arc<Self> {
        Arc::new(Self {
            store: ProjectServerStore::new(data_dir),
            terminals,
            settings,
            projects,
            tuning,
            admission: tokio::sync::Mutex::default(),
            locks: Mutex::default(),
            watched: Mutex::default(),
            // The host before this one may have ended in the middle of a stop or a start.
            sweep_until: Mutex::new(Some(tokio::time::Instant::now())),
            core_away: Mutex::default(),
            wake: Arc::default(),
            changes: tokio::sync::watch::channel(0).0,
            task: Mutex::default(),
        })
    }

    fn limits(&self) -> Limits {
        if let Some(limits) = self.tuning.limits {
            return limits;
        }
        let settings = self.settings.get();
        let memory = u64::from(settings.project_server_memory_cap_mib) << 20;
        Limits {
            idle: Duration::from_secs(u64::from(settings.project_server_idle_minutes) * 60),
            per_project: settings.project_server_max_per_project as usize,
            global: settings.project_server_max_global as usize,
            memory,
            memory_total: MEMORY_TOTAL_BYTES,
        }
    }

    async fn lock(&self, dedup_key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        self.key_lock(dedup_key).lock_owned().await
    }

    fn key_lock(&self, dedup_key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = locked(&self.locks);
        // Those that nobody holds or waits for are made again when they are needed.
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        locks.entry(dedup_key.to_owned()).or_default().clone()
    }

    fn change(
        &self,
        server_id: &str,
        change: impl FnOnce(&mut ProjectServerRow),
    ) -> Result<ProjectServerRow> {
        let row = self.store.update(server_id, change)?;
        self.changes.send_modify(|count| *count += 1);
        row.ok_or_else(ProjectServerError::not_found)
    }

    /// A server of project, or of any project for a person.
    fn row(&self, server_id: &str, project: Option<&ProjectId>) -> Result<ProjectServerRow> {
        self.store
            .get(server_id)?
            .filter(|row| project.is_none_or(|project| *project == row.project_id))
            .ok_or_else(ProjectServerError::not_found)
    }

    /// Changes after every change of a server.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Looking at the list does not count as use.
    pub fn list(&self, project: Option<&ProjectId>) -> Result<Vec<ProjectServer>> {
        Ok(self.store.list(project)?.iter().map(view).collect())
    }

    /// The address of a running server.
    pub fn open(&self, server_id: &str, project: Option<&ProjectId>) -> Result<ProjectServer> {
        if !self.row(server_id, project)?.is_active() {
            return Err(ProjectServerError::new(
                "not_running",
                "The server does not run. Restart it, or read its logs.",
            ));
        }
        self.touch(server_id).map(|row| view(&row))
    }

    fn touch(&self, server_id: &str) -> Result<ProjectServerRow> {
        self.change(server_id, |row| row.last_used_at_ms = now_ms())
    }

    /// The end of the output, redacted: of the running program, or what was kept of the last one.
    pub async fn logs(
        &self,
        server_id: &str,
        project: Option<&ProjectId>,
    ) -> Result<(ProjectServer, String)> {
        self.row(server_id, project)?;
        let row = self.touch(server_id)?;
        let logs = match &row.terminal {
            Some(address) if row.is_active() => {
                let read = self.terminals.server_tail(address, 2 * LOG_TAIL_BYTES);
                log_tail(&read.await?)
            }
            _ => row.last_log_tail.clone().unwrap_or_default(),
        };
        Ok((view(&row), logs))
    }

    /// A person's choice. No agent tool leads here.
    pub async fn set_keep_running(&self, server_id: &str, keep: bool) -> Result<ProjectServer> {
        // Not while it is being ended: whoever ends it has decided by the old value.
        let row = self.row(server_id, None)?;
        let _server = self.lock(&row.dedup_key).await;
        // The idle time starts again when it is let go.
        let row = self.change(server_id, |row| {
            row.keep_running = keep;
            row.last_used_at_ms = now_ms();
        })?;
        Ok(view(&row))
    }

    pub async fn stop(
        &self,
        server_id: &str,
        project: Option<&ProjectId>,
    ) -> Result<ProjectServer> {
        let row = self.row(server_id, project)?;
        let _server = self.lock(&row.dedup_key).await;
        self.stop_locked(server_id).await.map(|row| view(&row))
    }

    /// The caller holds the server's lock.
    async fn stop_locked(&self, server_id: &str) -> Result<ProjectServerRow> {
        let row = self.row(server_id, None)?;
        if !row.is_active() {
            return Ok(row);
        }
        let terminal = self.terminal_of(&row).await?;
        let ended = (ProjectServerStatus::Stopped, "stopped");
        self.end(&row, terminal.as_ref(), ended).await
    }

    /// Stops the server and forgets it.
    pub async fn remove(&self, server_id: &str) -> Result<()> {
        let row = self.row(server_id, None)?;
        let _server = self.lock(&row.dedup_key).await;
        self.stop_locked(server_id).await?;
        // Afterwards nothing tells whose it is.
        self.end_leftovers(server_id).await?;
        self.store.remove(server_id)?;
        self.changes.send_modify(|count| *count += 1);
        Ok(())
    }

    /// Stops the servers of one project, or of all. An agent leaves alone what a person keeps running.
    pub async fn stop_all(
        self: &Arc<Self>,
        project: Option<&ProjectId>,
        keep_running_too: bool,
    ) -> Result<StoppedAll> {
        let mut all = StoppedAll::default();
        let mut stops = tokio::task::JoinSet::new();
        for row in self.store.list(project)? {
            if !row.is_active() {
                continue;
            }
            if row.keep_running && !keep_running_too {
                all.skipped_keep_running.push(row.server_id);
                continue;
            }
            let servers = self.clone();
            stops.spawn(async move {
                let _server = servers.lock(&row.dedup_key).await;
                // A person may have decided to keep it while this waited.
                if servers.row(&row.server_id, None)?.keep_running && !keep_running_too {
                    return Ok(Err(row.server_id));
                }
                servers.stop_locked(&row.server_id).await.map(Ok)
            });
        }
        let mut failed = None;
        while let Some(stopped) = stops.join_next().await {
            match stopped {
                Ok(Ok(Ok(row))) => all.stopped.push(view(&row)),
                Ok(Ok(Err(kept))) => all.skipped_keep_running.push(kept),
                Ok(Err(error)) => failed = Some(error),
                Err(error) => {
                    failed = Some(ProjectServerError::new("internal", error.to_string()));
                }
            }
        }
        failed.map_or(Ok(all), Err)
    }

    /// Ends what runs for a server that is not counted as running. The caller holds the server's lock.
    async fn end_leftovers(&self, server_id: &str) -> Result<()> {
        let terminals = self.terminals.server_terminals().await?.unwrap_or_default();
        let none = HashSet::new();
        for terminal in terminals
            .iter()
            .filter(|terminal| terminal.server_id == server_id)
        {
            self.terminals
                .server_end(server_id, Some(terminal), &none, 0)
                .await?;
        }
        self.terminals.server_end(server_id, None, &none, 0).await?;
        Ok(())
    }

    async fn terminal_of(&self, row: &ProjectServerRow) -> Result<Option<ServerTerminal>> {
        let terminals = self.terminals.server_terminals().await?.unwrap_or_default();
        Ok(terminals
            .into_iter()
            .find(|terminal| belongs(terminal, row)))
    }

    /// Ends the server's processes and keeps the end of its output. The caller holds the server's lock. After an error the
    /// server still counts as running, so that the next look tries again.
    async fn end(
        &self,
        row: &ProjectServerRow,
        terminal: Option<&ServerTerminal>,
        (status, reason): (ProjectServerStatus, &'static str),
    ) -> Result<ProjectServerRow> {
        let seen = locked(&self.watched)
            .get(&row.server_id)
            .map(|watched| watched.seen.clone())
            .unwrap_or_default();
        let end = self
            .terminals
            .server_end(&row.server_id, terminal, &seen, 2 * LOG_TAIL_BYTES)
            .await?;
        locked(&self.watched).remove(&row.server_id);
        self.change(&row.server_id, |row| {
            row.status = status;
            row.terminal = None;
            row.exit_code = end.exit_code;
            row.exit_signal = end.signal;
            row.exit_reason = Some(reason.to_owned());
            row.rss_bytes = None;
            row.last_log_tail = end.tail.as_deref().map(log_tail);
        })
    }

    /// The looks at the servers end with the host. The servers go on.
    pub fn shutdown(&self) {
        if let Some(task) = locked(&self.task).take() {
            task.abort();
        }
    }
}

/// The terminal a row names. A row without one was stored by a host that ended during the start.
fn belongs(terminal: &ServerTerminal, row: &ProjectServerRow) -> bool {
    terminal.server_id == row.server_id
        && row
            .terminal
            .as_ref()
            .is_none_or(|address| *address == terminal.address)
}

impl Drop for ProjectServers {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(test, unix))]
mod tests;
