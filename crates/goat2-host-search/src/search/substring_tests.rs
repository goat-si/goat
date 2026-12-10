//! Substring search inside Korean compounds, the trigram tokenizer guard on open, and the
//! defensive connection settings.
//!
//! Korean writes compounds and particles without spaces ("하위스레드", "안티그래비티",
//! "스레드를"), so a two- or three-syllable Hangul query must match inside a word. Latin keeps
//! v1's rule that a word shorter than four letters starts a word ("fts" never hits "drafts").

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::tests::World;
use super::{SearchIndex, SearchRequest};
use crate::store::ThreadStore;

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

/// Hangul substrings of two and three syllables inside a compound are found in messages and
/// titles, in the middle and at the end of the word.
#[test]
fn hangul_substrings_inside_a_compound_match_messages_and_titles() {
    let mut w = World::new();
    let msg = w.thread("msg", "untitled", None);
    w.say(
        &msg,
        "안티그래비티 문서를 정리했어요",
        Some("하위스레드로 나눴습니다"),
    );
    let _title = w.thread("title", "하위스레드 정리", None);
    let _other = w.thread("other", "다른 일", None);
    for query in ["래비", "비티", "티그", "그래비티"] {
        assert_eq!(w.find(query), vec!["msg".to_owned()], "{query}");
    }
    for query in ["스레드", "위스레", "레드"] {
        assert_eq!(
            sorted(w.find(query)),
            vec!["msg".to_owned(), "title".to_owned()],
            "{query}"
        );
    }
    // A particle attached to the end of a word.
    assert_eq!(w.find("문서"), vec!["msg".to_owned()]);
    assert!(w.find("드를").is_empty());
}

/// A word-start hit still grades above a mid-word one: the snippet starts at the whole word.
#[test]
fn a_whole_hangul_word_still_wins_the_snippet_over_a_mid_word_hit() {
    let mut w = World::new();
    let t = w.thread("t", "untitled", None);
    w.say(&t, "하위스레드 이야기", None);
    w.say(&t, "스레드 이야기", None);
    let found = w.search(SearchRequest {
        query: "스레드".into(),
        limit: 50,
        ..SearchRequest::default()
    });
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].snippet, "스레드 이야기");
}

/// English keeps v1's word rules: partial identifiers of four or more letters match inside a
/// word, shorter ones only at a word start.
#[test]
fn latin_short_words_still_start_a_word_and_identifiers_match_inside() {
    let mut w = World::new();
    let t = w.thread("ident", "fix DirectCdpTransport bug", None);
    w.say(&t, "saved two drafts", None);
    for query in ["DirectCdp", "irectCdp", "CdpTrans", "ctCd", "Cdp"] {
        assert_eq!(w.find(query), vec!["ident".to_owned()], "{query}");
    }
    assert!(w.find("fts").is_empty());
    assert!(w.find("ect").is_empty());
}

fn wait_complete(index: &SearchIndex) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !index.is_complete() {
        assert!(Instant::now() < deadline, "backfill did not finish in 10 s");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn message_search_sql(index: &SearchIndex) -> String {
    super::lock(&index.write)
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'message_search'",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

/// Replaces the trigram table with a word-tokenized one holding the same rows, as an index
/// written before the trigram tokenizer (or by hand) would have, and keeps every other table.
fn downgrade_tokenizer(w: &mut World) {
    w.close();
    let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
    conn.execute_batch(
        "DROP TABLE message_search;
         CREATE VIRTUAL TABLE message_search USING fts5(
           text, content = '', contentless_delete = 1, tokenize = 'unicode61');
         INSERT INTO message_search (rowid, text) SELECT rowid, text FROM messages;",
    )
    .unwrap();
}

/// An index whose message table is not trigram is rebuilt from the thread logs on open, whatever
/// its schema label says, and finds the substring once the backfill ran.
#[test]
fn an_index_without_the_trigram_tokenizer_is_rebuilt_from_the_thread_logs() {
    let mut w = World::new();
    let t = w.thread("old", "untitled", None);
    w.say(&t, "안티그래비티 정리", Some("DirectCdpTransport 연결"));
    assert_eq!(w.find("그래비티"), vec!["old".to_owned()]);
    let lines_before = w.store().inner().read_after(&t, 0).unwrap();
    assert!(!lines_before.is_empty());
    downgrade_tokenizer(&mut w);

    let index = w.open();
    assert!(
        message_search_sql(&index).contains("trigram"),
        "message_search is trigram again"
    );
    assert!(!index.is_complete(), "a rebuilt index starts incomplete");
    index.catch_up(&**w.store().inner()).unwrap();
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    wait_complete(&index);
    for query in ["그래비티", "ctCdp", "연결"] {
        assert_eq!(w.find(query), vec!["old".to_owned()], "{query}");
    }
    // The thread log itself was never touched.
    assert_eq!(store.read_after(&t, 0).unwrap(), lines_before);
}

/// A schema older than the trigram table is recreated empty and backfilled; nothing in the
/// thread logs is lost.
#[test]
fn a_pre_trigram_schema_upgrades_and_backfills() {
    let mut w = World::new();
    let t = w.thread("legacy", "하위스레드 계획", None);
    w.say(&t, "partial identifiers like DirectCdp", None);
    w.close();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(w.dir().join(format!("{}{suffix}", super::FILE_NAME)));
    }
    {
        let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('schema', '4'), ('complete', '1');
             CREATE TABLE threads (thread_id TEXT PRIMARY KEY, title TEXT NOT NULL);
             CREATE TABLE messages (rowid INTEGER PRIMARY KEY, thread_id TEXT, text TEXT);
             CREATE VIRTUAL TABLE message_search USING fts5(text, tokenize = 'unicode61');",
        )
        .unwrap();
    }
    let index = w.open();
    assert!(message_search_sql(&index).contains("trigram"));
    assert!(!index.is_complete());
    index.catch_up(&**w.store().inner()).unwrap();
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    wait_complete(&index);
    assert_eq!(w.find("위스레"), vec!["legacy".to_owned()]);
    assert_eq!(w.find("rectCdp"), vec!["legacy".to_owned()]);
}

/// Both connections check cell sizes and read without a memory map, on a new and a reopened
/// file (the settings are per connection).
#[test]
fn both_connections_check_cell_sizes_and_read_without_mmap() {
    let dir = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let index = SearchIndex::open(dir.path()).unwrap();
        for conn in [super::lock(&index.write), super::lock(&index.read)] {
            let cell_size_check: i64 = conn
                .query_row("PRAGMA cell_size_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(cell_size_check, 1, "cell_size_check = ON");
            let mmap: i64 = conn
                .query_row("PRAGMA mmap_size", [], |r| r.get(0))
                .unwrap();
            assert_eq!(mmap, 0, "mmap_size = 0");
        }
    }
}

fn table_count(index: &SearchIndex, table: &str) -> i64 {
    super::lock(&index.write)
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

struct PausedBackfill {
    first: std::sync::atomic::AtomicBool,
    entered: std::sync::mpsc::SyncSender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl super::backfill::Pressure for PausedBackfill {
    fn ok(&self) -> bool {
        if !self.first.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        self.entered.send(()).unwrap();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        true
    }
}

#[test]
fn mislabeled_current_schema_rebuilds_and_preserves_writes_across_reopens() {
    let mut w = World::new();
    let t = w.thread("old", "기존 스레드", None);
    w.say(&t, "오래된 메시지", None);
    downgrade_tokenizer(&mut w);
    {
        let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
        conn.execute("UPDATE meta SET value = '6' WHERE key = 'schema'", [])
            .unwrap();
        conn.execute("UPDATE meta SET value = '1' WHERE key = 'complete'", [])
            .unwrap();
    }
    let index = w.open();
    assert!(!index.is_complete());
    for table in ["threads", "messages", "pair_search"] {
        assert_eq!(table_count(&index, table), 0, "{table}");
    }
    index.catch_up(&**w.store().inner()).unwrap();
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(PausedBackfill {
            first: std::sync::atomic::AtomicBool::new(true),
            entered: entered_tx,
            release: std::sync::Mutex::new(release_rx),
        }),
    );
    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    w.say(&t, "동시추가표식", None);
    release_tx.send(()).unwrap();
    wait_complete(&index);
    assert!(index.wait_indexed(Duration::from_secs(10)));
    assert_eq!(w.find("동시추가"), vec!["old"]);
    let counts: Vec<_> = ["threads", "messages", "pair_search"]
        .iter()
        .map(|t| table_count(&index, t))
        .collect();
    assert!(counts.iter().all(|count| *count > 0));
    index.stop_backfill();
    drop(index);
    drop(store);
    let reopened = w.open();
    assert!(reopened.is_complete());
    for (table, count) in ["threads", "messages", "pair_search"].iter().zip(counts) {
        assert_eq!(table_count(&reopened, table), count, "{table}");
    }
    assert_eq!(w.find("동시추가"), vec!["old"]);
}

#[test]
fn valid_trigram_tokenizer_variants_do_not_rebuild() {
    for tokenizer in ["TRIGRAM", "trigram case_sensitive 0"] {
        let mut w = World::new();
        let t = w.thread("kept", "보존 제목", None);
        w.say(&t, "보존 메시지", None);
        w.close();
        {
            let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
            conn.execute_batch(&format!("DROP TABLE message_search; CREATE VIRTUAL TABLE message_search USING fts5(text, content='', contentless_delete=1, tokenize='{tokenizer}'); INSERT INTO message_search(rowid,text) SELECT rowid,text FROM messages;")).unwrap();
        }
        let index = w.open();
        assert!(index.is_complete(), "{tokenizer}");
        assert!(table_count(&index, "messages") > 0, "{tokenizer}");
        assert_eq!(w.find("메시지"), vec!["kept"], "{tokenizer}");
    }
}

#[test]
fn garbage_file_is_recreated_as_incomplete_index() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(super::FILE_NAME),
        b"not a sqlite database at all",
    )
    .unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    assert!(!index.is_complete());
    assert!(message_search_sql(&index).contains("trigram"));
    for table in ["threads", "messages", "pair_search"] {
        assert_eq!(table_count(&index, table), 0);
    }
}

#[test]
fn schema_five_with_non_trigram_table_is_recreated() {
    let mut w = World::new();
    let t = w.thread("legacy", "legacy title", None);
    w.say(&t, "이전검색자료", None);
    downgrade_tokenizer(&mut w);
    {
        let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
        conn.execute("UPDATE meta SET value = '5' WHERE key = 'schema'", [])
            .unwrap();
    }
    let index = w.open();
    assert!(!index.is_complete());
    for table in ["threads", "messages", "pair_search"] {
        assert_eq!(table_count(&index, table), 0);
    }
    index.catch_up(&**w.store().inner()).unwrap();
    let store: Arc<dyn ThreadStore> = w.store().inner().clone();
    index.start_backfill(
        Arc::downgrade(&store),
        Arc::new(super::backfill::NoPressure),
    );
    wait_complete(&index);
    assert_eq!(w.find("검색자료"), vec!["legacy"]);
}
