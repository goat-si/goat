//! The program a session runs, as it was when the session started.
use super::*;
use goat2_engine_api::{ProgramStatus, version_cache::VersionCache};
use std::path::Path;
use std::sync::OnceLock;

/// How long a start that is otherwise done waits for the program's version.
const VERSION_WAIT: Duration = Duration::from_millis(500);

/// The file a path led to. Another one, or the same one written again, compares unequal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    canonical: PathBuf,
    #[cfg(unix)]
    device_inode: (u64, u64),
    len: u64,
    modified: Option<std::time::SystemTime>,
}
impl FileIdentity {
    fn read(path: &Path) -> Option<Self> {
        let canonical = path.canonicalize().ok()?;
        let meta = canonical.metadata().ok()?;
        Some(Self {
            canonical,
            #[cfg(unix)]
            device_inode: {
                use std::os::unix::fs::MetadataExt as _;
                (meta.dev(), meta.ino())
            },
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

type Found = Vec<(PathBuf, Option<FileIdentity>)>;

/// Read right before the spawn, so a replacement right after it shows.
pub(super) struct SpawnedProgram {
    /// Only what finds the program: its name, folder and search path.
    lookup: Launch,
    selected: PathBuf,
    /// The programs the lookup finds, up to the selected one. The start's check passed over the ones
    /// before it, so a changed or a new one there can be what a start selects now.
    found: Found,
    version: Arc<OnceLock<String>>,
}

impl SpawnedProgram {
    /// The lookup part of `launch`, taken before a start selects one of its candidates.
    pub(super) fn lookup(launch: &Launch) -> Launch {
        let mut lookup = launch.clone();
        lookup.args.clear();
        lookup.env_set.retain(|(name, _)| {
            name.eq_ignore_ascii_case("PATH") || name.eq_ignore_ascii_case("PATHEXT")
        });
        lookup
    }

    /// `version` is what the start's own check read, if it had to choose.
    pub(super) fn new(lookup: Launch, selected: PathBuf, version: Option<String>) -> Self {
        let found = find(&lookup, &selected);
        let known = OnceLock::new();
        if let Some(version) = version {
            let _ = known.set(version);
        }
        Self {
            lookup,
            selected,
            found,
            version: Arc::new(known),
        }
    }

    pub(super) fn path(&self) -> PathBuf {
        absolute(&self.lookup, &self.selected)
    }

    pub(super) fn version(&self) -> Option<String> {
        self.version.get().cloned()
    }

    pub(super) fn status(&self) -> ProgramStatus {
        let now = find(&self.lookup, &self.selected);
        let path = self.path();
        let there = |found: &Found| {
            found
                .last()
                .is_some_and(|(last, file)| *last == path && file.is_some())
        };
        if !there(&self.found) || !there(&now) {
            // Not there right now, as in the middle of an update.
            ProgramStatus::Unknown
        } else if now == self.found {
            ProgramStatus::Current
        } else {
            ProgramStatus::Stale
        }
    }

    /// Ask the program for its version beside the start. The answer is dropped when the file changed
    /// meanwhile: it is another program's.
    pub(super) fn read_version(
        &self,
        env: std::collections::BTreeMap<String, String>,
    ) -> VersionRead {
        if self.version.get().is_some() {
            return VersionRead(None);
        }
        let (path, known) = (self.path(), Arc::clone(&self.version));
        let started = self.found.last().and_then(|(_, file)| file.clone());
        VersionRead(Some(tokio::spawn(async move {
            static VERSIONS: VersionCache<Option<String>> = VersionCache::empty();
            let answer = VERSIONS
                .probe(|| Some(path.clone()), &env, (), async {
                    Ok(crate::pi::probe::version_of(&path, &env).await)
                })
                .await;
            if let Ok(Some(version)) = answer
                && FileIdentity::read(&path) == started
            {
                let _ = known.set(version);
            }
        })))
    }
}

/// A version being read. Not awaited, it still arrives in [SpawnedProgram::version].
pub(super) struct VersionRead(Option<tokio::task::JoinHandle<()>>);
impl VersionRead {
    pub(super) async fn wait(self) {
        if let Some(task) = self.0 {
            let _ = tokio::time::timeout(VERSION_WAIT, task).await;
        }
    }
}

fn absolute(lookup: &Launch, path: &Path) -> PathBuf {
    match &lookup.cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_owned(),
    }
}

fn find(lookup: &Launch, selected: &Path) -> Found {
    let mut found = Vec::new();
    for candidate in lookup.cli_candidates() {
        let path = absolute(lookup, &candidate);
        let file = FileIdentity::read(&path);
        found.push((path, file));
        if candidate == selected {
            break;
        }
    }
    found
}
