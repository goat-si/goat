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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CandidateKind {
    /// Normal entry (temp, log, tagged cache) — no reference scan, standard idle/high-mark rules.
    Standard,
    /// Unreferenced provider conversation — requires reference scan before removal.
    Conversation(String),
    /// One-off conversation marked by GOAT — no reference scan, goes after `min_idle`.
    OneOff,
    /// Strictly ephemeral brain sub-artifact of a conversation that stays: one a thread runs in
    /// ("on_card"), or one only named somewhere (an agent another conversation started)
    /// (`steps/<n>/output.txt`, `tasks/`, `.tempmediaStorage/<entry>`,
    /// `logs/transcript_full.jsonl`, `logs/chunks/transcript_full`).
    /// Never deletes the conversation DB, UI media in `steps/`, or active/`<7d` threads.
    BrainEphemera {
        profile: PathBuf,
        conversation_id: String,
        on_card: bool,
    },
}

#[derive(Debug, Clone)]
pub(super) struct Candidate {
    /// What goes together, each with the folder it is moved aside in.
    pub parts: Vec<(PathBuf, PathBuf)>,
    /// Additional paths whose open status protects this candidate without being deleted.
    pub guard_paths: Vec<PathBuf>,
    /// Use that the files themselves do not show (the conversation a cache or ephemeron belongs to).
    pub used: SystemTime,
    /// A run, a live session or a lock holds it.
    pub active: bool,
    pub kind: CandidateKind,
}

impl Candidate {
    /// Whether the provider's presence lock for this conversation is currently held.
    pub(super) fn is_locked_now(&self) -> bool {
        match &self.kind {
            CandidateKind::Conversation(id) => {
                let Some((_, folder)) = self.parts.first() else {
                    return false;
                };
                let Some(profile) = folder.parent() else {
                    return false;
                };
                locked(&profile.join("presence").join(format!("{id}.lock")))
            }
            CandidateKind::BrainEphemera {
                profile,
                conversation_id,
                ..
            } => locked(
                &profile
                    .join("presence")
                    .join(format!("{conversation_id}.lock")),
            ),
            CandidateKind::Standard | CandidateKind::OneOff => false,
        }
    }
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

pub(super) fn has_conversation(ctx: &Context, id: &str) -> bool {
    ctx.conversations.contains_key(id) || {
        let lower = id.to_ascii_lowercase();
        lower != id && ctx.conversations.contains_key(&lower)
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

/// When conversation `id` was last used, and whether it is in use now: its database and the log
/// SQLite writes beside it, its protobuf record, its brain folder and compact transcript, the
/// thread that runs in it, and the provider's lock.
pub(super) fn conversation_use(profile: &Path, id: &str, ctx: &Context) -> (SystemTime, bool) {
    let db = profile.join("conversations").join(format!("{id}.db"));
    let mut wal = db.clone().into_os_string();
    wal.push("-wal");
    let pb = profile.join("conversations").join(format!("{id}.pb"));
    let brain = profile.join("brain").join(id);
    let transcript = brain
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let thread = ctx.conversations.get(id).or_else(|| {
        let lower = id.to_ascii_lowercase();
        (lower != id)
            .then(|| ctx.conversations.get(&lower))
            .flatten()
    });
    let used = [
        modified(&db),
        modified(Path::new(&wal)),
        modified(&pb),
        modified(&brain),
        modified(&transcript),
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
    if !is_real_file(&tag) {
        return false;
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut head = [0u8; CACHE_TAG.len()];
    opts.open(tag)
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
        guard_paths: Vec::new(),
        used: SystemTime::UNIX_EPOCH,
        active: false,
        kind: CandidateKind::Standard,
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

/// Strictly ephemeral brain sub-artifacts of a conversation that stays:
/// - `.system_generated/steps/<n>` when it holds ONLY `output.txt` (or `.system_generated/steps/<n>/output.txt`
///   when other files such as `media_*.png` served by thread media sit beside it),
/// - `.system_generated/tasks`,
/// - direct children of `.tempmediaStorage/` (never renaming `.tempmediaStorage` itself so `brain/<id>` mtime stays untouched),
/// - `.system_generated/logs/transcript_full.jsonl`,
/// - `.system_generated/logs/chunks/transcript_full`.
///
/// Every intermediate directory is verified with `symlink_metadata` (never following symlinks),
/// and actual renames are anchored via `openat(O_NOFOLLOW)` + `renameat` in [super::tree].
pub(super) fn brain_ephemera(profile: &Path, id: &str, ctx: &Context) -> Vec<Candidate> {
    let brain_root = profile.join("brain");
    if !is_real_dir(&brain_root) {
        return Vec::new();
    }
    let brain = brain_root.join(id);
    if !is_real_dir(&brain) {
        return Vec::new();
    }
    let (used, active) = conversation_use(profile, id, ctx);
    let on_card = has_conversation(ctx, id);
    let conversations_dir = profile.join("conversations");
    let guard_paths = vec![
        conversations_dir.join(format!("{id}.db")),
        conversations_dir.join(format!("{id}.db-wal")),
        conversations_dir.join(format!("{id}.db-shm")),
        conversations_dir.join(format!("{id}.pb")),
        profile.join("presence").join(format!("{id}.lock")),
        brain.clone(),
    ];
    let make = |path: PathBuf| Candidate {
        parts: vec![(path, brain_root.clone())],
        guard_paths: guard_paths.clone(),
        used,
        active,
        kind: CandidateKind::BrainEphemera {
            profile: profile.to_path_buf(),
            conversation_id: id.to_owned(),
            on_card,
        },
    };
    let mut out = Vec::new();
    let sysgen = brain.join(".system_generated");
    if is_real_dir(&sysgen) {
        let steps = sysgen.join("steps");
        if is_real_dir(&steps) {
            for (step_name, step_dir) in dirs(&steps) {
                if step_name.starts_with(ASIDE_PREFIX) {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&step_dir) else {
                    continue;
                };
                let mut total = 0usize;
                let mut only_output_txt = false;
                let mut has_output_txt = false;
                let mut readable = true;
                for entry in entries {
                    let Ok(entry) = entry else {
                        readable = false;
                        break;
                    };
                    let Ok(kind) = entry.file_type() else {
                        readable = false;
                        break;
                    };
                    total += 1;
                    if entry.file_name() == "output.txt" && kind.is_file() {
                        has_output_txt = true;
                        only_output_txt = total == 1;
                    } else {
                        only_output_txt = false;
                    }
                }
                if !readable {
                    continue;
                }
                if only_output_txt && total == 1 {
                    out.push(make(step_dir));
                } else if has_output_txt {
                    let output_txt = step_dir.join("output.txt");
                    if is_real_file(&output_txt) {
                        out.push(make(output_txt));
                    }
                }
            }
        }
        let tasks = sysgen.join("tasks");
        if is_real_dir(&tasks) {
            out.push(make(tasks));
        }
        let logs = sysgen.join("logs");
        if is_real_dir(&logs) {
            let full = logs.join("transcript_full.jsonl");
            if is_real_file(&full) {
                out.push(make(full));
            }
            let chunks = logs.join("chunks");
            if is_real_dir(&chunks) {
                let chunks_full = chunks.join("transcript_full");
                if is_real_dir(&chunks_full) {
                    out.push(make(chunks_full));
                }
            }
        }
    }
    let tmp_media = brain.join(".tempmediaStorage");
    if is_real_dir(&tmp_media) {
        for (name, path) in list(&tmp_media, |_| true) {
            if !name.starts_with(ASIDE_PREFIX) {
                out.push(make(path));
            }
        }
    }
    out
}

/// Conversations no thread card names (whole), plus strictly ephemeral brain sub-artifacts for
/// conversations referenced by thread cards.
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
                "" | ".db" | ".db-wal" | ".db-shm" | ".db-journal" | ".meta" | ".pbtxt" | ".pb"
            );
            if known {
                let entry = parts.entry(id.to_owned()).or_default();
                entry.push((path, root.clone()));
            }
        }
    }
    let mut out = Vec::new();
    for (id, parts) in parts {
        if has_conversation(ctx, &id) {
            out.extend(brain_ephemera(profile, &id, ctx));
        } else {
            let (used, active) = conversation_use(profile, &id, ctx);
            let kind = if marked.contains(&id) {
                CandidateKind::OneOff
            } else {
                CandidateKind::Conversation(id)
            };
            out.push(Candidate {
                parts,
                guard_paths: Vec::new(),
                used,
                active,
                kind,
            });
        }
    }
    out.sort_by(|a, b| a.parts.cmp(&b.parts));
    out
}
