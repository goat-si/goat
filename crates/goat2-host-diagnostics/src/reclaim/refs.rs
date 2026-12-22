//! Whether a provider conversation is named anywhere. A thread's card names only the conversation it
//! runs in; the agents that one started have conversations of their own, named only inside it. So a
//! conversation counts as unused only when nothing GOAT or the provider keeps names it.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Files of the data folder that hold no conversation ids or only copies of what is read anyway.
const SKIP: &[&str] = &[
    "search.sqlite",
    "usage-ledger-cursor",
    "hub-transfer.sqlite",
    "storage-reclaim.json",
];
const CHUNK: usize = 1024 * 1024;
/// `xxxxxxxx-xxxx-xxxx` and `-xxxx-xxxxxxxxxxxx`: either half of an id is a mention, so one that a
/// database page boundary cuts in two still counts.
const HALF: usize = 18;

struct Search<'a> {
    halves: HashMap<[u8; HALF], &'a str>,
    found: HashSet<String>,
}

impl Search<'_> {
    /// Looks through `bytes`; an id in `own` does not count (a conversation's own files name it).
    fn scan(&mut self, bytes: &[u8], own: Option<&str>) {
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
                if let Some(id) = self.halves.get(&half)
                    && own != Some(*id)
                {
                    self.found.insert((*id).to_owned());
                }
            }
        }
    }

    fn read(&mut self, mut from: impl Read, own: Option<&str>) -> io::Result<()> {
        let mut buf = vec![0u8; CHUNK + 64];
        let mut held = 0;
        loop {
            let n = from.read(&mut buf[held..])?;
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
}

/// The ids of `ids` that some file names. `Err` (also when `stop` says so): not everything was read,
/// so nothing may be concluded.
pub(super) fn mentioned(
    data_dir: &Path,
    profiles: &[PathBuf],
    ids: &HashSet<String>,
    stop: &dyn Fn() -> bool,
) -> io::Result<HashSet<String>> {
    let mut halves = HashMap::new();
    for id in ids {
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
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(data_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type()?;
        let wanted = if kind.is_dir() {
            matches!(
                name.as_str(),
                "threads" | "bots" | "channels" | "memory" | "remote-dispatch" | "control"
            )
        } else {
            kind.is_file() && !SKIP.iter().any(|skip| name.starts_with(skip))
        };
        if wanted {
            roots.push(entry.path());
        }
    }
    for profile in profiles {
        roots.extend(["brain", "conversations"].map(|dir| profile.join(dir)));
        // Everything directly in the profile, such as the provider's own list of conversations.
        for entry in std::fs::read_dir(profile)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                roots.push(entry.path());
            }
        }
    }
    let mut stack = roots;
    while let Some(path) = stack.pop() {
        if stop() {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if meta.is_dir() {
            // Tool output and an agent's scratch files say nothing about who owns a conversation.
            let skip = path.ends_with("blobs") || path.ends_with("scratch");
            if !skip {
                for entry in std::fs::read_dir(&path)? {
                    stack.push(entry?.path());
                }
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let own = path.components().find_map(|part| {
            let id = part.as_os_str().to_str()?.get(..36)?;
            ids.get(id).map(String::as_str)
        });
        if path.extension().is_some_and(|ext| ext == "zst") {
            search.read(zstd::stream::read::Decoder::new(file)?, own)?;
        } else {
            search.read(file, own)?;
        }
    }
    Ok(search.found)
}
