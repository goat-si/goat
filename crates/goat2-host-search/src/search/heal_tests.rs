//! A damaged text index: repaired in place, made again when that fails, and never in the way of a shutdown.

use super::tests::World;
use super::*;
use goat2_thread_store::sqlite_space::FtsHealth;

fn text_hits(index: &SearchIndex, query: &str) -> Option<i64> {
    lock(&index.write)
        .query_row(
            "SELECT count(*) FROM message_search WHERE message_search MATCH ?1",
            [query],
            |row| row.get(0),
        )
        .ok()
}

fn add_messages(index: &SearchIndex) {
    let mut conn = lock(&index.write);
    let tx = conn.transaction().unwrap();
    for n in 0..300_i64 {
        let text = format!("penguin report {n} 펭귄 보고 {}", n * 7919);
        let bigrams = index_pairs(&tx, n, &text).unwrap();
        tx.execute(
            "INSERT INTO messages (rowid, thread_id, message_id, role, created_at, text, indexed, cjk_bigrams)
             VALUES (?1, 't', ?2, 'user', '2026-12-24T00:00:00Z', ?3, 1, ?4)",
            params![n, n.to_string(), text, bigrams],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO message_search (rowid, text) VALUES (?1, ?2)",
            params![n, text],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn damaged_records_are_filled_from_the_messages_with_their_pairs() {
    let mut world = World::new();
    let index = world.open();
    add_messages(&index);
    assert_eq!(
        index.heal(super::heal::START_CHECK).unwrap(),
        FtsHealth::Healthy
    );
    lock(&index.write)
        .execute_batch(
            "UPDATE message_search_data SET block = zeroblob(length(block)) WHERE id > 1000;
             UPDATE pair_search_data SET block = zeroblob(length(block)) WHERE id > 1000;",
        )
        .unwrap();
    assert_ne!(text_hits(&index, "penguin"), Some(300));

    assert_eq!(
        index.heal(super::heal::START_CHECK).unwrap(),
        FtsHealth::Repaired
    );
    assert_eq!(text_hits(&index, "penguin"), Some(300));
    let conn = lock(&index.write);
    let pairs = || -> i64 {
        conn.query_row("SELECT count(*) FROM pair_search", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(pairs(), 300);
    // The triggers are back: a removed message takes its pairs along.
    conn.execute("DELETE FROM messages WHERE rowid = 7", [])
        .unwrap();
    assert_eq!(pairs(), 299);
}

#[test]
fn an_index_beyond_repair_is_made_again_by_the_next_open() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    add_messages(&index);
    lock(&index.write)
        .execute(
            "INSERT INTO meta (key, value) VALUES (?1, '1')",
            [heal::META_DAMAGED],
        )
        .unwrap();
    drop(index);
    let index = SearchIndex::open(dir.path()).unwrap();
    assert!(!index.is_complete(), "the backfill fills the new file");
    assert_eq!(text_hits(&index, "penguin"), Some(0));
}

#[test]
fn a_stopped_index_does_not_start_a_repair() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    add_messages(&index);
    index.stop_backfill();
    assert_eq!(
        index.heal(super::heal::START_CHECK).unwrap(),
        FtsHealth::Stopped
    );
    assert_eq!(text_hits(&index, "penguin"), Some(300));
}

#[test]
fn damage_that_a_repair_does_not_end_makes_the_next_open_start_again() {
    let dir = tempfile::tempdir().unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    add_messages(&index);
    let marked = |index: &SearchIndex| -> bool {
        lock(&index.write)
            .prepare("SELECT 1 FROM meta WHERE key = ?1")
            .unwrap()
            .exists([heal::META_DAMAGED])
            .unwrap()
    };
    let damage = SearchError::Sql(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
        None,
    ));
    index.heal_after(&damage);
    assert!(!marked(&index), "the first report is repaired in place");
    assert_eq!(text_hits(&index, "penguin"), Some(300));
    index.heal_after(&damage);
    assert!(marked(&index));
}
