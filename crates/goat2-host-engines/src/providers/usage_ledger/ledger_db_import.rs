//! Legacy cursor file import and checkpoint export for the SQLite usage ledger (PERF-P1-02).
//!
//! `usage-ledger-cursor.json` (the [`CursorStore`] serde format) is streamed in one [`FileCursor`] at a
//! time, so importing a large history never holds it all. The same format is written back as the
//! rollback checkpoint whenever archived history changes: an older build reads it as its own cursor
//! file, and everything newer than it can be re-read from the source logs.

use std::collections::HashMap;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;
use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::cursor::{CURSOR_SCHEMA_VERSION, FileCursor, write_file_atomic};
use super::ledger_db::{Placement, load_events, write_cursor};

/// Result of importing a readable legacy file.
#[derive(Debug)]
pub(super) enum ImportOutcome {
    Imported {
        files: usize,
        events: usize,
    },
    /// Not a cursor file this build understands (malformed JSON, wrong schema version).
    Invalid(String),
}

/// Identity of the legacy file (length, mtime, inode on Unix), or `None` when it is absent. A symlink
/// counts as absent: the ledger never reads or replaces a file through a link.
pub(super) fn legacy_fingerprint(path: &Path) -> std::io::Result<Option<String>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_symlink() {
        tracing::warn!(path = %path.display(), "usage ledger cursor file is a symlink; ignored");
        return Ok(None);
    }
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let ino = 0u64;
    Ok(Some(format!("{}:{secs}:{nanos}:{ino}", meta.len())))
}

fn open_no_follow(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Streaming importer state: each cursor is written as soon as it is parsed.
struct Importer<'c> {
    conn: &'c Connection,
    version: Option<u32>,
    active: HashMap<String, i64>,
    archived: usize,
    events: usize,
    /// A database error (as opposed to bad JSON) stopped the import.
    db_error: Option<String>,
}

impl Importer<'_> {
    fn add(&mut self, placement: Placement<'_>, mut cursor: FileCursor) -> Result<(), String> {
        cursor.slot = Default::default();
        let count = cursor.events.len();
        let result = (|| -> rusqlite::Result<()> {
            if let Placement::Active(key) = placement
                && let Some(old) = self.active.remove(key)
            {
                // A repeated key replaces the earlier entry, as deserializing into a map did.
                self.conn
                    .execute("DELETE FROM events WHERE cursor_id = ?1", [old])?;
                self.conn
                    .execute("DELETE FROM cursors WHERE id = ?1", [old])?;
            }
            write_cursor(self.conn, placement, &mut cursor, true)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                if let (Placement::Active(key), Some(id)) = (placement, cursor.slot.id) {
                    self.active.insert(key.to_owned(), id);
                }
                self.events += count;
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                self.db_error = Some(msg.clone());
                Err(msg)
            }
        }
    }
}

struct StoreSeed<'a, 'c>(&'a mut Importer<'c>);
struct FilesSeed<'a, 'c>(&'a mut Importer<'c>);
struct ArchivedSeed<'a, 'c>(&'a mut Importer<'c>);

impl<'de> DeserializeSeed<'de> for StoreSeed<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StoreSeed<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a usage ledger cursor store")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "version" => {
                    let version: u32 = map.next_value()?;
                    self.0.version = Some(version);
                    if version != CURSOR_SCHEMA_VERSION {
                        return Err(de::Error::custom(format!("schema version {version}")));
                    }
                }
                "files" => map.next_value_seed(FilesSeed(&mut *self.0))?,
                "archivedFiles" => map.next_value_seed(ArchivedSeed(&mut *self.0))?,
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for FilesSeed<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for FilesSeed<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map of file cursors")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some((key, cursor)) = map.next_entry::<String, FileCursor>()? {
            self.0
                .add(Placement::Active(&key), cursor)
                .map_err(de::Error::custom)?;
        }
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for ArchivedSeed<'_, '_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for ArchivedSeed<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of archived file cursors")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(cursor) = seq.next_element::<FileCursor>()? {
            let ord = self.0.archived;
            self.0
                .add(Placement::Archived(ord), cursor)
                .map_err(de::Error::custom)?;
            self.0.archived += 1;
        }
        Ok(())
    }
}

/// Streams the legacy file at `path` into the (empty) tables inside the caller's transaction.
/// `Err` means it could not be read or written (retry later); bad content is [`ImportOutcome::Invalid`].
pub(super) fn import_legacy(conn: &Connection, path: &Path) -> Result<ImportOutcome, String> {
    let file = open_no_follow(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let head = reader
        .fill_buf()
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        reader.consume(3);
    }
    let mut importer = Importer {
        conn,
        version: None,
        active: HashMap::new(),
        archived: 0,
        events: 0,
        db_error: None,
    };
    let mut de = serde_json::Deserializer::from_reader(reader);
    let parsed = StoreSeed(&mut importer)
        .deserialize(&mut de)
        .and_then(|()| de.end());
    if let Some(err) = importer.db_error.take() {
        return Err(err);
    }
    if let Err(err) = parsed {
        if err.is_io() {
            return Err(format!("read {}: {err}", path.display()));
        }
        return Ok(ImportOutcome::Invalid(err.to_string()));
    }
    match importer.version {
        Some(CURSOR_SCHEMA_VERSION) => Ok(ImportOutcome::Imported {
            files: importer.active.len() + importer.archived,
            events: importer.events,
        }),
        Some(other) => Ok(ImportOutcome::Invalid(format!("schema version {other}"))),
        None => Ok(ImportOutcome::Invalid("missing schema version".to_owned())),
    }
}

fn db_io(err: rusqlite::Error) -> std::io::Error {
    std::io::Error::other(err)
}

fn write_cursor_json(
    w: &mut impl Write,
    conn: &Connection,
    id: i64,
    state: &str,
) -> std::io::Result<()> {
    let mut cursor: FileCursor = serde_json::from_str(state).map_err(std::io::Error::other)?;
    cursor.events = load_events(conn, id).map_err(db_io)?;
    serde_json::to_writer(&mut *w, &cursor).map_err(std::io::Error::other)
}

/// Writes the stored history as a legacy cursor file at `path` (atomic replace, `0600`), one cursor's
/// events in memory at a time, byte-compatible with `serde_json::to_vec(&CursorStore)`. Returns the new
/// file's fingerprint.
pub(super) fn export_checkpoint(
    conn: &Connection,
    path: &Path,
    cancel: &AtomicBool,
) -> std::io::Result<String> {
    if super::scanner::is_cancelled(cancel) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "usage ledger scan cancelled",
        ));
    }
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::other(
            "refusing to replace a symlinked cursor file",
        ));
    }
    write_file_atomic(path, |file| {
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        write!(w, "{{\"version\":{CURSOR_SCHEMA_VERSION},\"files\":{{")?;
        {
            let mut stmt = conn
                .prepare("SELECT id, file_key, state FROM cursors WHERE active = 1 ORDER BY file_key, id")
                .map_err(db_io)?;
            let mut rows = stmt.query([]).map_err(db_io)?;
            let mut first = true;
            while let Some(row) = rows.next().map_err(db_io)? {
                if super::scanner::is_cancelled(cancel) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "usage ledger scan cancelled",
                    ));
                }
                let id: i64 = row.get(0).map_err(db_io)?;
                let key: String = row.get(1).map_err(db_io)?;
                let state: String = row.get(2).map_err(db_io)?;
                if !first {
                    w.write_all(b",")?;
                }
                first = false;
                serde_json::to_writer(&mut w, &key).map_err(std::io::Error::other)?;
                w.write_all(b":")?;
                write_cursor_json(&mut w, conn, id, &state)?;
            }
        }
        w.write_all(b"}")?;
        {
            let mut stmt = conn
                .prepare("SELECT id, state FROM cursors WHERE active = 0 ORDER BY archived_ord, id")
                .map_err(db_io)?;
            let mut rows = stmt.query([]).map_err(db_io)?;
            let mut first = true;
            while let Some(row) = rows.next().map_err(db_io)? {
                if super::scanner::is_cancelled(cancel) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "usage ledger scan cancelled",
                    ));
                }
                let id: i64 = row.get(0).map_err(db_io)?;
                let state: String = row.get(1).map_err(db_io)?;
                w.write_all(if first { b",\"archivedFiles\":[" } else { b"," })?;
                first = false;
                write_cursor_json(&mut w, conn, id, &state)?;
            }
            if !first {
                w.write_all(b"]")?;
            }
        }
        w.write_all(b"}")?;
        w.flush()
    })?;
    legacy_fingerprint(path)?
        .ok_or_else(|| std::io::Error::other("checkpoint vanished after write"))
}
