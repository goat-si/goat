//! The durable record of used secret requests. A value is decrypted only after its row is on disk.
//!
//! Rows are never deleted: an old row is what refuses a replay after a clock change.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::{RequestId, ThreadId};
use goat2_host_kit::sqlite_journal::Journal;
use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior, params};

use super::IntakeError;
use super::plain::PlainSender;

/// Longer than the host keeps any stored answer: 24 hours (goat2-host-secrets SECRET_REF_TTL_MS), and for a sign-in
/// code some minutes more.
const VALUE_LIFE_MS: i64 = 25 * 60 * 60 * 1000;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS burned(
  request_id TEXT NOT NULL,
  thread_id TEXT NOT NULL,
  target_node_id TEXT NOT NULL,
  canonical_origin TEXT,
  burned_at INTEGER NOT NULL,
  scope TEXT NOT NULL,
  source_device TEXT NOT NULL,
  source_key TEXT NOT NULL,
  source_node TEXT,
  revoked_at INTEGER,
  discarded_at INTEGER,
  PRIMARY KEY(request_id, thread_id, target_node_id));
CREATE INDEX IF NOT EXISTS burned_scope ON burned(scope) WHERE discarded_at IS NULL;
CREATE TABLE IF NOT EXISTS lost(at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS consumed(
  offer_id TEXT NOT NULL UNIQUE,
  nonce BLOB NOT NULL,
  boot_id BLOB NOT NULL,
  scope TEXT NOT NULL,
  durability TEXT NOT NULL,
  source_device TEXT NOT NULL,
  source_node TEXT,
  consumed_at INTEGER NOT NULL,
  stored INTEGER,
  revoked_at INTEGER,
  discarded_at INTEGER,
  PRIMARY KEY(offer_id, nonce, boot_id));
CREATE INDEX IF NOT EXISTS consumed_scope ON consumed(scope) WHERE discarded_at IS NULL;
CREATE TABLE IF NOT EXISTS envelope_peers(node_id TEXT PRIMARY KEY, seen_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS replaced(at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS ledger(id TEXT NOT NULL, changes INTEGER NOT NULL);
";

/// The request a sealed answer uses up. The origin is stored but is not part of the key, so
/// changing it cannot make a second row.
#[derive(Debug, Clone, Copy)]
pub struct BurnId<'a> {
    pub request_id: &'a str,
    pub thread_id: &'a str,
    pub target_node_id: &'a str,
    pub canonical_origin: Option<&'a str>,
}

/// Who sent the accepted envelope, so that a later revoke finds the value.
#[derive(Debug, Clone, Copy)]
pub struct BurnSource<'a> {
    /// The pairing id, which is new for every pairing.
    pub device: &'a str,
    /// Fingerprint of the signing key of that pairing.
    pub key: &'a str,
    /// The peer machine that passed the envelope on.
    pub node: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
pub enum RevokedSource<'a> {
    /// A phone of this machine. Phones of a linked machine go with that machine.
    Device(&'a str),
    Node(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurnedRequest {
    pub request_id: String,
    pub thread_id: String,
    pub scope: String,
}

pub struct BurnLedger {
    conn: Mutex<Connection>,
    path: PathBuf,
    marker: PathBuf,
    /// The file that was opened. Another one under the same path has another history.
    file: FileId,
    /// Whether it ever had an answer or a loss. If not, a file that disappears takes nothing with it.
    held: AtomicBool,
}

impl BurnLedger {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("mesh").join("secret-burn.sqlite")
    }

    /// When the last sealed answer may have been stored, for a ledger that does not open. The marker is written before a
    /// value is decrypted, so without one there is none, unless somebody deleted it.
    pub fn last_marked_answer(data_dir: &Path) -> Option<i64> {
        match Marked::read(&marker(data_dir)) {
            Ok(Marked::Never) => None,
            Ok(Marked::As(marker)) => marker.last_answer,
            Ok(Marked::Unreadable) | Err(_) => Some(real_now_ms()),
        }
    }

    /// Opens or creates the ledger. Any setting that would weaken durability refuses.
    pub fn open(data_dir: &Path) -> Result<Self, IntakeError> {
        let path = Self::path(data_dir);
        let opened = match open_connection(data_dir, &path, false) {
            Err(error) if error.is_damaged() => {
                tracing::warn!(%error, "the record of used secret requests is damaged; it is set aside");
                set_aside(&path)
                    .map_err(OpenError::from)
                    .and_then(|()| open_connection(data_dir, &path, true))
            }
            opened => opened,
        };
        let (conn, file) = opened.map_err(|error| {
            tracing::warn!(%error, "the record of used secret requests did not open");
            IntakeError::LedgerUnavailable
        })?;
        let held = last_answer(&conn).map_err(unavailable)?.is_some();
        Ok(Self {
            conn: Mutex::new(conn),
            path,
            marker: marker(data_dir),
            file,
            held: AtomicBool::new(held),
        })
    }

    /// Ok(()) for the one caller that inserted the row. Any other result, errors included, refuses.
    pub fn check_and_burn(
        &self,
        id: &BurnId<'_>,
        scope: &str,
        source: &BurnSource<'_>,
        now_ms: i64,
    ) -> Result<(), IntakeError> {
        let inserted = self.write_answer(|tx| {
            tx.execute(
                "INSERT INTO burned(request_id, thread_id, target_node_id, canonical_origin,
                   burned_at, scope, source_device, source_key, source_node)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT DO NOTHING",
                params![
                    id.request_id,
                    id.thread_id,
                    id.target_node_id,
                    id.canonical_origin,
                    now_ms,
                    scope,
                    source.device,
                    source.key,
                    source.node,
                ],
            )
        })?;
        if inserted == 1 {
            Ok(())
        } else {
            Err(IntakeError::AlreadyUsed)
        }
    }

    /// Records who sent a plain answer, before it is stored. The row names the sender where a sealed answer has the id of
    /// this machine, so it never counts as a used envelope. A second try of one sender keeps a removal that is not done.
    pub fn record_plain(
        &self,
        (thread_id, request_id): (&ThreadId, &RequestId),
        scope: &str,
        sender: &PlainSender,
        now_ms: i64,
    ) -> Result<(), IntakeError> {
        let (device, node, id) = match sender {
            PlainSender::Phone(id) => (id.as_str(), None, format!("plain:phone:{id}")),
            PlainSender::Node(id) => ("", Some(id.as_str()), format!("plain:node:{id}")),
        };
        self.write_answer(|tx| {
            tx.execute(
                "INSERT INTO burned(request_id, thread_id, target_node_id, burned_at, scope,
                   source_device, source_key, source_node)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, '', ?7)
                 ON CONFLICT DO UPDATE SET burned_at = excluded.burned_at, scope = excluded.scope,
                   revoked_at = CASE WHEN discarded_at IS NULL THEN revoked_at END, discarded_at = NULL",
                params![
                    request_id.as_str(),
                    thread_id.as_str(),
                    id,
                    now_ms,
                    scope,
                    device,
                    node,
                ],
            )
        })
        .map(|_| ())
    }

    pub fn is_burned(
        &self,
        request_id: &str,
        thread_id: &str,
        target_node_id: &str,
    ) -> Result<bool, IntakeError> {
        self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM burned
                 WHERE request_id = ?1 AND thread_id = ?2 AND target_node_id = ?3)",
                params![request_id, thread_id, target_node_id],
                |row| row.get(0),
            )
        })
    }

    /// Phones of this machine whose values are not revoked.
    pub fn phone_sources(&self) -> Result<BTreeSet<String>, IntakeError> {
        self.read(|conn| {
            conn.prepare(
                "SELECT source_device FROM burned
                 WHERE source_node IS NULL AND revoked_at IS NULL AND discarded_at IS NULL
                 UNION SELECT source_device FROM consumed
                 WHERE source_node IS NULL AND revoked_at IS NULL AND discarded_at IS NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect()
        })
    }

    /// Linked machines that passed on values which are not revoked.
    pub fn node_sources(&self) -> Result<BTreeSet<String>, IntakeError> {
        self.read(|conn| {
            conn.prepare(
                "SELECT source_node FROM burned
                 WHERE source_node IS NOT NULL AND revoked_at IS NULL AND discarded_at IS NULL
                 UNION SELECT source_node FROM consumed
                 WHERE source_node IS NOT NULL AND revoked_at IS NULL AND discarded_at IS NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect()
        })
    }

    /// Blocks every value from this source. The caller removes the values afterwards.
    pub fn revoke(&self, source: RevokedSource<'_>, now_ms: i64) -> Result<usize, IntakeError> {
        let (matches, id) = match source {
            RevokedSource::Device(id) => ("source_node IS NULL AND source_device", id),
            RevokedSource::Node(id) => ("source_node", id),
        };
        self.write(|tx| {
            let mut changed = 0;
            for table in ["burned", "consumed"] {
                changed += tx.execute(
                    &format!(
                        "UPDATE {table} SET revoked_at = ?1
                         WHERE {matches} = ?2 AND revoked_at IS NULL AND discarded_at IS NULL"
                    ),
                    params![now_ms, id],
                )?;
            }
            Ok(changed)
        })
    }

    /// Revoked values whose copies are not all gone yet.
    pub fn awaiting_removal(&self) -> Result<Vec<BurnedRequest>, IntakeError> {
        self.read(|conn| {
            conn.prepare(
                "SELECT request_id, thread_id, scope FROM burned
                 WHERE revoked_at IS NOT NULL AND discarded_at IS NULL
                 ORDER BY burned_at, request_id",
            )?
            .query_map([], |row| {
                Ok(BurnedRequest {
                    request_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    scope: row.get(2)?,
                })
            })?
            .collect()
        })
    }

    /// Records that every copy of a revoked value is gone.
    pub fn mark_discarded(
        &self,
        request_id: &str,
        thread_id: &str,
        now_ms: i64,
    ) -> Result<(), IntakeError> {
        self.write(|tx| {
            tx.execute(
                "UPDATE burned SET discarded_at = ?1
                 WHERE request_id = ?2 AND thread_id = ?3
                   AND revoked_at IS NOT NULL AND discarded_at IS NULL",
                params![now_ms, request_id, thread_id],
            )
        })
        .map(|_| ())
    }

    /// Whether the scope may hold a value from a revoked source that has not expired: one that is marked and not
    /// removed, or any while the list of its kind of source was not compared. After an earlier ledger was lost, every scope
    /// is blocked until the values of that time have expired. A bound value that is kept longer than one use has no such
    /// end: it blocks until [super::SecretIntake::bound_value_removed].
    pub fn is_blocked(
        &self,
        scope: &str,
        phones_compared: bool,
        nodes_compared: bool,
        now_ms: i64,
    ) -> Result<bool, IntakeError> {
        // A time in the future also counts as recent: the clock was set back.
        let recent = now_ms.saturating_sub(VALUE_LIFE_MS);
        let blocked = self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM lost WHERE at > ?4) OR EXISTS(SELECT 1 FROM burned
                 WHERE scope = ?1 AND discarded_at IS NULL AND burned_at > ?4 AND (revoked_at IS NOT NULL
                   OR CASE WHEN source_node IS NULL THEN NOT ?2 ELSE NOT ?3 END))
                 OR EXISTS(SELECT 1 FROM consumed
                 WHERE scope = ?1 AND discarded_at IS NULL AND stored IS NOT 0
                   AND (durability <> 'once' OR consumed_at > ?4) AND (revoked_at IS NOT NULL
                   OR CASE WHEN source_node IS NULL THEN NOT ?2 ELSE NOT ?3 END))",
                params![scope, phones_compared, nodes_compared, recent],
                |row| row.get(0),
            )
        });
        if blocked.is_err() && !self.held.load(Ordering::SeqCst) {
            return Ok(false);
        }
        blocked
    }

    /// [Self::write] for a row that a value may follow.
    pub(super) fn write_answer(
        &self,
        work: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<usize>,
    ) -> Result<usize, IntakeError> {
        self.require_same_file()?;
        // Before the write, because one that reports an error may still be on disk.
        self.held.store(true, Ordering::SeqCst);
        self.write(work)
    }

    /// Runs one change, which returns how many rows it changed. The marker follows before this returns, so a copy of the
    /// ledger from before the change is noticed later.
    pub(super) fn write(
        &self,
        work: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<usize>,
    ) -> Result<usize, IntakeError> {
        self.require_same_file()?;
        let mut conn = self.lock();
        let done = (|| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = work(&tx)?;
            if changed > 0 {
                tx.execute("UPDATE ledger SET changes = changes + 1", [])?;
            }
            tx.commit()?;
            if changed > 0 {
                update_marker(&mut conn, &self.marker)?;
            }
            Ok::<_, OpenError>(changed)
        })();
        done.map_err(|error| {
            tracing::warn!(%error, "the record of used secret requests failed");
            IntakeError::LedgerUnavailable
        })
    }

    pub(super) fn read<T>(
        &self,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, IntakeError> {
        self.require_same_file()?;
        work(&self.lock()).map_err(unavailable)
    }

    /// SQLite goes on with a file that was deleted or replaced, and nobody would see its rows after a restart.
    fn require_same_file(&self) -> Result<(), IntakeError> {
        if file_id(&self.path).is_ok_and(|now| now == self.file) {
            return Ok(());
        }
        tracing::warn!("the record of used secret requests was replaced or deleted");
        Err(IntakeError::LedgerUnavailable)
    }

    /// A panic inside a transaction rolls it back, so the connection stays usable.
    pub(super) fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn unavailable(error: rusqlite::Error) -> IntakeError {
    tracing::warn!(%error, "the record of used secret requests failed");
    IntakeError::LedgerUnavailable
}

#[derive(Debug, thiserror::Error)]
enum OpenError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Sql(#[from] rusqlite::Error),
    #[error("setting {0} was not accepted")]
    Setting(&'static str),
    #[error("its check failed: {0}")]
    Damaged(String),
}

impl OpenError {
    fn is_damaged(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        match self {
            Self::Damaged(_) => true,
            Self::Sql(error) => matches!(
                error.sqlite_error_code(),
                Some(DatabaseCorrupt | NotADatabase)
            ),
            Self::Io(_) | Self::Setting(_) => false,
        }
    }
}

/// Keeps a damaged ledger for a look at it. The new one then finds a marker that is not its own.
fn set_aside(path: &Path) -> std::io::Result<()> {
    for end in ["-journal", "-wal", "-shm", ""] {
        let mut from = path.as_os_str().to_owned();
        from.push(end);
        let mut to = path.with_extension("damaged").into_os_string();
        to.push(end);
        match std::fs::rename(&from, &to) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(unix)]
type FileId = (u64, u64);
/// Without a stable file number only a missing file is noticed.
#[cfg(not(unix))]
type FileId = u64;

fn file_id(path: &Path) -> std::io::Result<FileId> {
    let meta = std::fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        Ok(0)
    }
}

/// Names the ledger that belongs to this data folder. It lies outside the ledger's folder, so that it stays when that
/// one is lost.
fn marker(data_dir: &Path) -> PathBuf {
    data_dir.join("secret-burn.current")
}

/// What the marker says about the ledger.
struct Marker {
    id: String,
    /// How many changes the ledger had. An older copy has fewer.
    changes: i64,
    /// When the last sealed answer was taken, or the end of the time an earlier loss counts from. None: there never was
    /// one, so a lost ledger loses nothing.
    last_answer: Option<i64>,
    /// Latest `envelope_peers.seen_at` recorded in this ledger, so a clock rollback before ledger
    /// loss cannot forget v2 peers even when zero sealed answers were ever stored.
    last_peer_seen: Option<i64>,
}

enum Marked {
    /// No marker: a new data folder, or the first start ended before it was written.
    Never,
    Unreadable,
    As(Marker),
}

impl Marked {
    fn read(path: &Path) -> std::io::Result<Self> {
        let bytes = match std::fs::read(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::Never),
            read => read?,
        };
        let parsed = std::str::from_utf8(&bytes).ok().and_then(Marker::parse);
        Ok(parsed.map_or(Self::Unreadable, Self::As))
    }
}

impl Marker {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(' ');
        let (id, changes, last) = (parts.next()?, parts.next()?, parts.next()?);
        let peer_seen = parts.next();
        if id.is_empty() || parts.next().is_some() {
            return None;
        }
        Some(Self {
            id: id.to_owned(),
            changes: changes.parse().ok()?,
            last_answer: match last {
                "-" => None,
                at => Some(at.parse().ok()?),
            },
            last_peer_seen: match peer_seen {
                None | Some("-") => None,
                Some(at) => Some(at.parse().ok()?),
            },
        })
    }

    fn text(&self) -> String {
        let last = self
            .last_answer
            .map_or_else(|| "-".to_owned(), |at| at.to_string());
        match self.last_peer_seen {
            Some(seen) => format!("{} {} {last} {seen}", self.id, self.changes),
            None => format!("{} {} {last}", self.id, self.changes),
        }
    }
}

/// The last time a sealed answer may have been stored, as far as this ledger knows.
fn last_answer(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT MAX(at) FROM (SELECT MAX(burned_at) AS at FROM burned UNION ALL SELECT MAX(at) FROM lost
           UNION ALL SELECT MAX(consumed_at) FROM consumed)",
        [],
        |row| row.get(0),
    )
}

/// The latest timestamp at which a v2 peer capability or ledger replacement was recorded.
fn last_peer_seen(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT MAX(at) FROM (SELECT MAX(seen_at) AS at FROM envelope_peers UNION ALL SELECT MAX(at) FROM replaced)",
        [],
        |row| row.get(0),
    )
}

fn real_now_ms() -> i64 {
    i64::try_from(std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis())).unwrap_or(i64::MAX)
}

/// Whether a value from that time may still be stored. A time in the future counts: the clock was set back.
pub(super) fn may_be_stored(at_ms: i64, now_ms: i64) -> bool {
    at_ms > now_ms.saturating_sub(VALUE_LIFE_MS)
}

/// Whether the marker is of this ledger. The ledger may be ahead, when the host ended before it wrote the marker.
fn is_own(marker: &Marker, known: Option<&(String, i64)>) -> bool {
    known.is_some_and(|(id, changes)| marker.id == *id && marker.changes <= *changes)
}

/// Since when values may be stored that this ledger does not know, or None.
fn lost_since(
    marked: &Marked,
    known: Option<&(String, i64)>,
    last_answer: Option<i64>,
) -> Option<i64> {
    let clamped_now = || {
        let now = real_now_ms();
        last_answer.map_or(now, |last| now.max(last))
    };
    match marked {
        Marked::As(marker) if is_own(marker, known) => None,
        Marked::As(marker) => match (marker.last_answer, last_answer) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(real_now_ms().max(b)),
            (None, None) => None,
        },
        Marked::Unreadable => Some(clamped_now()),
        Marked::Never => last_answer.map(|last| real_now_ms().max(last)),
    }
}

/// Writes what the ledger says now into the marker. The transaction keeps another connection from doing it out of order.
fn update_marker(conn: &mut Connection, path: &Path) -> Result<(), OpenError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (id, changes) = tx.query_row("SELECT id, changes FROM ledger", [], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    let marker = Marker {
        id,
        changes,
        last_answer: last_answer(&tx)?,
        last_peer_seen: last_peer_seen(&tx)?,
    };
    write_marker(path, &marker.text())?;
    Ok(())
}

/// was_damaged: the ledger that was here has just been set aside.
fn open_connection(
    data_dir: &Path,
    path: &Path,
    was_damaged: bool,
) -> Result<(Connection, FileId), OpenError> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(OpenError::Setting("path"));
    };
    std::fs::create_dir_all(dir)?;
    // The data folder may be reached through a link, which NOFOLLOW would refuse. The file itself may not be one.
    let dir = &dir.canonicalize()?;
    let path = &dir.join(name);
    let marker = marker(data_dir);
    let marked = Marked::read(&marker)?;
    create_owner_only(path)?;
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let journal = Journal::prepare(&conn, "secret-burn")?;
    sqlite_space::prefer_incremental(&conn)?;
    let mode = journal.apply(&conn, "FULL")?;
    if !mode.eq_ignore_ascii_case(journal.mode()) {
        return Err(OpenError::Setting("journal_mode"));
    }
    conn.pragma_update(
        None,
        "journal_size_limit",
        sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
    )?;
    // EXTRA: with a rollback journal, FULL can lose the last commit when the power fails. With WAL both are the same.
    set_and_check(&conn, "synchronous", 3)?;
    #[cfg(target_os = "macos")]
    {
        set_and_check(&conn, "fullfsync", 1)?;
        set_and_check(&conn, "checkpoint_fullfsync", 1)?;
    }
    // Damage inside a page shows only when it is read, and would then block every use at every start.
    let check: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(OpenError::Damaged(check));
    }
    let file = file_id(path)?;
    let mut conn = conn;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    let known: Option<(String, i64)> = tx
        .query_row("SELECT id, changes FROM ledger", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let tx_last_answer = last_answer(&tx)?;
    let tx_last_peer_seen = last_peer_seen(&tx)?;
    let lost = lost_since(&marked, known.as_ref(), tx_last_answer);
    let other_ledger = match &marked {
        Marked::As(marker) => !is_own(marker, known.as_ref()),
        Marked::Unreadable => true,
        // A ledger without its marker can be an older copy. This also counts a first start that ended between the two.
        Marked::Never => known.is_some(),
    };
    if other_ledger || was_damaged {
        // Date the loss no earlier than any known answer or v2 peer timestamp so a clock rollback
        // before ledger loss cannot hide prior approvals or v2 peer memories.
        let mut loss_at = real_now_ms();
        if let Marked::As(marker) = &marked {
            if let Some(last) = marker.last_answer {
                loss_at = loss_at.max(last);
            }
            if let Some(seen) = marker.last_peer_seen {
                loss_at = loss_at.max(seen);
            }
        }
        if let Some(last) = tx_last_answer {
            loss_at = loss_at.max(last);
        }
        if let Some(seen) = tx_last_peer_seen {
            loss_at = loss_at.max(seen);
        }
        // Its used offers and its machines with version 2 are not known here, whether or not it ever had an answer.
        tx.execute("INSERT INTO replaced(at) VALUES(?1)", params![loss_at])?;
    }
    // A new id for a record that is not the one of the marker. With the old id, its lower count of changes would go into
    // the marker, and a second older copy could then pass for the current one.
    let (id, changes) = match known {
        Some((id, changes)) if lost.is_none() && !other_ledger => (id, changes + 1),
        _ => (uuid::Uuid::new_v4().simple().to_string(), 1),
    };
    if let Some(at) = lost {
        tracing::warn!(
            "the record of used secret requests was lost or replaced; secrets are blocked until the old ones expire"
        );
        tx.execute("INSERT INTO lost(at) VALUES(?1)", params![at])?;
    }
    tx.execute("DELETE FROM ledger", [])?;
    tx.execute(
        "INSERT INTO ledger(id, changes) VALUES(?1, ?2)",
        params![id, changes],
    )?;
    tx.commit()?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    // Last: until the loss is on disk, the old marker shows it again at the next start.
    update_marker(&mut conn, &marker)?;
    Ok((conn, file))
}

/// Replaces the marker in one step.
fn write_marker(marker: &Path, text: &str) -> std::io::Result<()> {
    let next = marker.with_extension("next");
    let _ = std::fs::remove_file(&next);
    let mut file = create_owner_only(&next)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&next, marker)?;
    #[cfg(unix)]
    if let Some(dir) = marker.parent() {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

fn set_and_check(conn: &Connection, name: &'static str, value: i64) -> Result<(), OpenError> {
    conn.pragma_update(None, name, value)?;
    let read: i64 = conn.pragma_query_value(None, name, |row| row.get(0))?;
    if read == value {
        Ok(())
    } else {
        Err(OpenError::Setting(name))
    }
}

/// Creates the file for this user only, and refuses a link in its place. SQLite gives its
/// side files the same mode.
fn create_owner_only(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.sync_all()?;
    Ok(file)
}
