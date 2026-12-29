//! After edits made outside GOAT, a refreshed text index is the same as a rebuilt one.

use std::fs;
use std::path::Path;

use goat2_contracts::MemoryIndexState;
use goat2_memory::episodic::{EpisodicRecord, render_markdown_shard};
use goat2_memory::{EditRequest, ForgetRequest, MemoryStore};
use tempfile::TempDir;

fn put(root: &Path, path: &str, content: impl AsRef<[u8]>) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

/// Every stored row of the index of `root`, read over its own connection.
fn contents(root: &Path) -> Vec<Vec<String>> {
    let conn = rusqlite::Connection::open(root.join(".index/fts.sqlite")).unwrap();
    [
        "SELECT path, kind, revision, updated_at, CAST(bytes AS TEXT), content FROM docs ORDER BY path",
        "SELECT path, body FROM docs_fts ORDER BY path, body",
        "SELECT path, 'hit' FROM docs_fts WHERE docs_fts MATCH 'shared' ORDER BY path",
    ]
    .iter()
    .flat_map(|sql| {
        let mut stmt = conn.prepare(sql).unwrap();
        let columns = stmt.column_count();
        stmt.query_map([], |r| (0..columns).map(|c| r.get(c)).collect())
            .unwrap()
            .collect::<Result<Vec<Vec<String>>, _>>()
            .unwrap()
    })
    .collect()
}

fn mark(root: &Path) {
    rusqlite::Connection::open(root.join(".index/fts.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO index_meta (key, value) VALUES ('kept', 'yes')",
            [],
        )
        .unwrap();
}

fn was_rebuilt(root: &Path) -> bool {
    rusqlite::Connection::open(root.join(".index/fts.sqlite"))
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM index_meta WHERE key = 'kept'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        == 0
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

fn vault(root: &Path) {
    put(root, "MEMORY.md", "# Memory\n- shared fact\n");
    for i in 0..6 {
        put(
            root,
            &format!("projects/p{i}.md"),
            format!("# P{i}\n- shared project {i}\n"),
        );
    }
    put(root, "bots/helper/MEMORY.md", "# Bot\n- shared bot fact\n");
    put(
        root,
        "bots/helper/concepts/c.md",
        "# C\n- shared bot page\n",
    );
    put(
        root,
        "episodic/2026-12-20/dev-a.md",
        shard("a", "shared morning note"),
    );
    put(
        root,
        "episodic/2026-12-20/dev-b.md",
        shard("b", "shared evening note"),
    );
    put(
        root,
        "conflicts/projects__p1.md/1000-0-dev-b.md",
        "# Conflict\n- shared conflict\n",
    );
}

type Change = fn(&Path);

/// One kind of change made outside GOAT each.
const CHANGES: &[(&str, Change)] = &[
    ("nothing", |_| {}),
    ("edit", |r| {
        put(r, "projects/p1.md", "# P1\n- shared, rewritten\n")
    }),
    ("add", |r| {
        put(r, "concepts/new.md", "# New\n- shared concept\n")
    }),
    ("delete", |r| {
        fs::remove_file(r.join("projects/p2.md")).unwrap()
    }),
    ("crlf", |r| {
        put(r, "projects/p3.md", "# P3\r\n- shared windows line\r\n")
    }),
    ("touch", |r| {
        let file = fs::File::options()
            .write(true)
            .open(r.join("projects/p4.md"))
            .unwrap();
        file.set_modified(
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000),
        )
        .unwrap();
    }),
    ("episodic shard edit", |r| {
        put(
            r,
            "episodic/2026-12-20/dev-b.md",
            shard("b", "shared, corrected"),
        )
    }),
    ("episodic shard delete", |r| {
        fs::remove_file(r.join("episodic/2026-12-20/dev-a.md")).unwrap();
    }),
    ("conflict copy", |r| {
        put(
            r,
            "conflicts/projects__p0.md/2000-0-dev-c.md",
            "# Conflict\n- shared\n",
        )
    }),
    ("bot page", |r| {
        put(r, "bots/helper/concepts/c.md", "# C\n- shared, bot edit\n")
    }),
    ("not utf-8", |r| {
        put(r, "projects/p5.md", [b'#', b' ', 0xff, 0xfe, b'\n'])
    }),
    ("tombstone file", |r| {
        put(r, "FORGOTTEN.md", "# Forgotten\n")
    }),
];

#[test]
fn a_refresh_ends_like_a_rebuild_for_every_kind_of_outside_change() {
    for (name, change) in CHANGES {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        vault(root);
        let mut store = MemoryStore::open(root, "dev-a").unwrap();
        store.rebuild_index().unwrap();
        mark(root);
        change(root);
        let refreshed = store
            .refresh_index()
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let after_refresh = contents(root);
        let kept = !was_rebuilt(root);
        let rebuilt = store.rebuild_index().unwrap();
        assert!(kept, "{name}: the refresh rebuilt the index");
        assert_eq!(refreshed.indexed_files, rebuilt.indexed_files, "{name}");
        assert_eq!(refreshed.index_state, MemoryIndexState::Ready, "{name}");
        assert_eq!(after_refresh, contents(root), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_page_is_refused_like_in_a_rebuild_and_leaves_the_index_alone() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    vault(root);
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    store.rebuild_index().unwrap();
    let before = contents(root);
    fs::remove_file(root.join("projects/p0.md")).unwrap();
    std::os::unix::fs::symlink(root.join("MEMORY.md"), root.join("projects/p0.md")).unwrap();

    let refused = store.refresh_index().unwrap_err().to_string();
    assert_eq!(refused, store.rebuild_index().unwrap_err().to_string());
    assert_eq!(contents(root), before);
}

#[test]
fn a_file_changed_while_the_store_was_closed_is_found_by_the_next_refresh() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    vault(root);
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    store.rebuild_index().unwrap();
    drop(store);
    put(root, "projects/p1.md", "# P1\n- offline edit\n");

    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    mark(root);
    store.refresh_index().unwrap();
    assert!(!was_rebuilt(root));
    let rows = contents(root);
    assert!(rows.iter().flatten().any(|v| v.contains("offline edit")));
    assert!(
        !rows
            .iter()
            .flatten()
            .any(|v| v.contains("shared project 1"))
    );
}

#[test]
fn a_forget_after_a_refresh_leaves_no_forgotten_text_on_disk() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    vault(root);
    let mut store = MemoryStore::open(root, "dev-a").unwrap();
    store.rebuild_index().unwrap();
    let marker = "zebraquartz";
    store
        .write_file(EditRequest {
            path: "people/jun.md".to_owned(),
            content: format!("# Jun\n- likes {marker}\n"),
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: false,
            actor: "tester".to_owned(),
            source: None,
        })
        .unwrap();
    put(
        root,
        "people/jun.md",
        format!("# Jun\n- really likes {marker}\n"),
    );
    store.refresh_index().unwrap();
    store
        .forget(ForgetRequest {
            memory_id: None,
            sentence: None,
            source_id: None,
            path: Some("people/jun.md".to_owned()),
            actor: "tester".to_owned(),
            caller_thread_id: None,
        })
        .unwrap();
    store.refresh_index().unwrap();

    for file in ["fts.sqlite", "fts.sqlite-wal"] {
        let bytes = fs::read(root.join(".index").join(file)).unwrap_or_default();
        assert!(
            !bytes.windows(marker.len()).any(|w| w == marker.as_bytes()),
            "{file} still holds the forgotten text"
        );
    }
}
