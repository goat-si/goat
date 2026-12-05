//! Read-only storage candidates derived from host cards and Part 5 worktree facts.
//!
//! Ownerless entries under the managed root are protected. The listing is partial because
//! bounded discovery and registered-project inventory cannot establish that all trees were seen.
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use goat2_contracts::{RequestId, RequestKind, ThreadCard, ThreadId};
use sha2::{Digest, Sha256};

use goat2_host_diagnostics::storage_measure::{
    self, CandidateMeasurement, DirectoryIdentity, ScanLimits,
};

use super::{
    git::{Git, GitOptions, complete},
    inventory::{self, InventoryContext},
    lease::WorkspaceLease,
    ownership_receipt,
    prepare::CreatedCheckout,
};

#[derive(Debug)]
pub struct Candidate {
    pub id: String,
    pub path: PathBuf,
    pub thread_id: Option<String>,
    pub reason: String,
    pub metadata: Option<CandidateMeasurement>,
}

#[derive(Debug)]
pub struct Candidates {
    pub rows: Vec<Candidate>,
    /// Bounded enumeration cannot establish that every worktree was seen.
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

fn measure(
    data: &Path,
    path: &Path,
    identity: DirectoryIdentity,
    limits: ScanLimits,
) -> std::io::Result<CandidateMeasurement> {
    let worktrees = data.join("worktrees").canonicalize()?;
    let target = path.canonicalize()?;
    let relative = target
        .strip_prefix(worktrees)
        .map_err(std::io::Error::other)?;
    let parts: Vec<_> = relative.components().map(|c| c.as_os_str()).collect();
    #[cfg(unix)]
    let root = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(data)?
    };
    #[cfg(not(unix))]
    let root = std::fs::File::open(data)?;
    storage_measure::measure_candidate(&root, &parts, Some(identity), limits)
}

/// Directory entries are read through no-follow descriptors; they are never removal candidates.
#[cfg(unix)]
fn ownerless(
    data: &Path,
    ctx: &InventoryContext,
    row_limit: usize,
    limits: ScanLimits,
) -> Vec<Candidate> {
    use std::{
        ffi::{CStr, CString, OsString},
        os::{
            fd::{AsRawFd, FromRawFd, IntoRawFd},
            unix::{
                ffi::{OsStrExt, OsStringExt},
                fs::OpenOptionsExt,
            },
        },
    };
    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    fn open_child(parent: &std::fs::File, name: &std::ffi::OsStr) -> Option<std::fs::File> {
        let name = CString::new(name.as_bytes()).ok()?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        (fd >= 0).then(|| unsafe { std::fs::File::from_raw_fd(fd) })
    }
    fn names(
        dir: std::fs::File,
        budget: &mut usize,
        deadline: std::time::Instant,
    ) -> Vec<OsString> {
        let fd = dir.into_raw_fd();
        let raw = unsafe { libc::fdopendir(fd) };
        if raw.is_null() {
            unsafe {
                libc::close(fd);
            }
            return Vec::new();
        }
        let stream = Dir(raw);
        let mut names = Vec::new();
        while *budget > 0 && std::time::Instant::now() < deadline {
            let entry = unsafe { libc::readdir(stream.0) };
            if entry.is_null() {
                break;
            }
            *budget -= 1;
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(OsString::from_vec(name.to_vec()));
            }
        }
        names
    }
    let Ok(data_fd) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(data)
    else {
        return Vec::new();
    };
    let Some(worktrees) = open_child(&data_fd, std::ffi::OsStr::new("worktrees")) else {
        return Vec::new();
    };
    let Ok(copy) = worktrees.try_clone() else {
        return Vec::new();
    };
    let mut budget = limits.max_entries;
    let projects = names(copy, &mut budget, limits.deadline);
    let mut rows = Vec::new();
    for project in projects {
        if rows.len() >= row_limit || budget == 0 || std::time::Instant::now() >= limits.deadline {
            break;
        }
        let Some(dir) = open_child(&worktrees, &project) else {
            continue;
        };
        for name in names(dir, &mut budget, limits.deadline) {
            if rows.len() >= row_limit {
                break;
            }
            let path = data.join("worktrees").join(&project).join(&name);
            if !inventory::threads_within(&ctx.threads, &path).is_empty() {
                continue;
            }
            let mut hash = Sha256::new();
            hash.update(b"goat2-storage-ownerless-v1\0");
            hash.update(path.as_os_str().as_bytes());
            rows.push(Candidate {
                id: format!("{:x}", hash.finalize()),
                path,
                thread_id: None,
                reason: "no thread record; ownership and eligibility are unknown".into(),
                metadata: None,
            });
        }
    }
    rows
}

#[cfg(not(unix))]
fn ownerless(_: &Path, _: &InventoryContext, _: usize, _: ScanLimits) -> Vec<Candidate> {
    Vec::new()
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

fn candidate_lease(
    path: &Path,
    existing: Option<&WorkspaceLease>,
) -> Result<Option<WorkspaceLease>, ()> {
    match existing {
        Some(lease) if lease.covers_exact(path) => Ok(None),
        Some(_) => Err(()),
        None => super::lease::try_lease(path).map(Some).ok_or(()),
    }
}

fn omit_pending_request(
    card: &mut ThreadCard,
    fold: &mut goat2_contracts::Fold,
    request: &RequestId,
) -> bool {
    if !crate::diagnostics::storage_request::is_storage_request(request) {
        return false;
    }
    let mut matching = fold
        .open_requests
        .iter()
        .filter(|r| &r.request_id == request);
    let Some(found) = matching.next() else {
        return false;
    };
    if matching.next().is_some() || found.kind != RequestKind::Approval || found.run_id.is_some() {
        return false;
    }
    fold.open_requests.retain(|r| &r.request_id != request);
    goat2_thread_store::fold::refresh_status(card, fold);
    true
}

async fn evaluate(
    host: &crate::core::Host,
    ctx: &InventoryContext,
    card: &ThreadCard,
    path: PathBuf,
    limits: ScanLimits,
    existing_lease: Option<&WorkspaceLease>,
) -> Candidate {
    let mut row = Candidate {
        id: candidate_id(card, &path),
        path,
        thread_id: Some(card.id.as_str().to_owned()),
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
    let _lease = match candidate_lease(&row.path, existing_lease) {
        Ok(lease) => lease,
        Err(()) => protect!("worktree is in use or lease does not match"),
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
    let measured = measure(&host.inner.opts.data_dir, &row.path, identity, limits);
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
        match tokio::time::timeout_at(
            until,
            evaluate(host, &ctx, card, path.clone(), limits, None),
        )
        .await
        {
            Ok(row) => rows.push(row),
            Err(_) => {
                rows.push(Candidate {
                    id: candidate_id(card, &path),
                    path,
                    thread_id: Some(card.id.as_str().to_owned()),
                    reason: "deadline expired before verification".into(),
                    metadata: None,
                });
                break;
            }
        }
    }
    let remaining = limit.saturating_sub(rows.len());
    rows.extend(ownerless(
        &host.inner.opts.data_dir,
        &ctx,
        remaining,
        limits,
    ));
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
    limits: ScanLimits,
) -> Result<Option<Candidate>, inventory::InventoryError> {
    resolve_with_lease(host, id, limit, deadline, limits, None, None).await
}

/// For a pending host-owned storage approval already verified against its durable plan and log.
/// Only that exact request is excluded from the owner's busy projection; live runtime, queued
/// work, preparation and all other requests remain blockers. Never use for an unverified ID.
pub(crate) async fn resolve_for_pending(
    host: &crate::core::Host,
    id: &str,
    limit: usize,
    deadline: Duration,
    limits: ScanLimits,
    thread: &ThreadId,
    request: &RequestId,
) -> Result<Option<Candidate>, inventory::InventoryError> {
    resolve_with_lease(
        host,
        id,
        limit,
        deadline,
        limits,
        None,
        Some((thread, request)),
    )
    .await
}

/// Re-evaluate a server-owned candidate while the caller holds its exclusive Part 5 lease.
/// A mismatched lease leaves the candidate protected, and ownerless entries remain protected.
pub async fn revalidate_under_lease(
    host: &crate::core::Host,
    id: &str,
    limit: usize,
    deadline: Duration,
    limits: ScanLimits,
    lease: &WorkspaceLease,
) -> Result<Option<Candidate>, inventory::InventoryError> {
    resolve_with_lease(host, id, limit, deadline, limits, Some(lease), None).await
}

async fn resolve_with_lease(
    host: &crate::core::Host,
    id: &str,
    limit: usize,
    deadline: Duration,
    mut limits: ScanLimits,
    lease: Option<&WorkspaceLease>,
    pending: Option<(&ThreadId, &RequestId)>,
) -> Result<Option<Candidate>, inventory::InventoryError> {
    limits.deadline = limits.deadline.min(std::time::Instant::now() + deadline);
    let mut ctx = inventory::host_context(host)?;
    let mut cards = host.inner.store.cards();
    if let Some((thread, request)) = pending {
        let unavailable = || {
            inventory::InventoryError::Unavailable(
                "Pending storage approval cannot be verified".into(),
            )
        };
        let (mut card, mut fold) = host
            .inner
            .store
            .card_and_fold(thread)
            .ok_or_else(unavailable)?;
        if !omit_pending_request(&mut card, &mut fold, request) {
            return Err(unavailable());
        }
        let mut bound = inventory::BoundThread::from_card(&card).ok_or_else(unavailable)?;
        bound.busy |= host
            .inner
            .runtime
            .lock()
            .expect("runtime")
            .get(thread)
            .is_some_and(|rt| rt.busy || rt.active_run.is_some() || rt.live_subagents > 0);
        let old = ctx
            .threads
            .iter_mut()
            .find(|t| t.thread_id == thread.as_str())
            .ok_or_else(unavailable)?;
        *old = bound;
        let original = cards
            .iter_mut()
            .find(|c| c.id == *thread)
            .ok_or_else(unavailable)?;
        *original = card;
    }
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
        return Ok(ownerless(&host.inner.opts.data_dir, &ctx, limit, limits)
            .into_iter()
            .find(|row| row.id == id));
    };
    let result = tokio::time::timeout(
        deadline,
        evaluate(host, &ctx, card, path.clone(), limits, lease),
    )
    .await;
    Ok(Some(match result {
        Ok(row) => row,
        Err(_) => Candidate {
            id: candidate_id(card, &path),
            path,
            thread_id: Some(card.id.as_str().to_owned()),
            reason: "deadline expired before verification".into(),
            metadata: None,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_projection_excludes_only_the_exact_storage_approval() {
        use goat2_contracts::{
            Fold, InputId, InputMode, InputSource, QueuedInput, RunId, ThreadStatus,
        };
        use goat2_host_diagnostics::storage_approval::{PlanItem, PlanTarget, request};
        let card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/part5.json"
        ))
        .unwrap();
        let id = RequestId::new("storage_example");
        let approval = request::build(
            "device",
            &card.id,
            &id,
            &[PlanItem {
                item_id: "item".into(),
                path: "/tmp/example".into(),
                bytes: 1,
                mtime_hash: "hash".into(),
                target: PlanTarget::Worktree,
            }],
            1,
        )
        .unwrap();
        let mut fold = Fold::default();
        fold.open_requests.push(approval.clone());
        let mut with_approval = card.clone();
        goat2_thread_store::fold::refresh_status(&mut with_approval, &fold);
        assert_eq!(with_approval.status, ThreadStatus::NeedsYou);
        assert!(
            inventory::BoundThread::from_card(&with_approval)
                .unwrap()
                .busy
        );
        let mut projected = with_approval.clone();
        let mut quiet_fold = fold.clone();
        assert!(omit_pending_request(&mut projected, &mut quiet_fold, &id));
        assert!(!inventory::BoundThread::from_card(&projected).unwrap().busy);
        assert!(!omit_pending_request(&mut projected, &mut quiet_fold, &id));
        let mut other = approval.clone();
        other.request_id = RequestId::new("other_approval");
        fold.open_requests.push(other);
        let mut projected = with_approval.clone();
        assert!(omit_pending_request(&mut projected, &mut fold, &id));
        assert!(inventory::BoundThread::from_card(&projected).unwrap().busy);
        let mut queued = Fold::default();
        queued.open_requests.push(approval.clone());
        queued.queued_inputs.push(QueuedInput {
            input_id: InputId::new("input"),
            text: "queued".into(),
            mode: InputMode::Followup,
            source: InputSource::User,
            attachments: vec![],
            context_records: vec![],
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
        });
        let mut projected = card.clone();
        assert!(omit_pending_request(&mut projected, &mut queued, &id));
        assert!(inventory::BoundThread::from_card(&projected).unwrap().busy);
        let mut active = Fold::default();
        active.open_requests.push(approval);
        active.active_run_id = Some(RunId::new("run"));
        let mut projected = card;
        assert!(omit_pending_request(&mut projected, &mut active, &id));
        assert!(inventory::BoundThread::from_card(&projected).unwrap().busy);
    }

    #[test]
    fn matching_lease_is_reused_and_unrelated_lease_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("selected");
        let other = dir.path().join("other");
        std::fs::create_dir(&selected).unwrap();
        std::fs::create_dir(&other).unwrap();
        let held = super::super::lease::try_lease(&selected).unwrap();
        assert!(candidate_lease(&selected, Some(&held)).unwrap().is_none());
        assert!(candidate_lease(&other, Some(&held)).is_err());
        assert!(candidate_lease(&selected, None).is_err());
        drop(held);
        assert!(candidate_lease(&selected, None).unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn ownerless_rows_are_protected_and_bounded() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path().join("worktrees/project");
        std::fs::create_dir_all(root.join("one")).unwrap();
        std::fs::create_dir_all(root.join("two")).unwrap();
        let limits = ScanLimits {
            max_entries: 100,
            max_depth: 10,
            deadline: std::time::Instant::now() + Duration::from_secs(10),
        };
        let rows = ownerless(data.path(), &InventoryContext::default(), 1, limits);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].thread_id.is_none());
        assert!(rows[0].metadata.is_none());
        assert!(rows[0].reason.contains("unknown"));
        let expired = ScanLimits {
            deadline: std::time::Instant::now(),
            ..limits
        };
        assert!(ownerless(data.path(), &InventoryContext::default(), 10, expired).is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn measures_nested_candidate_from_data_root() {
        use std::os::unix::fs::MetadataExt;
        let data = tempfile::tempdir().unwrap();
        let candidate = data.path().join("worktrees/project/checkout");
        std::fs::create_dir_all(&candidate).unwrap();
        std::fs::write(candidate.join("file"), b"fixture").unwrap();
        let stat = std::fs::metadata(&candidate).unwrap();
        let identity = DirectoryIdentity {
            device: stat.dev(),
            inode: stat.ino(),
        };
        let limits = ScanLimits {
            max_entries: 100,
            max_depth: 10,
            deadline: std::time::Instant::now() + Duration::from_secs(10),
        };
        assert!(
            measure(data.path(), &candidate, identity, limits)
                .unwrap()
                .logical_bytes
                >= 7
        );
        let wrong = DirectoryIdentity {
            inode: identity.inode.wrapping_add(1),
            ..identity
        };
        assert!(measure(data.path(), &candidate, wrong, limits).is_err());
        let outer = tempfile::tempdir().unwrap();
        let link = outer.path().join("data-link");
        std::os::unix::fs::symlink(data.path(), &link).unwrap();
        assert!(measure(&link, &candidate, identity, limits).is_err());
    }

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
