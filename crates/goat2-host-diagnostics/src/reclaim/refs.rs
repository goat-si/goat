//! Whether a provider conversation is named anywhere. A thread's card names only the conversation it
//! runs in; the agents that one started have conversations of their own, named only inside it. So a
//! conversation counts as unused only when nothing that stays names it: neither a file of GOAT nor a
//! conversation that is kept. Old conversations that only name each other are unused together.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Files of the data folder that hold no conversation ids or only copies of what is read anyway.
const SKIP: &[&str] = &[
    "search.sqlite",
    "usage-ledger-cursor",
    "hub-transfer.sqlite",
    "storage-reclaim",
];
/// Folders that say nothing about who still needs a conversation: checkouts, programs, caches, logs,
/// credentials, attachments, and the providers' own (their conversations are read by profile). Every
/// other folder is read, so a new one that names conversations protects them without a change here.
const SKIP_DIRS: &[&str] = &[
    "agent-downloads",
    "antigravity-tmp",
    "assets",
    "attachment-uploads",
    "auth",
    "blobs",
    "builtin-skills",
    "cache",
    "caches",
    "checkpoints",
    "chrome-bridge",
    "claude-home",
    "crashes",
    "desktop",
    "device",
    "forge-credentials",
    "html-preview-profiles",
    "logs",
    "mcp-keys",
    "media-gen",
    "models",
    "pen",
    "provider-homes",
    "providers",
    "repos",
    "runtime-locations",
    "scratch",
    "secret-files",
    "secrets",
    "speech",
    "ssh-scratch",
    "tmp",
    "tools",
    "trash",
    "upload-parts",
    "worktrees",
];
/// The provider's own lists of every conversation it ever had: being in one is no sign of use.
const SKIP_LISTS: &[&str] = &["conversation_summaries.db", "jetbox_summaries_proto.pb"];
const CHUNK: usize = 1024 * 1024;
/// `xxxxxxxx-xxxx-xxxx` and `-xxxx-xxxxxxxxxxxx`: either half of an id is a mention, so one that a
/// database page boundary cuts in two still counts.
const HALF: usize = 18;

struct Search<'a> {
    halves: HashMap<[u8; HALF], &'a str>,
    /// Named by something that stays.
    found: HashSet<&'a str>,
    /// What each conversation in question names.
    by: HashMap<&'a str, HashSet<&'a str>>,
}

/// What the look found out about the conversations in question.
#[derive(Debug, Default)]
pub(super) struct Names {
    /// Those nothing that stays names, by family: each with every one that names it or that it names.
    /// One that is in none must stay.
    pub families: Vec<HashSet<String>>,
}

impl<'a> Search<'a> {
    fn names(self) -> Names {
        let mut linked: HashMap<&str, HashSet<&str>> = HashMap::new();
        for (from, to) in &self.by {
            for to in to {
                linked.entry(from).or_default().insert(to);
                linked.entry(to).or_default().insert(from);
            }
        }
        let ids: HashSet<&str> = self.halves.values().copied().collect();
        let kept = self.kept();
        let mut families = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for id in ids {
            let mut family = HashSet::new();
            let mut next = vec![id];
            while let Some(id) = next.pop() {
                if !kept.contains(id) && seen.insert(id) {
                    family.insert(id.to_owned());
                    next.extend(linked.get(id).into_iter().flatten());
                }
            }
            if !family.is_empty() {
                families.push(family);
            }
        }
        Names { families }
    }

    /// The ids named by what stays, and by the conversations that stay because of that.
    fn kept(self) -> HashSet<String> {
        let mut kept = self.found.clone();
        let mut next: Vec<&str> = self.found.into_iter().collect();
        while let Some(id) = next.pop() {
            for named in self.by.get(id).into_iter().flatten() {
                if kept.insert(named) {
                    next.push(named);
                }
            }
        }
        kept.into_iter().map(str::to_owned).collect()
    }

    /// Looks through `bytes`, a file of the conversation `own` when that is one in question.
    fn scan(&mut self, bytes: &[u8], own: Option<&'a str>) {
        let mut at = 0;
        while let Some(dash) = bytes[at..].iter().position(|b| *b == b'-').map(|n| at + n) {
            at = dash + 1;
            if bytes.get(dash + 5) != Some(&b'-') {
                continue;
            }
            let first = dash
                .checked_sub(8)
                .and_then(|from| bytes.get(from..from + HALF));
            let last = bytes.get(dash..dash + HALF);
            for half in [first, last].into_iter().flatten() {
                let Ok(half) = <[u8; HALF]>::try_from(half) else {
                    continue;
                };
                let Some(id) = self.halves.get(&half).copied() else {
                    continue;
                };
                match own {
                    Some(own) => self.by.entry(own).or_default().insert(id),
                    None => self.found.insert(id),
                };
            }
        }
    }

    fn read(&mut self, mut from: impl Read, own: Option<&'a str>) -> io::Result<()> {
        let mut buf = vec![0u8; CHUNK + 64];
        let mut held = 0;
        loop {
            let n = match from.read(&mut buf[held..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                n => n?,
            };
            if n == 0 {
                return Ok(());
            }
            let filled = held + n;
            self.scan(&buf[..filled], own);
            // An id across two reads: the end of this one is looked at again with the next.
            held = filled.min(40);
            buf.copy_within(filled - held..filled, 0);
        }
    }

    /// Reads one file, or adds what is in a folder to `stack`. What is gone by now names nothing.
    fn visit(
        &mut self,
        path: &Path,
        own: Option<&'a str>,
        brain_dir: Option<&Path>,
        stack: &mut Vec<(PathBuf, Option<&'a str>, Option<PathBuf>)>,
    ) -> io::Result<()> {
        if let Some(brain) = brain_dir
            && is_ephemeral_brain_path(brain, path)
        {
            return Ok(());
        }
        let meta = std::fs::symlink_metadata(path)?;
        if meta.is_dir() {
            // Tool output and an agent's scratch files say nothing about who owns a conversation.
            if path.ends_with("blobs") || path.ends_with("scratch") {
                return Ok(());
            }
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                // A record can name a conversation by its file name alone.
                self.scan(entry.file_name().as_encoded_bytes(), own);
                stack.push((entry.path(), own, brain_dir.map(Path::to_path_buf)));
            }
            return Ok(());
        }
        if !meta.is_file() {
            return Ok(());
        }
        let file = File::open(path)?;
        if path.extension().is_some_and(|ext| ext == "zst") {
            self.read(zstd::stream::read::Decoder::new(file)?, own)
        } else {
            self.read(file, own)
        }
    }
}

/// Ephemeral brain subtrees/duplicates strictly anchored under `profile/brain/<uuid>/` that hold
/// tool output overflow, task logs, temp media, or chunked copies of transcripts. Authoritative
/// conversation references live in `conversations/<uuid>.db`, `brain/<uuid>/.system_generated/subagents/`,
/// `brain/<uuid>/.system_generated/messages/`, `brain/<uuid>/.system_generated/logs/transcript.jsonl`,
/// and `threads/`/`deleted-threads/`.
fn is_ephemeral_brain_path(brain: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(brain) else {
        return false;
    };
    let parts: Vec<_> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    matches!(
        parts.as_slice(),
        [".tempmediaStorage"]
            | [".system_generated", "steps"]
            | [".system_generated", "tasks"]
            | [".system_generated", "logs", "chunks"]
            | [".system_generated", "logs", "transcript_full.jsonl"]
    )
}

/// Looks for the names of the conversations `asked` about, each given with the profile it is in: the
/// same id in another profile is another copy, which stays. `Err` (also when `stop` says so): not
/// everything was read, so nothing may be concluded.
pub(super) fn mentioned(
    data_dir: &Path,
    profiles: &[PathBuf],
    asked: &HashSet<(PathBuf, String)>,
    stop: &dyn Fn() -> bool,
) -> io::Result<Names> {
    let mut halves = HashMap::new();
    for (_, id) in asked {
        let bytes = id.as_bytes();
        if bytes.len() != 36 {
            return Err(io::Error::other("not a conversation id"));
        }
        for half in [&bytes[..HALF], &bytes[HALF..]] {
            halves.insert(half.try_into().map_err(io::Error::other)?, id.as_str());
        }
    }
    let mut search = Search {
        halves,
        found: HashSet::new(),
        by: HashMap::new(),
    };
    // Each with the conversation in question whose file it is, and optional anchored brain dir.
    let mut stack: Vec<(PathBuf, Option<&str>, Option<PathBuf>)> = Vec::new();
    for entry in std::fs::read_dir(data_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        let wanted = if kind.is_dir() {
            !SKIP_DIRS.contains(&name.as_str())
        } else {
            kind.is_file() && !SKIP.iter().any(|skip| name.starts_with(skip))
        };
        if wanted {
            stack.push((entry.path(), None, None));
        }
    }
    for profile in profiles {
        for entry in std::fs::read_dir(profile)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let list = SKIP_LISTS.iter().any(|list| name.starts_with(list));
            if entry.file_type()?.is_file() && !list {
                stack.push((entry.path(), None, None));
            }
        }
        for folder in ["brain", "conversations"] {
            let entries = match std::fs::read_dir(profile.join(folder)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let entry = entry?;
                // Only this name says whose the files are: further inside, a started agent's id can
                // name the record its parent keeps of it.
                let name = entry.file_name().to_string_lossy().into_owned();
                let own = name
                    .get(..36)
                    .and_then(|id| asked.get(&(profile.clone(), id.to_owned())));
                let path = entry.path();
                let brain_dir = (folder == "brain" && super::areas::is_conversation_id(&name))
                    .then(|| path.clone());
                stack.push((path, own.map(|(_, id)| id.as_str()), brain_dir));
            }
        }
    }
    while let Some((path, own, brain_dir)) = stack.pop() {
        if stop() {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        match search.visit(&path, own, brain_dir.as_deref(), &mut stack) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(io::Error::other(format!("{}: {e}", path.display())));
            }
            _ => {}
        }
    }
    Ok(search.names())
}
