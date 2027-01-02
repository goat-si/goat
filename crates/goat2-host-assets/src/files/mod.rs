//! Files for the Files tab and MCP `workspace.*` (lane P3-F): folder listings with git's ignore
//! answers ([list], [ignore_rules]) and watches on exactly the folders a tree has open ([watch]).
//! Ported from GOAT v1 `apps/server/src/workspace/{WorkspaceEntries,WorkspacePaths}.ts` @ 916b5ccc1b2;
//! see `docs/PROVENANCE.md`.

#[cfg(unix)]
pub mod anchored;
pub mod archive;
pub mod browse;
pub mod fenced;
pub mod file_io;
mod git_read;
pub mod git_status;
pub mod ignore_rules;
pub mod list;
pub mod paths;
pub mod policy;
pub mod search;
pub(crate) mod search_stream;
pub mod thread_refs;
pub mod timeout_guard;
pub mod watch;
mod watch_poll;

#[cfg(test)]
mod git_probe;
#[cfg(test)]
mod shared_reads_tests;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod windows_tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use goat2_host_kit::data_folders::FolderRefusal;
use goat2_host_kit::fenced_files::FencedFolder;

pub use ignore_rules::IgnoreCache;
pub use list::list;
pub use paths::FilesError;
pub use timeout_guard::{
    BoundedOpError, DEFAULT_FILE_READ_TIMEOUT, DEFAULT_SEARCH_TIMEOUT, TimedOutPathSuppressor,
};
pub use watch::{
    BackendFactory, Change, NotifyBackend, PathChange, PollBackend, RawEvent, WatchBackend,
    WatchHub, WatchSub, is_watch_limit_error,
};

/// The host's files service: one ignore cache and one watch hub for every connection.
pub struct FilesService {
    pub ignore: IgnoreCache,
    pub hub: Arc<WatchHub>,
    /// Kept name indexes for `workspace_search_entries` (see [search::EntryIndexes]).
    pub indexes: search::EntryIndexes,
    /// Session-scoped timed-out-path suppressor shared across reads and searches on this service.
    pub timed_out_paths: Arc<TimedOutPathSuppressor>,
}

impl FilesService {
    pub fn new(factory: BackendFactory) -> Arc<Self> {
        Self::new_with_suppressor(factory, Arc::new(TimedOutPathSuppressor::new()))
    }

    fn new_with_suppressor(
        factory: BackendFactory,
        timed_out_paths: Arc<TimedOutPathSuppressor>,
    ) -> Arc<Self> {
        Arc::new(Self {
            ignore: IgnoreCache::default(),
            hub: WatchHub::new(factory),
            indexes: search::EntryIndexes::default(),
            timed_out_paths,
        })
    }

    /// The process's service on the platform watcher. Nothing is watched until a tab asks.
    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<FilesService>> = OnceLock::new();
        SHARED
            .get_or_init(|| {
                Self::new_with_suppressor(
                    NotifyBackend::factory(),
                    TimedOutPathSuppressor::shared(),
                )
            })
            .clone()
    }

    /// Lists one workspace-relative folder level (strictly confined to `cwd`).
    pub fn list(
        &self,
        cwd: &str,
        directory_path: &str,
    ) -> Result<goat2_contracts::WorkspaceListing, FilesError> {
        list::list(&self.ignore, cwd, directory_path)
    }

    /// [Self::list] for an agent behind the Vault fence.
    pub fn list_fenced(
        &self,
        work: &FencedFolder,
        directory_path: &str,
    ) -> Result<goat2_contracts::WorkspaceListing, FolderRefusal> {
        fenced::list(&self.ignore, work, directory_path)
    }

    /// Safely inspects a workspace-confined ZIP archive read-only (zip-slip & bomb guarded).
    pub fn inspect_archive(
        &self,
        root: &std::path::Path,
        relative_path: &str,
        internal: Option<&std::path::Path>,
    ) -> Result<archive::SafeArchiveListing, archive::ArchiveInspectError> {
        archive::inspect_workspace_zip(root, relative_path, internal)
    }

    /// Safely reads one UTF-8 text entry from a workspace-confined ZIP archive (bounded).
    pub fn read_archive_entry_text(
        &self,
        root: &std::path::Path,
        relative_path: &str,
        entry_path: &str,
        internal: Option<&std::path::Path>,
    ) -> Result<archive::SafeArchiveTextPreview, archive::ArchiveInspectError> {
        archive::read_workspace_zip_entry_text(root, relative_path, entry_path, internal)
    }

    pub fn list_excluding(
        &self,
        cwd: &str,
        directory_path: &str,
        internal: Option<&std::path::Path>,
    ) -> Result<goat2_contracts::WorkspaceListing, FilesError> {
        list::list_excluding(&self.ignore, cwd, directory_path, internal)
    }

    pub fn list_excluding_with_scope(
        &self,
        cwd: &str,
        directory_path: &str,
        internal: Option<&std::path::Path>,
        scope: Option<&policy::ThreadInternalScope>,
    ) -> Result<goat2_contracts::WorkspaceListing, FilesError> {
        list::list_excluding_with_scope(&self.ignore, cwd, directory_path, internal, scope)
    }

    /// The workspace's changed paths for the tree's colours: see [git_status::git_status].
    /// Blocking: run on a blocking thread.
    pub fn git_status(
        &self,
        cwd: &str,
    ) -> Result<goat2_contracts::WorkspaceGitStatusList, FilesError> {
        git_status::git_status(cwd)
    }

    /// File and folder names matching a query (lane P3-F slice 4, MCP `workspace.search` kind
    /// name): see [search::search_entries]. Blocking: run on a blocking thread.
    pub fn search_entries(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchEntriesInput,
    ) -> Result<goat2_contracts::project_search::ProjectSearchEntriesResult, search::SearchFailure>
    {
        search::search_entries_bounded(
            &self.ignore,
            input,
            None,
            &self.timed_out_paths,
            DEFAULT_SEARCH_TIMEOUT,
        )
    }

    /// Lines of text matching a query (MCP `workspace.search` kind content): see
    /// [search::search_contents]. Blocking: run on a blocking thread.
    pub fn search_contents(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchContentsInput,
    ) -> Result<goat2_contracts::project_search::ProjectSearchContentsResult, search::SearchFailure>
    {
        search::search_contents_bounded(
            &self.ignore,
            input,
            None,
            None,
            &self.timed_out_paths,
            DEFAULT_SEARCH_TIMEOUT,
        )
    }

    /// File and folder names for the client frame `workspace_search_entries`: as
    /// [Self::search_entries_excluding], over the workspace's kept index (walked again when stale).
    /// MCP `workspace.search` keeps walking per call, so an agent always finds what its shell just
    /// wrote. Blocking: run on a blocking thread.
    pub fn search_entries_indexed(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchEntriesInput,
        internal: Option<&std::path::Path>,
    ) -> Result<goat2_contracts::project_search::ProjectSearchEntriesResult, search::SearchFailure>
    {
        if self.timed_out_paths.is_suppressed(input.cwd.as_str()) {
            return Err(search::SearchFailure::ScanTimedOut);
        }
        search::search_entries_indexed(&self.ignore, &self.indexes, input, internal)
    }

    /// The host wrote a file in `cwd`: its kept name index walks again on the next search.
    /// Blocking (resolves `cwd`).
    pub fn search_written(&self, cwd: &str) {
        if let Ok(root) = paths::normalize_root(cwd)
            && let Ok(root) = std::fs::canonicalize(root)
        {
            self.indexes.written(&root);
        }
    }

    /// [Self::search_entries] leaving out `internal`, the host's data folder (MCP `workspace.search`,
    /// lane P5-M): never walked into, under any name or spelling (by identity on Unix); a file link
    /// into it is listed under its own name only and never read; a workspace inside it, outside its managed
    /// worktrees, is refused (`workspace_path_outside_root`). Blocking: run on a blocking thread.
    pub fn search_entries_excluding(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchEntriesInput,
        internal: Option<&std::path::Path>,
    ) -> Result<goat2_contracts::project_search::ProjectSearchEntriesResult, search::SearchFailure>
    {
        search::search_entries_bounded(
            &self.ignore,
            input,
            internal,
            &self.timed_out_paths,
            DEFAULT_SEARCH_TIMEOUT,
        )
    }

    /// [Self::search_contents] leaving out `internal` as [Self::search_entries_excluding] does; no
    /// file whose real path is inside it is read. Blocking: run on a blocking thread.
    pub fn search_contents_excluding(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchContentsInput,
        internal: Option<&std::path::Path>,
    ) -> Result<goat2_contracts::project_search::ProjectSearchContentsResult, search::SearchFailure>
    {
        search::search_contents_bounded(
            &self.ignore,
            input,
            internal,
            None,
            &self.timed_out_paths,
            DEFAULT_SEARCH_TIMEOUT,
        )
    }

    /// [Self::search_entries] in the work folder of an agent behind the Vault fence.
    pub fn search_entries_fenced(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchEntriesInput,
        work: &FencedFolder,
    ) -> Result<goat2_contracts::project_search::ProjectSearchEntriesResult, search::SearchFailure>
    {
        search::search_entries_fenced(&self.ignore, input, work)
    }

    /// [Self::search_contents] in the work folder of an agent behind the Vault fence.
    pub fn search_contents_fenced(
        &self,
        input: &goat2_contracts::project_search::ProjectSearchContentsInput,
        work: &FencedFolder,
    ) -> Result<goat2_contracts::project_search::ProjectSearchContentsResult, search::SearchFailure>
    {
        search::search_contents_fenced(&self.ignore, input, work)
    }

    /// The canonical folders to watch for `directories` under `cwd`, checked as a listing checks
    /// them; the rest come back as failed.
    pub fn resolve_watch(
        &self,
        cwd: &str,
        directories: &[String],
    ) -> (HashMap<String, PathBuf>, Vec<String>) {
        let resolved = self.resolve_watch_noting_links(cwd, directories);
        (resolved.folders, resolved.failed)
    }

    /// [Self::resolve_watch], plus whether any folder it resolved was reached through a symbolic link
    /// (the workspace's own path included), told from that same read with no second filesystem call:
    /// a link replaced right after it must still count as a link; and the name each requested folder
    /// is stored under (`link/` is `link`), so callers compare the names the watch keeps.
    pub fn resolve_watch_noting_links(&self, cwd: &str, directories: &[String]) -> WatchResolve {
        let mut wanted = HashMap::new();
        let mut failed = Vec::new();
        let mut linked = false;
        let mut names = HashMap::new();
        for dir in directories {
            match list::folder(cwd, dir) {
                Ok(folder) => {
                    let plain = if folder.relative.is_empty() {
                        Some(folder.root.clone())
                    } else {
                        paths::resolve_within_root(&folder.root, &folder.relative)
                            .map(|(plain, _)| plain)
                    };
                    linked |= folder.real_root != folder.root
                        || plain.is_none_or(|plain| plain != folder.directory);
                    names.insert(dir.clone(), folder.relative.clone());
                    wanted.insert(folder.relative, folder.directory);
                }
                Err(_) => failed.push(dir.clone()),
            }
        }
        WatchResolve {
            folders: wanted,
            failed,
            linked,
            names,
        }
    }
}

/// What [FilesService::resolve_watch_noting_links] found.
pub struct WatchResolve {
    /// Stored name -> canonical folder.
    pub folders: HashMap<String, PathBuf>,
    /// Requested names that did not resolve.
    pub failed: Vec<String>,
    /// A resolved folder (or the workspace) was reached through a symbolic link.
    pub linked: bool,
    /// Requested name -> stored name, for those that resolved.
    pub names: HashMap<String, String>,
}
