//! Durable ownership of worktrees created for projectless threads.
//!
//! GOAT 1's inventory scanned registered projects (WorktreeInventoryService.ts:412-440);
//! projectless launches need an explicit per-worktree record to preserve that boundary.
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRecord {
    pub worktree_path: PathBuf,
    pub main_checkout: PathBuf,
    pub thread_id: String,
    pub created_at: i64,
}

fn read_unlocked(data: &Path) -> io::Result<Vec<ManagedRecord>> {
    match std::fs::read(data.join("worktrees/managed.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

pub fn load(data: &Path) -> io::Result<Vec<ManagedRecord>> {
    let _guard = LOCK.lock().unwrap();
    read_unlocked(data)
}

fn update(data: &Path, change: impl FnOnce(&mut Vec<ManagedRecord>) -> bool) -> io::Result<()> {
    let _guard = LOCK.lock().unwrap();
    let mut records = read_unlocked(data)?;
    if !change(&mut records) {
        return Ok(());
    }
    write_unlocked(data, &records)
}

fn write_unlocked(data: &Path, records: &[ManagedRecord]) -> io::Result<()> {
    let dir = data.join("worktrees");
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("managed.json.tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(&records)?)?;
    file.sync_all()?;
    std::fs::rename(tmp, dir.join("managed.json"))?;
    super::snapshot::sync_dir_after_rename(&dir);
    Ok(())
}

pub fn insert(data: &Path, path: &Path, root: &Path, thread: &str) -> io::Result<()> {
    let path = std::fs::canonicalize(path)?;
    let _guard = LOCK.lock().unwrap();
    let mut records = read_unlocked(data)?;
    if records.iter().any(|r| r.worktree_path == path) {
        return Ok(());
    }
    let root = std::fs::canonicalize(root)?;
    records.push(ManagedRecord {
        worktree_path: path,
        main_checkout: root,
        thread_id: thread.to_owned(),
        created_at: super::snapshot::now_ms(),
    });
    write_unlocked(data, &records)
}

pub fn retire(data: &Path, path: &Path) -> io::Result<()> {
    update(data, |records| {
        let before = records.len();
        records.retain(|r| r.worktree_path != path);
        before != records.len()
    })
}

pub fn backfill(
    data: &Path,
    entries: impl IntoIterator<Item = (PathBuf, PathBuf, String)>,
) -> io::Result<()> {
    update(data, |records| {
        let before = records.len();
        // An inaccessible folder is not evidence that it was deleted.
        records.retain(|r| !matches!(r.worktree_path.try_exists(), Ok(false)));
        let mut changed = records.len() != before;
        for (path, root, thread_id) in entries {
            let (Ok(worktree_path), Ok(main_checkout)) =
                (std::fs::canonicalize(path), std::fs::canonicalize(root))
            else {
                continue;
            };
            if !records.iter().any(|r| r.worktree_path == worktree_path) {
                records.push(ManagedRecord {
                    worktree_path,
                    main_checkout,
                    thread_id,
                    created_at: super::snapshot::now_ms(),
                });
                changed = true;
            }
        }
        changed
    })
}
