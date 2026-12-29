//! Secrets and forgotten text that reach a file from outside GOAT stay out of the text and vector indexes.

use std::fs;
use std::path::Path;

use goat2_memory::episodic::{EpisodicRecord, render_markdown_shard};
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::semantic::{DeterministicHashEmbedder, VectorIndex};
use goat2_memory::{ForgetRequest, MemoryStore};
use tempfile::TempDir;

const FORGOTTEN: &str = "the lighthouse keeper paints every railing bright turquoise";

fn secret() -> String {
    format!("AKIA{}", "ABCDEFGH23456789")
}

fn put(root: &Path, path: &str, content: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

fn record(id: &str, text: &str) -> EpisodicRecord {
    EpisodicRecord {
        id: id.to_owned(),
        at: "2026-12-20T10:00:00Z".to_owned(),
        device_id: "dev-b".to_owned(),
        actor: "tester".to_owned(),
        scope: "thread".to_owned(),
        path: None,
        source_id: None,
        text: text.to_owned(),
    }
}

fn shard(id: &str, text: &str) -> String {
    render_markdown_shard("2026-12-20", "dev-b", &[record(id, text)])
}

fn forget_sentence(store: &mut MemoryStore, sentence: &str) {
    store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: Some(sentence.to_owned()),
            source_id: None,
            path: None,
            actor: "tester".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
}

/// Paths in the text index, read over its own connection.
fn text_paths(root: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(root.join(".index/fts.sqlite")).unwrap();
    let mut stmt = conn
        .prepare("SELECT path FROM docs UNION SELECT path FROM docs_fts ORDER BY path")
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Paths the next vector build would embed.
fn vector_paths(store: &MemoryStore) -> Vec<String> {
    let mut paths: Vec<String> = store
        .collect_vector_chunks()
        .unwrap()
        .into_iter()
        .map(|c| c.path)
        .collect();
    paths.dedup();
    paths
}

fn on_disk(root: &Path, text: &str) -> bool {
    ["fts.sqlite", "fts.sqlite-wal"].iter().any(|file| {
        fs::read(root.join(".index").join(file))
            .unwrap_or_default()
            .windows(text.len())
            .any(|w| w == text.as_bytes())
    })
}

fn exact_hits(store: &mut MemoryStore, query: &str) -> Vec<String> {
    store
        .search_v2(
            HybridSearchV2Request {
                query: query.to_owned(),
                include_bots: true,
                include_history: true,
                ..HybridSearchV2Request::default()
            },
            None,
        )
        .unwrap()
        .hits
        .into_iter()
        .map(|h| h.path)
        .collect()
}

#[test]
fn a_refresh_and_a_rebuild_leave_secrets_and_forgotten_text_out_of_both_indexes() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    put(
        root,
        "projects/gone.md",
        &format!("# Gone\n- {FORGOTTEN}\n"),
    );
    forget_sentence(&mut store, FORGOTTEN);

    put(root, "projects/clean.md", "# Clean\n- plain note\n");
    put(root, "projects/key.md", &format!("# Key\n- {}\n", secret()));
    put(
        root,
        "projects/back.md",
        &format!("# Back\r\n- {FORGOTTEN}\r\n"),
    );
    put(
        root,
        "bots/helper/MEMORY.md",
        &format!("# Bot\n- {}\n", secret()),
    );
    put(root, "episodic/2026-12-20/dev-b.md", &shard("b", FORGOTTEN));
    put(
        root,
        "episodic/2026-12-21/dev-b.md",
        &shard("c", "plain day"),
    );

    let clean = ["episodic/2026-12-21.md", "projects/clean.md"];
    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), clean, "refresh");
    assert_eq!(vector_paths(&store), clean, "vectors");
    let rebuilt = store.rebuild_index().unwrap();
    assert_eq!(text_paths(root), clean, "rebuild");
    assert_eq!(rebuilt.indexed_files, 2);
    assert!(!on_disk(root, &secret()));
    assert!(!on_disk(root, "bright turquoise"));
}

#[test]
fn the_next_refresh_clears_rows_an_earlier_version_indexed() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    let body = format!("# Key\n- {}\n", secret());
    put(root, "projects/clean.md", "# Clean\n- plain note\n");
    put(root, "projects/key.md", &body);
    store.rebuild_index().unwrap();
    // The row as a version without the guard wrote it.
    let conn = rusqlite::Connection::open(root.join(".index/fts.sqlite")).unwrap();
    conn.execute("DELETE FROM docs_fts WHERE path = 'projects/key.md'", [])
        .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO docs (path, kind, revision, updated_at, bytes, content)
         VALUES ('projects/key.md', 'project', 'r', '2026-12-20T10:00:00Z', 1, ?1)",
        [&body],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO docs_fts (path, body) VALUES ('projects/key.md', ?1)",
        [&body],
    )
    .unwrap();
    drop(conn);
    assert!(text_paths(root).contains(&"projects/key.md".to_owned()));

    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), ["projects/clean.md"]);
}

#[test]
fn an_outside_edit_that_is_refused_drops_the_page_from_both_indexes_at_once() {
    for text in [secret(), FORGOTTEN.to_owned()] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let mut store = MemoryStore::open(root, "dev-a").unwrap();
        put(
            root,
            "projects/gone.md",
            &format!("# Gone\n- {FORGOTTEN}\n"),
        );
        forget_sentence(&mut store, FORGOTTEN);
        put(root, "projects/a.md", "# A\n- plain note\n");
        put(root, "projects/b.md", "# B\n- other note\n");
        let embedder = DeterministicHashEmbedder::default();
        store.rebuild_all_indexes(Some(&embedder)).unwrap();
        let before = store.vector_index().chunk_count();

        let edited = format!("# A\n- {text}\n");
        put(root, "projects/a.md", &edited);
        let run = store
            .record_external_change("projects/a.md", Some(&edited), "external")
            .unwrap();
        assert!(run.is_none());
        assert_eq!(text_paths(root), ["projects/b.md"]);
        assert!(store.vector_index().chunk_count() < before);
    }
}

#[test]
fn a_verdict_follows_the_page_and_the_forgotten_list() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    put(root, "projects/a.md", &format!("# A\n- {}\n", secret()));
    put(root, "projects/b.md", "# B\n- plain note\n");
    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), ["projects/b.md"]);

    // Cleaned up by the person, so it is searchable again.
    put(root, "projects/a.md", "# A\n- cleaned\n");
    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), ["projects/a.md", "projects/b.md"]);

    // Forgotten after the page passed: the page itself did not change since the last refresh.
    put(root, "projects/b.md", &format!("# B\n- {FORGOTTEN}\n"));
    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), ["projects/a.md", "projects/b.md"]);
    let same = fs::read_to_string(root.join("projects/b.md")).unwrap();
    forget_sentence(&mut store, FORGOTTEN);
    put(root, "projects/b.md", &same);
    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), ["projects/a.md"]);
    assert_eq!(vector_paths(&store), ["projects/a.md"]);

    // The list was reset: nothing is forgotten any more.
    fs::remove_file(root.join("forgotten.jsonl")).unwrap();
    store.refresh_index().unwrap();
    assert_eq!(text_paths(root), ["projects/a.md", "projects/b.md"]);
}

#[test]
fn a_new_note_does_not_index_a_day_that_holds_a_secret() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    store.rebuild_index().unwrap();
    put(root, "episodic/2026-12-20/dev-b.md", &shard("b", &secret()));
    store
        .append_episodic_record("2026-12-20", record("a", "plain note of the day"))
        .unwrap();
    assert!(text_paths(root).is_empty());
    assert!(!on_disk(root, &secret()));
}

/// Exact search reads the person's own files, so it still finds what the indexes leave out.
#[test]
fn exact_search_still_reads_the_files() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    put(
        root,
        "projects/key.md",
        &format!("# Key\n- staging login {}\n", secret()),
    );
    store.refresh_index().unwrap();
    assert_eq!(exact_hits(&mut store, "staging login"), ["projects/key.md"]);
}

fn forget_by(store: &mut MemoryStore, by: &str, value: &str) {
    let pick = |name: &str| (by == name).then(|| value.to_owned());
    store
        .forget(ForgetRequest {
            memory_id: pick("id"),
            sentence: pick("sentence"),
            source_id: pick("source"),
            path: pick("path"),
            actor: "tester".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
}

/// A daily log restored from a backup brings a forgotten note back in the file only.
#[test]
fn a_restored_daily_log_does_not_index_a_note_forgotten_by_id_source_or_path() {
    for (file, listed) in [
        ("episodic/2026-12-20/dev-b.md", "episodic/2026-12-20.md"),
        (
            "bots/helper/episodic/2026-12-20/dev-b.md",
            "bots/helper/episodic/2026-12-20/dev-b.md",
        ),
    ] {
        for (by, value) in [
            ("id", "note-1"),
            ("source", "thread-7:msg-3"),
            ("sentence", FORGOTTEN),
            ("path", file),
        ] {
            let dir = TempDir::new().unwrap();
            let root = dir.path();
            let mut store = MemoryStore::open(root, "dev-a").unwrap();
            let mut note = record("note-1", FORGOTTEN);
            note.source_id = Some("thread-7:msg-3".to_owned());
            note.path = Some("projects/lighthouse.md".to_owned());
            let log = render_markdown_shard("2026-12-20", "dev-b", &[note]);
            put(root, file, &log);
            store.refresh_index().unwrap();
            assert_eq!(text_paths(root), [listed], "{by}: before the forget");

            forget_by(&mut store, by, value);
            put(root, file, &log);
            store.refresh_index().unwrap();
            assert!(text_paths(root).is_empty(), "{by}: {listed} is indexed");
            assert!(vector_paths(&store).is_empty(), "{by}: {listed} vectors");
        }
    }
}

#[test]
fn a_forgotten_page_with_windows_line_endings_stays_out_when_it_returns() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    let page = "# Page\r\n- first line\r\n- second line\r\n";
    put(root, "projects/a.md", page);
    store.rebuild_index().unwrap();
    forget_by(&mut store, "path", "projects/a.md");
    put(root, "projects/a.md", page);

    let run = store
        .record_external_change("projects/a.md", Some(page), "external")
        .unwrap();
    assert!(run.is_none());
    store.refresh_index().unwrap();
    assert!(text_paths(root).is_empty());
    assert!(vector_paths(&store).is_empty());
}

/// Vectors are cleared even when no vector build follows, as with semantic search turned off.
#[test]
fn a_refresh_alone_removes_the_vectors_of_a_refused_page() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    put(root, "projects/a.md", "# A\n- plain note\n");
    put(root, "projects/b.md", "# B\n- other note\n");
    store
        .rebuild_all_indexes(Some(&DeterministicHashEmbedder::default()))
        .unwrap();
    put(root, "projects/a.md", &format!("# A\n- {}\n", secret()));
    store.refresh_index().unwrap();
    let left: Vec<&str> = store
        .vector_index()
        .meta()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.path.as_str())
        .collect();
    assert!(left.iter().all(|p| *p == "projects/b.md"), "{left:?}");
    assert!(!left.is_empty());
}

#[test]
fn a_vector_build_started_before_a_refused_edit_is_not_installed() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    put(root, "projects/a.md", "# A\n- plain note\n");
    let started = store.mutation_epoch();
    let edited = format!("# A\n- {}\n", secret());
    put(root, "projects/a.md", &edited);
    store
        .record_external_change("projects/a.md", Some(&edited), "external")
        .unwrap();
    let built = VectorIndex::open(root);
    assert!(
        store
            .commit_rebuilt_vector_index(started, built)
            .unwrap()
            .is_none()
    );
}
