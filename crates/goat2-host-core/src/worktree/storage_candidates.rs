//! Read-only storage candidates derived from host cards and Part 5 worktree facts.
//!
//! The listing is intentionally partial: cards cannot enumerate ownerless worktrees. Consumers
//! must display that limitation and re-resolve immediately before any subsequent operation.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use goat2_contracts::ThreadCard;
use sha2::{Digest, Sha256};

use goat2_host_diagnostics::storage_measure::{
    self, CandidateMeasurement, DirectoryIdentity, ScanLimits,
};

use super::{
    git::{Git, GitOptions, complete},
    inventory::{self, InventoryContext},
    ownership_receipt,
    prepare::CreatedCheckout,
};

#[derive(Debug)]
pub struct Candidate {
    pub id: String,
    pub path: PathBuf,
    pub thread_id: String,
    pub reason: String,
    pub metadata: Option<CandidateMeasurement>,
}

#[derive(Debug)]
pub struct Candidates {
    pub rows: Vec<Candidate>,
    /// Card enumeration cannot establish that ownerless or unregistered trees do not exist.
    pub partial: bool,
}

fn candidate_id(card: &ThreadCard, path: &Path) -> String {
    let mut hash = Sha256::new();
    hash.update(b"goat2-storage-worktree-v1\0");
    hash.update(card.id.as_str().as_bytes());
    hash.update(b"\0");
    hash.update(path.to_string_lossy().as_bytes());
    format!("{:x}", hash.finalize())
}

fn inside_root(data: &Path, path: &Path) -> bool {
    match (data.join("worktrees").canonicalize(), path.canonicalize()) {
        (Ok(root), Ok(path)) => path != root && path.starts_with(root),
        _ => false,
    }
}

async fn ignored_files(git: &Git, path: &Path) -> Result<bool, ()> {
    let out = git
        .run(
            "storage.candidate.ignored",
            path,
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
                "--directory",
            ],
            GitOptions {
                max_stdout: Some(1024 * 1024),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ())?;
    if !out.success() || complete("storage.candidate.ignored", path, &out).is_err() {
        return Err(());
    }
    Ok(!out.stdout.is_empty())
}

async fn has_submodules(git: &Git, path: &Path) -> Result<bool, ()> {
    let out = git
        .run(
            "storage.candidate.submodules",
            path,
            &["ls-files", "--stage", "-z"],
            GitOptions {
                max_stdout: Some(1024 * 1024),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ())?;
    if !out.success() || complete("storage.candidate.submodules", path, &out).is_err() {
        return Err(());
    }
    Ok(out
        .stdout
        .split('\0')
        .any(|entry| entry.starts_with("160000 ")))
}

async fn evaluate(
    host: &crate::core::Host,
    ctx: &InventoryContext,
    card: &ThreadCard,
    path: PathBuf,
    limits: ScanLimits,
) -> Candidate {
    let mut row = Candidate {
        id: candidate_id(card, &path),
        path,
        thread_id: card.id.as_str().to_owned(),
        reason: String::new(),
        metadata: None,
    };
    macro_rules! protect {
        ($reason:expr) => {{
            row.reason = $reason.to_string();
            return row;
        }};
    }
    if !inside_root(&host.inner.opts.data_dir, &row.path) {
        protect!("outside the data worktrees folder or path cannot be verified");
    }
    if card.pinned_at.is_some() {
        protect!("thread is pinned");
    }
    if card.archived_at.is_none() && card.settled_at.is_none() {
        protect!("thread inactivity is not established");
    }
    let git = Git::default();
    let facts = match inventory::scan_one(&git, ctx, &row.path).await {
        Ok(Some(f)) => f,
        _ => protect!("worktree registration or status could not be verified"),
    };
    if facts.entry.missing {
        protect!("worktree is missing");
    }
    if let Some(reason) = inventory::sweep_blocker(&facts) {
        protect!(reason);
    }
    let records = match super::list::list_worktrees(
        &git,
        "storage.candidate.registration",
        &facts.entry.repository,
    )
    .await
    {
        Ok(records) => records,
        Err(_) => protect!("worktree lock could not be checked"),
    };
    let canonical = row.path.canonicalize().ok();
    let record = records
        .iter()
        .find(|r| canonical.is_some() && r.path.canonicalize().ok() == canonical);
    match record {
        Some(r) if r.locked.is_none() && !r.prunable && !r.bare => {}
        _ => protect!("worktree is locked or its registration is uncertain"),
    }
    if facts.entry.threads.len() != 1 || facts.entry.threads[0].thread_id != card.id.as_str() {
        protect!("worktree ownership is shared or unknown");
    }
    let Some(branch) = facts.entry.branch.clone() else {
        protect!("worktree branch is unknown");
    };
    let checkout = CreatedCheckout {
        path: row.path.to_string_lossy().into_owned(),
        branch,
    };
    #[cfg(unix)]
    let identity = match ownership_receipt::confirmed_identity(
        &host.inner.opts.data_dir,
        &card.id,
        &facts.entry.repository,
        &checkout,
    ) {
        Some(identity) => DirectoryIdentity {
            device: identity.device,
            inode: identity.inode,
        },
        None => protect!("GOAT creation ownership is unknown"),
    };
    #[cfg(not(unix))]
    let identity: DirectoryIdentity = {
        let _ = checkout;
        protect!("GOAT creation ownership is unknown")
    };
    let Some(_lease) = super::lease::try_lease(&row.path) else {
        protect!("worktree is in use or lease is unavailable");
    };
    if let Err(reason) = inventory::unsaved_work(&git, &facts).await {
        protect!(reason);
    }
    match ignored_files(&git, &row.path).await {
        Ok(false) => {}
        Ok(true) => protect!("ignored files are not covered by a snapshot"),
        Err(()) => protect!("ignored files could not be checked"),
    }
    match has_submodules(&git, &row.path).await {
        Ok(false) => {}
        Ok(true) => protect!("submodule contents are not covered by a snapshot"),
        Err(()) => protect!("submodule contents could not be checked"),
    }
    let measured = (|| -> std::io::Result<CandidateMeasurement> {
        let root = host.inner.opts.data_dir.join("worktrees").canonicalize()?;
        let target = row.path.canonicalize()?;
        let relative = target.strip_prefix(&root).map_err(std::io::Error::other)?;
        let parts: Vec<_> = relative.components().map(|c| c.as_os_str()).collect();
        let root = std::fs::File::open(root)?;
        storage_measure::measure_candidate(&root, &parts, Some(identity), limits)
    })();
    match measured {
        Ok(value) => {
            #[cfg(unix)]
            if !ownership_receipt::confirmed_identity(
                &host.inner.opts.data_dir,
                &card.id,
                &facts.entry.repository,
                &checkout,
            )
            .is_some_and(|current| {
                current.device == identity.device && current.inode == identity.inode
            }) {
                protect!("ownership changed during measurement");
            }
            row.metadata = Some(value);
            row.reason = "registered, owned and inactive; no unsaved or ignored files found".into();
        }
        Err(reason) => row.reason = format!("measurement unavailable: {reason}"),
    }
    row
}

/// Bounded by `limit`, `deadline`, and measurement limits; protected rows have no metadata.
pub async fn list(
    host: &crate::core::Host,
    limit: usize,
    deadline: Duration,
    mut limits: ScanLimits,
) -> Result<Candidates, inventory::InventoryError> {
    limits.deadline = limits.deadline.min(std::time::Instant::now() + deadline);
    let ctx = inventory::host_context(host)?;
    let mut cards = host.inner.store.cards();
    cards.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    let mut rows = Vec::new();
    let until = tokio::time::Instant::now() + deadline;
    for card in &cards {
        let Some(workspace) = &card.workspace else {
            continue;
        };
        let path = workspace.worktree_path.as_ref().unwrap_or(&workspace.root);
        if rows.len() >= limit {
            break;
        }
        let path = PathBuf::from(path);
        match tokio::time::timeout_at(until, evaluate(host, &ctx, card, path.clone(), limits)).await
        {
            Ok(row) => rows.push(row),
            Err(_) => {
                rows.push(Candidate {
                    id: candidate_id(card, &path),
                    path,
                    thread_id: card.id.as_str().to_owned(),
                    reason: "deadline expired before verification".into(),
                    metadata: None,
                });
                break;
            }
        }
    }
    Ok(Candidates {
        rows,
        partial: true,
    })
}

/// IDs are generated by the host; paths supplied by clients are never accepted.
pub async fn resolve(
    host: &crate::core::Host,
    id: &str,
    limit: usize,
    deadline: Duration,
    mut limits: ScanLimits,
) -> Result<Option<Candidate>, inventory::InventoryError> {
    limits.deadline = limits.deadline.min(std::time::Instant::now() + deadline);
    let ctx = inventory::host_context(host)?;
    let mut cards = host.inner.store.cards();
    cards.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    let selected = cards
        .iter()
        .filter_map(|card| {
            let workspace = card.workspace.as_ref()?;
            let path = PathBuf::from(workspace.worktree_path.as_ref().unwrap_or(&workspace.root));
            Some((card, path))
        })
        .take(limit)
        .find(|(card, path)| candidate_id(card, path) == id);
    let Some((card, path)) = selected else {
        return Ok(None);
    };
    let result =
        tokio::time::timeout(deadline, evaluate(host, &ctx, card, path.clone(), limits)).await;
    Ok(Some(match result {
        Ok(row) => row,
        Err(_) => Candidate {
            id: candidate_id(card, &path),
            path,
            thread_id: card.id.as_str().to_owned(),
            reason: "deadline expired before verification".into(),
            metadata: None,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ignored_files_are_detected() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(dir.path().join(".gitignore"), "local-secret\n").unwrap();
        let git = Git::default();
        assert_eq!(ignored_files(&git, dir.path()).await, Ok(false));
        std::fs::write(dir.path().join("local-secret"), "fixture").unwrap();
        assert_eq!(ignored_files(&git, dir.path()).await, Ok(true));
    }

    #[test]
    fn confines_paths_to_existing_worktree_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worktrees");
        std::fs::create_dir_all(root.join("project/checkout")).unwrap();
        assert!(inside_root(dir.path(), &root.join("project/checkout")));
        assert!(!inside_root(dir.path(), &root));
        assert!(!inside_root(dir.path(), dir.path()));
        assert!(!inside_root(dir.path(), &root.join("missing")));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("worktrees");
        std::fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("escape")).unwrap();
        assert!(!inside_root(dir.path(), &root.join("escape")));
    }
}
