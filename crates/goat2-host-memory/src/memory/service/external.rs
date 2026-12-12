//! Memory v3 external read-only markdown folders on [MemoryService]
//! (docs/design/memory-v3-personal-assistant.md §6): the four Settings > Memory commands, the
//! search and read merged into `memory.search` / `memory.read` / recall, forget, and the index
//! passes after host start and after each dream cycle (no watcher, no timer of its own).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    MemoryExternalSourceState, MemoryExternalSourcesResult, MemoryFileDocument, MemoryFileKind,
    MemoryScope, MemorySearchHit, MemorySearchResult,
};
use goat2_memory::external::{
    self, ExternalError, ExternalIndex, ExternalSource, RootPolicy, external_sources_supported,
};
use goat2_memory::forget::read_tombstones;

use super::MemoryService;

/// Serializes registry changes, and index passes with forgets and removals, and tracks running
/// index passes.
#[derive(Debug, Default)]
pub struct ExternalState {
    registry: Mutex<()>,
    /// Held for a whole index pass, a path forget, a removal purge and a tombstone scrub, so a
    /// pass never writes rows a concurrent forget or removal already dropped.
    passes: Mutex<()>,
    indexing: Mutex<HashSet<String>>,
}

fn join_err(e: tokio::task::JoinError) -> ExternalError {
    ExternalError {
        code: "external_index_error",
        message: e.to_string(),
    }
}

/// Whether registered external folders join a memory search (#5709): an unscoped or user-scope search with no
/// project or thread filter, and never for a bot whose memory is kept apart from shared memory.
pub fn external_search_applies(scope: Option<MemoryScope>, filtered: bool, isolated: bool) -> bool {
    !isolated && !filtered && matches!(scope, None | Some(MemoryScope::User))
}

fn unknown_source() -> ExternalError {
    ExternalError {
        code: "external_source_unknown",
        message: "no external folder with that id".to_owned(),
    }
}

/// Whether a registered root is currently a real folder (not gone, not a symlink).
fn root_present(src: &ExternalSource) -> bool {
    std::fs::symlink_metadata(&src.path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

fn status_all(
    memory_root: &Path,
    state: &ExternalState,
) -> Result<MemoryExternalSourcesResult, ExternalError> {
    let sources = external::load_registry(memory_root)?;
    let mut out = Vec::with_capacity(sources.len());
    if !sources.is_empty() {
        let idx = ExternalIndex::open(memory_root)?;
        let running = state.indexing.lock().map(|g| g.clone()).unwrap_or_default();
        for src in &sources {
            let mut st = idx.status(src)?;
            if running.contains(&src.id) {
                st.state = MemoryExternalSourceState::Indexing;
            }
            out.push(st);
        }
    }
    Ok(MemoryExternalSourcesResult {
        sources: out,
        supported: external_sources_supported(),
    })
}

/// Runs one index pass unless one is already running for the source.
fn index_one(memory_root: &Path, state: &ExternalState, src: &ExternalSource) {
    {
        let Ok(mut running) = state.indexing.lock() else {
            return;
        };
        if !running.insert(src.id.clone()) {
            return;
        }
    }
    let result = (|| -> Result<(), ExternalError> {
        let _pass = state.passes.lock().map_err(|_| unknown_source())?;
        // The source may have been removed while this pass waited for the lock.
        if !external::load_registry(memory_root)?
            .iter()
            .any(|s| s.id == src.id)
        {
            return Ok(());
        }
        let tombstones = read_tombstones(memory_root)?;
        let mut idx = ExternalIndex::open(memory_root)?;
        match idx.index_source(src, &tombstones) {
            Ok(_) => Ok(()),
            Err(e)
                if e.code == "external_source_missing" || e.code == "external_source_unknown" =>
            {
                Ok(())
            }
            // index_source recorded this one itself and kept the last report (#5758).
            Err(e) if e.code == "external_source_unreadable" => Err(e),
            Err(e) => {
                let _ = idx.record_error(&src.id, e.code);
                Err(e)
            }
        }
    })();
    if let Err(e) = result {
        tracing::warn!(source = %src.id, code = e.code, "external memory folder index pass failed");
    }
    if let Ok(mut running) = state.indexing.lock() {
        running.remove(&src.id);
    }
}

impl MemoryService {
    pub(crate) fn external_state(&self) -> Arc<ExternalState> {
        Arc::clone(&self.external)
    }

    fn external_policy(&self) -> RootPolicy {
        RootPolicy {
            home: std::env::var_os("HOME").map(PathBuf::from),
            data_dirs: vec![self.data_dir.clone(), self.memory_root.clone()],
        }
    }

    /// Every registered folder with its status.
    pub async fn external_sources(&self) -> Result<MemoryExternalSourcesResult, ExternalError> {
        let root = self.memory_root.clone();
        let state = self.external_state();
        tokio::task::spawn_blocking(move || status_all(&root, &state))
            .await
            .map_err(join_err)?
    }

    /// Validates (fail-closed), registers and indexes a folder; answers the updated list.
    pub async fn external_source_add(
        &self,
        path: String,
        label: Option<String>,
    ) -> Result<MemoryExternalSourcesResult, ExternalError> {
        let root = self.memory_root.clone();
        let state = self.external_state();
        let policy = self.external_policy();
        tokio::task::spawn_blocking(move || {
            let src = {
                let _guard = state.registry.lock().map_err(|_| unknown_source())?;
                let mut sources = external::load_registry(&root)?;
                let canonical = external::validate_root(&path, &policy, &sources)?;
                let src = ExternalSource {
                    id: external::new_source_id(),
                    path: canonical.to_string_lossy().into_owned(),
                    label: external::clean_label(label.as_deref(), &canonical),
                    added_at: goat2_memory::io::now_rfc3339(),
                };
                sources.push(src.clone());
                external::save_registry(&root, &sources)?;
                src
            };
            index_one(&root, &state, &src);
            status_all(&root, &state)
        })
        .await
        .map_err(join_err)?
    }

    /// Re-indexes one folder now.
    pub async fn external_source_refresh(
        &self,
        source_id: String,
    ) -> Result<MemoryExternalSourcesResult, ExternalError> {
        let root = self.memory_root.clone();
        let state = self.external_state();
        tokio::task::spawn_blocking(move || {
            let src = external::load_registry(&root)?
                .into_iter()
                .find(|s| s.id == source_id)
                .ok_or_else(unknown_source)?;
            index_one(&root, &state, &src);
            status_all(&root, &state)
        })
        .await
        .map_err(join_err)?
    }

    /// Unregisters a folder and purges its index rows; the folder itself is never touched.
    pub async fn external_source_remove(
        &self,
        source_id: String,
    ) -> Result<MemoryExternalSourcesResult, ExternalError> {
        let root = self.memory_root.clone();
        let state = self.external_state();
        tokio::task::spawn_blocking(move || {
            {
                let _guard = state.registry.lock().map_err(|_| unknown_source())?;
                let mut sources = external::load_registry(&root)?;
                let before = sources.len();
                sources.retain(|s| s.id != source_id);
                if sources.len() == before {
                    return Err(unknown_source());
                }
                external::save_registry(&root, &sources)?;
            }
            {
                let _pass = state.passes.lock().map_err(|_| unknown_source())?;
                ExternalIndex::open(&root)?.remove_source(&source_id)?;
            }
            status_all(&root, &state)
        })
        .await
        .map_err(join_err)?
    }

    /// One index pass over every registered folder (after host start and after a dream cycle).
    pub async fn refresh_all_external_sources(&self) {
        if !external_sources_supported() {
            return;
        }
        let root = self.memory_root.clone();
        let state = self.external_state();
        let _ = tokio::task::spawn_blocking(move || {
            let Ok(sources) = external::load_registry(&root) else {
                return;
            };
            for src in &sources {
                index_one(&root, &state, src);
            }
        })
        .await;
    }

    /// External hits for `query` (registered folders that are present), filtered against
    /// tombstones. Empty when memory is off or nothing is registered.
    pub async fn external_search(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemorySearchHit>, ExternalError> {
        if !self.is_enabled() || !external_sources_supported() {
            return Ok(Vec::new());
        }
        let root = self.memory_root.clone();
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || {
            let sources: Vec<(String, String)> = external::load_registry(&root)?
                .into_iter()
                .filter(root_present)
                .map(|s| (s.id, s.label))
                .collect();
            if sources.is_empty() {
                return Ok(Vec::new());
            }
            let tombstones = read_tombstones(&root)?;
            ExternalIndex::open(&root)?.search(&query, &sources, limit, &tombstones)
        })
        .await
        .map_err(join_err)?
    }

    /// Merges external hits for `query` into `res`, one policy for the Settings `memory_search` command and the MCP
    /// `memory_search` tool (#5709): up to a third of `limit` (at least two, never more than `limit`) is kept for
    /// them, and a failed external search marks `res` incomplete. The caller checks [external_search_applies].
    pub async fn merge_external_hits(
        &self,
        res: &mut MemorySearchResult,
        query: &str,
        limit: usize,
    ) {
        let limit = limit.max(1);
        match self.external_search(query, limit).await {
            Ok(ext) if !ext.is_empty() => {
                let reserved = ext.len().min((limit / 3).max(2)).min(limit);
                res.hits.truncate(limit.saturating_sub(reserved));
                res.hits.extend(ext.into_iter().take(reserved));
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(code = e.code, "external memory search failed");
                res.incomplete = true;
            }
        }
    }

    /// Read-only indexed text of `external/<sourceId>/<relPath>`.
    pub async fn external_read(
        &self,
        path: &str,
    ) -> Result<Option<MemoryFileDocument>, ExternalError> {
        if !external_sources_supported() {
            return Ok(None);
        }
        let root = self.memory_root.clone();
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            let active: Vec<String> = external::load_registry(&root)?
                .into_iter()
                .filter(root_present)
                .map(|s| s.id)
                .collect();
            let tombstones = read_tombstones(&root)?;
            let Some((content, revision, at)) =
                ExternalIndex::open(&root)?.read(&path, &active, &tombstones)?
            else {
                return Ok(None);
            };
            Ok(Some(MemoryFileDocument {
                bytes: content.len() as u64,
                path,
                kind: MemoryFileKind::External,
                content,
                revision,
                updated_at: at,
                synced: false,
                virtual_merged: false,
                history: None,
                conflicts: Vec::new(),
            }))
        })
        .await
        .map_err(join_err)?
    }

    /// Forgets one external file from the cache (the file on disk is untouched).
    pub async fn external_forget_path(&self, path: &str) -> Result<bool, ExternalError> {
        let root = self.memory_root.clone();
        let path = path.to_owned();
        let state = self.external_state();
        tokio::task::spawn_blocking(move || {
            let _pass = state.passes.lock().map_err(|_| unknown_source())?;
            ExternalIndex::open(&root)?.suppress_path(&path)
        })
        .await
        .map_err(join_err)?
    }

    /// Re-applies every tombstone to the external cache (after a sentence forget).
    pub async fn external_apply_tombstones(&self) -> Result<u32, ExternalError> {
        let root = self.memory_root.clone();
        let state = self.external_state();
        tokio::task::spawn_blocking(move || {
            let _pass = state.passes.lock().map_err(|_| unknown_source())?;
            if external::load_registry(&root)?.is_empty() {
                return Ok(0);
            }
            let tombstones = read_tombstones(&root)?;
            ExternalIndex::open(&root)?.apply_tombstones(&tombstones)
        })
        .await
        .map_err(join_err)?
    }
}
