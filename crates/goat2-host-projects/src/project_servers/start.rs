//! Starting a server, again or for the first time.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{ProjectId, ProjectServer, ProjectServerStatus, ThreadId};
use goat2_host_kit::fenced_files::VAULT_FENCE_REASON;
use goat2_host_store::project_servers::ProjectServerRow;
use goat2_host_terminal::service::ServerLaunch;
use goat2_secret_redaction::redact_text;

use super::{
    ProjectServerError, ProjectServers, Result, StartRequest, Started, locked, now_ms, policy,
    port, view,
};

const NAME_CHARS: usize = 60;

/// GOAT can only promise loopback where it can see the addresses a program listens on.
const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos"));

impl ProjectServers {
    /// Starts a server, or answers with the one that already runs this command in this folder.
    /// It goes on when the caller goes away, so that nothing is left half started.
    pub async fn start(self: &Arc<Self>, request: StartRequest) -> Result<Started> {
        let servers = self.clone();
        to_the_end(async move { servers.start_now(request).await }).await
    }

    async fn start_now(self: &Arc<Self>, request: StartRequest) -> Result<Started> {
        let command = request.command.trim().to_owned();
        policy::check_command(&command)?;
        let cwd = work_folder(&request.workspace, request.cwd.as_deref())?;
        self.check_can_start(&request.project_id, &cwd).await?;
        let key = policy::dedup_key(&cwd, &command);
        let started_id = {
            let _server = self.lock(&key).await;
            if let Some(row) = self.store.by_key(&key)? {
                if row.project_id != request.project_id {
                    return Err(ProjectServerError::new(
                        "other_project",
                        "Another project has a server with this command in this folder.",
                    ));
                }
                // It may have ended a moment ago.
                let row = self.settle(row).await?;
                if row.is_active() {
                    let row = self.touch(&row.server_id)?;
                    return Ok(Started {
                        server: view(&row),
                        deduplicated: true,
                    });
                }
                self.change(&row.server_id, |row| {
                    row.creator_thread = Some(request.thread_id.clone());
                })?;
                self.launch(&row).await?;
                row.server_id
            } else {
                let row = new_row(&request, key, command, &cwd);
                self.launch(&row).await?;
                row.server_id
            }
        };
        Ok(Started {
            server: self.wait_started(&started_id).await?,
            deduplicated: false,
        })
    }

    /// Ends the server if it runs and starts it at the same address.
    pub async fn restart(
        self: &Arc<Self>,
        server_id: &str,
        project: Option<&ProjectId>,
    ) -> Result<ProjectServer> {
        let row = self.row(server_id, project)?;
        let servers = self.clone();
        to_the_end(async move { servers.restart_now(&row).await }).await
    }

    async fn restart_now(self: &Arc<Self>, row: &ProjectServerRow) -> Result<ProjectServer> {
        let server_id = row.server_id.as_str();
        self.check_can_start(&row.project_id, Path::new(&row.cwd))
            .await?;
        {
            let _server = self.lock(&row.dedup_key).await;
            let row = self.stop_locked(server_id).await?;
            self.launch(&row).await?;
        }
        self.wait_started(server_id).await
    }

    async fn check_can_start(&self, project: &ProjectId, cwd: &Path) -> Result<()> {
        if !SUPPORTED {
            return Err(ProjectServerError::new(
                "not_supported",
                "Project servers are not available on this system yet.",
            ));
        }
        if (self.projects.as_ref()).is_none_or(|projects| projects.get(project, false).is_none()) {
            return Err(ProjectServerError::new(
                "project_not_found",
                "The project of this server does not exist.",
            ));
        }
        check_fence(cwd).await
    }

    /// Runs the command of a server that does not run. The caller holds the server's lock.
    async fn launch(self: &Arc<Self>, row: &ProjectServerRow) -> Result<()> {
        if self.store.get(&row.server_id)?.is_some() {
            // Of an earlier start whose outcome was not known.
            self.end_leftovers(&row.server_id).await?;
            // Not in admit, which nobody else can enter meanwhile.
            let until = tokio::time::Instant::now() + self.tuning.port_wait;
            while !is_free(row.assigned_port).await && tokio::time::Instant::now() < until {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        let is_new = self.admit(row).await?;
        // From here on the row counts as running. When this host ends now, the looks of the next one find out what became
        // of it.
        self.wake.notify_one();
        let row = self.row(&row.server_id, None)?;
        let opened = async {
            // It may have been turned on since the first check.
            check_fence(Path::new(&row.cwd)).await?;
            let launch = ServerLaunch {
                server_id: &row.server_id,
                project_id: row.project_id.as_str(),
                creator_thread: row.creator_thread.as_ref().map(ThreadId::as_str),
                cwd: &row.cwd,
                argv: vec!["/bin/sh".into(), "-c".into(), row.command.clone()],
                env: environment(row.assigned_port),
            };
            let terminal = self.terminals.server_open(launch).await?;
            self.change(&row.server_id, |row| row.terminal = Some(terminal.address))
        };
        locked(&self.watched).remove(&row.server_id);
        if let Err(error) = opened.await {
            self.give_up(&row.server_id, is_new).await;
            return Err(error);
        }
        self.look_at_first(row.server_id);
        Ok(())
    }

    /// A start that failed. The program may run all the same, when only the answer was lost, so it is ended first. If that
    /// is not possible now, the row still counts as running, and the looks try again. They also end one that comes late.
    async fn give_up(&self, server_id: &str, is_new: bool) {
        let until = tokio::time::Instant::now() + self.tuning.first_looks_for;
        *locked(&self.sweep_until) = Some(until);
        self.wake.notify_one();
        let cleared = async {
            self.end_leftovers(server_id).await?;
            if is_new {
                self.store.remove(server_id)?;
            } else {
                self.change(server_id, |row| {
                    row.status = ProjectServerStatus::Crashed;
                    row.exit_reason = Some("start_failed".to_owned());
                })?;
            }
            Ok::<_, ProjectServerError>(())
        };
        if let Err(error) = cleared.await {
            tracing::warn!(%error, server = %server_id, "a failed start of a project server could not be cleared yet");
        }
    }

    /// Checks the limits and takes a port. True when the server is new.
    async fn admit(&self, row: &ProjectServerRow) -> Result<bool> {
        let _admission = self.admission.lock().await;
        let limits = self.limits();
        let all = self.store.list(None)?;
        let active = || {
            all.iter()
                .filter(|other| other.is_active() && other.server_id != row.server_id)
        };
        if active()
            .filter(|other| other.project_id == row.project_id)
            .count()
            >= limits.per_project
        {
            return Err(ProjectServerError::new(
                "project_limit_reached",
                format!(
                    "This project already runs {} servers. Stop one first.",
                    limits.per_project
                ),
            ));
        }
        if active().count() >= limits.global {
            return Err(ProjectServerError::new(
                "global_limit_reached",
                format!(
                    "This machine already runs {} project servers. Stop one first.",
                    limits.global
                ),
            ));
        }
        let is_new = !all.iter().any(|other| other.server_id == row.server_id);
        if is_new {
            let taken: HashSet<u16> = all.iter().map(|other| other.assigned_port).collect();
            let key = row.dedup_key.clone();
            let find = move || {
                let mut ports = port::candidates(&key).filter(|port| !taken.contains(port));
                ports.find(|port| port::is_free(*port))
            };
            let free = tokio::task::spawn_blocking(find)
                .await
                .ok()
                .flatten()
                .ok_or_else(|| {
                    ProjectServerError::new("no_free_port", "No port is free for the server.")
                })?;
            self.store.insert(&ProjectServerRow {
                assigned_port: free,
                url: port::url(free),
                ..row.clone()
            })?;
        } else {
            if !is_free(row.assigned_port).await {
                return Err(ProjectServerError::new(
                    "port_occupied_by_foreign_process",
                    format!(
                        "Another program listens on port {} of this server. GOAT leaves it alone. Stop it, or remove this server and start it again for another port.",
                        row.assigned_port
                    ),
                ));
            }
            self.change(&row.server_id, |row| {
                row.status = ProjectServerStatus::Starting;
                row.url = port::url(row.assigned_port);
                row.terminal = None;
                row.exit_code = None;
                row.exit_signal = None;
                row.exit_reason = None;
                row.rss_bytes = None;
                row.last_log_tail = None;
                row.last_used_at_ms = now_ms();
            })?;
        }
        Ok(is_new)
    }

    /// The server once it listens or has ended, or as it is when that takes too long.
    async fn wait_started(&self, server_id: &str) -> Result<ProjectServer> {
        let mut changes = self.subscribe();
        let until = tokio::time::Instant::now() + self.tuning.start_wait;
        loop {
            changes.borrow_and_update();
            let row = self.row(server_id, None)?;
            if row.status != ProjectServerStatus::Starting {
                return Ok(view(&row));
            }
            let changed = tokio::time::timeout_at(until, changes.changed()).await;
            if !matches!(changed, Ok(Ok(()))) {
                return Ok(view(&self.row(server_id, None)?));
            }
        }
    }
}

async fn is_free(port: u16) -> bool {
    let is_free = tokio::task::spawn_blocking(move || port::is_free(port)).await;
    is_free.unwrap_or(false)
}

async fn to_the_end<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    let done = tokio::spawn(work).await;
    done.unwrap_or_else(|error| Err(ProjectServerError::new("internal", error.to_string())))
}

/// herdr-core starts every program without the Vault fence.
async fn check_fence(cwd: &Path) -> Result<()> {
    match goat2_host_kit::fenced_start::work_request(cwd).await {
        Ok(None) => Ok(()),
        Ok(Some(_)) | Err(_) => Err(ProjectServerError::new(
            VAULT_FENCE_REASON,
            "Project servers do not run while the Vault fence is on, because they would run without it. Use process.run.",
        )),
    }
}

fn new_row(request: &StartRequest, key: String, command: String, cwd: &Path) -> ProjectServerRow {
    let name = (request.name.as_deref().map(str::trim))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| command.lines().next().unwrap_or_default());
    let now = now_ms();
    ProjectServerRow {
        server_id: server_id(now),
        project_id: request.project_id.clone(),
        dedup_key: key,
        name: redact_text(name).chars().take(NAME_CHARS).collect(),
        command,
        cwd: cwd.display().to_string(),
        creator_thread: Some(request.thread_id.clone()),
        terminal: None,
        assigned_port: 0,
        url: String::new(),
        keep_running: false,
        status: ProjectServerStatus::Starting,
        exit_code: None,
        exit_signal: None,
        exit_reason: None,
        rss_bytes: None,
        last_used_at_ms: now,
        created_at_ms: now,
        last_log_tail: None,
    }
}

fn environment(port: u16) -> BTreeMap<String, String> {
    let port = port.to_string();
    [
        ("PORT", port.as_str()),
        ("GOAT_SERVER_PORT", port.as_str()),
        ("HOST", "127.0.0.1"),
        ("HOSTNAME", "127.0.0.1"),
        ("BIND_HOST", "127.0.0.1"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into()
}

/// The folder without links, in the workspace or below it.
fn work_folder(workspace: &Path, cwd: Option<&str>) -> Result<PathBuf> {
    let refused = |detail: &str| ProjectServerError::new("invalid_workspace_path", detail);
    let root = (workspace.canonicalize())
        .map_err(|_| refused("The work folder of this thread does not exist."))?;
    let folder = match cwd.map(str::trim).filter(|cwd| !cwd.is_empty()) {
        // An absolute path replaces the root.
        Some(cwd) => (root.join(cwd).canonicalize())
            .map_err(|_| refused("The folder for the server does not exist."))?,
        None => root.clone(),
    };
    if !folder.is_dir() || !folder.starts_with(&root) || folder.to_str().is_none() {
        return Err(refused(
            "The server must run in a folder of this thread's workspace.",
        ));
    }
    Ok(folder)
}

/// srv_ and a ULID: 48 bits of time and 80 random ones, in the 32 symbols of Crockford.
fn server_id(now_ms: i64) -> String {
    const SYMBOLS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let time = u128::from(now_ms.unsigned_abs() & 0xffff_ffff_ffff);
    let bits = (time << 80) | (rand::random::<u128>() >> 48);
    let symbols = (0..26)
        .rev()
        .map(|at| char::from(SYMBOLS[(bits >> (at * 5)) as usize & 31]));
    std::iter::once("srv_".to_owned())
        .chain(symbols.map(String::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_ulids_in_the_order_of_time() {
        let id = server_id(1_469_918_176_385);
        assert!(id.starts_with("srv_01ARYZ6S41"), "{id}");
        assert_eq!(id.len(), 30);
        assert_ne!(id, server_id(1_469_918_176_385));
        assert!(id < server_id(1_469_918_176_386));
    }

    #[test]
    fn a_server_runs_only_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let work = root.join("work");
        std::fs::create_dir_all(work.join("app")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        assert_eq!(work_folder(&work, None).unwrap(), work);
        assert_eq!(work_folder(&work, Some("app")).unwrap(), work.join("app"));
        for outside in ["..", "../other", "/", "missing"] {
            let refused = work_folder(&work, Some(outside)).unwrap_err();
            assert_eq!(refused.code, "invalid_workspace_path", "{outside}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("other"), work.join("link")).unwrap();
            assert!(work_folder(&work, Some("link")).is_err());
        }
    }
}
