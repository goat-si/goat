//! Schema 5: the host library of 100,000 artifacts (`docs/design/artifacts-library.md`). One
//! transaction adds the columns, their indexes, the running totals and the content search tables.

use rusqlite::{Transaction, params};
use unicode_normalization::UnicodeNormalization as _;

use super::sqlite::sql;
use super::{ArtifactStoreError, FailPoint};

/// The form titles are sorted and searched in: NFKC, lower case, NFKC again (lower-casing can
/// leave a decomposed character behind).
pub(super) fn title_key(title: &str) -> String {
    let folded = title.nfkc().collect::<String>().to_lowercase();
    folded.nfkc().collect()
}

const COLUMNS: &str = "
ALTER TABLE artifacts ADD COLUMN title_key TEXT NOT NULL DEFAULT '';
ALTER TABLE artifacts ADD COLUMN purpose TEXT NOT NULL DEFAULT 'other';
ALTER TABLE artifacts ADD COLUMN purpose_source TEXT NOT NULL DEFAULT 'rule';
ALTER TABLE artifacts ADD COLUMN purpose_rule TEXT;
ALTER TABLE artifacts ADD COLUMN source_kind TEXT;
ALTER TABLE artifacts ADD COLUMN source_id TEXT;
ALTER TABLE artifacts ADD COLUMN archived_at_ms INTEGER;
ALTER TABLE artifacts ADD COLUMN last_opened_at_ms INTEGER;
UPDATE artifacts SET source_kind = 'thread', source_id = thread_id WHERE thread_id IS NOT NULL;
";

/// Each library query names one of these with `INDEXED BY` (library.rs). Every index carries all
/// filter columns, so a filter that matches little reads index entries only. The title and created
/// ones cover archived rows too, so the archived view sorts by them without a sort step.
///
/// The triggers keep `store_totals` in the transaction of every change. Nothing writes these
/// tables with `OR REPLACE`, whose implicit deletes fire no trigger.
const TABLES: &str = "
CREATE INDEX lib_updated ON artifacts(updated_at_ms DESC, artifact_id DESC, title_key, kind, purpose, project_id, thread_id, source_kind, starred, last_opened_at_ms) WHERE archived_at_ms IS NULL;
CREATE INDEX lib_kind ON artifacts(kind, updated_at_ms DESC, artifact_id DESC, title_key, purpose, project_id, thread_id, source_kind, starred, last_opened_at_ms) WHERE archived_at_ms IS NULL;
CREATE INDEX lib_purpose ON artifacts(purpose, updated_at_ms DESC, artifact_id DESC, title_key, kind, project_id, thread_id, source_kind, starred, last_opened_at_ms) WHERE archived_at_ms IS NULL;
CREATE INDEX lib_project ON artifacts(project_id, updated_at_ms DESC, artifact_id DESC, title_key, kind, purpose, thread_id, source_kind, starred, last_opened_at_ms) WHERE archived_at_ms IS NULL;
CREATE INDEX lib_thread ON artifacts(thread_id, updated_at_ms DESC, artifact_id DESC, title_key, kind, purpose, project_id, source_kind, starred, last_opened_at_ms) WHERE archived_at_ms IS NULL;
CREATE INDEX lib_starred ON artifacts(updated_at_ms DESC, artifact_id DESC, title_key, kind, purpose, project_id, thread_id, source_kind, last_opened_at_ms) WHERE starred = 1 AND archived_at_ms IS NULL;
CREATE INDEX lib_opened ON artifacts(last_opened_at_ms DESC, artifact_id DESC, title_key, kind, purpose, project_id, thread_id, source_kind, starred) WHERE last_opened_at_ms IS NOT NULL AND archived_at_ms IS NULL;
CREATE INDEX lib_archived ON artifacts(archived_at_ms DESC, artifact_id DESC, title_key, kind, purpose, project_id, thread_id, source_kind, starred, last_opened_at_ms) WHERE archived_at_ms IS NOT NULL;
CREATE INDEX lib_title ON artifacts(title_key, artifact_id, kind, purpose, project_id, thread_id, source_kind, starred, last_opened_at_ms, archived_at_ms);
CREATE INDEX lib_created ON artifacts(created_at_ms DESC, artifact_id DESC, title_key, kind, purpose, project_id, thread_id, source_kind, starred, last_opened_at_ms, archived_at_ms);

CREATE TABLE store_totals (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    artifacts INTEGER NOT NULL,
    committed_bytes INTEGER NOT NULL,
    reserved_bytes INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    -- Artifacts in the content index; fewer than `artifacts` while the backfill runs.
    search_docs INTEGER NOT NULL,
    -- Documents deleted or replaced since the content index was last merged; their words still
    -- sit in its segments.
    search_dirty INTEGER NOT NULL
) STRICT;
INSERT INTO store_totals SELECT 1,
    (SELECT COUNT(*) FROM artifacts),
    (SELECT COALESCE(SUM(stored_bytes), 0) FROM blobs),
    (SELECT COALESCE(SUM(stored_bytes), 0) FROM pending_blob_writes),
    1, 0, 0;
CREATE TRIGGER totals_artifact_insert AFTER INSERT ON artifacts BEGIN
    UPDATE store_totals SET artifacts = artifacts + 1, revision = revision + 1;
END;
CREATE TRIGGER totals_artifact_update AFTER UPDATE ON artifacts BEGIN
    UPDATE store_totals SET revision = revision + 1;
END;
CREATE TRIGGER totals_version_pin AFTER UPDATE OF pinned ON artifact_versions BEGIN
    UPDATE store_totals SET revision = revision + 1;
END;
CREATE TRIGGER totals_blob_insert AFTER INSERT ON blobs BEGIN
    UPDATE store_totals SET committed_bytes = committed_bytes + NEW.stored_bytes;
END;
CREATE TRIGGER totals_blob_update AFTER UPDATE OF stored_bytes ON blobs BEGIN
    UPDATE store_totals SET committed_bytes = committed_bytes + NEW.stored_bytes - OLD.stored_bytes;
END;
CREATE TRIGGER totals_blob_delete AFTER DELETE ON blobs BEGIN
    UPDATE store_totals SET committed_bytes = committed_bytes - OLD.stored_bytes;
END;
CREATE TRIGGER totals_pending_insert AFTER INSERT ON pending_blob_writes BEGIN
    UPDATE store_totals SET reserved_bytes = reserved_bytes + NEW.stored_bytes;
END;
CREATE TRIGGER totals_pending_update AFTER UPDATE OF stored_bytes ON pending_blob_writes BEGIN
    UPDATE store_totals SET reserved_bytes = reserved_bytes + NEW.stored_bytes - OLD.stored_bytes;
END;
CREATE TRIGGER totals_pending_delete AFTER DELETE ON pending_blob_writes BEGIN
    UPDATE store_totals SET reserved_bytes = reserved_bytes - OLD.stored_bytes;
END;

CREATE TABLE artifact_previews (
    artifact_id TEXT PRIMARY KEY NOT NULL,
    version_id TEXT NOT NULL,
    body TEXT NOT NULL,
    truncated INTEGER NOT NULL
) STRICT;
CREATE TABLE artifact_search_docs (
    doc_id INTEGER PRIMARY KEY,
    artifact_id TEXT NOT NULL UNIQUE,
    version_id TEXT NOT NULL
) STRICT;
CREATE VIRTUAL TABLE artifact_fts USING fts5(body, content='', contentless_delete=1, tokenize='unicode61', prefix='2 3');
CREATE TRIGGER totals_doc_insert AFTER INSERT ON artifact_search_docs BEGIN
    UPDATE store_totals SET search_docs = search_docs + 1, revision = revision + 1;
END;
CREATE TRIGGER totals_doc_update AFTER UPDATE ON artifact_search_docs BEGIN
    UPDATE store_totals SET search_dirty = search_dirty + 1, revision = revision + 1;
END;
CREATE TRIGGER totals_doc_delete AFTER DELETE ON artifact_search_docs BEGIN
    UPDATE store_totals SET search_docs = search_docs - 1, search_dirty = search_dirty + 1;
END;
CREATE TRIGGER library_artifact_delete AFTER DELETE ON artifacts BEGIN
    UPDATE store_totals SET artifacts = artifacts - 1, revision = revision + 1;
    DELETE FROM artifact_fts WHERE rowid = (SELECT doc_id FROM artifact_search_docs WHERE artifact_id = OLD.artifact_id);
    DELETE FROM artifact_search_docs WHERE artifact_id = OLD.artifact_id;
    DELETE FROM artifact_previews WHERE artifact_id = OLD.artifact_id;
END;
";

/// Moves schema 4 to 5 inside the caller's transaction.
pub(super) fn apply(
    tx: &Transaction<'_>,
    fail: &dyn Fn(FailPoint) -> Result<(), ArtifactStoreError>,
) -> Result<(), ArtifactStoreError> {
    tx.execute_batch(COLUMNS).map_err(sql)?;
    let titles: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare("SELECT artifact_id, title FROM artifacts")
            .map_err(sql)?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    let mut set = tx
        .prepare("UPDATE artifacts SET title_key = ?2 WHERE artifact_id = ?1")
        .map_err(sql)?;
    for (id, title) in titles {
        set.execute(params![id, title_key(&title)]).map_err(sql)?;
    }
    drop(set);
    fail(FailPoint::DuringMigration)?;
    tx.execute_batch(TABLES).map_err(sql)
}

/// Takes a database back to schema 4, for the tests that start from an older store.
#[cfg(test)]
pub(super) fn undo(conn: &rusqlite::Connection) {
    let names = |kind: &str| -> Vec<String> {
        conn.prepare("SELECT name FROM sqlite_schema WHERE type = ?1 AND (name GLOB 'lib_*' OR name GLOB 'totals_*' OR name = 'library_artifact_delete')")
            .unwrap()
            .query_map([kind], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    for kind in ["trigger", "index"] {
        for name in names(kind) {
            conn.execute_batch(&format!("DROP {kind} {name};")).unwrap();
        }
    }
    conn.execute_batch(
        "DROP TABLE artifact_fts; DROP TABLE artifact_search_docs; DROP TABLE artifact_previews; DROP TABLE store_totals;",
    )
    .unwrap();
    for column in [
        "title_key",
        "purpose",
        "purpose_source",
        "purpose_rule",
        "source_kind",
        "source_id",
        "archived_at_ms",
        "last_opened_at_ms",
    ] {
        conn.execute_batch(&format!("ALTER TABLE artifacts DROP COLUMN {column};"))
            .unwrap();
    }
    conn.pragma_update(None, "user_version", 4).unwrap();
}
