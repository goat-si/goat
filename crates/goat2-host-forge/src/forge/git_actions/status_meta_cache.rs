//! Cached repository metadata (`remotes`, `default_branch`, `source_control_provider`) and
//! branch merge-base resolution for warm `git status` reads (`status.rs`).

use super::*;
use goat2_contracts::SourceControlProviderInfo;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Instant, SystemTime};

const MAX_CACHED_BASES_PER_REPO: usize = 16;

static REPO_META: LazyLock<Mutex<HashMap<PathBuf, RepoMetaCache>>> = LazyLock::new(Mutex::default);

#[derive(Clone, PartialEq, Eq)]
pub(super) struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ino: u64,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        ino: std::os::unix::fs::MetadataExt::ino(&meta),
    })
}

fn is_uncached_test_path(path: &Path) -> bool {
    #[cfg(test)]
    {
        super::UNCACHED_PATHS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|uncached| path.starts_with(uncached))
    }
    #[cfg(not(test))]
    {
        let _ = path;
        false
    }
}

#[derive(Clone)]
pub(super) struct RepoDirs {
    pub(super) physical_root: PathBuf,
    pub(super) git_dir: Option<PathBuf>,
    pub(super) common_dir: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
struct RepoMetaStamp {
    config: Option<FileStamp>,
    worktree_config: Option<FileStamp>,
    reftable: bool,
    refs_index: Option<FileStamp>,
    /// Raw contents of `refs/remotes/<primary>/HEAD` (~32 bytes) so same-length rewrites
    /// (`main` -> `prod`) on non-Unix filesystems with coarse mtime never collide.
    remote_head_content: Option<String>,
    /// Stamp of the symref target `<common_dir>/<target_ref>` so creating/deleting the remote
    /// default branch ref invalidates the cached default branch immediately.
    remote_head_target: Option<FileStamp>,
}

fn compute_repo_meta_stamp(dirs: &RepoDirs, primary_remote: Option<&str>) -> Option<RepoMetaStamp> {
    let common_dir = dirs.common_dir.as_deref()?;
    let config = file_stamp(&common_dir.join("config"));
    let worktree_config = dirs
        .git_dir
        .as_deref()
        .and_then(|dir| file_stamp(&dir.join("config.worktree")));
    let reftable = common_dir.join("reftable").is_dir();
    let refs_index = if reftable {
        file_stamp(&common_dir.join("reftable").join("tables.list"))
    } else {
        file_stamp(&common_dir.join("packed-refs"))
    };
    let (remote_head_content, remote_head_target) = if reftable {
        (None, None)
    } else if let Some(remote) = primary_remote {
        let head_path = common_dir
            .join("refs")
            .join("remotes")
            .join(remote)
            .join("HEAD");
        let content = std::fs::read_to_string(&head_path)
            .ok()
            .map(|s| s.trim().to_owned());
        let target = content
            .as_deref()
            .and_then(|c| c.strip_prefix("ref:"))
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .and_then(|r| file_stamp(&common_dir.join(r)));
        (content, target)
    } else {
        (None, None)
    };
    Some(RepoMetaStamp {
        config,
        worktree_config,
        reftable,
        refs_index,
        remote_head_content,
        remote_head_target,
    })
}

#[derive(Clone)]
pub(super) struct CachedRepoMeta {
    stamp: RepoMetaStamp,
    pub(super) remotes: Vec<String>,
    pub(super) default_branch: Option<String>,
    pub(super) source_control_provider: Option<SourceControlProviderInfo>,
    looked_up: Instant,
}

#[derive(Clone)]
struct CachedBaseRef {
    config: Option<FileStamp>,
    worktree_config: Option<FileStamp>,
    reftable: bool,
    refs_index: Option<FileStamp>,
    /// For files-backend repos: `(ref_path, loose_file_existed)` for every ref probed during
    /// `resolve_base_with_probes`. Combined with `refs_index` (`packed-refs`) and `config`, any
    /// creation, deletion, or config override invalidates the entry immediately.
    probed_refs: Vec<(String, bool)>,
    resolved: Option<String>,
    looked_up: Instant,
}

#[derive(Default)]
struct RepoMetaCache {
    meta: Option<CachedRepoMeta>,
    base_refs: HashMap<(String, Option<String>, Option<String>), CachedBaseRef>,
}

fn cached_repo_meta(dirs: &RepoDirs) -> Option<CachedRepoMeta> {
    if is_uncached_test_path(&dirs.physical_root) {
        return None;
    }
    let cache = REPO_META.lock().unwrap_or_else(|e| e.into_inner());
    let entry = cache.get(&dirs.physical_root)?;
    let meta = entry.meta.as_ref()?;
    if meta.looked_up.elapsed() >= super::PATHS_TTL {
        return None;
    }
    let primary = crate::worktree::default_branch::resolve_primary_remote(&meta.remotes);
    let current = compute_repo_meta_stamp(dirs, primary)?;
    (current == meta.stamp).then(|| meta.clone())
}

fn remember_repo_meta(dirs: &RepoDirs, meta: CachedRepoMeta) {
    if is_uncached_test_path(&dirs.physical_root) {
        return;
    }
    let mut cache = REPO_META.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= super::MAX_CACHED_PATHS && !cache.contains_key(&dirs.physical_root) {
        cache.clear();
    }
    cache.entry(dirs.physical_root.clone()).or_default().meta = Some(meta);
}

pub(super) async fn resolve_repo_meta(
    git: &Git,
    cwd: &Path,
    repo_dirs: Option<&RepoDirs>,
) -> Result<
    (
        Vec<String>,
        Option<String>,
        Option<SourceControlProviderInfo>,
    ),
    GitActionError,
> {
    if let Some(dirs) = repo_dirs
        && let Some(hit) = cached_repo_meta(dirs)
    {
        return Ok((hit.remotes, hit.default_branch, hit.source_control_provider));
    }
    let remotes = list_remotes(git, cwd).await?;
    let (default_branch, source_control_provider) = tokio::join!(
        async {
            crate::worktree::default_branch::resolve_primary_default_branch(git, cwd, &remotes)
                .await
                .ok()
                .flatten()
        },
        provider::resolve_source_control_provider(git, cwd, &remotes),
    );
    if let Some(dirs) = repo_dirs {
        let primary = crate::worktree::default_branch::resolve_primary_remote(&remotes);
        if let Some(stamp) = compute_repo_meta_stamp(dirs, primary) {
            remember_repo_meta(
                dirs,
                CachedRepoMeta {
                    stamp,
                    remotes: remotes.clone(),
                    default_branch: default_branch.clone(),
                    source_control_provider: source_control_provider.clone(),
                    looked_up: Instant::now(),
                },
            );
        }
    }
    Ok((remotes, default_branch, source_control_provider))
}

pub(super) fn cached_base_ref(
    dirs: &RepoDirs,
    branch: &str,
    primary_remote: Option<&str>,
    default_branch: Option<&str>,
) -> Option<Option<String>> {
    if is_uncached_test_path(&dirs.physical_root) {
        return None;
    }
    let common_dir = dirs.common_dir.as_deref()?;
    let cache = REPO_META.lock().unwrap_or_else(|e| e.into_inner());
    let repo = cache.get(&dirs.physical_root)?;
    let key = (
        branch.to_owned(),
        primary_remote.map(str::to_owned),
        default_branch.map(str::to_owned),
    );
    let cached = repo.base_refs.get(&key)?;
    if cached.looked_up.elapsed() >= super::PATHS_TTL {
        return None;
    }
    let config = file_stamp(&common_dir.join("config"));
    let worktree_config = dirs
        .git_dir
        .as_deref()
        .and_then(|dir| file_stamp(&dir.join("config.worktree")));
    let reftable = common_dir.join("reftable").is_dir();
    let refs_index = if reftable {
        file_stamp(&common_dir.join("reftable").join("tables.list"))
    } else {
        file_stamp(&common_dir.join("packed-refs"))
    };
    if config != cached.config
        || worktree_config != cached.worktree_config
        || reftable != cached.reftable
        || refs_index != cached.refs_index
    {
        return None;
    }
    if !reftable {
        for (ref_path, existed) in &cached.probed_refs {
            if common_dir.join(ref_path).is_file() != *existed {
                return None;
            }
        }
    }
    Some(cached.resolved.clone())
}

pub(super) fn remember_base_ref(
    dirs: &RepoDirs,
    branch: &str,
    primary_remote: Option<&str>,
    default_branch: Option<&str>,
    resolved: Option<String>,
    probed: Vec<String>,
) {
    if is_uncached_test_path(&dirs.physical_root) {
        return;
    }
    let Some(common_dir) = dirs.common_dir.as_deref() else {
        return;
    };
    let config = file_stamp(&common_dir.join("config"));
    let worktree_config = dirs
        .git_dir
        .as_deref()
        .and_then(|dir| file_stamp(&dir.join("config.worktree")));
    let reftable = common_dir.join("reftable").is_dir();
    let refs_index = if reftable {
        file_stamp(&common_dir.join("reftable").join("tables.list"))
    } else {
        file_stamp(&common_dir.join("packed-refs"))
    };
    let probed_refs = if reftable {
        Vec::new()
    } else {
        probed
            .into_iter()
            .map(|r| {
                let exists = common_dir.join(&r).is_file();
                (r, exists)
            })
            .collect()
    };
    let mut cache = REPO_META.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= super::MAX_CACHED_PATHS && !cache.contains_key(&dirs.physical_root) {
        cache.clear();
    }
    let entry = cache.entry(dirs.physical_root.clone()).or_default();
    if entry.base_refs.len() >= MAX_CACHED_BASES_PER_REPO {
        entry
            .base_refs
            .retain(|_, v| v.looked_up.elapsed() < super::PATHS_TTL);
        if entry.base_refs.len() >= MAX_CACHED_BASES_PER_REPO {
            entry.base_refs.clear();
        }
    }
    entry.base_refs.insert(
        (
            branch.to_owned(),
            primary_remote.map(str::to_owned),
            default_branch.map(str::to_owned),
        ),
        CachedBaseRef {
            config,
            worktree_config,
            reftable,
            refs_index,
            probed_refs,
            resolved,
            looked_up: Instant::now(),
        },
    );
}
