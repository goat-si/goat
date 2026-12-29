//! The snapshot ref cleanup's scan: which folders to list refs in (one per repository) and the
//! listing and deletion of unreferenced snapshot refs, with bounded warnings.

use std::path::PathBuf;

use super::{
    off_worker, orphan_git_deadline, referenced_snapshots, repository_git_args,
    snapshot_root_candidates,
};

/// Bounds the warnings of one cleanup pass. A host with many folders on one broken disk or
/// with many broken repositories would otherwise log one warning per folder at every startup
/// (125 lines at one startup on a real host); after [`Self::LIMIT`] the rest go to debug and
/// one line at the end says how many.
#[derive(Default)]
struct ScanWarnings {
    warned: usize,
    suppressed: usize,
}

impl ScanWarnings {
    /// Mirrors the not-responding breaker below: three failures say enough.
    const LIMIT: usize = 3;

    /// Whether the next failure is logged as a warning (else at debug).
    fn admit(&mut self) -> bool {
        if self.warned < Self::LIMIT {
            self.warned += 1;
            true
        } else {
            self.suppressed += 1;
            false
        }
    }

    fn finish(&self) {
        if self.suppressed > 0 {
            tracing::warn!(
                suppressed = self.suppressed,
                "more fork snapshot cleanup failures were logged at debug level"
            );
        }
    }
}

/// One failure of the snapshot cleanup: a warning while the pass's budget lasts, else debug.
macro_rules! scan_failure {
    ($warnings:expr, $($event:tt)+) => {
        if $warnings.admit() {
            tracing::warn!($($event)+)
        } else {
            tracing::debug!($($event)+)
        }
    };
}

/// The folders to scan for snapshot refs, one per repository, with the number skipped for a
/// failure. Refs live in a repository's common Git directory, so every linked worktree lists the
/// same refs: the first folder (in path order) of each common directory is kept. A folder that no
/// longer exists or is not in a repository is left out at debug level: historical cards keep the
/// paths of deleted worktrees, and no Git is started there.
async fn scan_roots(
    git: &crate::worktree::git::Git,
    roots: impl IntoIterator<Item = PathBuf>,
    deadline: std::time::Duration,
    warnings: &mut ScanWarnings,
) -> (Vec<PathBuf>, usize) {
    // Background work must not pile up stuck probes: after a few folders that did not answer, the
    // rest of this pass is skipped (every worktree on one stuck volume would otherwise each hold a
    // blocking thread; seen on a host on 2026-12-05).
    const STOP_AFTER_NOT_RESPONDING: usize = 3;
    let mut not_responding = 0;
    let mut skipped = 0;
    let mut common_dirs = std::collections::HashSet::new();
    let mut selected = Vec::new();
    for root in roots {
        if not_responding >= STOP_AFTER_NOT_RESPONDING {
            skipped += 1;
            continue;
        }
        // This runs at start-up, for nobody: it must not make macOS ask about an external volume.
        if !goat2_engine_api::external_volume::background_may_read(&root) {
            tracing::debug!(root = %root.display(), "skipping fork snapshot scan: macOS has not allowed this volume");
            skipped += 1;
            continue;
        }
        // A folder that does not answer (stuck disk, share or macOS permission prompt) is skipped
        // after one bounded probe, and at once while it is known not to answer: no git is started
        // there to hang until its deadline and leave a stuck process behind (a host on 2026-12-05
        // logged one TimedOut scan every 30 s, one per root on the stuck volume).
        let probe_root = root.clone();
        let probed = goat2_host_worktree::fs_gate::probe(root.clone(), move || {
            std::fs::metadata(&probe_root).map(|m| m.is_dir())
        })
        .await;
        match probed {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                tracing::debug!(root = %root.display(), "skipping fork snapshot scan: not a folder");
                continue;
            }
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                tracing::debug!(root = %root.display(), "skipping fork snapshot scan: the folder no longer exists");
                continue;
            }
            Ok(Err(e)) => {
                scan_failure!(warnings, root = %root.display(), error = %e, "skipping fork snapshot scan");
                skipped += 1;
                continue;
            }
            Err(e) => {
                if matches!(
                    e,
                    goat2_host_worktree::fs_gate::FsGateError::NotResponding { .. }
                ) {
                    not_responding += 1;
                }
                scan_failure!(warnings, root = %root.display(), error = %e, "skipping fork snapshot scan");
                skipped += 1;
                continue;
            }
        }
        let args = repository_git_args(
            &root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        );
        #[cfg(test)]
        super::test_hooks::note_git(&root, "fork snapshot repository");
        let output = git
            .run(
                "fork snapshot repository",
                &root,
                &args,
                crate::worktree::git::GitOptions {
                    timeout: Some(deadline),
                    allow_non_zero_exit: true,
                    // Git's English message tells "not a repository" from a real failure.
                    env: vec![("LC_ALL".into(), "C".into())],
                    ..Default::default()
                },
            )
            .await;
        let output = match output {
            Ok(output) => output,
            Err(e) => {
                scan_failure!(warnings, root = %root.display(), reason = ?e.reason, exit_code = ?e.exit_code, "skipping fork snapshot scan");
                skipped += 1;
                continue;
            }
        };
        if !output.success() {
            if output.stderr.contains("not a git repository") {
                tracing::debug!(root = %root.display(), "skipping fork snapshot scan: not in a Git repository");
            } else {
                scan_failure!(warnings, root = %root.display(), exit_code = ?output.exit_code, "skipping fork snapshot scan");
                skipped += 1;
            }
            continue;
        }
        if let Err(e) = crate::worktree::git::complete("fork snapshot repository", &root, &output) {
            scan_failure!(warnings, root = %root.display(), reason = ?e.reason, "skipping incomplete fork snapshot scan");
            skipped += 1;
            continue;
        }
        let common_dir = output.stdout.trim();
        if common_dir.is_empty() {
            scan_failure!(warnings, root = %root.display(), "skipping fork snapshot scan: Git named no repository folder");
            skipped += 1;
            continue;
        }
        if !common_dirs.insert(PathBuf::from(common_dir)) {
            tracing::debug!(root = %root.display(), common_dir, "fork snapshot scan: the repository is already listed");
            continue;
        }
        selected.push(root);
    }
    (selected, skipped)
}

pub(super) async fn cleanup_unreferenced_refs(host: &crate::core::Host) -> (usize, usize) {
    let listed = {
        let host = host.clone();
        off_worker(move || Ok(snapshot_root_candidates(&host))).await
    };
    let (roots, mut skipped) = match listed {
        Ok(listed) => listed,
        Err(e) => {
            tracing::warn!("cannot list the fork snapshot repositories: {e}");
            return (0, 1);
        }
    };
    let mut cleaned = 0;
    let git = crate::worktree::git::Git::default();
    let deadline = orphan_git_deadline(&host.options().data_dir);
    let mut warnings = ScanWarnings::default();
    let (roots, roots_skipped) = scan_roots(&git, roots, deadline, &mut warnings).await;
    skipped += roots_skipped;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for root in roots {
        let scan_args = repository_git_args(
            &root,
            &[
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(committerdate:unix)",
                "refs/goat/snapshots/",
            ],
        );
        #[cfg(test)]
        super::test_hooks::note_git(&root, "fork snapshot scan");
        let listing = git
            .run(
                "fork snapshot scan",
                &root,
                &scan_args,
                crate::worktree::git::GitOptions {
                    timeout: Some(deadline),
                    ..Default::default()
                },
            )
            .await;
        let listing = match listing {
            Ok(listing) => listing,
            Err(e) => {
                scan_failure!(warnings, root = %root.display(), reason = ?e.reason, exit_code = ?e.exit_code, "skipping fork snapshot scan");
                skipped += 1;
                continue;
            }
        };
        if let Err(e) = crate::worktree::git::complete("fork snapshot scan", &root, &listing) {
            scan_failure!(warnings, root = %root.display(), reason = ?e.reason, exit_code = ?e.exit_code, "skipping incomplete fork snapshot scan");
            skipped += 1;
            continue;
        }
        for line in listing.stdout.lines() {
            let parts: Vec<_> = line.split('\t').collect();
            if parts.len() != 3 {
                skipped += 1;
                continue;
            }
            let (reference, oid) = (parts[0], parts[1]);
            let valid = reference
                .strip_prefix("refs/goat/snapshots/fork-")
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .is_some()
                && matches!(oid.len(), 40 | 64)
                && oid.bytes().all(|b| b.is_ascii_hexdigit())
                && parts[2]
                    .parse::<u64>()
                    .is_ok_and(|time| now.saturating_sub(time) >= 24 * 60 * 60 && time <= now);
            if !valid {
                skipped += 1;
                continue;
            }
            let _admission = host.command_lock().lock("fork_cleanup").await;
            if host.has_in_flight_commands() {
                skipped += 1;
                continue;
            }
            if !host
                .fork_cleanup_claims()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
            {
                skipped += 1;
                continue;
            }
            // Reads every saved launch of this home and its siblings; only the wait holds the command lock.
            let unreferenced = {
                let (host, reference) = (host.clone(), reference.to_owned());
                off_worker(move || {
                    Ok(crate::dev_import::snapshot_ref_unreferenced_across_homes(
                        &host.options().data_dir,
                        host.options().dev_data_dir.as_deref(),
                        &reference,
                        |dir| referenced_snapshots(dir, None),
                    ))
                })
                .await
            };
            if !unreferenced.unwrap_or(false) {
                skipped += 1;
                continue;
            }
            drop(_admission);
            let delete_args = repository_git_args(&root, &["update-ref", "-d", reference, oid]);
            match git
                .run(
                    "fork snapshot cleanup",
                    &root,
                    &delete_args,
                    crate::worktree::git::GitOptions {
                        timeout: Some(deadline),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(_) => cleaned += 1,
                Err(e) => {
                    scan_failure!(warnings, root = %root.display(), reason = ?e.reason, exit_code = ?e.exit_code, "cannot clean unreferenced fork snapshot");
                    skipped += 1;
                }
            }
        }
    }
    warnings.finish();
    (cleaned, skipped)
}
