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
    #[serde(default)]
    adoption_complete: bool,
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
                adoption_complete: false,
            }),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Records {
            version: 1,
            ..Default::default()
        }),
        Err(e) => Err(e),
    }
}

/// Adopt only cards whose checkout and Git administration agree with the card.
/// Called on a blocking worker, once per data directory.
pub fn adopt_once(
    data: &Path,
    cards: Vec<goat2_contracts::ThreadCard>,
    deadline: std::time::Instant,
) -> io::Result<()> {
    use super::directory::is_managed_worktree_location;
    use goat2_contracts::ThreadEnvMode;
    // The file is atomically replaced. This unlocked read avoids probing again on restart;
    // the authoritative check and update happen under LOCK after all probes finish.
    let initial = read_unlocked(data)?;
    if initial.adoption_complete {
        return Ok(());
    }
    let mut candidates = Vec::new();
    let root = data.join("worktrees");
    let handle = tokio::runtime::Handle::current();
    let git = super::git::Git::default();
    for card in cards {
        if std::time::Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "worktree adoption timed out",
            ));
        }
        let Some(ws) = card.workspace else { continue };
        let (Some(path), Some(branch)) = (ws.worktree_path, ws.branch) else {
            continue;
        };
        let path = PathBuf::from(path);
        let source = PathBuf::from(ws.root);
        // Do not resurrect an ownership record retired while this scan is running.
        if initial
            .records
            .iter()
            .any(|record| record.worktree_path == path)
        {
            continue;
        }
        let check = || -> Option<ManagedRecord> {
            if !ws.managed
                || ws.mode != ThreadEnvMode::Worktree
                || !is_managed_worktree_location(&root, &path)
            {
                return None;
            }
            no_symlinks(&path).ok()?;
            no_symlinks(&source).ok()?;
            let gitfile = std::fs::read_to_string(path.join(".git")).ok()?;
            let admin = gitfile.trim().strip_prefix("gitdir: ")?;
            no_symlinks(&path.join(admin)).ok()?;
            let id = identity(&path).ok()?;
            no_symlinks(&id.admin_dir).ok()?;
            if !std::fs::symlink_metadata(id.admin_dir.join("gitdir"))
                .ok()?
                .file_type()
                .is_file()
            {
                return None;
            }
            let backlink = std::fs::read_to_string(id.admin_dir.join("gitdir")).ok()?;
            no_symlinks(&id.admin_dir.join(backlink.trim())).ok()?;
            let query = |cwd: &Path, args: &[&str]| -> Option<String> {
                let out = handle
                    .block_on(git.run(
                        "worktree.adopt",
                        cwd,
                        args,
                        super::git::GitOptions {
                            timeout: Some(std::time::Duration::from_secs(5)),
                            max_stdout: Some(16 * 1024),
                            ..Default::default()
                        },
                    ))
                    .ok()?;
                if !out.success() || out.stdout_unfinished || out.stdout_truncated {
                    return None;
                }
                Some(out.stdout.trim().to_owned())
            };
            if query(&path, &["symbolic-ref", "HEAD"])? != format!("refs/heads/{branch}") {
                return None;
            }
            let common = query(&source, &["rev-parse", "--git-common-dir"])?;
            let common = source.join(common);
            no_symlinks(&common).ok()?;
            let common = std::fs::canonicalize(common).ok()?;
            let admin_parent = id.admin_dir.parent()?;
            if admin_parent != common.join("worktrees") {
                return None;
            }
            Some(ManagedRecord {
                worktree_path: std::fs::canonicalize(&path).ok()?,
                main_checkout: std::fs::canonicalize(&source).ok()?,
                thread_id: card.id.as_str().to_owned(),
                created_at: super::snapshot::now_ms(),
                identity: Some(id),
            })
        };
        if let Some(record) = check() {
            candidates.push(record);
        } else {
            tracing::debug!("skipped unverified pre-existing managed worktree");
        }
    }
    if std::time::Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "worktree adoption timed out",
        ));
    }
    let _guard = LOCK.lock().unwrap();
    if std::time::Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "worktree adoption timed out",
        ));
    }
    let mut file = read_unlocked(data)?;
    if file.adoption_complete {
        return Ok(());
    }
    for record in candidates {
        if !file
            .records
            .iter()
            .any(|existing| existing.worktree_path == record.worktree_path)
        {
            file.records.push(record);
        }
    }
    file.adoption_complete = true;
    write_unlocked(data, &file)
}

fn no_symlinks(path: &Path) -> io::Result<()> {
    use std::path::Component;
    if !path.is_absolute() {
        return Err(io::Error::other("path is not absolute"));
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        if matches!(part, Component::ParentDir) {
            if !current.pop() {
                return Err(io::Error::other("parent outside root"));
            }
        } else {
            current.push(part);
        }
        if std::fs::symlink_metadata(&current)?
            .file_type()
            .is_symlink()
        {
            return Err(io::Error::other("symlink component"));
        }
    }
    Ok(())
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
