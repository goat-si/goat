//! Durable ownership for projectless worktrees. GOAT 1 scanned project repositories
//! (WorktreeInventoryService.ts:412-440); GOAT 2 also records exact folder identities.
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Identity {
    device: u64,
    inode: u64,
    admin_dir: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedRecord {
    pub worktree_path: PathBuf,
    pub main_checkout: PathBuf,
    pub thread_id: String,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<Identity>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Records {
    version: u32,
    records: Vec<ManagedRecord>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Current(Records),
    Legacy(Vec<ManagedRecord>),
}

#[cfg(unix)]
fn identity(path: &Path) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::other("worktree is not a real directory"));
    }
    let gitfile = path.join(".git");
    if !std::fs::symlink_metadata(&gitfile)?.file_type().is_file() {
        return Err(io::Error::other("worktree .git is not a regular file"));
    }
    let contents = std::fs::read_to_string(&gitfile)?;
    let gitdir = contents
        .trim()
        .strip_prefix("gitdir: ")
        .ok_or_else(|| io::Error::other("invalid worktree gitfile"))?;
    let admin_dir = std::fs::canonicalize(path.join(gitdir))?;
    let backlink = std::fs::read_to_string(admin_dir.join("gitdir"))?;
    let backlink = admin_dir.join(backlink.trim());
    if std::fs::canonicalize(backlink)? != std::fs::canonicalize(&gitfile)? {
        return Err(io::Error::other("worktree gitdir does not point back"));
    }
    Ok(Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
        admin_dir,
    })
}

#[cfg(not(unix))]
fn identity(_path: &Path) -> io::Result<Identity> {
    Err(io::Error::other(
        "managed worktree identity is unsupported on this platform",
    ))
}

pub(crate) fn matches_path(record: &ManagedRecord, path: &Path) -> bool {
    record.worktree_path == path
        || super::inventory::real(&record.worktree_path) == super::inventory::real(path)
}

/// Resolve ancestors consistently, but check the recorded folder itself without following a symlink.
pub fn owns(record: &ManagedRecord, path: &Path) -> bool {
    matches_path(record, path)
        && record.identity.as_ref().is_some_and(
            |expected| matches!(identity(&record.worktree_path), Ok(actual) if &actual == expected),
        )
}

fn read_unlocked(data: &Path) -> io::Result<Records> {
    match std::fs::read(data.join("worktrees/managed.json")) {
        Ok(bytes) => match serde_json::from_slice(&bytes).map_err(io::Error::other)? {
            Stored::Current(r) if r.version == 1 => Ok(r),
            Stored::Current(_) => Err(io::Error::other(
                "unsupported managed worktree record version",
            )),
            Stored::Legacy(records) => Ok(Records {
                version: 1,
                records,
            }),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Records {
            version: 1,
            ..Default::default()
        }),
        Err(e) => Err(e),
    }
}

pub fn load(data: &Path) -> io::Result<Vec<ManagedRecord>> {
    let _guard = LOCK.lock().unwrap();
    Ok(read_unlocked(data)?.records)
}

fn write_unlocked(data: &Path, records: &Records) -> io::Result<()> {
    let dir = data.join("worktrees");
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("managed.json.tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(records)?)?;
    file.sync_all()?;
    std::fs::rename(tmp, dir.join("managed.json"))?;
    super::snapshot::sync_dir_after_rename(&dir);
    Ok(())
}

pub fn insert(data: &Path, path: &Path, root: &Path, thread: &str) -> io::Result<()> {
    let id = identity(path)?;
    let path = std::fs::canonicalize(path)?;
    let _guard = LOCK.lock().unwrap();
    let mut file = read_unlocked(data)?;
    if file.records.iter().any(|r| owns(r, &path)) {
        return Ok(());
    }
    file.records.retain(|r| owns(r, &r.worktree_path));
    file.records.push(ManagedRecord {
        worktree_path: path,
        main_checkout: std::fs::canonicalize(root)?,
        thread_id: thread.to_owned(),
        created_at: super::snapshot::now_ms(),
        identity: Some(id),
    });
    write_unlocked(data, &file)
}

pub fn retire(data: &Path, path: &Path) -> io::Result<()> {
    let _guard = LOCK.lock().unwrap();
    let mut file = read_unlocked(data)?;
    let before = file.records.len();
    file.records
        .retain(|r| !matches_path(r, path) && owns(r, &r.worktree_path));
    if before != file.records.len() {
        write_unlocked(data, &file)?;
    }
    Ok(())
}
