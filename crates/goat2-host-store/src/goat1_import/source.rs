//! The GOAT 1 database and attachment folder, read without writing or locking either.
//!
//! A database without a WAL file is opened `immutable`: SQLite then takes no lock and creates no
//! `-wal`/`-shm` file next to it. With a WAL (GOAT 1 running, or quit without a checkpoint) the
//! database and its WAL are copied into a private folder inside GOAT 2's own data folder first and
//! the copy is opened, so rows still in the WAL are read and GOAT 1's files are only ever read. The
//! copy goes when the import ends (or at GOAT 2's next start, after a crash). A database that
//! changes while it is read is refused, never half-imported. Schema: `055_OrchestrationV2.ts`,
//! `005_Projections.ts` and `attachmentStore.ts` @ 916b5ccc1b2.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::Value;

use super::Goat1ImportError;

/// GOAT 1's database file inside its `userdata` folder (`apps/server/src/config.ts:143-153`).
pub const DATABASE_FILE: &str = "statev2.sqlite";
const ATTACHMENTS_DIR: &str = "attachments";
/// More threads than GOAT 1 itself reads from another home (`AuxiliarySqliteWorkerSource.ts`) fails
/// closed instead of importing part of them.
pub(super) const MAX_THREADS: usize = 100_000;
/// Per thread; more fails that thread.
pub(super) const MAX_RUNS_PER_THREAD: usize = 50_000;
pub(super) const MAX_ITEMS_PER_THREAD: usize = 500_000;
/// Attachment files larger than this are left out.
pub(super) const MAX_ATTACHMENT_BYTES: u64 = 64 * 1024 * 1024;
/// Entries of the attachments folder looked at; the rest count as missing.
const MAX_ATTACHMENT_FILES: usize = 1_000_000;
const REQUIRED_TABLES: [&str; 3] = [
    "orchestration_v2_projection_threads",
    "orchestration_v2_projection_runs",
    "orchestration_v2_projection_turn_items",
];
const BUSY: &str = "GOAT 1 is writing its database; quit GOAT 1 and run the import again";
/// Folder name prefix of the private copy inside GOAT 2's `threads/`: the thread store removes
/// every `.restore-staging-*` folder left there when it next starts.
const SNAPSHOT_PREFIX: &str = ".restore-staging-goat1-source-";

/// GOAT 1 data folders the import looks at when none is named, in order: Desktop, then Nightly
/// (`apps/server/src/otherGoatHomes.test.ts:109-110` @ 916b5ccc1b2).
pub fn default_source_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".goat").join("desktop").join("userdata"),
        home.join(".goat").join("desktop-nightly").join("userdata"),
    ]
}

pub(super) struct V1Project {
    pub title: String,
    pub root: String,
}

pub(super) struct V1Thread {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub created_at: String,
    pub archived_at: Option<String>,
    pub payload: Value,
}

pub(super) struct V1Run {
    pub id: String,
    pub status: String,
    pub requested_at: String,
    pub completed_at: Option<String>,
    pub payload: Value,
}

pub(super) struct V1Item {
    pub id: String,
    pub run_id: Option<String>,
    pub kind: String,
    pub payload: Value,
}

/// Plain files of the attachments folder by attachment id (the file name without its extension,
/// `attachmentStore.ts` `attachmentRelativePath`). Built from one listing, so a lookup never
/// builds a path from an id; links, folders and odd names are never in it.
#[derive(Default)]
pub(super) struct AttachmentFiles {
    files: HashMap<String, (PathBuf, u64)>,
}

impl AttachmentFiles {
    /// The file of a valid attachment id and its size, when it is in the folder.
    pub(super) fn find(&self, id: &str) -> Option<&(PathBuf, u64)> {
        valid_attachment_id(id)
            .then(|| self.files.get(id))
            .flatten()
    }

    /// The bytes of an attachment: a plain file of at most [MAX_ATTACHMENT_BYTES], checked again
    /// when it is opened. `None` leaves the attachment without its file.
    pub(super) fn read(&self, id: &str) -> Option<Vec<u8>> {
        let (path, len) = self.find(id)?;
        if *len > MAX_ATTACHMENT_BYTES {
            return None;
        }
        if !fs::symlink_metadata(path).ok()?.file_type().is_file() {
            return None;
        }
        let file = fs::File::open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(MAX_ATTACHMENT_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= MAX_ATTACHMENT_BYTES).then_some(bytes)
    }
}

/// GOAT 1 attachment ids are a thread segment, a UUID and an optional extension joined by `-`
/// (`attachmentStore.ts` `ATTACHMENT_ID_PATTERN`): no dots, no separators.
pub(super) fn valid_attachment_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Size and modification time of the database and of its WAL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint([Option<(u64, Option<SystemTime>)>; 2]);

impl Fingerprint {
    fn wal_in_use(&self) -> bool {
        self.0[1].is_some_and(|(len, _)| len > 0)
    }
}

fn sibling(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn fingerprint(db: &Path) -> Result<Fingerprint, Goat1ImportError> {
    let mut parts = [None, None];
    for (part, path) in parts
        .iter_mut()
        .zip([db.to_path_buf(), sibling(db, "-wal")])
    {
        match fs::symlink_metadata(&path) {
            Ok(meta) => *part = Some((meta.len(), meta.modified().ok())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error("read the GOAT 1 database", &e)),
        }
    }
    Ok(Fingerprint(parts))
}

fn io_error(what: &str, e: &std::io::Error) -> Goat1ImportError {
    Goat1ImportError::Source(format!("cannot {what}: {:?}", e.kind()))
}

fn sql_error(e: rusqlite::Error) -> Goat1ImportError {
    Goat1ImportError::Source(format!("cannot read the GOAT 1 database: {e}"))
}

/// A private copy of the database, removed when the import ends.
struct SnapshotDir(PathBuf);

impl Drop for SnapshotDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An SQLite URI that opens `path` read-only and immutable, or `None` for a path a URI cannot
/// name plainly (not UTF-8, a network share): such a database is copied instead.
fn immutable_uri(path: &Path) -> Option<String> {
    let path = path.to_str()?.replace('\\', "/");
    if path.starts_with("//") {
        return None;
    }
    let mut uri = String::from(if path.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    Some(uri)
}

pub(super) struct Source {
    conn: Connection,
    db: PathBuf,
    attachments_dir: PathBuf,
    /// The live file was opened in place: it must not change before the import is installed.
    opened_in_place: Option<Fingerprint>,
    has_projects: bool,
    has_messages: bool,
    _snapshot: Option<SnapshotDir>,
}

impl Source {
    /// Open the database of the GOAT 1 `userdata` folder `dir`. A private copy, when one is
    /// needed, is made in `scratch` (GOAT 2's `threads/` folder).
    pub(super) fn open(dir: &Path, scratch: &Path) -> Result<Self, Goat1ImportError> {
        let db = dir.join(DATABASE_FILE);
        match fs::symlink_metadata(&db) {
            Ok(meta) if meta.file_type().is_file() => {}
            Ok(_) => {
                return Err(Goat1ImportError::Source(
                    "statev2.sqlite in the GOAT 1 folder is not a plain file".into(),
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Goat1ImportError::NotFound);
            }
            Err(e) => return Err(io_error("read the GOAT 1 database", &e)),
        }
        for _ in 0..3 {
            let before = fingerprint(&db)?;
            let uri = (!before.wal_in_use()).then(|| immutable_uri(&db)).flatten();
            let (conn, snapshot) = match uri {
                Some(uri) => (open_immutable(&uri)?, None),
                None => {
                    let (conn, snapshot) = open_copy(&db, scratch)?;
                    (conn, Some(snapshot))
                }
            };
            if fingerprint(&db)? != before {
                continue;
            }
            let mut source = Source {
                conn,
                attachments_dir: dir.join(ATTACHMENTS_DIR),
                opened_in_place: snapshot.is_none().then_some(before),
                db: db.clone(),
                has_projects: false,
                has_messages: false,
                _snapshot: snapshot,
            };
            source.check_schema()?;
            return Ok(source);
        }
        Err(Goat1ImportError::Source(BUSY.into()))
    }

    fn check_schema(&mut self) -> Result<(), Goat1ImportError> {
        let tables: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
                .map_err(sql_error)?;
            stmt.query_map([], |r| r.get::<_, String>(0))
                .map_err(sql_error)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql_error)?
        };
        if let Some(missing) = REQUIRED_TABLES
            .iter()
            .find(|t| !tables.iter().any(|name| name == *t))
        {
            return Err(Goat1ImportError::Source(format!(
                "not a GOAT 1 database: table {missing} is missing"
            )));
        }
        self.has_projects = tables.iter().any(|t| t == "projection_projects");
        self.has_messages = tables
            .iter()
            .any(|t| t == "orchestration_v2_projection_messages");
        Ok(())
    }

    /// Fails when the live database was opened in place and has changed since: what was read may
    /// not be one consistent state.
    pub(super) fn verify_unchanged(&self) -> Result<(), Goat1ImportError> {
        match &self.opened_in_place {
            Some(before) if fingerprint(&self.db)? != *before => {
                Err(Goat1ImportError::Source(BUSY.into()))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn projects(&self) -> Result<HashMap<String, V1Project>, Goat1ImportError> {
        if !self.has_projects {
            return Ok(HashMap::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT project_id, title, workspace_root FROM projection_projects \
                 WHERE deleted_at IS NULL",
            )
            .map_err(sql_error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    V1Project {
                        title: r.get(1)?,
                        root: r.get(2)?,
                    },
                ))
            })
            .map_err(sql_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql_error)
    }

    /// The `subagent` item that started each child thread, by GOAT 1 child thread id (the first
    /// one), so a child imported after its parent still names the parent's real item.
    pub(super) fn subagent_items(&self) -> Result<HashMap<String, String>, Goat1ImportError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT turn_item_id, payload_json FROM orchestration_v2_projection_turn_items \
                 WHERE type = 'subagent' ORDER BY thread_id, ordinal, turn_item_id",
            )
            .map_err(sql_error)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(sql_error)?;
        let mut out = HashMap::new();
        for row in rows {
            let (item, payload) = row.map_err(sql_error)?;
            if let Some(child) = json(payload).get("childThreadId").and_then(Value::as_str) {
                out.entry(child.to_owned()).or_insert(item);
            }
        }
        Ok(out)
    }

    /// Threads not deleted in GOAT 1, oldest first.
    pub(super) fn threads(&self) -> Result<Vec<V1Thread>, Goat1ImportError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT thread_id, project_id, title, created_at, archived_at, payload_json \
                 FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL \
                 ORDER BY created_at, thread_id",
            )
            .map_err(sql_error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(V1Thread {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    title: r.get(2)?,
                    created_at: r.get(3)?,
                    archived_at: r.get(4)?,
                    payload: json(r.get::<_, String>(5)?),
                })
            })
            .map_err(sql_error)?;
        let threads: Vec<V1Thread> = rows
            .take(MAX_THREADS + 1)
            .collect::<rusqlite::Result<_>>()
            .map_err(sql_error)?;
        if threads.len() > MAX_THREADS {
            return Err(Goat1ImportError::Source(format!(
                "the GOAT 1 database holds more than {MAX_THREADS} threads"
            )));
        }
        Ok(threads)
    }

    pub(super) fn runs(&self, thread: &str) -> Result<Vec<V1Run>, String> {
        let read = || -> rusqlite::Result<Vec<V1Run>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT run_id, status, requested_at, completed_at, payload_json \
                 FROM orchestration_v2_projection_runs WHERE thread_id = ?1 \
                 ORDER BY ordinal, run_id",
            )?;
            let rows = stmt.query_map(params![thread], |r| {
                Ok(V1Run {
                    id: r.get(0)?,
                    status: r.get(1)?,
                    requested_at: r.get(2)?,
                    completed_at: r.get(3)?,
                    payload: json(r.get::<_, String>(4)?),
                })
            })?;
            rows.take(MAX_RUNS_PER_THREAD + 1).collect()
        };
        let runs = read().map_err(|e| format!("runs could not be read: {e}"))?;
        if runs.len() > MAX_RUNS_PER_THREAD {
            return Err(format!("more than {MAX_RUNS_PER_THREAD} runs"));
        }
        Ok(runs)
    }

    pub(super) fn items(&self, thread: &str) -> Result<Vec<V1Item>, String> {
        let read = || -> rusqlite::Result<Vec<V1Item>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT turn_item_id, run_id, type, payload_json \
                 FROM orchestration_v2_projection_turn_items WHERE thread_id = ?1 \
                 ORDER BY ordinal, turn_item_id",
            )?;
            let rows = stmt.query_map(params![thread], |r| {
                Ok(V1Item {
                    id: r.get(0)?,
                    run_id: r.get(1)?,
                    kind: r.get(2)?,
                    payload: json(r.get::<_, String>(3)?),
                })
            })?;
            rows.take(MAX_ITEMS_PER_THREAD + 1).collect()
        };
        let items = read().map_err(|e| format!("items could not be read: {e}"))?;
        if items.len() > MAX_ITEMS_PER_THREAD {
            return Err(format!("more than {MAX_ITEMS_PER_THREAD} items"));
        }
        Ok(items)
    }

    /// A conversation message (`OrchestrationV2ConversationMessage`) by id.
    pub(super) fn message(&self, id: &str) -> Option<Value> {
        if !self.has_messages {
            return None;
        }
        self.conn
            .prepare_cached(
                "SELECT payload_json FROM orchestration_v2_projection_messages WHERE message_id = ?1",
            )
            .and_then(|mut stmt| {
                stmt.query_row(params![id], |r| r.get::<_, String>(0))
                    .optional()
            })
            .ok()
            .flatten()
            .map(json)
    }

    /// A run's assistant messages, oldest first: what is left of a run whose items GOAT 1 moved
    /// to a cold archive.
    pub(super) fn assistant_messages(&self, run: &str) -> Vec<Value> {
        if !self.has_messages {
            return Vec::new();
        }
        let read = || -> rusqlite::Result<Vec<Value>> {
            let mut stmt = self.conn.prepare_cached(
                "SELECT payload_json FROM orchestration_v2_projection_messages \
                 WHERE run_id = ?1 AND role = 'assistant' ORDER BY created_at, message_id",
            )?;
            let rows = stmt.query_map(params![run], |r| r.get::<_, String>(0))?;
            rows.take(MAX_ITEMS_PER_THREAD)
                .map(|r| r.map(json))
                .collect()
        };
        read().unwrap_or_default()
    }

    /// One listing of the attachments folder. A missing folder has no attachments.
    pub(super) fn attachment_files(&self) -> AttachmentFiles {
        let mut out = AttachmentFiles::default();
        // The folder itself must be a real folder: a link or junction would list another one.
        if !fs::symlink_metadata(&self.attachments_dir).is_ok_and(|m| m.file_type().is_dir()) {
            return out;
        }
        let Ok(entries) = fs::read_dir(&self.attachments_dir) else {
            return out;
        };
        for entry in entries.flatten().take(MAX_ATTACHMENT_FILES) {
            // DirEntry::file_type does not follow links: a link is never a plain file here.
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((stem, ext)) = name.rsplit_once('.') else {
                continue;
            };
            if !valid_attachment_id(stem)
                || ext.is_empty()
                || ext.len() > 10
                || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                continue;
            }
            let len = entry.metadata().map_or(u64::MAX, |m| m.len());
            out.files.insert(stem.to_owned(), (entry.path(), len));
        }
        out
    }
}

fn json(text: String) -> Value {
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

fn open_immutable(uri: &str) -> Result<Connection, Goat1ImportError> {
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sql_error)?;
    conn.pragma_update(None, "query_only", true)
        .map_err(sql_error)?;
    Ok(conn)
}

/// Copy the database and its WAL into a new folder of `scratch` and open the copy (SQLite folds
/// the WAL in).
fn open_copy(db: &Path, scratch: &Path) -> Result<(Connection, SnapshotDir), Goat1ImportError> {
    let dir = scratch.join(format!("{SNAPSHOT_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir)
        .map_err(|e| io_error("make a private copy of the GOAT 1 database", &e))?;
    let snapshot = SnapshotDir(dir.clone());
    let copy = dir.join(DATABASE_FILE);
    copy_plain(db, &copy)?;
    let wal = sibling(db, "-wal");
    if fs::symlink_metadata(&wal).is_ok_and(|m| m.file_type().is_file()) {
        copy_plain(&wal, &sibling(&copy, "-wal"))?;
    }
    let conn = Connection::open_with_flags(
        &copy,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sql_error)?;
    conn.pragma_update(None, "query_only", true)
        .map_err(sql_error)?;
    Ok((conn, snapshot))
}

/// Read `from` and write a new file `to`: GOAT 1's file is opened for reading only.
fn copy_plain(from: &Path, to: &Path) -> Result<(), Goat1ImportError> {
    let mut source = fs::File::open(from).map_err(|e| io_error("read the GOAT 1 database", &e))?;
    let mut target = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|e| io_error("make a private copy of the GOAT 1 database", &e))?;
    std::io::copy(&mut source, &mut target)
        .map_err(|e| io_error("make a private copy of the GOAT 1 database", &e))?;
    Ok(())
}

#[cfg(test)]
mod uri_tests {
    use super::*;

    #[test]
    fn uris_escape_everything_but_plain_path_characters() {
        assert_eq!(
            immutable_uri(Path::new("/home/a b/x?#%.sqlite")).as_deref(),
            Some("file:///home/a%20b/x%3F%23%25.sqlite?mode=ro&immutable=1")
        );
        assert_eq!(
            immutable_uri(Path::new(r"C:\Users\me\statev2.sqlite")).as_deref(),
            Some("file:///C:/Users/me/statev2.sqlite?mode=ro&immutable=1")
        );
        assert_eq!(immutable_uri(Path::new(r"\\server\share\db")), None);
    }

    #[test]
    fn attachment_ids_never_carry_separators_or_dots() {
        assert!(valid_attachment_id(
            "thread-1-0b8b3c1e-1f0a-4c5e-9d2a-3b4c5d6e7f80-png"
        ));
        for bad in ["", "../x", "a/b", "a\\b", "a.png", "a b", "a\u{0}"] {
            assert!(!valid_attachment_id(bad), "{bad:?}");
        }
    }
}
