use std::fs;
use std::path::Path;

use super::super::{INDEX_DB_FILE, get_meta, set_meta};
use super::*;
use crate::paths::INDEX_DIR;

fn doc(path: &str, content: &str) -> IndexDoc {
    IndexDoc {
        path: path.to_owned(),
        kind: "concept".to_owned(),
        revision: format!("rev-{content}"),
        updated_at: "2026-12-27T00:00:00Z".to_owned(),
        bytes: content.len() as u64,
        content: content.to_owned(),
    }
}

fn docs() -> Vec<IndexDoc> {
    (0..6)
        .map(|i| {
            doc(
                &format!("concepts/c{i}.md"),
                &format!("ordinary text number {i}"),
            )
        })
        .collect()
}

fn conn(index: &MemoryIndex) -> &Connection {
    index.conn.as_ref().expect("open index")
}

/// Every stored field of both tables.
pub(crate) fn contents(index: &MemoryIndex) -> Vec<Vec<String>> {
    [
        "SELECT path, kind, revision, updated_at, CAST(bytes AS TEXT), content FROM docs ORDER BY path",
        "SELECT path, body FROM docs_fts ORDER BY path, body",
    ]
    .iter()
    .flat_map(|sql| {
        let mut stmt = conn(index).prepare(sql).unwrap();
        let columns = stmt.column_count();
        stmt.query_map([], |r| (0..columns).map(|c| r.get(c)).collect())
            .unwrap()
            .collect::<Result<Vec<Vec<String>>, _>>()
            .unwrap()
    })
    .collect()
}

/// Marks the database file: a rebuild deletes the file and the mark with it.
pub(crate) fn mark(index: &MemoryIndex) {
    set_meta(conn(index), "kept", "yes").unwrap();
}

pub(crate) fn was_rebuilt(index: &MemoryIndex) -> bool {
    get_meta(conn(index), "kept").unwrap().is_none()
}

fn found(index: &mut MemoryIndex, term: &str) -> Vec<String> {
    let mut paths: Vec<String> = index
        .query_fts(term, 50)
        .unwrap()
        .into_iter()
        .map(|c| c.path)
        .collect();
    paths.sort();
    paths
}

fn built(root: &Path) -> MemoryIndex {
    let mut index = MemoryIndex::open(root, true).unwrap();
    index.rebuild(&docs()).unwrap();
    mark(&index);
    index
}

fn assert_like_a_rebuild(index: &MemoryIndex, docs: &[IndexDoc]) {
    let other = tempfile::tempdir().unwrap();
    let mut fresh = MemoryIndex::open(other.path(), true).unwrap();
    fresh.rebuild(docs).unwrap();
    assert_eq!(contents(index), contents(&fresh));
}

#[test]
fn only_the_rows_that_differ_are_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = built(dir.path());
    let rowids = |index: &MemoryIndex| -> Vec<(i64, String)> {
        let mut stmt = conn(index)
            .prepare("SELECT rowid, path FROM docs_fts ORDER BY rowid")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let before = rowids(&index);
    let writes = index.total_writes();
    let mut edited = docs();
    edited[2] = doc("concepts/c2.md", "a rewritten paragraph");
    edited.remove(4);
    edited.push(doc("concepts/new.md", "a brand new paragraph"));

    assert_eq!(index.refresh(&edited).unwrap().0, 6);
    assert!(!was_rebuilt(&index));
    assert_eq!(index.total_writes() - writes, 3);
    let kept: Vec<_> = before
        .into_iter()
        .filter(|(_, p)| p != "concepts/c2.md" && p != "concepts/c4.md")
        .collect();
    assert_eq!(rowids(&index)[..kept.len()], kept, "unchanged rows moved");
    assert_like_a_rebuild(&index, &edited);
    assert_eq!(found(&mut index, "rewritten"), ["concepts/c2.md"]);
    assert_eq!(found(&mut index, "brand"), ["concepts/new.md"]);
    assert_eq!(found(&mut index, "ordinary").len(), 4);
}

#[test]
fn a_refresh_without_differences_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = built(dir.path());
    let other = Connection::open(dir.path().join(INDEX_DIR).join(INDEX_DB_FILE)).unwrap();
    let seen = |c: &Connection| -> i64 {
        c.query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap()
    };
    let (writes, version) = (index.total_writes(), seen(&other));
    index.refresh(&docs()).unwrap();
    assert_eq!(index.total_writes(), writes);
    assert_eq!(seen(&other), version, "another connection sees a commit");
}

#[test]
fn a_new_time_or_kind_updates_the_row_and_keeps_its_terms() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = built(dir.path());
    let mut touched = docs();
    touched[0].updated_at = "2027-01-01T00:00:00Z".to_owned();
    touched[1].kind = "project".to_owned();
    index.refresh(&touched).unwrap();
    assert!(!was_rebuilt(&index));
    assert_like_a_rebuild(&index, &touched);
}

#[test]
fn readable_rows_with_wrong_content_are_repaired() {
    for damage in [
        "UPDATE docs SET content = 'forgotten words' WHERE path = 'concepts/c1.md'",
        "UPDATE docs SET bytes = 1 WHERE path = 'concepts/c1.md'",
        "UPDATE docs_fts SET body = 'forgotten words' WHERE path = 'concepts/c1.md'",
        "INSERT INTO docs_fts (path, body) VALUES ('concepts/gone.md', 'forgotten words')",
        "INSERT INTO docs_fts (path, body) SELECT path, body FROM docs_fts WHERE path = 'concepts/c1.md'",
        "DELETE FROM docs_fts WHERE path = 'concepts/c1.md'",
        "DELETE FROM docs WHERE path = 'concepts/c1.md'",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut index = built(dir.path());
        conn(&index).execute(damage, []).unwrap();
        index.refresh(&docs()).unwrap();
        assert!(!was_rebuilt(&index), "{damage}");
        assert_like_a_rebuild(&index, &docs());
        assert!(found(&mut index, "forgotten").is_empty(), "{damage}");
        assert_eq!(found(&mut index, "ordinary").len(), 6, "{damage}");
    }
}

#[test]
fn a_damaged_term_index_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let index = built(dir.path());
    // The rows stay readable and equal; only the terms are gone.
    conn(&index)
        .execute("DELETE FROM docs_fts_data WHERE id > 10", [])
        .unwrap();
    drop(index);
    let mut index = MemoryIndex::open(dir.path(), true).unwrap();
    index.refresh(&docs()).unwrap();
    assert!(was_rebuilt(&index));
    assert_eq!(found(&mut index, "ordinary").len(), 6);
}

#[test]
fn a_missing_stale_or_unreadable_index_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = MemoryIndex::open(dir.path(), true).unwrap();
    assert_eq!(index.state(), MemoryIndexState::Stale);
    index.refresh(&docs()).unwrap();
    assert_eq!(found(&mut index, "ordinary").len(), 6);

    mark(&index);
    index.set_state(MemoryIndexState::Stale, Some("test".to_owned()));
    index.refresh(&docs()).unwrap();
    assert!(was_rebuilt(&index));
    drop(index);

    let db = dir.path().join(INDEX_DIR).join(INDEX_DB_FILE);
    fs::write(
        &db,
        b"not a database, long enough to be read as a header".repeat(4),
    )
    .unwrap();
    let mut index = MemoryIndex::open(dir.path(), true).unwrap();
    assert_eq!(index.state(), MemoryIndexState::Error);
    index.refresh(&docs()).unwrap();
    assert_eq!(index.state(), MemoryIndexState::Ready);
    assert_eq!(found(&mut index, "ordinary").len(), 6);
}

#[test]
fn many_changed_texts_are_rebuilt_and_a_few_are_not() {
    let many = |version: usize, changed: usize| -> Vec<IndexDoc> {
        (0..40)
            .map(|i| {
                let v = if i < changed { version } else { 0 };
                doc(
                    &format!("concepts/c{i}.md"),
                    &format!("ordinary text {i} version {v}"),
                )
            })
            .collect()
    };
    let dir = tempfile::tempdir().unwrap();
    let mut index = MemoryIndex::open(dir.path(), true).unwrap();
    index.rebuild(&many(0, 0)).unwrap();
    mark(&index);
    index.refresh(&many(1, ROW_WRITES_MIN)).unwrap();
    assert!(!was_rebuilt(&index));
    let docs = many(2, ROW_WRITES_MIN + 1);
    index.refresh(&docs).unwrap();
    assert!(was_rebuilt(&index));
    assert_like_a_rebuild(&index, &docs);
}

#[test]
fn an_index_another_connection_writes_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = built(dir.path());
    conn(&index)
        .busy_timeout(std::time::Duration::from_millis(20))
        .unwrap();
    let writer = Connection::open(dir.path().join(INDEX_DIR).join(INDEX_DB_FILE)).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut edited = docs();
    edited[2] = doc("concepts/c2.md", "a rewritten paragraph");
    assert!(index.refresh(&edited).unwrap_err().is_index_locked());
    assert_eq!(index.state(), MemoryIndexState::Ready);
    writer.execute_batch("ROLLBACK").unwrap();

    index.refresh(&edited).unwrap();
    assert!(!was_rebuilt(&index));
    assert_like_a_rebuild(&index, &edited);
}

#[test]
fn a_full_disk_leaves_the_index_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = built(dir.path());
    let pages: i64 = conn(&index)
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    let limit = |index: &MemoryIndex, pages: i64| {
        conn(index)
            .query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))
            .unwrap();
    };
    limit(&index, pages);
    let mut edited = docs();
    edited[2] = doc("concepts/c2.md", &"a much longer paragraph ".repeat(20_000));
    let err = index.refresh(&edited).unwrap_err();
    assert!(!err.is_index_locked(), "{err}");
    assert_like_a_rebuild(&index, &docs());

    limit(&index, 1_000_000);
    index.refresh(&edited).unwrap();
    assert_like_a_rebuild(&index, &edited);
}

/// Holds the whole database, so that not even a read of another connection works.
fn lock_out(root: &Path) -> Connection {
    let other = Connection::open(root.join(INDEX_DIR).join(INDEX_DB_FILE)).unwrap();
    other
        .execute_batch(
            "PRAGMA journal_mode = DELETE; PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;",
        )
        .unwrap();
    other
}

#[test]
fn an_index_that_cannot_be_read_or_opened_for_a_moment_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut index = built(dir.path());
    let mut edited = docs();
    edited[2] = doc("concepts/c2.md", "a rewritten paragraph");

    // Already open: the health check fails, not the refresh.
    conn(&index)
        .execute_batch("PRAGMA journal_mode = DELETE")
        .unwrap();
    conn(&index)
        .busy_timeout(std::time::Duration::from_millis(20))
        .unwrap();
    let other = lock_out(dir.path());
    assert!(index.refresh(&edited).unwrap_err().is_index_locked());
    drop(other);
    index.refresh(&edited).unwrap();
    assert!(!was_rebuilt(&index));
    assert_like_a_rebuild(&index, &edited);

    // Locked while the host opens it.
    drop(index);
    let other = lock_out(dir.path());
    let mut index = MemoryIndex::open(dir.path(), true).unwrap();
    assert_eq!(index.state(), MemoryIndexState::Error);
    assert!(index.refresh(&docs()).unwrap_err().is_index_locked());
    drop(other);
    index.refresh(&docs()).unwrap();
    assert!(!was_rebuilt(&index));
    assert_like_a_rebuild(&index, &docs());
}
