//! The local servers of projects: `<dataDir>/project-servers.sqlite` (WAL). A row outlives the server's process, the thread
//! that started it and the host, so that a crash stays visible until a person or an agent removes it.
//!
//! The command is kept as it was given, because a restart needs it. The file is readable by its owner only. Everything that
//! leaves this store for a client goes through [ProjectServerRow::view], which redacts it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use goat2_contracts::{ProjectId, ProjectServer, ProjectServerRef, ProjectServerStatus, ThreadId};
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};

pub const PROJECT_SERVERS_FILE: &str = "project-servers.sqlite";
/// How much of the end of a server's output is kept.
pub const LOG_TAIL_BYTES: usize = 64 * 1024;
/// The write-ahead log is cut back to this after a checkpoint.
const WAL_LIMIT_BYTES: i64 = 4 * 1024 * 1024;
const SCHEMA_VERSION: i64 = 1;
const SCHEMA: &str = "
CREATE TABLE project_servers (
    server_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL,
    dedup_key TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    command TEXT NOT NULL,
    cwd TEXT NOT NULL,
    creator_thread TEXT,
    terminal TEXT,
    assigned_port INTEGER NOT NULL UNIQUE,
    url TEXT NOT NULL,
    keep_running INTEGER NOT NULL,
    status TEXT NOT NULL,
    exit_code INTEGER,
    exit_signal INTEGER,
    exit_reason TEXT,
    rss_bytes INTEGER,
    last_used_at_ms INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    last_log_tail TEXT
);
CREATE INDEX idx_project_servers_project ON project_servers(project_id, created_at_ms);
";
const COLUMNS: &str = "server_id, project_id, dedup_key, name, command, cwd, creator_thread, terminal, assigned_port, url, \
    keep_running, status, exit_code, exit_signal, exit_reason, rss_bytes, last_used_at_ms, created_at_ms, last_log_tail";

#[derive(Debug, thiserror::Error)]
pub enum ProjectServerStoreError {
    #[error("the project server database could not be used: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the project server database could not be opened: {0}")]
    Io(#[from] std::io::Error),
    #[error("the project server database was written by a newer GOAT")]
    Newer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectServerRow {
    pub server_id: String,
    pub project_id: ProjectId,
    /// The hash of folder and command.
    pub dedup_key: String,
    pub name: String,
    pub command: String,
    pub cwd: String,
    pub creator_thread: Option<ThreadId>,
    /// The terminal it runs in, while it has one.
    pub terminal: Option<String>,
    pub assigned_port: u16,
    pub url: String,
    pub keep_running: bool,
    pub status: ProjectServerStatus,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub exit_reason: Option<String>,
    pub rss_bytes: Option<u64>,
    pub last_used_at_ms: i64,
    pub created_at_ms: i64,
    /// Redacted before it gets here.
    pub last_log_tail: Option<String>,
}

impl ProjectServerRow {
    pub fn is_active(&self) -> bool {
        matches!(
            self.status,
            ProjectServerStatus::Starting | ProjectServerStatus::Running
        )
    }

    /// What clients and agents see. redact is the secret redaction of the host.
    pub fn view(&self, redact: impl Fn(&str) -> String) -> ProjectServer {
        ProjectServer {
            server: ProjectServerRef {
                server_id: self.server_id.clone(),
                project_id: self.project_id.clone(),
                name: self.name.clone(),
                url: self.url.clone(),
                status: self.status,
            },
            command: redact(&self.command),
            cwd: self.cwd.clone(),
            port: self.assigned_port,
            keep_running: self.keep_running,
            last_used_at_ms: self.last_used_at_ms,
            creator_thread_id: self.creator_thread.clone(),
            exit_code: self.exit_code,
            exit_signal: self.exit_signal,
            exit_reason: self.exit_reason.clone(),
            rss_bytes: self.rss_bytes,
        }
    }
}

const fn status_text(status: ProjectServerStatus) -> &'static str {
    match status {
        ProjectServerStatus::Starting => "starting",
        ProjectServerStatus::Running => "running",
        ProjectServerStatus::Stopped => "stopped",
        ProjectServerStatus::Crashed => "crashed",
    }
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<ProjectServerRow> {
    let status: String = row.get(11)?;
    Ok(ProjectServerRow {
        server_id: row.get(0)?,
        project_id: ProjectId::new(row.get::<_, String>(1)?),
        dedup_key: row.get(2)?,
        name: row.get(3)?,
        command: row.get(4)?,
        cwd: row.get(5)?,
        creator_thread: row.get::<_, Option<String>>(6)?.map(ThreadId::new),
        terminal: row.get(7)?,
        assigned_port: row.get(8)?,
        url: row.get(9)?,
        keep_running: row.get(10)?,
        status: match status.as_str() {
            "starting" => ProjectServerStatus::Starting,
            "running" => ProjectServerStatus::Running,
            "stopped" => ProjectServerStatus::Stopped,
            _ => ProjectServerStatus::Crashed,
        },
        exit_code: row.get(12)?,
        exit_signal: row.get(13)?,
        exit_reason: row.get(14)?,
        rss_bytes: (row.get::<_, Option<i64>>(15)?).and_then(|bytes| u64::try_from(bytes).ok()),
        last_used_at_ms: row.get(16)?,
        created_at_ms: row.get(17)?,
        last_log_tail: row.get(18)?,
    })
}

/// The servers of one data folder. The database is made with the first server.
#[derive(Debug)]
pub struct ProjectServerStore {
    path: PathBuf,
    connection: Mutex<Option<Connection>>,
}

impl ProjectServerStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(PROJECT_SERVERS_FILE),
            connection: Mutex::new(None),
        }
    }

    /// None when there is no database yet and create is false.
    fn with<T>(
        &self,
        create: bool,
        run: impl FnOnce(&mut Connection) -> Result<T, ProjectServerStoreError>,
    ) -> Result<Option<T>, ProjectServerStoreError> {
        let mut slot = self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            if !create && !self.path.exists() {
                return Ok(None);
            }
            *slot = Some(open(&self.path)?);
        }
        slot.as_mut().map(run).transpose()
    }

    /// There was a server at some time.
    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// Oldest first.
    pub fn list(
        &self,
        project: Option<&ProjectId>,
    ) -> Result<Vec<ProjectServerRow>, ProjectServerStoreError> {
        let rows = self.with(false, |connection| {
            let mut statement = connection.prepare_cached(&format!(
                "SELECT {COLUMNS} FROM project_servers WHERE ?1 IS NULL OR project_id = ?1 \
                 ORDER BY created_at_ms, server_id"
            ))?;
            let rows = statement.query_map([project.map(ProjectId::as_str)], read_row)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        Ok(rows.unwrap_or_default())
    }

    pub fn get(
        &self,
        server_id: &str,
    ) -> Result<Option<ProjectServerRow>, ProjectServerStoreError> {
        self.one("server_id", server_id)
    }

    pub fn by_key(
        &self,
        dedup_key: &str,
    ) -> Result<Option<ProjectServerRow>, ProjectServerStoreError> {
        self.one("dedup_key", dedup_key)
    }

    fn one(
        &self,
        column: &'static str,
        value: &str,
    ) -> Result<Option<ProjectServerRow>, ProjectServerStoreError> {
        let row = self.with(false, |connection| find(connection, column, value))?;
        Ok(row.flatten())
    }

    /// Adds a server. A second one with the same key or port is refused.
    pub fn insert(&self, row: &ProjectServerRow) -> Result<(), ProjectServerStoreError> {
        self.with(true, |connection| write(connection, row))?;
        Ok(())
    }

    /// Changes a row in one step, so that a change from elsewhere is never written over. None when it is gone.
    pub fn update(
        &self,
        server_id: &str,
        change: impl FnOnce(&mut ProjectServerRow),
    ) -> Result<Option<ProjectServerRow>, ProjectServerStoreError> {
        let row = self.with(false, |connection| {
            let transaction = connection.transaction()?;
            let Some(mut row) = find(&transaction, "server_id", server_id)? else {
                return Ok(None);
            };
            change(&mut row);
            // Not a REPLACE, which would quietly delete another server with the same port.
            transaction.execute(
                "DELETE FROM project_servers WHERE server_id = ?1",
                [server_id],
            )?;
            write(&transaction, &row)?;
            transaction.commit()?;
            Ok(Some(row))
        })?;
        Ok(row.flatten())
    }

    pub fn remove(&self, server_id: &str) -> Result<bool, ProjectServerStoreError> {
        let removed = self.with(false, |connection| {
            Ok(connection.execute(
                "DELETE FROM project_servers WHERE server_id = ?1",
                [server_id],
            )?)
        })?;
        Ok(removed.is_some_and(|count| count > 0))
    }
}

fn find(
    connection: &Connection,
    column: &'static str,
    value: &str,
) -> Result<Option<ProjectServerRow>, ProjectServerStoreError> {
    let mut statement = connection.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM project_servers WHERE {column} = ?1"
    ))?;
    Ok(statement.query_row([value], read_row).optional()?)
}

fn write(connection: &Connection, row: &ProjectServerRow) -> Result<(), ProjectServerStoreError> {
    let mut statement = connection.prepare_cached(&format!(
        "INSERT INTO project_servers ({COLUMNS}) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)"
    ))?;
    statement.execute(params![
        row.server_id,
        row.project_id.as_str(),
        row.dedup_key,
        row.name,
        row.command,
        row.cwd,
        row.creator_thread.as_ref().map(ThreadId::as_str),
        row.terminal,
        row.assigned_port,
        row.url,
        row.keep_running,
        status_text(row.status),
        row.exit_code,
        row.exit_signal,
        row.exit_reason,
        row.rss_bytes.and_then(|bytes| i64::try_from(bytes).ok()),
        row.last_used_at_ms,
        row.created_at_ms,
        row.last_log_tail,
    ])?;
    Ok(())
}

fn open(path: &Path) -> Result<Connection, ProjectServerStoreError> {
    // The file itself must be no link, but a folder above it can be one, as /var on macOS. SQLite refuses both.
    let path = &match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => folder.canonicalize()?.join(name),
        _ => path.to_owned(),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        // SQLite gives its two other files the mode of this one.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                return Err(error.into());
            }
            _ => {}
        }
        if std::fs::symlink_metadata(path)?.file_type().is_file() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let mut connection = Connection::open_with_flags(path, flags)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    let journal = Journal::prepare(&connection, "project-servers")?;
    let version: i64 =
        connection.pragma_query_value(None, "user_version", |version| version.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(ProjectServerStoreError::Newer);
    }
    if version == 0 {
        // Only before the first page. Outputs come and go, and the file gives their space back.
        connection.pragma_update(None, "auto_vacuum", "FULL")?;
    }
    journal.apply(&connection, "NORMAL")?;
    connection.pragma_update(None, "journal_size_limit", WAL_LIMIT_BYTES)?;
    // A removed command or output does not stay in the file.
    connection.pragma_update(None, "secure_delete", "ON")?;
    if version == 0 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(SCHEMA)?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
    }
    Ok(connection)
}

#[cfg(test)]
mod tests;
