//! The status file count agrees with the file list.

use std::fs;
use std::path::Path;

use goat2_memory::MemoryStore;
use tempfile::TempDir;

fn put(root: &Path, path: &str, content: impl AsRef<[u8]>) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

fn assert_same(store: &MemoryStore, step: &str) {
    let listed = store.list_files(None, false).unwrap().len() as u32;
    let counted = store.status_snapshot(true, false).unwrap().file_count;
    assert_eq!(counted, listed, "{step}");
}

#[test]
fn the_status_counts_the_files_the_list_shows() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let store = MemoryStore::open(root, "dev-a").unwrap();
    assert_same(&store, "empty");
    let day = "<!-- mem:a src:t-1:m-1 at:2026-12-20T10:00:00Z -->\n- note\n";
    let pages: &[(&str, &str)] = &[
        ("MEMORY.md", "# Memory\n"),
        ("projects/a.md", "# A\n"),
        ("projects/.hidden.md", "# Hidden\n"),
        ("projects/note.txt", "text"),
        ("projects/bytes.md", ""),
        ("concepts/big.md", "# Big\n"),
        ("concepts/big/part-2.md", "# Big 2\n"),
        ("concepts/big/history.md", "# Old\n"),
        ("concepts/big/other.md", "# Not a part\n"),
        ("threads/t-1.md", "# Thread\n"),
        ("bots/helper/MEMORY.md", "# Bot\n"),
        ("bots/helper/entities/e.md", "# E\n"),
        ("bots/helper/routines/r.md", "# R\n"),
        ("bots/helper/episodic/2026-12-20/dev-a.md", day),
        ("bots/helper/episodic/2026-12-20/dev-b.jsonl", ""),
        ("bots/empty/readme.txt", "text"),
        ("episodic/2026-12-20/dev-a.md", day),
        ("episodic/2026-12-20/dev-b.md", day),
        ("episodic/2026-12-21/notes.txt", "text"),
        ("conflicts/projects__a.md/1000-0-dev-b.md", "# Conflict\n"),
    ];
    for (path, content) in pages {
        put(root, path, content);
        assert_same(&store, path);
    }
    put(root, "projects/bytes.md", [b'#', 0xff, 0xfe]);
    assert_same(&store, "not utf-8");
    assert_eq!(store.status_snapshot(true, false).unwrap().file_count, 13);
}

#[cfg(unix)]
#[test]
fn a_symlinked_page_is_refused_by_the_count_like_by_the_list() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let store = MemoryStore::open(root, "dev-a").unwrap();
    put(root, "MEMORY.md", "# Memory\n");
    put(root, "projects/a.md", "# A\n");
    std::os::unix::fs::symlink(root.join("MEMORY.md"), root.join("projects/link.md")).unwrap();
    assert_eq!(
        store.status_snapshot(true, false).unwrap_err().to_string(),
        store.list_files(None, false).unwrap_err().to_string()
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_daily_log_is_refused_by_the_count_like_by_the_list() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let store = MemoryStore::open(root, "dev-a").unwrap();
    put(root, "MEMORY.md", "# Memory\n");
    fs::create_dir_all(root.join("episodic/2026-12-20")).unwrap();
    std::os::unix::fs::symlink(
        root.join("MEMORY.md"),
        root.join("episodic/2026-12-20/dev-a.md"),
    )
    .unwrap();
    assert_eq!(
        store.status_snapshot(true, false).unwrap_err().to_string(),
        store.list_files(None, false).unwrap_err().to_string()
    );
}
