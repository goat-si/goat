//! Report-only build output inventory for receipt-verified worktrees.
use crate::core::Host;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::worktree::{ownership_receipt, prepare::CreatedCheckout};
use goat2_contracts::StorageCleanupCandidate;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use goat2_contracts::ThreadId;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use goat2_host_diagnostics::storage_measure::{self, DirectoryIdentity, ScanLimits, ScanStatus};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use sha2::{Digest, Sha256};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::Path;
use std::time::Instant;

pub(super) const ID_PREFIX: &str = "build-output:";

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn list(
    host: &Host,
    max_rows: usize,
    deadline: Instant,
    max_entries: usize,
) -> Vec<StorageCleanupCandidate> {
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    let data = &host.inner.opts.data_dir;
    let Ok(root) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(data)
    else {
        return Vec::new();
    };
    let Ok(worktrees) = data.join("worktrees").canonicalize() else {
        return Vec::new();
    };
    let mut cards = host.inner.store.cards();
    cards.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    let mut rows = Vec::new();
    let mut remaining = max_entries;
    for card in cards {
        if rows.len() >= max_rows || remaining == 0 || Instant::now() >= deadline {
            break;
        }
        let Some(workspace) = card.workspace else {
            continue;
        };
        let (Some(path), Some(branch)) = (workspace.worktree_path, workspace.branch) else {
            continue;
        };
        let checkout = CreatedCheckout {
            path: path.clone(),
            branch,
        };
        let Some(id) = ownership_receipt::confirmed_identity(
            data,
            &card.id,
            Path::new(&workspace.root),
            &checkout,
        ) else {
            continue;
        };
        let Ok(canonical) = Path::new(&path).canonicalize() else {
            continue;
        };
        let Ok(relative) = canonical.strip_prefix(&worktrees) else {
            continue;
        };
        let parts: Vec<_> = relative.components().map(|c| c.as_os_str()).collect();
        let expected = DirectoryIdentity {
            device: id.device,
            inode: id.inode,
        };
        let Ok(scan) = storage_measure::discover_build_outputs(
            &root,
            &parts,
            expected,
            ScanLimits {
                max_entries: remaining,
                max_depth: 3,
                deadline,
            },
            max_rows - rows.len(),
        ) else {
            continue;
        };
        remaining = remaining.saturating_sub(scan.visited_entries);
        if !ownership_receipt::confirmed_identity(
            data,
            &card.id,
            Path::new(&workspace.root),
            &checkout,
        )
        .is_some_and(|current| current.device == id.device && current.inode == id.inode)
        {
            continue;
        }
        for output in scan.outputs {
            let output_path = canonical.join(&output.relative_path);
            let Some(text) = output_path.to_str() else {
                continue;
            };
            let mut hash = Sha256::new();
            hash.update(b"goat2-storage-build-output-v1\0");
            hash.update(card.id.as_str().as_bytes());
            hash.update(b"\0");
            hash.update(output_path.as_os_str().as_bytes());
            rows.push(StorageCleanupCandidate {
                item_id: format!("{ID_PREFIX}{:x}", hash.finalize()),
                kind: match output.kind {
                    storage_measure::BuildOutputKind::NodeModules => "node_modules",
                    storage_measure::BuildOutputKind::CargoTarget => "cargo_target",
                }
                .into(),
                path: text.into(),
                bytes: output.logical_bytes,
                eligible: false,
                reason: "Build output is report-only; its contents may contain user data".into(),
                thread_id: Some(ThreadId::new(card.id.as_str())),
                snapshot_ref: None,
            });
        }
        if scan.status == ScanStatus::Partial && Instant::now() >= deadline {
            break;
        }
    }
    rows
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn list(_: &Host, _: usize, _: Instant, _: usize) -> Vec<StorageCleanupCandidate> {
    Vec::new()
}
