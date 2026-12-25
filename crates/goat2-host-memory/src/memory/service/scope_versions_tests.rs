//! The same snapshot received again, between two real stores.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{MemoryScope, MemorySnapshotFile, MemoryVersionVector};
use goat2_memory::{ForgetRequest, MemorySnapshotChunkData, RememberRequest};

use super::MemoryService;
use super::scope_versions::REL_PATH;

struct Device {
    dir: tempfile::TempDir,
    service: Arc<MemoryService>,
}

impl Device {
    fn open(name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = MemoryService::open(dir.path().to_path_buf(), name, true, true).unwrap();
        Self { dir, service }
    }

    fn root(&self) -> &Path {
        &self.service.memory_root
    }

    async fn remember(&self, scope: MemoryScope, fact: &str) {
        self.service
            .remember(RememberRequest {
                scope,
                text: fact.to_owned(),
                memory_id: None,
                project_key: (scope == MemoryScope::Project).then(|| "walrus".to_owned()),
                thread_id: None,
                source_id: None,
                actor: "user".to_owned(),
                provenance: None,
                taxonomy: None,
            })
            .await
            .unwrap();
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }

    async fn receive(&self, chunks: &[MemorySnapshotChunkData]) {
        for (n, chunk) in chunks.iter().enumerate() {
            self.receive_chunk(chunk, n + 1 == chunks.len()).await;
        }
    }

    async fn receive_chunk(&self, chunk: &MemorySnapshotChunkData, last: bool) {
        self.service
            .apply_snapshot(
                chunk.files.clone(),
                chunk.forgotten_lines.clone(),
                chunk.vector.clone(),
                last,
            )
            .await
            .unwrap();
    }

    /// Size, time and identity of every file of the store. SQLite's shared-memory files also change
    /// when a database is read.
    fn files(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut folders = vec![self.root().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let entry = entry.unwrap();
                let meta = entry.metadata().unwrap();
                if meta.is_dir() {
                    folders.push(entry.path());
                    continue;
                }
                let name = entry.path().display().to_string();
                if name.ends_with("-shm") {
                    continue;
                }
                #[cfg(unix)]
                let id = std::os::unix::fs::MetadataExt::ino(&meta);
                #[cfg(not(unix))]
                let id = 0;
                let state = format!("{} {:?} {id}", meta.len(), meta.modified().unwrap());
                out.insert(name, state);
            }
        }
        out
    }
}

const CONFLICT: &str = "conflicts/MEMORY/1700000000000-0-dev-x.md";
const SHARD: &str = "episodic/2026-12-01/dev-a.jsonl";

/// A device with a rules page, a project page, a conflict copy and an episodic shard.
async fn full_device() -> Device {
    let a = Device::open("dev-a");
    a.remember(MemoryScope::User, "Prefers short answers.")
        .await;
    a.remember(MemoryScope::Project, "The walrus project ships on Fridays.")
        .await;
    a.write(CONFLICT, "- An older rule.\n");
    a.write(
        SHARD,
        "{\"id\":\"r1\",\"at\":\"2026-12-01T10:00:00Z\",\"deviceId\":\"dev-a\",\"actor\":\"user\",\"scope\":\"user\",\"text\":\"Fixed the build.\"}\n",
    );
    a
}

async fn snapshot(device: &Device) -> Vec<MemorySnapshotChunkData> {
    device.service.build_snapshot(64 * 1024).await.unwrap()
}

#[tokio::test]
async fn the_same_snapshot_again_writes_no_file() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    let first = snapshot(&a).await;
    let paths: Vec<&str> = first[0].files.iter().map(|f| &*f.path).collect();
    assert!(paths.contains(&CONFLICT), "{paths:?}");
    b.receive(&first).await;
    assert_eq!(b.read("projects/walrus.md"), a.read("projects/walrus.md"));
    let before = b.files();
    assert!(
        before
            .keys()
            .any(|name| name.ends_with("committed_scope_versions.json"))
    );

    // Built anew: a page without a stamp of its own gets the time of the build.
    // discipline-allow: test-fixed-sleep the clock has to move on for a new stamp
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let second = snapshot(&a).await;
    b.receive(&second).await;
    assert_eq!(b.files(), before, "nothing on disk changes");
}

#[tokio::test]
async fn only_the_scope_that_changed_is_applied() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    b.receive(&snapshot(&a).await).await;
    a.write(
        "conflicts/MEMORY/1700000000001-0-dev-y.md",
        "- Another older rule.\n",
    );
    let before = b.files();
    b.receive(&snapshot(&a).await).await;
    let after = b.files();
    let page = |name: &&String| name.ends_with("walrus.md") || name.ends_with("/MEMORY.md");
    for name in before.keys().filter(page) {
        assert_eq!(before.get(name), after.get(name), "{name}");
    }
    assert_eq!(
        b.read("conflicts/MEMORY/1700000000001-0-dev-y.md"),
        "- Another older rule.\n"
    );
}

#[tokio::test]
async fn a_file_changed_or_removed_here_is_offered_again() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    let chunks = snapshot(&a).await;
    b.receive(&chunks).await;
    fs::remove_file(b.root().join(CONFLICT)).unwrap();
    b.receive(&chunks).await;
    assert_eq!(b.read(CONFLICT), "- An older rule.\n");
    b.write(CONFLICT, "- Damaged.\n");
    b.receive(&chunks).await;
    assert_eq!(b.read(CONFLICT), "- An older rule.\n");
}

#[tokio::test]
async fn a_refused_file_is_not_recorded_as_committed() {
    let b = Device::open("dev-b");
    let refused = MemorySnapshotFile {
        path: CONFLICT.to_owned(),
        hlc: goat2_contracts::MemoryHlc { ms: 1, c: 0 },
        origin: "dev-a".to_owned(),
        revision: String::new(),
        content: format!(
            "- key: {}{}\n",
            "ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8"
        ),
    };
    let chunk = MemorySnapshotChunkData {
        seq: 0,
        total_chunks: 1,
        files: vec![refused],
        forgotten_lines: Vec::new(),
        vector: MemoryVersionVector::default(),
    };
    b.receive(std::slice::from_ref(&chunk)).await;
    assert!(
        !b.root().join(CONFLICT).exists(),
        "the store refuses a secret"
    );
    let saved = b.read(REL_PATH);
    assert!(saved.contains("\"scopes\":{}"), "{saved}");
}

/// One file the store will not take must not cost the others their shortcut.
#[tokio::test]
async fn a_refused_file_beside_committed_ones_rewrites_nothing() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    let mut chunks = snapshot(&a).await;
    let mut refused = chunks[0].files[0].clone();
    refused.path = "conflicts/MEMORY/1700000000009-0-dev-z.md".to_owned();
    refused.content = format!(
        "- key: {}{}\n",
        "ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8"
    );
    chunks[0].files.push(refused);
    b.receive(&chunks).await;
    let before = b.files();
    b.receive(&chunks).await;
    let after = b.files();
    let ours = |name: &str| name.contains("committed_scope_versions") || name.contains("/.sync/");
    for (name, state) in &before {
        assert!(ours(name) || after.get(name) == Some(state), "{name}");
    }
}

#[tokio::test]
async fn a_new_forget_line_is_applied_and_leaves_no_versions_behind() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    b.receive(&snapshot(&a).await).await;
    assert!(b.read("projects/walrus.md").contains("Fridays"));
    a.service
        .forget(ForgetRequest {
            sentence: Some("The walrus project ships on Fridays.".to_owned()),
            ..ForgetRequest::default()
        })
        .await
        .unwrap();
    b.receive(&snapshot(&a).await).await;
    let walrus = fs::read_to_string(b.root().join("projects/walrus.md")).unwrap_or_default();
    assert!(!walrus.contains("Fridays"), "{walrus}");

    // The settled state is quiet again.
    let chunks = snapshot(&a).await;
    b.receive(&chunks).await;
    let before = b.files();
    b.receive(&snapshot(&a).await).await;
    assert_eq!(b.files(), before);

    b.service
        .forget(ForgetRequest {
            sentence: Some("Prefers short answers.".to_owned()),
            ..ForgetRequest::default()
        })
        .await
        .unwrap();
    assert!(b.read(REL_PATH).contains("\"scopes\":{}"));
}

/// The process ends between two chunks, or after the store wrote and before the versions were.
#[tokio::test]
async fn an_interrupted_snapshot_is_finished_by_the_next_one() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    let chunk = snapshot(&a).await.remove(0);
    // The first of two chunks: files are written, the index is not rebuilt.
    b.receive_chunk(&chunk, false).await;
    assert!(b.read(REL_PATH).contains("\"rebuildOwed\":true"));
    let index = || {
        fs::metadata(b.root().join(".index/fts.sqlite-wal"))
            .unwrap()
            .modified()
    };
    let before = index().unwrap();
    // discipline-allow: test-fixed-sleep the clock has to move on for a new stamp
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    b.receive_chunk(&chunk, true).await;
    assert!(b.read(REL_PATH).contains("\"rebuildOwed\":false"));
    assert_ne!(index().unwrap(), before, "the owed rebuild ran");

    // A lost or damaged file only costs the shortcut.
    for damage in [
        "",
        "{",
        "{\"format\":1,\"scopes\":{\"x\":{\"scopeVersion\":\"no\",\"files\":{}}}}",
    ] {
        fs::write(b.root().join(REL_PATH), damage).unwrap();
        fs::remove_file(b.root().join(CONFLICT)).unwrap();
        b.receive_chunk(&chunk, true).await;
        assert_eq!(b.read(CONFLICT), "- An older rule.\n", "after {damage:?}");
    }
}

/// The store commits the version vector before it rebuilds the index, so a rebuild that only the
/// vector asked for has to stay owed when it does not end.
#[tokio::test]
async fn a_rebuild_that_failed_after_the_vector_moved_is_still_owed() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    let mut chunk = snapshot(&a).await.remove(0);
    b.receive_chunk(&chunk, true).await;
    chunk.vector.entries.insert("dev-c".to_owned(), 7);
    let index = b.root().join(".index/fts.sqlite");
    fs::remove_file(&index).unwrap();
    fs::create_dir(&index).unwrap();
    let failed = b
        .service
        .apply_snapshot(
            chunk.files.clone(),
            chunk.forgotten_lines.clone(),
            chunk.vector.clone(),
            true,
        )
        .await;
    assert!(failed.is_err(), "a folder is in the way of the index");
    assert!(b.read(REL_PATH).contains("\"rebuildOwed\":true"));
    fs::remove_dir(&index).unwrap();
    b.receive_chunk(&chunk, true).await;
    assert!(index.is_file(), "the same snapshot rebuilt the index");
    assert!(b.read(REL_PATH).contains("\"rebuildOwed\":false"));
}

/// The versions outlive the sync database's last writes in a power loss.
#[tokio::test]
async fn a_page_whose_record_was_lost_is_applied_again() {
    let a = full_device().await;
    let b = Device::open("dev-b");
    let chunks = snapshot(&a).await;
    b.receive(&chunks).await;
    let rules = chunks[0]
        .files
        .iter()
        .find(|f| f.path == "MEMORY.md")
        .expect("the rules page is in the snapshot");
    let database = b.root().join(".sync/sync.sqlite");
    let count = |sql: &str| -> i64 {
        rusqlite::Connection::open(&database)
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .unwrap()
    };
    let has = "SELECT count(*) FROM sync_lww WHERE path = 'MEMORY.md'";
    assert_eq!(count(has), 1);
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute("DELETE FROM sync_lww WHERE path = 'MEMORY.md'", [])
        .unwrap();
    b.receive(&chunks).await;
    assert_eq!(count(has), 1, "the record is back");
    assert_eq!(b.read("MEMORY.md"), rules.content);
}

/// `cargo test -p goat2-host-memory snapshot_again_bench -- --ignored --nocapture`
#[tokio::test]
#[ignore = "a measurement"]
async fn snapshot_again_bench() {
    let a = full_device().await;
    for n in 0..300 {
        a.write(
            &format!("conflicts/MEMORY/17000000{n:05}-0-dev-x.md"),
            &"- A rule from another machine.\n".repeat(40),
        );
        a.write(
            &format!("projects/project-{n}.md"),
            &format!(
                "# Project {n}\n\n{}",
                "- A fact about the project.\n".repeat(60)
            ),
        );
    }
    let b = Device::open("dev-b");
    let chunks = a.service.build_snapshot(512 * 1024).await.unwrap();
    for round in [
        "first",
        "again",
        "again",
        "again, versions lost",
        "again, versions lost",
    ] {
        if round.ends_with("lost") {
            fs::remove_file(b.root().join(REL_PATH)).unwrap();
        }
        let before = b.files();
        let at = std::time::Instant::now();
        b.receive(&chunks).await;
        let took = at.elapsed();
        let after = b.files();
        let written = after
            .iter()
            .filter(|(k, v)| before.get(*k) != Some(v))
            .count();
        println!("{round}: {took:?}, {written} files written");
    }
    drop(a.dir);
    drop(b.dir);
}

/// A page nobody stamped gets the time of each snapshot. Its newer stamp has to be stored, or two
/// devices would later choose different versions, so it is applied each time.
#[tokio::test]
async fn a_page_without_a_stamp_keeps_taking_the_newer_one() {
    let a = Device::open("dev-a");
    a.write("projects/plain.md", "# Plain\n");
    let b = Device::open("dev-b");
    b.receive(&snapshot(&a).await).await;
    // discipline-allow: test-fixed-sleep the clock has to move on for a new stamp
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let chunks = snapshot(&a).await;
    b.receive(&chunks).await;
    let stamp: i64 = rusqlite::Connection::open(b.root().join(".sync/sync.sqlite"))
        .unwrap()
        .query_row(
            "SELECT hlc_ms FROM sync_lww WHERE path = 'projects/plain.md'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stamp as u64, chunks[0].files[0].hlc.ms);
}
