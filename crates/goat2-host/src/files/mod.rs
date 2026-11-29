//! Files for the Files tab and MCP `workspace.*` (lane P3-F): folder listings with git's ignore
//! answers ([list], [ignore_rules]) and watches on exactly the folders a tree has open ([watch]).
//! Ported from GOAT v1 `apps/server/src/workspace/{WorkspaceEntries,WorkspacePaths}.ts` @ 916b5ccc1b2;
//! see `docs/PROVENANCE.md`.

pub mod ignore_rules;
pub mod list;
pub mod paths;
pub mod watch;
pub(crate) mod ws;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

pub use ignore_rules::IgnoreCache;
pub use list::list;
pub use paths::FilesError;
pub use watch::{
    BackendFactory, Change, NotifyBackend, RawEvent, WatchBackend, WatchHub, WatchSub,
};

/// The host's files service: one ignore cache and one watch hub for every connection.
pub struct FilesService {
    pub ignore: IgnoreCache,
    pub hub: Arc<WatchHub>,
}

impl FilesService {
    pub fn new(factory: BackendFactory) -> Arc<Self> {
        Arc::new(Self {
            ignore: IgnoreCache::default(),
            hub: WatchHub::new(factory),
        })
    }

    /// The process's service on the platform watcher. Nothing is watched until a tab asks.
    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<FilesService>> = OnceLock::new();
        SHARED
            .get_or_init(|| Self::new(NotifyBackend::factory()))
            .clone()
    }

    pub fn list(
        &self,
        cwd: &str,
        directory_path: &str,
    ) -> Result<goat2_contracts::WorkspaceListing, FilesError> {
        list::list(&self.ignore, cwd, directory_path)
    }

    /// The canonical folders to watch for `directories` under `cwd`, checked as a listing checks
    /// them; the rest come back as failed.
    pub fn resolve_watch(
        &self,
        cwd: &str,
        directories: &[String],
    ) -> (HashMap<String, PathBuf>, Vec<String>) {
        let mut wanted = HashMap::new();
        let mut failed = Vec::new();
        for dir in directories {
            match list::folder(cwd, dir) {
                Ok(folder) => {
                    wanted.insert(folder.relative, folder.directory);
                }
                Err(_) => failed.push(dir.clone()),
            }
        }
        (wanted, failed)
    }
}
