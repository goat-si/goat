//! The host side of the repository map (MCP path `repo.map`): one process-wide [RepoMapService]
//! that keeps [goat2_repo_map::RepoMapper]'s parsed-tag cache warm between calls and runs each map
//! off the async runtime, at most [MAX_CONCURRENT_MAPS] at a time.
//!
//! The service decides nothing about access: the caller resolves and authorises the workspace root
//! and passes its own deny policy, which [goat2_repo_map] applies to every folder and file on top of
//! its built-in refusals.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::sync::Semaphore;

pub use goat2_repo_map::{
    DEFAULT_BUDGET_TOKENS, DenyFn, MAX_BUDGET_TOKENS, MAX_FILES_LIMIT, MAX_FOCUS_ENTRIES,
    MIN_BUDGET_TOKENS, RepoMap, RepoMapConfig, RepoMapError, RepoMapRequest, RepoMapper,
};

/// Maps running at once; more wait for a slot (a cold map of a large tree is CPU-heavy).
pub const MAX_CONCURRENT_MAPS: usize = 2;
/// Disk cache folders (data folders) with a live mapper; tests run several hosts in one process.
const MAX_MAPPERS: usize = 4;

/// The disk cache folder of a host data folder.
pub fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cache").join("repo-map")
}

/// Builds repository maps for the host.
pub struct RepoMapService {
    slots: Semaphore,
    /// One mapper (and so one memory cache) per disk cache folder, most recently used last.
    mappers: Mutex<Vec<(PathBuf, Arc<RepoMapper>)>>,
}

impl RepoMapService {
    /// The process-wide service.
    pub fn shared() -> &'static Self {
        static SERVICE: OnceLock<RepoMapService> = OnceLock::new();
        SERVICE.get_or_init(Self::new)
    }

    fn new() -> Self {
        Self {
            slots: Semaphore::new(MAX_CONCURRENT_MAPS),
            mappers: Mutex::new(Vec::new()),
        }
    }

    /// The mapper whose disk cache lives in `disk_dir`.
    fn mapper(&self, disk_dir: &Path) -> Arc<RepoMapper> {
        let mut mappers = self
            .mappers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(at) = mappers.iter().position(|(dir, _)| dir == disk_dir) {
            let entry = mappers.remove(at);
            let mapper = entry.1.clone();
            mappers.push(entry);
            return mapper;
        }
        let mapper = Arc::new(RepoMapper::new(RepoMapConfig {
            disk_dir: Some(disk_dir.to_path_buf()),
            ..RepoMapConfig::default()
        }));
        if mappers.len() >= MAX_MAPPERS {
            mappers.remove(0);
        }
        mappers.push((disk_dir.to_path_buf(), mapper.clone()));
        mapper
    }

    /// Maps `request` on a blocking thread, with its disk cache in `disk_dir` (see [cache_dir]).
    pub async fn map(
        &self,
        request: RepoMapRequest,
        deny: DenyFn,
        disk_dir: &Path,
    ) -> Result<RepoMap, RepoMapError> {
        let _slot = self
            .slots
            .acquire()
            .await
            .map_err(|_| RepoMapError::Io("the repository map service is closed".into()))?;
        let mapper = self.mapper(disk_dir);
        tokio::task::spawn_blocking(move || mapper.map(&request, &deny))
            .await
            .unwrap_or_else(|_| Err(RepoMapError::Io("the repository map failed".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow() -> DenyFn {
        Arc::new(|_: &Path, _| false)
    }

    #[tokio::test]
    async fn maps_share_one_warm_cache_per_data_folder() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace.path().join("src")).unwrap();
        std::fs::write(
            workspace.path().join("src/lib.rs"),
            "pub struct Shared;\npub fn make_shared() -> Shared { Shared }\n",
        )
        .unwrap();
        std::fs::write(
            workspace.path().join("src/user.rs"),
            "pub fn use_it() -> Shared { make_shared() }\n",
        )
        .unwrap();
        let service = RepoMapService::new();
        let request = RepoMapRequest {
            root: workspace.path().to_path_buf(),
            ..RepoMapRequest::default()
        };
        let disk = cache_dir(data.path());
        let cold = service.map(request.clone(), allow(), &disk).await.unwrap();
        assert_eq!((cold.cache.hits, cold.cache.misses), (0, 2));
        assert!(cold.map.contains("pub struct Shared"), "{}", cold.map);
        let warm = service.map(request.clone(), allow(), &disk).await.unwrap();
        assert_eq!((warm.cache.hits, warm.cache.misses), (2, 0));
        assert_eq!(warm.map, cold.map);
        assert!(disk.is_dir(), "the disk cache lives under the data folder");

        // Concurrent maps queue on the slots and all answer.
        let service = Arc::new(service);
        let mut running = Vec::new();
        for _ in 0..(MAX_CONCURRENT_MAPS * 3) {
            let (service, request, disk) = (service.clone(), request.clone(), disk.clone());
            running.push(tokio::spawn(async move {
                service.map(request, allow(), &disk).await
            }));
        }
        for task in running {
            assert_eq!(task.await.unwrap().unwrap().map, cold.map);
        }

        // A refusal keeps its reason.
        let mut outside = request;
        outside.path = Some("..".into());
        let refused = service.map(outside, allow(), &disk).await.unwrap_err();
        assert_eq!(refused.reason(), "workspace_path_outside_root");
    }

    #[test]
    fn mappers_are_kept_per_cache_folder_and_bounded() {
        let service = RepoMapService::new();
        let first = service.mapper(Path::new("/data/a"));
        assert!(Arc::ptr_eq(&first, &service.mapper(Path::new("/data/a"))));
        for i in 0..MAX_MAPPERS {
            service.mapper(Path::new(&format!("/data/{i}")));
        }
        assert!(!Arc::ptr_eq(&first, &service.mapper(Path::new("/data/a"))));
        assert!(service.mappers.lock().unwrap().len() <= MAX_MAPPERS);
    }
}
