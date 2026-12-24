//! Background orphan fork launch and unreferenced snapshot ref cleanup (moved out of
//! `goat2-host-core/src/worktree/wiring.rs`, P16-1 Wave C2.2).

use std::path::{Path, PathBuf};

use goat2_contracts::ThreadId;

use super::wiring::StoredLaunch;
#[cfg(test)]
use super::wiring::register_snapshot_repository;
#[cfg(any(test, feature = "test-support"))]
use super::wiring::test_hooks;

/// Releases a per-key cleanup claim even if the background task is cancelled during Git.
struct CleanupClaim {
    host: crate::core::Host,
    key: String,
    done: tokio::sync::watch::Sender<bool>,
}

impl Drop for CleanupClaim {
    fn drop(&mut self) {
        self.host
            .fork_cleanup_claims()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
        let _ = self.done.send(true);
    }
}

// Background cleanup holds no command lock during Git; only a fork with the same key waits on
// its claim. A skipped orphan is left for a later startup. Loaded shutdown-test runs took
// 7–12 s without identifying the wait, so allow more time for these calls.
const ORPHAN_GIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn orphan_git_deadline(data_dir: &Path) -> std::time::Duration {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(deadline) = test_hooks::GIT_DEADLINES.lock().unwrap().get(data_dir) {
        return *deadline;
    }
    let _ = data_dir;
    ORPHAN_GIT_DEADLINE
}

/// Keep interrupted admissions available for retry for a day. Startup removes only expired,
/// cardless fork admissions whose snapshot still has the object the admission published.
pub async fn cleanup_orphan_forks(host: &crate::core::Host) {
    use sha2::{Digest, Sha256};
    #[cfg(any(test, feature = "test-support"))]
    {
        let pause = test_hooks::PAUSES
            .lock()
            .unwrap()
            .remove(&host.options().data_dir);
        if let Some(pause) = pause {
            pause.ready.notify_one();
            pause.release.notified().await;
        }
    }
    let dir = host.options().data_dir.join("worktree-launch");
    let entries: Vec<_> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries.flatten().collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            tracing::warn!("cannot read saved worktree launches: {e}");
            tracing::info!(cleaned = 0, skipped = 1, "fork snapshot cleanup finished");
            return;
        }
    };
    let (mut cleaned, mut seen) = (0usize, 0usize);
    for entry in entries {
        seen += 1;
        let name = entry.file_name();
        let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if !name.starts_with("thr_fork_") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let old = metadata
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= std::time::Duration::from_secs(24 * 60 * 60));
        if !old {
            continue;
        }
        let id = ThreadId::new(name);
        let Ok(launch_bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(launch) = serde_json::from_slice::<StoredLaunch>(&launch_bytes) else {
            continue;
        };
        let Some(admission) = launch.fork_admission.clone() else {
            continue;
        };
        let Some(key) = admission.created.client_request_id.as_deref() else {
            continue;
        };
        let digest = Sha256::digest(key.as_bytes());
        let expected: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        if name != format!("thr_fork_{}", &expected[..24]) {
            continue;
        }
        // Only admission checks and claim insertion hold the command lock; all file and Git
        // operations happen outside it. A same-key fork waits on this claim.
        let admission_guard = host.command_lock().lock("fork_cleanup").await;
        if !matches!(host.store().card_checked(&id), Ok(None))
            || host.has_in_flight_command_key(key)
        {
            continue;
        }
        let claim = {
            let mut claims = host
                .fork_cleanup_claims()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if claims.contains_key(key) {
                continue;
            }
            let (done, receiver) = tokio::sync::watch::channel(false);
            claims.insert(key.to_owned(), receiver);
            CleanupClaim {
                host: host.clone(),
                key: key.to_owned(),
                done,
            }
        };
        drop(admission_guard);
        let unchanged = std::fs::read(entry.path()).is_ok_and(|bytes| bytes == launch_bytes);
        let still_old = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= std::time::Duration::from_secs(24 * 60 * 60));
        if !unchanged || !still_old {
            continue;
        }
        match (
            launch.extras.carry_snapshot.as_deref(),
            admission.snapshot_oid.as_deref(),
        ) {
            (Some(reference), Some(oid))
                if reference
                    .strip_prefix("refs/goat/snapshots/fork-")
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    .is_some()
                    && matches!(oid.len(), 40 | 64)
                    && oid.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                let git = super::git::Git::default();
                let others = referenced_snapshots(&host.options().data_dir, Some(&entry.path()));
                if !matches!(others, Ok(ref refs) if !refs.contains(reference)) {
                    continue;
                }
                let inspect_args = repository_git_args(
                    &admission.source_root,
                    &["rev-parse", "--verify", "--end-of-options", reference],
                );
                #[cfg(any(test, feature = "test-support"))]
                {
                    let pause = test_hooks::CLAIM_PAUSES
                        .lock()
                        .unwrap()
                        .remove(&host.options().data_dir);
                    if let Some(pause) = pause {
                        pause.ready.notify_one();
                        pause.release.notified().await;
                    }
                }
                let actual = git
                    .run(
                        "fork snapshot inspection",
                        &admission.source_root,
                        &inspect_args,
                        super::git::GitOptions {
                            timeout: Some(orphan_git_deadline(&host.options().data_dir)),
                            ..Default::default()
                        },
                    )
                    .await;
                match actual {
                    Err(e) => {
                        tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "skipping orphan fork cleanup: snapshot inspection failed");
                        continue;
                    }
                    Ok(output) if output.stdout.trim() != oid => {
                        tracing::warn!("skipping orphan fork cleanup: snapshot oid mismatch");
                        continue;
                    }
                    Ok(_) => {}
                }
                if let Err(e) = std::fs::remove_file(entry.path()) {
                    tracing::warn!("cannot remove orphan fork launch: {e}");
                    continue;
                }
                let delete_args = repository_git_args(
                    &admission.source_root,
                    &["update-ref", "-d", reference, oid],
                );
                if let Err(e) = git
                    .run(
                        "fork snapshot cleanup",
                        &admission.source_root,
                        &delete_args,
                        super::git::GitOptions {
                            timeout: Some(orphan_git_deadline(&host.options().data_dir)),
                            ..Default::default()
                        },
                    )
                    .await
                {
                    tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "cannot clean orphan fork snapshot");
                    continue;
                }
                cleaned += 1;
            }
            (None, None) => {
                if let Err(e) = std::fs::remove_file(entry.path()) {
                    tracing::warn!("cannot remove orphan fork launch: {e}");
                } else {
                    cleaned += 1;
                }
            }
            _ => continue,
        }
        drop(claim);
    }
    let (ref_cleaned, ref_skipped) = cleanup_unreferenced_refs(host).await;
    tracing::info!(
        cleaned = cleaned + ref_cleaned,
        skipped = seen - cleaned + ref_skipped,
        "fork snapshot cleanup finished"
    );
}

/// Read every launch before deleting an unreferenced ref. An unreadable or incomplete launch
/// makes ownership uncertain, so the sweep refuses to delete any refs on that pass.
fn referenced_snapshots(
    data_dir: &Path,
    except: Option<&Path>,
) -> std::io::Result<std::collections::HashSet<String>> {
    let mut refs = std::collections::HashSet::new();
    let entries = match std::fs::read_dir(data_dir.join("worktree-launch")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(refs),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if except == Some(entry.path().as_path()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".json") && !name.ends_with(".json.partial") {
            continue;
        }
        let bytes = std::fs::read(entry.path())?;
        let launch: StoredLaunch = serde_json::from_slice(&bytes)?;
        if let Some(reference) = launch.extras.carry_snapshot {
            refs.insert(reference);
        }
    }
    Ok(refs)
}

/// Every folder that may hold snapshot refs (the fork snapshot repository records, every card's
/// folders, every project root) in path order, so the folder chosen for each repository stays
/// the same from pass to pass; with the number of unreadable records.
fn snapshot_root_candidates(
    host: &crate::core::Host,
) -> (std::collections::BTreeSet<PathBuf>, usize) {
    use sha2::{Digest, Sha256};
    // Path order keeps the folder chosen for each repository the same from pass to pass.
    let mut roots = std::collections::BTreeSet::new();
    let mut skipped = 0;
    match std::fs::read_dir(host.options().data_dir.join("fork-snapshot-repositories")) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        skipped += 1;
                        tracing::warn!("cannot inspect a fork snapshot repository record");
                        continue;
                    }
                };
                let name = entry.file_name();
                let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                    continue;
                };
                let Ok(bytes) = std::fs::read(entry.path()) else {
                    skipped += 1;
                    tracing::warn!("cannot read a fork snapshot repository record");
                    continue;
                };
                let digest = Sha256::digest(&bytes);
                let expected: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                if name != expected {
                    skipped += 1;
                    tracing::warn!("invalid fork snapshot repository record");
                    continue;
                }
                match serde_json::from_slice::<PathBuf>(&bytes) {
                    Ok(root) if root.is_absolute() => {
                        roots.insert(root);
                    }
                    _ => {
                        skipped += 1;
                        tracing::warn!("invalid fork snapshot repository record");
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            skipped += 1;
            tracing::warn!("cannot read fork snapshot repositories: {e}");
        }
    }
    for card in host.store().cards() {
        roots.insert(PathBuf::from(card.engine.cwd));
        if let Some(workspace) = card.workspace {
            roots.insert(PathBuf::from(workspace.root));
            if let Some(path) = workspace.worktree_path {
                roots.insert(PathBuf::from(path));
            }
        }
    }
    if let Ok(projects) = host.forge_state().projects() {
        for project in projects.list(true) {
            roots.insert(PathBuf::from(project.workspace_root.as_str()));
        }
    }
    (roots, skipped)
}

#[path = "wiring_scan.rs"]
mod scan;
use scan::cleanup_unreferenced_refs;

/// Git's `safe.bareRepository=explicit` requires an explicit git-dir when scanning a common
/// Git directory. Worktree paths from older records continue to use normal discovery.
fn repository_git_args(root: &Path, args: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    if root.join("HEAD").is_file() && root.join("objects").is_dir() {
        result.push("--git-dir=.".into());
    }
    result.extend(args.iter().map(|arg| (*arg).to_owned()));
    result
}

#[cfg(test)]
#[path = "wiring_scan_tests.rs"]
mod scan_tests;
