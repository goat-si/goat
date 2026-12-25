//! Content search over the latest versions (`artifact_fts`, prefix words, SQLite's `unicode61`) and
//! the stored summaries. Both are written in the transaction that makes a version the latest, and
//! by the sweep for artifacts older than the index.

use goat2_contracts::ArtifactKind;
use rusqlite::{Connection, OptionalExtension as _, Transaction, params};

use super::sqlite::sql;
use super::{ArtifactStoreError, extract};

/// Most text of one version the index takes, in bytes.
const MAX_BODY_BYTES: usize = 256 * 1024;
/// Index pages one merge step may write.
const MERGE_PAGES: i64 = 64;

/// What the index and the lists keep of one version, made before any lock is taken.
#[derive(Default)]
pub(super) struct Digest {
    body: String,
    summary: String,
    truncated: bool,
}

impl Digest {
    pub(super) fn new(kind: &ArtifactKind, text: &str) -> Self {
        let (body, _) = extract::plain_text(kind, text, MAX_BODY_BYTES);
        let (summary, truncated) = extract::summary(kind, text);
        // The index matches lower case itself, but not the characters lower-casing composes anew.
        Self {
            body: super::schema_v5::title_key(&body),
            summary,
            truncated,
        }
    }
}

/// Most words one search uses; of more, the longest, which leave the fewest artifacts.
const MAX_WORDS: usize = 16;

/// The artifacts whose latest version holds every word of a [match_expression].
pub(super) const MATCHES: &str = "artifact_id IN (SELECT d.artifact_id FROM artifact_fts JOIN artifact_search_docs d ON d.doc_id = artifact_fts.rowid WHERE artifact_fts MATCH ?)";

/// The FTS5 expression for `words` (already in the form of `title_key`): each one quoted, matched
/// as a prefix, all required. `None` when nothing in them can be searched, such as punctuation.
pub(super) fn match_expression(words: &[String]) -> Option<String> {
    let mut parts: Vec<String> = words
        .iter()
        .flat_map(|word| word.split(|c: char| !c.is_alphanumeric()))
        .filter(|part| !part.is_empty())
        .map(|part| format!("\"{part}\"*"))
        .collect();
    parts.sort_unstable();
    parts.dedup();
    parts.sort_by_key(|part| std::cmp::Reverse(part.len()));
    parts.truncate(MAX_WORDS);
    (!parts.is_empty()).then(|| parts.join(" AND "))
}

/// Makes `digest` the one document of the artifact, for its latest version `version_id`.
pub(super) fn store_digest(
    tx: &Transaction<'_>,
    artifact_id: &str,
    version_id: &str,
    digest: &Digest,
) -> Result<(), ArtifactStoreError> {
    let doc: Option<i64> = tx
        .prepare_cached("SELECT doc_id FROM artifact_search_docs WHERE artifact_id = ?1")
        .and_then(|mut stmt| stmt.query_row([artifact_id], |r| r.get(0)).optional())
        .map_err(sql)?;
    let doc = match doc {
        Some(doc) => {
            tx.prepare_cached("DELETE FROM artifact_fts WHERE rowid = ?1")
                .and_then(|mut stmt| stmt.execute([doc]))
                .map_err(sql)?;
            tx.prepare_cached("UPDATE artifact_search_docs SET version_id = ?2 WHERE doc_id = ?1")
                .and_then(|mut stmt| stmt.execute(params![doc, version_id]))
                .map_err(sql)?;
            doc
        }
        None => {
            tx.prepare_cached(
                "INSERT INTO artifact_search_docs (artifact_id, version_id) VALUES (?1, ?2)",
            )
            .and_then(|mut stmt| stmt.execute([artifact_id, version_id]))
            .map_err(sql)?;
            tx.last_insert_rowid()
        }
    };
    tx.prepare_cached("INSERT INTO artifact_fts (rowid, body) VALUES (?1, ?2)")
        .and_then(|mut stmt| stmt.execute(params![doc, digest.body]))
        .map_err(sql)?;
    tx.prepare_cached("INSERT INTO artifact_previews (artifact_id, version_id, body, truncated) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (artifact_id) DO UPDATE SET version_id = excluded.version_id, body = excluded.body, truncated = excluded.truncated")
        .and_then(|mut stmt| {
            stmt.execute(params![artifact_id, version_id, digest.summary, digest.truncated])
        })
        .map_err(sql)?;
    Ok(())
}

/// The stored summary of a version, when it is an indexed latest one.
pub(super) fn stored_summary(
    conn: &Connection,
    version_id: &str,
    artifact_id: &str,
) -> Result<Option<(String, bool)>, ArtifactStoreError> {
    conn.prepare_cached(
        "SELECT body, truncated FROM artifact_previews WHERE artifact_id = ?1 AND version_id = ?2",
    )
    .and_then(|mut stmt| {
        stmt.query_row([artifact_id, version_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
    })
    .map_err(sql)
}

/// One bounded step that rewrites index segments without the words of deleted and replaced
/// documents. The first step (`started` is `None`) begins a merge of every segment. Answers what
/// the next step takes, or `None` at the end.
///
/// A document deleted while the merge runs may have its words in the part already written, so the
/// index counts as clean only when `search_dirty` still is what it was at the start. Otherwise the
/// next sweep merges again.
pub(super) fn merge_step(
    tx: &Transaction<'_>,
    started: Option<i64>,
) -> Result<Option<i64>, ArtifactStoreError> {
    let dirty: i64 = tx
        .query_row("SELECT search_dirty FROM store_totals", [], |r| r.get(0))
        .map_err(sql)?;
    if dirty == 0 {
        return Ok(None);
    }
    let before = tx.total_changes();
    let pages = if started.is_none() {
        -MERGE_PAGES
    } else {
        MERGE_PAGES
    };
    tx.execute(
        "INSERT INTO artifact_fts (artifact_fts, rank) VALUES ('merge', ?1)",
        [pages],
    )
    .map_err(sql)?;
    let started = started.unwrap_or(dirty);
    // SQLite's own test for a finished merge: the command itself counts as one change.
    if tx.total_changes() - before >= 2 {
        return Ok(Some(started));
    }
    tx.execute(
        "UPDATE store_totals SET search_dirty = 0 WHERE search_dirty = ?1",
        [started],
    )
    .map_err(sql)?;
    Ok(None)
}
