//! What each area offers for removal. Only names and places GOAT or the provider creates are
//! listed; sign-in files, settings, caches and every other file of a profile are never candidates.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use goat2_engine_api::ONE_OFF_SESSIONS_DIR as ONE_OFF_DIR;

use super::tree::{ASIDE_PREFIX, KEPT_MARK};
use super::{Area, Context};

/// The first bytes of a `CACHEDIR.TAG` (bford.info/cachedir): the tool that made the folder
/// declares that it can be made again.
const CACHE_TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
/// How deep below `scratch/` a tagged folder is looked for.
const CACHE_DEPTH: usize = 8;

#[derive(Debug, Clone)]
pub(super) struct Candidate {
    /// What goes together, each with the folder it is moved aside in.
    pub parts: Vec<(PathBuf, PathBuf)>,
    /// Use that the files themselves do not show (the conversation a cache belongs to).
    pub used: SystemTime,
    /// A run, a live session or a lock holds it.
    pub active: bool,
    /// A conversation: it may go only when nothing names it. None once GOAT marked it as its own.
    pub conversation: Option<String>,
}

fn dirs(root: &Path) -> Vec<(String, PathBuf)> {
    list(root, |kind| kind.is_dir())
}

/// Entries of `root` of the wanted kind, by name. A `root` that is a link has none.
fn list(root: &Path, wanted: impl Fn(&fs::FileType) -> bool) -> Vec<(String, PathBuf)> {
    if !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| wanted(&kind)))
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .collect();
    out.sort();
    out
}

fn is_hex(name: &str, len: usize) -> bool {
    name.len() == len && name.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn is_conversation_id(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The provider folders of every Antigravity instance of this data folder: the first one's profile and
/// the homes of added accounts.
pub(super) fn profiles(data_dir: &Path) -> Vec<PathBuf> {
    dirs(&data_dir.join("providers").join("antigravity"))
        .into_iter()
        .filter(|(name, _)| is_hex(name, 64))
        .chain(dirs(&data_dir.join("provider-homes")))
        .map(|(_, path)| path.join("antigravity-acp"))
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()))
        .collect()
}

/// The folders agents get as their temp folder.
fn temp_roots(data_dir: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = dirs(&data_dir.join("antigravity-tmp"))
        .into_iter()
        .filter(|(name, _)| is_hex(name, 12))
        .map(|(_, path)| path)
        .collect();
    roots.extend(profiles(data_dir).into_iter().map(|p| p.join("tmp")));
    roots
}

fn modified(path: &Path) -> SystemTime {
    fs::symlink_metadata(path)
        .and_then(|meta| meta.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// A lock file some process holds. The check takes a shared lock for a moment and only when the
/// file exists.
#[cfg(unix)]
fn locked(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    match file {
        // SAFETY: the descriptor is open for the whole call; closing it drops the lock.
        Ok(file) => unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) != 0 },
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

#[cfg(not(unix))]
fn locked(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// When conversation `id` was last used, and whether it is in use now: its database and the log
/// SQLite writes beside it, its own files, the thread that runs in it, and the provider's lock.
fn conversation_use(profile: &Path, id: &str, ctx: &Context) -> (SystemTime, bool) {
    let db = profile.join("conversations").join(format!("{id}.db"));
    let mut wal = db.clone().into_os_string();
    wal.push("-wal");
    let thread = ctx.conversations.get(id);
    let used = [
        modified(&db),
        modified(Path::new(&wal)),
        modified(&profile.join("brain").join(id)),
        thread.map_or(SystemTime::UNIX_EPOCH, |t| t.updated),
    ]
    .into_iter()
    .max()
    .unwrap_or(SystemTime::UNIX_EPOCH);
    let active = thread.is_some_and(|t| t.active)
        || locked(&profile.join("presence").join(format!("{id}.lock")));
    (used, active)
}

fn is_tagged_cache(dir: &Path) -> bool {
    use std::io::Read;
    let tag = dir.join("CACHEDIR.TAG");
    if !fs::symlink_metadata(&tag).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let mut head = [0u8; CACHE_TAG.len()];
    fs::File::open(tag)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && head == *CACHE_TAG
}

/// The outermost tagged folders below `dir`, never `dir` itself.
fn tagged_caches(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for (name, path) in dirs(dir) {
        if name.starts_with(ASIDE_PREFIX) || name == ".git" {
            continue;
        }
        if is_tagged_cache(&path) {
            out.push(path);
        } else if depth < CACHE_DEPTH {
            tagged_caches(&path, depth + 1, out);
        }
    }
}

fn single(path: PathBuf, root: &Path) -> Candidate {
    Candidate {
        parts: vec![(path, root.to_path_buf())],
        used: SystemTime::UNIX_EPOCH,
        active: false,
        conversation: None,
    }
}

/// Folders a removal of this area moves entries aside in.
pub(super) fn aside_roots(area: Area, data_dir: &Path) -> Vec<PathBuf> {
    match area {
        // Worktree trash a person emptied is moved aside in place as well ([super::Reclaimer::remove_chosen]).
        Area::AgentTemp => {
            let mut roots = temp_roots(data_dir);
            roots.push(data_dir.join("trash").join("worktrees"));
            roots
        }
        Area::AgentLogs => profiles(data_dir).iter().map(|p| p.join("log")).collect(),
        Area::AgentCaches => profiles(data_dir)
            .iter()
            .flat_map(|p| dirs(&p.join("brain")))
            .map(|(_, brain)| brain.join("scratch"))
            .collect(),
        Area::AgentConversations => profiles(data_dir)
            .iter()
            .flat_map(|p| ["brain", "conversations", "annotations", ONE_OFF_DIR].map(|d| p.join(d)))
            .collect(),
    }
}

/// Entries an earlier pass had checked and moved aside when the host stopped.
pub(super) fn left_aside(area: Area, data_dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    aside_roots(area, data_dir)
        .into_iter()
        .flat_map(|root| {
            list(&root, |_| true)
                .into_iter()
                .filter(|(name, _)| name.starts_with(ASIDE_PREFIX))
                .map(move |(_, path)| (path, root.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The list is cut short when `stop` says so; the caller asks it again.
pub(super) fn candidates(
    area: Area,
    data_dir: &Path,
    ctx: &Context,
    stop: &dyn Fn() -> bool,
) -> Vec<Candidate> {
    match area {
        Area::AgentTemp => temp_roots(data_dir)
            .iter()
            .flat_map(|root| {
                list(root, |_| true)
                    .into_iter()
                    .filter(|(name, _)| !name.starts_with(ASIDE_PREFIX))
                    .map(|(_, path)| single(path, root))
                    .collect::<Vec<_>>()
            })
            .collect(),
        Area::AgentLogs => profiles(data_dir)
            .iter()
            .flat_map(|profile| {
                // `cli.log` links to the log being written.
                let current = fs::canonicalize(profile.join("cli.log")).ok();
                let root = profile.join("log");
                list(&root, |kind| kind.is_file())
                    .into_iter()
                    .filter(|(name, path)| {
                        !name.starts_with(ASIDE_PREFIX)
                            && current.as_deref().is_none_or(|live| {
                                fs::canonicalize(path).is_ok_and(|real| real != live)
                            })
                    })
                    .map(|(_, path)| single(path, &root))
                    .collect::<Vec<_>>()
            })
            .collect(),
        Area::AgentCaches => {
            let mut out = Vec::new();
            for profile in profiles(data_dir) {
                for (id, brain) in dirs(&profile.join("brain")) {
                    if stop() {
                        return out;
                    }
                    let scratch = brain.join("scratch");
                    let mut found = Vec::new();
                    if is_conversation_id(&id) {
                        tagged_caches(&scratch, 0, &mut found);
                    }
                    if found.is_empty() {
                        continue;
                    }
                    let (used, active) = conversation_use(&profile, &id, ctx);
                    out.extend(found.into_iter().map(|path| Candidate {
                        used,
                        active,
                        ..single(path, &scratch)
                    }));
                }
            }
            out
        }
        Area::AgentConversations => profiles(data_dir)
            .iter()
            .flat_map(|profile| conversations(profile, ctx))
            .collect(),
    }
}

/// Conversations no thread card names, with all files of each.
fn conversations(profile: &Path, ctx: &Context) -> Vec<Candidate> {
    let marked: HashSet<String> = list(&profile.join(ONE_OFF_DIR), |kind| kind.is_file())
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut parts: HashMap<String, Vec<(PathBuf, PathBuf)>> = HashMap::new();
    for folder in ["conversations", "brain", "annotations", ONE_OFF_DIR] {
        let root = profile.join(folder);
        for (name, path) in list(&root, |kind| kind.is_dir() || kind.is_file()) {
            let Some(id) = name.get(..36).filter(|id| is_conversation_id(id)) else {
                continue;
            };
            // Also one that could not go back under its name ([super::tree::put_back]).
            let kind = name[36..].split(KEPT_MARK).next().unwrap_or_default();
            let known = matches!(
                kind,
                "" | ".db" | ".db-wal" | ".db-shm" | ".db-journal" | ".pbtxt" | ".pb"
            );
            if known {
                let entry = parts.entry(id.to_owned()).or_default();
                entry.push((path, root.clone()));
            }
        }
    }
    let mut out: Vec<Candidate> = parts
        .into_iter()
        .filter(|(id, _)| !ctx.conversations.contains_key(id))
        .map(|(id, parts)| {
            let (used, active) = conversation_use(profile, &id, ctx);
            Candidate {
                parts,
                used,
                active,
                conversation: (!marked.contains(&id)).then_some(id),
            }
        })
        .collect();
    out.sort_by(|a, b| a.parts.cmp(&b.parts));
    out
}
