//! Substring search inside Korean compounds, the trigram tokenizer guard on open, and the
//! defensive connection settings.
//!
//! Korean writes compounds and particles without spaces ("하위스레드", "안티그래비티",
//! "스레드를"), so a two- or three-syllable Hangul query must match inside a word. Latin keeps
//! v1's rule that a word shorter than four letters starts a word ("fts" never hits "drafts").

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::backfill::{NoPressure, Step};
use super::tests::World;
use super::{SearchIndex, SearchRequest};
use crate::store::ThreadStore;

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

#[test]
fn korean_normalization_live_and_backfill() {
    let mut w = World::new();
    let nfd = w.thread("nfd", "untitled", None);
    let nfc = w.thread("nfc", "untitled", None);
    w.say(&nfd, "앞 한글 문서", None);
    w.say(&nfc, "한글 문서", None);
    assert_eq!(sorted(w.find("한글")), vec!["nfc", "nfd"]);
    assert_eq!(sorted(w.find("한글")), vec!["nfc", "nfd"]);
    let index = w.index().clone();
    index.rebuild(&**w.store().inner()).unwrap();
    backfill_all(&index, &**w.store().inner());
    assert_eq!(sorted(w.find("한글")), vec!["nfc", "nfd"]);
}

#[test]
fn korean_normalization_matcher_preserves_original_offset() {
    let text: Vec<char> = "앞 한글 문서".chars().collect();
    let found = super::rules::MessageMatcher::new("한글")
        .matches(&text)
        .unwrap();
    assert_eq!(found.offset, 2);
    let text: Vec<char> = "가 앞 한글".chars().collect();
    let found = super::rules::MessageMatcher::new("한글")
        .matches(&text)
        .unwrap();
    assert_eq!(found.offset, 5);
    let text: Vec<char> = "한글 문서".chars().collect();
    assert!(
        super::rules::MessageMatcher::new("한글")
            .matches(&text)
            .is_some()
    );
}

#[test]
fn korean_single_syllable_finds_messages_and_titles() {
    let mut w = World::new();
    let msg = w.thread("msg", "untitled", None);
    w.say(&msg, "대한민국", None);
    w.thread("title", "대한민국", None);
    let other = w.thread("other", "neutral", None);
    w.say(&other, "unrelated", None);
    assert_eq!(sorted(w.find("한")), vec!["msg", "title"]);
}

#[test]
fn korean_single_syllable_scan_is_bounded() {
    let mut w = World::new();
    let old = w.thread("old", "untitled", None);
    w.say(&old, "대한민국", None);
    assert!(w.index().wait_indexed(Duration::from_secs(10)));
    {
        let conn = super::lock(&w.index().write);
        let old_row: i64 = conn
            .query_row("SELECT max(rowid) FROM messages", [], |r| r.get(0))
            .unwrap();
        conn.execute_batch(&format!("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < {}) INSERT INTO messages(rowid, thread_id, message_id, role, created_at, text, indexed) SELECT {old_row}+x, 'old', 'filler-' || x, 'user', '2026-01-01T00:00:00Z', 'unrelated', 1 FROM n;", super::rules::MESSAGE_CANDIDATE_LIMIT)).unwrap();
    }
    let result = w
        .index()
        .search(&SearchRequest {
            query: "한".into(),
            ..SearchRequest::default()
        })
        .unwrap();
    assert!(result.matches.is_empty());
    assert!(
        result.truncated,
        "the capped scan reports incomplete results"
    );
}

#[test]
fn korean_single_syllable_scan_applies_the_thread_filter_before_its_cap() {
    let mut w = World::new();
    let old = w.thread("old", "untitled", None);
    w.say(&old, "대한민국", None);
    w.thread("busy", "untitled", None);
    assert!(w.index().wait_indexed(Duration::from_secs(10)));
    {
        let conn = super::lock(&w.index().write);
        let last: i64 = conn
            .query_row("SELECT max(rowid) FROM messages", [], |r| r.get(0))
            .unwrap();
        conn.execute_batch(&format!("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < {}) INSERT INTO messages(rowid, thread_id, message_id, role, created_at, text, indexed) SELECT {last}+x, 'busy', 'filler-' || x, 'user', '2026-01-01T00:00:00Z', 'unrelated', 1 FROM n;", super::rules::MESSAGE_CANDIDATE_LIMIT + 5)).unwrap();
    }
    let result = w
        .index()
        .search(&SearchRequest {
            query: "한".into(),
            thread_ids: Some(vec![old]),
            ..SearchRequest::default()
        })
        .unwrap();
    assert_eq!(
        result.matches.len(),
        1,
        "newer messages in another thread must not crowd out the selected thread"
    );
    assert!(!result.truncated, "the selected thread has one message");
}

#[test]
fn korean_normalization_old_index_is_rebuilt() {
    let mut w = World::new();
    let t = w.thread("legacy-nfd", "untitled", None);
    w.say(&t, "한글 문서", None);
    w.close();
    let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
    conn.execute("UPDATE meta SET value = '6' WHERE key = 'schema'", [])
        .unwrap();
    drop(conn);
    let index = w.open();
    assert!(!index.is_complete());
    index.catch_up(&**w.store().inner()).unwrap();
    backfill_all(&index, &**w.store().inner());
    assert_eq!(w.find("한글"), vec!["legacy-nfd"]);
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

/// Runs the backfill on this thread until the index is complete.
fn backfill_all(index: &SearchIndex, store: &dyn ThreadStore) {
    for _ in 0..1000 {
        match index.backfill_step(store, &NoPressure, 64).unwrap() {
            Step::Done => return,
            Step::More => continue,
            other => panic!("backfill stopped: {other:?}"),
        }
    }
    panic!("backfill did not finish in 1000 steps");
}

/// Waits (bounded) for the background backfill worker a test started to complete the index.
fn wait_complete(index: &SearchIndex) {
    let deadline = Instant::now() + Duration::from_secs(10); // discipline-allow: test-wall-clock bounded wait for the backfill worker this test started, no deadline under test
    while !index.is_complete() {
        assert!(Instant::now() < deadline, "backfill did not finish in 10 s"); // discipline-allow: test-wall-clock bound on the poll above
        std::thread::sleep(Duration::from_millis(10)); // discipline-allow: test-fixed-sleep poll interval of a bounded wait, never read back after a fixed sleep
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
    backfill_all(&index, &**w.store().inner());
    for query in ["그래비티", "ctCdp", "연결"] {
        assert_eq!(w.find(query), vec!["old".to_owned()], "{query}");
    }
    // The thread log itself was never touched.
    assert_eq!(w.store().inner().read_after(&t, 0).unwrap(), lines_before);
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
    backfill_all(&index, &**w.store().inner());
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
        conn.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'schema'",
            [super::SCHEMA_VERSION],
        )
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

/// The schema's tokenizer spelled in another case or spacing is kept; a trigram table without
/// diacritic folding (accented text would miss "fermee") is rebuilt.
#[test]
fn the_schema_tokenizer_in_any_spelling_is_kept_and_other_trigram_options_rebuild() {
    for (tokenizer, kept) in [
        ("TRIGRAM REMOVE_DIACRITICS 1", true),
        ("trigram   remove_diacritics   1", true),
        ("trigram case_sensitive 0", false),
        ("trigram remove_diacritics 0", false),
        ("trigram", false),
    ] {
        let mut w = World::new();
        let t = w.thread("kept", "보존 제목", None);
        w.say(&t, "보존 메시지", None);
        w.close();
        {
            let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
            conn.execute_batch(&format!("DROP TABLE message_search; CREATE VIRTUAL TABLE message_search USING fts5(text, content='', contentless_delete=1, tokenize='{tokenizer}'); INSERT INTO message_search(rowid,text) SELECT rowid,text FROM messages;")).unwrap();
        }
        let index = w.open();
        assert_eq!(index.is_complete(), kept, "{tokenizer}");
        assert_eq!(table_count(&index, "messages") > 0, kept, "{tokenizer}");
        assert!(
            message_search_sql(&index)
                .to_ascii_lowercase()
                .contains("trigram"),
            "{tokenizer}"
        );
        if !kept {
            index.catch_up(&**w.store().inner()).unwrap();
            backfill_all(&index, &**w.store().inner());
        }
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
    backfill_all(&index, &**w.store().inner());
    assert_eq!(w.find("검색자료"), vec!["legacy"]);
}

/// The guard accepts the schema's own statement and rejects other tokenizers and malformed SQL.
#[test]
fn the_tokenizer_guard_accepts_the_schema_and_rejects_other_tokenizers() {
    assert!(super::is_trigram_table(super::SCHEMA));
    for sql in [
        "CREATE VIRTUAL TABLE m USING fts5(text, tokenize = \"trigram remove_diacritics 1\")",
        "create virtual table m using fts5(text, TOKENIZE='Trigram  Remove_Diacritics 1')",
    ] {
        assert!(super::is_trigram_table(sql), "{sql}");
    }
    for sql in [
        "CREATE VIRTUAL TABLE m USING fts5(text)",
        "CREATE VIRTUAL TABLE m USING fts5(text, tokenize = 'unicode61')",
        "CREATE VIRTUAL TABLE m USING fts5(text, tokenize = trigram)",
        "CREATE VIRTUAL TABLE m USING fts5(text, tokenize = 'trigram remove_diacritics 1",
        "CREATE VIRTUAL TABLE m USING fts5(text, tokenize = 'porter trigram remove_diacritics 1')",
        "CREATE VIRTUAL TABLE m USING fts5(text, tokenize = 'trigram remove_diacritics 1 case_sensitive 0')",
    ] {
        assert!(!super::is_trigram_table(sql), "{sql}");
    }
}

/// A one-syllable Hangul word only narrows while the next word is typed, so like a short Latin
/// word it must start a word: "스레드 위" is not "하위스레드" (v1 paletteSearch.ts:520).
#[test]
fn a_one_syllable_hangul_narrowing_word_still_starts_a_word() {
    let w = World::new();
    let inside = w.thread("inside", "하위스레드 정리", None);
    let start = w.thread("start", "스레드 위치 정리", None);
    let _ = (inside, start);
    assert_eq!(w.find("스레드 위"), vec!["start".to_owned()]);
    assert_eq!(
        sorted(w.find("스레드")),
        vec!["inside".to_owned(), "start".to_owned()]
    );
}

#[test]
fn single_cjk_ideograph_finds_messages_and_titles() {
    let mut w = World::new();
    let msg = w.thread("msg", "untitled", None);
    w.say(&msg, "日本語漢字テスト", None);
    w.thread("title", "中文搜索", None);
    let other = w.thread("other", "neutral", None);
    w.say(&other, "unrelated", None);
    assert_eq!(w.find("漢"), vec!["msg".to_owned()]);
    assert_eq!(w.find("中"), vec!["title".to_owned()]);
}

#[test]
fn korean_compound_substrings_and_two_char_queries_and_migration_idempotency() {
    let mut w = World::new();
    let dream = w.thread("dream", "에이전트형드리밍 설계", None);
    w.say(&dream, "에이전트형드리밍과 메모리동기화 구현", None);
    let ops = w.thread("ops", "배포 및 결제 권한 설정", None);
    w.say(&ops, "결제 시스템 배포 권한 설정 완료", None);

    // 3+ char Korean compound substrings via FTS5 trigram
    assert_eq!(w.find("드리밍"), vec!["dream".to_owned()]);
    assert_eq!(w.find("동기화"), vec!["dream".to_owned()]);

    // 2-char Korean tokens via pair_search fallback (<3 chars)
    for two_char in ["결제", "배포", "설정", "권한"] {
        assert_eq!(w.find(two_char), vec!["ops".to_owned()], "{two_char}");
    }

    // Reopening the trigram index multiple times is idempotent and preserves all rows.
    for _ in 0..2 {
        w.close();
        let reopened = w.open();
        assert!(reopened.is_complete(), "reopen must stay complete");
        assert!(message_search_sql(&reopened).contains("trigram"));
        assert_eq!(w.find("드리밍"), vec!["dream".to_owned()]);
        assert_eq!(w.find("결제"), vec!["ops".to_owned()]);
    }
}

#[test]
fn smartcase_and_utf8_safe_context_snippets_preserve_multibyte_boundaries() {
    use super::rules::{
        CONTEXT_SNIPPET_AFTER_CHARS, CONTEXT_SNIPPET_BEFORE_CHARS, build_context_snippet,
        is_smartcase_sensitive,
    };

    assert!(!is_smartcase_sensitive("드리밍"));
    assert!(!is_smartcase_sensitive("hello_world"));
    assert!(is_smartcase_sensitive("Hello"));
    assert!(is_smartcase_sensitive("überÜ"));

    let prefix = "가".repeat(60);
    let needle = "드리밍😀";
    let suffix = "나".repeat(150);
    let full = format!("{prefix}{needle}{suffix}");
    let match_byte = prefix.len();
    // Pass a mid-codepoint byte offset (+1) to prove boundary clamping never panics.
    let snippet = build_context_snippet(
        &full,
        match_byte + 1,
        CONTEXT_SNIPPET_BEFORE_CHARS,
        CONTEXT_SNIPPET_AFTER_CHARS,
    );
    assert!(snippet.contains("드리밍😀"));
    assert_eq!(
        snippet.chars().count(),
        CONTEXT_SNIPPET_BEFORE_CHARS + CONTEXT_SNIPPET_AFTER_CHARS
    );
}

#[test]
fn conditional_cjk_bigram_triggers_index_korean_japanese_chinese_and_skip_ascii_rows() {
    let mut w = World::new();
    let ko = w.thread("ko", "배포 프리즈", None);
    w.say(&ko, "배포 프리즈 검색 점검", None);
    let ja = w.thread("ja", "環境設定", None);
    w.say(&ja, "環境設定とテスト", None);
    let zh = w.thread("zh", "中文搜索", None);
    w.say(&zh, "中文搜索优化", None);
    let en = w.thread("en", "Deploy Freeze Search", None);
    w.say(&en, "ASCII English deploy freeze search only", None);

    assert_eq!(w.find("배포"), vec!["ko"]);
    assert_eq!(w.find("프리즈"), vec!["ko"]);
    assert_eq!(w.find("검색"), vec!["ko"]);
    assert_eq!(w.find("設定"), vec!["ja"]);
    assert_eq!(w.find("搜索"), vec!["zh"]);
    assert_eq!(w.find("deploy"), vec!["en"]);

    // Verify English/ASCII message has NULL cjk_bigrams and ZERO entries in pair_search.
    let conn = super::lock(&w.index().write);
    let en_bigrams: Option<String> = conn
        .query_row(
            "SELECT cjk_bigrams FROM messages WHERE thread_id = 'en'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        en_bigrams.is_none(),
        "English row must have NULL cjk_bigrams"
    );
    let pair_rows: i64 = conn
        .query_row("SELECT count(*) FROM pair_search", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        pair_rows, 3,
        "only the 3 CJK messages (ko, ja, zh) should populate pair_search; English pays 0"
    );
    drop(conn);

    // Deleting a CJK thread cleans up pair_search via the conditional AFTER DELETE trigger.
    w.store().delete(&ja).unwrap();
    assert!(w.find("設定").is_empty());
    let pair_rows_after: i64 = super::lock(&w.index().write)
        .query_row("SELECT count(*) FROM pair_search", [], |r| r.get(0))
        .unwrap();
    assert_eq!(pair_rows_after, 2);
}

#[test]
fn search_index_open_fails_closed_before_destructive_recreate_above_preflight_threshold() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join(super::FILE_NAME);
    std::fs::write(&db_path, vec![b'x'; 2048]).unwrap();
    let err = match SearchIndex::open_with_migration_preflight_limit(dir.path(), 2048) {
        Ok(_) => panic!("corrupt search.sqlite at threshold must fail closed"),
        Err(err) => err,
    };
    assert!(
        matches!(
            err,
            super::SearchError::MigrationPreflight(
                goat2_thread_store::sqlite_space::MigrationPreflightError::ExceedsThreshold { .. }
            )
        ),
        "unexpected error: {err:?}"
    );
    assert_eq!(
        std::fs::metadata(&db_path).unwrap().len(),
        2048,
        "failed preflight must leave search.sqlite untouched on disk"
    );
}

#[test]
fn missing_pair_search_recovery_on_schema_v8_repopulates_cjk_bigrams() {
    let mut w = World::new();
    let ko = w.thread("ko-v8", "배포 검색", None);
    w.say(&ko, "배포 프리즈 검색 점검", None);
    let ja = w.thread("ja-v8", "環境設定", None);
    w.say(&ja, "環境設定とテスト", None);
    let zh = w.thread("zh-v8", "中文搜索", None);
    w.say(&zh, "中文搜索优化", None);
    let en = w.thread("en-v8", "ASCII only", None);
    w.say(&en, "English deploy freeze search only", None);

    // Simulate a schema v8 DB reopened after pair_search (and its triggers) were dropped while
    // messages.cjk_bigrams still holds the previously computed values.
    w.close();
    {
        let conn = rusqlite::Connection::open(w.dir().join(super::FILE_NAME)).unwrap();
        let schema: String = conn
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(schema, super::SCHEMA_VERSION);
        conn.execute_batch(super::DROP_PAIR_TRIGGER_SQL).unwrap();
        conn.execute_batch("DROP TABLE pair_search;").unwrap();
    }

    let index = w.open();
    assert!(
        !index.status().0,
        "missing pair_search must mark pairs_complete incomplete"
    );
    while !index.migrate_pairs_batch(2).unwrap() {}
    assert!(index.status().0);

    let pair_rows: i64 = super::lock(&index.write)
        .query_row("SELECT count(*) FROM pair_search", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        pair_rows, 3,
        "rebuilt pair_search must repopulate all 3 CJK messages and 0 ASCII messages"
    );
    drop(index);

    assert_eq!(w.find("배포"), vec!["ko-v8"]);
    assert_eq!(w.find("검색"), vec!["ko-v8"]);
    assert_eq!(w.find("設定"), vec!["ja-v8"]);
    assert_eq!(w.find("搜索"), vec!["zh-v8"]);
    assert_eq!(w.find("deploy"), vec!["en-v8"]);
}
