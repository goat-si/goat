//! Revisions of storage entries and the feed of their changes.
//!
//! SQLite triggers count the revisions, so a write by a build that does not know them counts too, and the
//! file keeps its schema version. A deleted key leaves its revision in `kv_floor`: a key made again
//! starts above it, so a writer that saw the old value can never take the new one for it.

use std::collections::VecDeque;
use std::sync::Mutex;

use goat2_contracts::ArtifactId;
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior};
use serde::Serialize;
use tokio::sync::watch;

use super::{ArtifactKv, CONFLICT_PREFIX, KvError, KvErrorCode, KvPut, error, sql};

const REVISIONS: &str = "
ALTER TABLE kv ADD COLUMN rev INTEGER NOT NULL DEFAULT 1;
CREATE TABLE kv_floor (rev INTEGER NOT NULL) STRICT;
INSERT INTO kv_floor (rev) VALUES (0);
CREATE TRIGGER kv_rev_insert AFTER INSERT ON kv BEGIN
  UPDATE kv SET rev = (SELECT rev FROM kv_floor) + 1 WHERE key = NEW.key;
END;
CREATE TRIGGER kv_rev_update AFTER UPDATE OF value ON kv WHEN NEW.rev = OLD.rev BEGIN
  UPDATE kv SET rev = OLD.rev + 1 WHERE key = NEW.key;
END;
CREATE TRIGGER kv_rev_delete AFTER DELETE ON kv BEGIN
  UPDATE kv_floor SET rev = max(rev, OLD.rev);
END;
";

/// Adds the revisions to a file that has none yet.
pub(super) fn ensure(conn: &mut Connection) -> Result<(), KvError> {
    let present = |conn: &Connection| {
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'kv_floor')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(sql)
    };
    if present(conn)? {
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    // Another connection may have added them while this one waited.
    if !present(&tx)? {
        tx.execute_batch(REVISIONS).map_err(sql)?;
    }
    tx.commit().map_err(sql)
}

fn checked(rev: i64) -> Result<u64, KvError> {
    u64::try_from(rev).map_err(|_| error(KvErrorCode::Corrupt, "invalid storage revision"))
}

/// The value of `key` and its revision. In one statement: another connection can write between two, and the caller
/// would save over that with the revision of a value it never saw.
pub(super) fn entry(conn: &Connection, key: &str) -> Result<Option<(String, u64)>, KvError> {
    let entry = "SELECT value, rev FROM kv WHERE key = ?1";
    let entry = conn.query_row(entry, [key], |row| Ok((row.get(0)?, row.get(1)?)));
    let entry = entry.optional().map_err(sql)?;
    entry
        .map(|(value, rev)| Ok((value, checked(rev)?)))
        .transpose()
}

/// The revision `key` has now; 0 when it is not there.
pub(super) fn current(conn: &Connection, key: &str) -> Result<u64, KvError> {
    let rev: i64 = conn
        .query_row(
            "SELECT coalesce((SELECT rev FROM kv WHERE key = ?1), 0)",
            [key],
            |row| row.get(0),
        )
        .map_err(sql)?;
    checked(rev)
}

/// Refuses a write whose caller saw another revision. `Some(0)`: the key must not be there yet.
pub(super) fn check(conn: &Connection, key: &str, expected: Option<u64>) -> Result<u64, KvError> {
    let now = current(conn, key)?;
    if expected.is_some_and(|expected| expected != now) {
        return Err(error(KvErrorCode::Conflict, "the storage entry changed"));
    }
    Ok(now)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KvOp {
    Set,
    Delete,
}

/// One committed change: which entry and who made it, never its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvChange {
    pub seq: u64,
    pub artifact_id: ArtifactId,
    pub key: String,
    /// The new revision, or the last one of a deleted key.
    pub rev: u64,
    pub op: KvOp,
    pub source: String,
}

/// Changes kept for readers that ask a little later.
const KEPT: usize = 1024;

pub struct KvChanges {
    kept: Mutex<VecDeque<KvChange>>,
    latest: watch::Sender<u64>,
}

impl Default for KvChanges {
    fn default() -> Self {
        Self {
            kept: Mutex::default(),
            latest: watch::Sender::new(0),
        }
    }
}

/// What happened to one artifact's storage after a reader's last position.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct KvNews {
    pub latest: u64,
    /// Changes were dropped or the host started again: the reader has to read its keys anew.
    pub missed: bool,
    pub changes: Vec<KvChange>,
}

impl KvChanges {
    pub(super) fn publish(&self, id: &ArtifactId, key: &str, rev: u64, op: KvOp, source: &str) {
        let mut kept = self.kept.lock().unwrap_or_else(|p| p.into_inner());
        let seq = *self.latest.borrow() + 1;
        if kept.len() == KEPT {
            kept.pop_front();
        }
        kept.push_back(KvChange {
            seq,
            artifact_id: id.clone(),
            key: key.to_owned(),
            rev,
            op,
            source: source.to_owned(),
        });
        self.latest.send_replace(seq);
    }

    /// The changes of `id` after position `after`.
    pub fn since(&self, id: &ArtifactId, after: u64) -> KvNews {
        let kept = self.kept.lock().unwrap_or_else(|p| p.into_inner());
        let latest = *self.latest.borrow();
        let oldest = kept.front().map_or(latest + 1, |change| change.seq);
        KvNews {
            latest,
            missed: after > latest || after + 1 < oldest,
            changes: kept
                .iter()
                .filter(|change| change.seq > after && change.artifact_id == *id)
                .cloned()
                .collect(),
        }
    }

    /// The position of the newest change; it moves with every change of any artifact.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.latest.subscribe()
    }
}

impl ArtifactKv {
    /// Keeps `put.value`, which lost against a newer one, beside its key and answers the copy's key.
    pub fn keep_conflict_copy(
        &self,
        id: &ArtifactId,
        put: KvPut<'_>,
        guard: &dyn Fn() -> bool,
    ) -> Result<String, KvError> {
        let mut at = (self.inner.clock)();
        loop {
            let room = usize::try_from(self.inner.limits.max_key_bytes)
                .unwrap_or(usize::MAX)
                .saturating_sub(CONFLICT_PREFIX.len() + 1 + at.to_string().len());
            let name = goat2_host_kit::primitives::truncate_utf8_bytes(put.key, room);
            let copy = format!("{CONFLICT_PREFIX}{name}/{at}");
            let fresh = KvPut {
                key: &copy,
                expected_rev: Some(0),
                ..put
            };
            match self.put(id, fresh, guard) {
                Ok(_) => return Ok(copy),
                // Another copy of the same millisecond.
                Err(e) if e.code == KvErrorCode::Conflict => at += 1,
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::artifacts::kv::KvLimits;

    fn open(dir: &tempfile::TempDir) -> ArtifactKv {
        let limits = KvLimits {
            min_free_disk_bytes: 0,
            max_writes_per_minute: u32::MAX,
            ..KvLimits::default()
        };
        ArtifactKv::new(dir.path().join("kv"), limits, Arc::new(|| 1))
    }

    fn fixture() -> (tempfile::TempDir, ArtifactKv, ArtifactId) {
        let dir = tempfile::tempdir().unwrap();
        let kv = open(&dir);
        (dir, kv, ArtifactId::new(format!("art_{}", "a".repeat(32))))
    }

    /// Another connection writes all the time, each time the number of its write. What a reader gets has the revision
    /// of its own value, so what it saves cannot undo a write it never saw.
    #[test]
    fn a_value_comes_with_its_own_revision() {
        let (dir, writer, id) = fixture();
        let reader = open(&dir);
        writer.set(&id, "n", "1").unwrap();
        std::thread::scope(|threads| {
            let write = |n: u32| writer.set(&id, "n", &n.to_string()).unwrap();
            let writes = threads.spawn(move || (2..=400).for_each(write));
            while !writes.is_finished() {
                let (value, rev) = reader.get_with_rev(&id, "n").unwrap().unwrap();
                assert_eq!(value, rev.to_string());
            }
        });
    }

    /// Two writers that saw the same revision: the second writes nothing, and its value can be kept
    /// beside the key. A key deleted and made again does not take the old revision back.
    #[test]
    fn a_write_over_another_revision_is_a_conflict_and_can_keep_a_copy() {
        let (_dir, kv, id) = fixture();
        let conflict = |e: KvError| e.code;
        assert_eq!(kv.set_with_rev(&id, "doc", "one", Some(0)).unwrap(), 1);
        assert_eq!(kv.set_with_rev(&id, "doc", "two", Some(1)).unwrap(), 2);
        assert_eq!(
            kv.set_with_rev(&id, "doc", "late", Some(1))
                .map_err(conflict),
            Err(KvErrorCode::Conflict)
        );
        assert_eq!(
            kv.get_with_rev(&id, "doc").unwrap(),
            Some(("two".into(), 2))
        );
        let lost = KvPut {
            key: "doc",
            value: "late",
            expected_rev: Some(1),
            source: "frame",
        };
        let copy = kv.keep_conflict_copy(&id, lost, &|| true).unwrap();
        assert_eq!(copy, "conflict/doc/1");
        assert_eq!(
            kv.keep_conflict_copy(&id, lost, &|| true).unwrap(),
            "conflict/doc/2"
        );
        assert_eq!(kv.get(&id, &copy).unwrap().as_deref(), Some("late"));

        let delete = |rev| kv.delete_guarded(&id, "doc", Some(rev), "frame", &|| true);
        assert_eq!(delete(1).map_err(conflict), Err(KvErrorCode::Conflict));
        assert!(delete(2).unwrap());
        assert_eq!(kv.set_with_rev(&id, "doc", "new", None).unwrap(), 3);

        let news = kv.changes().since(&id, 0);
        let doc: Vec<_> = (news.changes.iter())
            .filter(|c| c.key == "doc")
            .map(|c| (c.op, c.rev, c.source.as_str()))
            .collect();
        assert_eq!(
            doc,
            [
                (KvOp::Set, 1, "host"),
                (KvOp::Set, 2, "host"),
                (KvOp::Delete, 2, "frame"),
                (KvOp::Set, 3, "host"),
            ]
        );
        assert!(!news.missed);
        assert!(kv.changes().since(&id, news.latest + 1).missed);
    }

    /// A file of a build without revisions keeps its values at revision 1, and that build's own
    /// writes still count afterwards.
    #[test]
    fn a_file_without_revisions_gets_them_and_an_older_build_still_counts() {
        let (dir, kv, id) = fixture();
        std::fs::create_dir(dir.path().join("kv")).unwrap();
        let older = Connection::open(dir.path().join(format!("kv/{id}.sqlite"))).unwrap();
        older
            .execute_batch(
                "CREATE TABLE kv (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, updated_at_ms INTEGER NOT NULL) STRICT;
                 INSERT INTO kv VALUES ('k', 'old', 1); PRAGMA user_version = 1;",
            )
            .unwrap();
        assert_eq!(kv.get_with_rev(&id, "k").unwrap(), Some(("old".into(), 1)));
        older
            .execute("INSERT INTO kv (key, value, updated_at_ms) VALUES ('k', 'again', 2) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms", [])
            .unwrap();
        assert_eq!(
            kv.set_with_rev(&id, "k", "lost", Some(1)).unwrap_err().code,
            KvErrorCode::Conflict
        );
        assert_eq!(kv.set_with_rev(&id, "k", "new", Some(2)).unwrap(), 3);
    }
}
