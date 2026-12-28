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
    /// The folder's birth time (ns since the epoch) where the file system keeps one. A folder
    /// removed and created again at the same path can get the freed inode back (ext4 hands it out
    /// again while other folders come and go) and git gives its admin dir the same name, so only
    /// this tells the new folder from the recorded one. Records written before it have none and
    /// match on the other fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    born_ns: Option<u64>,
}

impl Identity {
    /// `self` is the recorded identity, `actual` the folder's now.
    fn same_folder(&self, actual: &Identity) -> bool {
        self.device == actual.device
            && self.inode == actual.inode
            && self.admin_dir == actual.admin_dir
            && (self.born_ns.is_none() || self.born_ns == actual.born_ns)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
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

/// The folder itself (never through a link): its device, file number and birth time.
#[cfg(unix)]
fn folder_id(path: &Path) -> io::Result<(u64, u64, Option<u64>)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::other("worktree is not a real directory"));
    }
    Ok((metadata.dev(), metadata.ino(), born_ns(&metadata)))
}

/// The folder itself, opened without following a reparse point (symlink or junction): its
/// volume serial number and file index (`GetFileInformationByHandle`) and birth time.
#[cfg(windows)]
fn folder_id(path: &Path) -> io::Result<(u64, u64, Option<u64>)> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let metadata = opened.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("worktree is not a real directory"));
    }
    let (volume, index) = windows_file_id(&opened)?;
    Ok((u64::from(volume), index, born_ns(&metadata)))
}

/// Volume serial number and file index of an open file (`GetFileInformationByHandle`), the same
/// reading as goat2-host-core's `mcp::artifact_transfer::windows_file_id` (this crate sits below it).
#[cfg(windows)]
pub(super) fn windows_file_id(file: &std::fs::File) -> io::Result<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    #[allow(dead_code)] // reason: the documented BY_HANDLE_FILE_INFORMATION layout; two fields are read
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[allow(dead_code)] // reason: the documented BY_HANDLE_FILE_INFORMATION layout; two fields are read
    #[repr(C)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            info: *mut ByHandleFileInformation,
        ) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<ByHandleFileInformation>::zeroed();
    // SAFETY: a valid open handle and a writable out-structure of the documented layout.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded and filled the structure.
    let info = unsafe { info.assume_init() };
    Ok((
        info.volume_serial_number,
        (u64::from(info.file_index_high) << 32) | u64::from(info.file_index_low),
    ))
}

#[cfg(not(any(unix, windows)))]
fn folder_id(_path: &Path) -> io::Result<(u64, u64, Option<u64>)> {
    Err(io::Error::other(
        "managed worktree identity is unsupported on this platform",
    ))
}

fn born_ns(metadata: &std::fs::Metadata) -> Option<u64> {
    metadata
        .created()
        .ok()
        .and_then(|born| born.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|since| u64::try_from(since.as_nanos()).ok())
}

fn identity(path: &Path) -> io::Result<Identity> {
    let (device, inode, born_ns) = folder_id(path)?;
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
        device,
        inode,
        admin_dir,
        born_ns,
    })
}

/// The folder at `moved` is the recorded one (same device or volume, file number and birth
/// time), wherever it now lives: a rename keeps these, unlike the gitfile backlink. False for a
/// record without an identity.
pub fn moved_is(record: &ManagedRecord, moved: &Path) -> bool {
    let Some(expected) = record.identity.as_ref() else {
        return false;
    };
    matches!(folder_id(moved), Ok((device, inode, born_ns))
        if expected.device == device
            && expected.inode == inode
            && (expected.born_ns.is_none() || expected.born_ns == born_ns))
}

/// A removal check (worktree::removal) that the moved folder is this record's.
pub fn moved_check(record: &ManagedRecord) -> Option<super::removal::MovedFolderCheck> {
    record.identity.as_ref()?;
    let record = record.clone();
    Some(super::removal::MovedFolderCheck(std::sync::Arc::new(
        move |moved: &Path| moved_is(&record, moved),
    )))
}

pub fn matches_path(record: &ManagedRecord, path: &Path) -> bool {
    if record.worktree_path == path {
        return std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
    }
    let canonical = |candidate: &Path| {
        std::fs::symlink_metadata(candidate)
            .ok()
            .filter(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
            .and_then(|_| std::fs::canonicalize(candidate).ok())
    };
    matches!(
        (canonical(&record.worktree_path), canonical(path)),
        (Some(recorded), Some(actual)) if recorded == actual
    )
}

/// Resolve ancestors consistently, but check the recorded folder itself without following a symlink.
pub fn owns(record: &ManagedRecord, path: &Path) -> bool {
    matches_path(record, path)
        && record.identity.as_ref().is_some_and(
            |expected| matches!(identity(&record.worktree_path), Ok(actual) if expected.same_folder(&actual)),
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
        // The adoption runs at start-up, for nobody. Ending it here keeps it due: it is tried again at the next start.
        // Only a card that would be read below counts.
        let read = ws.managed && ws.mode == ThreadEnvMode::Worktree;
        for folder in [&path, &source] {
            if read && !goat2_engine_api::external_volume::background_may_read(folder) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "a worktree is on an external volume that macOS has not allowed",
                ));
            }
        }
        // Do not resurrect an ownership record retired while this scan is running.
        if initial
            .records
            .iter()
            .any(|record| matches_path(record, &path))
        {
            continue;
        }
        let check = || -> Option<ManagedRecord> {
            if !ws.managed
                || ws.mode != ThreadEnvMode::Worktree
                || !path.is_absolute()
                || !source.is_absolute()
            {
                return None;
            }
            let metadata = std::fs::symlink_metadata(&path).ok()?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return None;
            }
            let canonical_path = std::fs::canonicalize(&path).ok()?;
            let canonical_root = std::fs::canonicalize(&root).ok()?;
            if !is_managed_worktree_location(&canonical_root, &canonical_path) {
                return None;
            }
            let id = identity(&path).ok()?;
            if !std::fs::symlink_metadata(id.admin_dir.join("gitdir"))
                .ok()?
                .file_type()
                .is_file()
            {
                return None;
            }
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
            let common = std::fs::canonicalize(common).ok()?;
            let admin_parent = id.admin_dir.parent()?;
            if admin_parent != common.join("worktrees") {
                return None;
            }
            Some(ManagedRecord {
                worktree_path: canonical_path,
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
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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

pub fn load(data: &Path) -> io::Result<Vec<ManagedRecord>> {
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    // P1-5: for worktrees belonging to a managed bare repository (including children launched
    // from another managed linked worktree), persist the verified common bare repo as the durable
    // ownership root so removing a parent checkout never strands inventory or recovery.
    let durable_root = super::managed_repo::managed_common_bare_root(data, root)
        .or_else(|| super::managed_repo::managed_common_bare_root(data, &path))
        .unwrap_or_else(|| root.to_path_buf());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut file = read_unlocked(data)?;
    if file.records.iter().any(|r| owns(r, &path)) {
        return Ok(());
    }
    file.records.retain(|r| owns(r, &r.worktree_path));
    file.records.push(ManagedRecord {
        worktree_path: path,
        main_checkout: std::fs::canonicalize(&durable_root)?,
        thread_id: thread.to_owned(),
        created_at: super::snapshot::now_ms(),
        identity: Some(id),
    });
    write_unlocked(data, &file)
}

pub fn retire(data: &Path, path: &Path) -> io::Result<()> {
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut file = read_unlocked(data)?;
    let before = file.records.len();
    file.records
        .retain(|r| !matches_path(r, path) && owns(r, &r.worktree_path));
    if before != file.records.len() {
        write_unlocked(data, &file)?;
    }
    Ok(())
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::{ManagedRecord, identity, moved_is, owns};

    /// A folder made again at a recorded path can come back with the recorded device, inode
    /// (ext4 hands a freed inode out again) and admin dir name; only its birth time differs, and
    /// GOAT must not treat it as its own. A record from before birth times were kept still owns
    /// its folder.
    #[test]
    fn a_folder_with_the_recorded_inode_but_another_birth_time_is_not_owned() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (worktree, admin) = (root.join("wt"), root.join("admin"));
        std::fs::create_dir(&worktree).unwrap();
        std::fs::create_dir(&admin).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        std::fs::write(
            admin.join("gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        )
        .unwrap();
        let recorded = identity(&worktree).unwrap();
        let record = |born_ns| ManagedRecord {
            worktree_path: worktree.clone(),
            main_checkout: root.clone(),
            thread_id: "thread".into(),
            created_at: 0,
            identity: Some(super::Identity {
                born_ns,
                ..recorded.clone()
            }),
        };
        assert!(owns(&record(recorded.born_ns), &worktree));
        // Another birth time; on a file system that keeps none, a recorded one fails closed too.
        let other = recorded.born_ns.map_or(1, |born| born + 1);
        assert!(!owns(&record(Some(other)), &worktree));
        // Written before birth times were recorded: no bornNs on disk.
        let legacy: ManagedRecord =
            serde_json::from_value(serde_json::to_value(record(None)).unwrap()).unwrap();
        assert!(
            !serde_json::to_string(&legacy).unwrap().contains("bornNs"),
            "an old record stays without a birth time"
        );
        assert!(owns(&legacy, &worktree));
    }

    /// Review P1 (2026-12-07): a removal renames the folder, then checks it is still the recorded
    /// one before anything is deleted. The renamed folder passes; a folder made at the old path
    /// after the record does not.
    #[test]
    fn a_renamed_folder_is_still_the_recorded_one_and_a_new_folder_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let (worktree, admin) = (root.join("wt"), root.join("admin"));
        std::fs::create_dir(&worktree).unwrap();
        std::fs::create_dir(&admin).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        std::fs::write(
            admin.join("gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        )
        .unwrap();
        let record = ManagedRecord {
            worktree_path: worktree.clone(),
            main_checkout: root.clone(),
            thread_id: "thread".into(),
            created_at: 0,
            identity: Some(identity(&worktree).unwrap()),
        };
        let moved = root.join("trash-wt");
        std::fs::rename(&worktree, &moved).unwrap();
        assert!(
            moved_is(&record, &moved),
            "a rename keeps the folder's identity"
        );
        std::fs::create_dir(&worktree).unwrap();
        assert!(
            !moved_is(&record, &worktree),
            "a new folder at the old path is another folder"
        );
        let legacy = ManagedRecord {
            identity: None,
            ..record
        };
        assert!(!moved_is(&legacy, &moved), "no recorded identity, no match");
    }
}
