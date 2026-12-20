//! Non-Unix (Windows) read-only disk breakdown (rejecting symlinks & reparse points)
//! and fail-closed bounded cleanup.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{
    BreakdownStatus, CleanupItemReport, CleanupOutcome, CleanupScope, DiskUsageBreakdown,
    DiskUsageCategory, RemainingBudget, StorageBreakdownService, ThreadDiskUsage, TraversalLimits,
    is_root_db_or_wal_name, is_symlink_or_reparse, is_valid_thread_id,
};

pub(super) fn scan_breakdown(
    service: &StorageBreakdownService,
    limits: TraversalLimits,
    normalized_active: &BTreeSet<String>,
) -> DiskUsageBreakdown {
    let mut report = DiskUsageBreakdown::empty(
        &service.data_dir,
        service.cache_root.as_deref(),
        BreakdownStatus::Complete,
    );
    let deadline = Instant::now() + limits.max_duration;
    let mut scanned_scratch_roots: Vec<PathBuf> = Vec::new();

    if let Ok(root_meta) = fs::symlink_metadata(&service.data_dir) {
        if is_symlink_or_reparse(&root_meta) || !root_meta.is_dir() {
            report.status = BreakdownStatus::Partial;
        } else if let Ok(entries) = fs::read_dir(&service.data_dir) {
            let canon_data =
                fs::canonicalize(&service.data_dir).unwrap_or_else(|_| service.data_dir.clone());
            for entry in entries.flatten() {
                if report.visited_entries >= limits.max_entries || Instant::now() >= deadline {
                    report.status = BreakdownStatus::Partial;
                    break;
                }
                report.visited_entries += 1;
                let name = entry.file_name().to_string_lossy().into_owned();
                let cat = match name.as_str() {
                    "threads" => Some(DiskUsageCategory::ThreadDbsWal),
                    "blobs" | "assets" => Some(DiskUsageCategory::AttachmentsBlobs),
                    "worktrees" => Some(DiskUsageCategory::ManagedWorktrees),
                    "tmp" | "temp" | "cache" | "caches" | "scratch" => {
                        Some(DiskUsageCategory::ScratchCaches)
                    }
                    other if is_root_db_or_wal_name(other) => Some(DiskUsageCategory::ThreadDbsWal),
                    _ => None,
                };
                let Some(cat) = cat else {
                    continue;
                };
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    mark_truncated(&mut report, cat);
                    continue;
                };
                if is_symlink_or_reparse(&meta) {
                    if let Some(c) = report.categories.get_mut(&cat) {
                        c.skipped_symlinks += 1;
                    }
                    continue;
                }
                if meta.is_file() {
                    if let Some(c) = report.categories.get_mut(&cat) {
                        c.bytes = c.bytes.saturating_add(meta.len());
                        c.file_count += 1;
                    }
                } else if meta.is_dir() {
                    if cat == DiskUsageCategory::ScratchCaches {
                        scanned_scratch_roots.push(canon_data.join(&name));
                    }
                    if let Some(c) = report.categories.get_mut(&cat) {
                        c.dir_count += 1;
                    }
                    let ctx = WalkCtx {
                        limits: &limits,
                        deadline,
                        normalized_active,
                    };
                    walk_non_unix(&path, 1, cat, name == "threads", None, &ctx, &mut report);
                }
            }
        } else {
            report.status = BreakdownStatus::Partial;
        }
    }

    if let Some(cache_root) = &service.cache_root {
        match fs::symlink_metadata(cache_root) {
            Ok(meta) if is_symlink_or_reparse(&meta) => {
                if let Some(c) = report.categories.get_mut(&DiskUsageCategory::ScratchCaches) {
                    c.skipped_symlinks += 1;
                }
                mark_truncated(&mut report, DiskUsageCategory::ScratchCaches);
            }
            Ok(meta) if meta.is_dir() => {
                let canon_cache =
                    fs::canonicalize(cache_root).unwrap_or_else(|_| cache_root.clone());
                for sub in CleanupScope::ManagedCacheRoot.allowed_subroots() {
                    let sub_path = canon_cache.join(sub);
                    let canon_sub = fs::canonicalize(&sub_path).unwrap_or(sub_path);
                    if scanned_scratch_roots
                        .iter()
                        .any(|seen| canon_sub.starts_with(seen) || seen.starts_with(&canon_sub))
                    {
                        continue;
                    }
                    let Ok(sub_meta) = fs::symlink_metadata(&canon_sub) else {
                        continue;
                    };
                    if is_symlink_or_reparse(&sub_meta) {
                        if let Some(c) =
                            report.categories.get_mut(&DiskUsageCategory::ScratchCaches)
                        {
                            c.skipped_symlinks += 1;
                        }
                        continue;
                    }
                    if sub_meta.is_dir() {
                        scanned_scratch_roots.push(canon_sub.clone());
                        if let Some(c) =
                            report.categories.get_mut(&DiskUsageCategory::ScratchCaches)
                        {
                            c.dir_count += 1;
                        }
                        let ctx = WalkCtx {
                            limits: &limits,
                            deadline,
                            normalized_active,
                        };
                        walk_non_unix(
                            &canon_sub,
                            1,
                            DiskUsageCategory::ScratchCaches,
                            false,
                            None,
                            &ctx,
                            &mut report,
                        );
                    }
                }
            }
            Ok(_) => {
                mark_truncated(&mut report, DiskUsageCategory::ScratchCaches);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                mark_truncated(&mut report, DiskUsageCategory::ScratchCaches);
            }
        }
    }

    report.finalize_totals();
    report
}

fn mark_truncated(report: &mut DiskUsageBreakdown, cat: DiskUsageCategory) {
    report.status = BreakdownStatus::Partial;
    if let Some(c) = report.categories.get_mut(&cat) {
        c.truncated = true;
    }
}

struct WalkCtx<'a> {
    limits: &'a TraversalLimits,
    deadline: Instant,
    normalized_active: &'a BTreeSet<String>,
}

fn walk_non_unix(
    dir: &Path,
    depth: usize,
    category: DiskUsageCategory,
    in_threads_root: bool,
    thread_id: Option<&str>,
    ctx: &WalkCtx<'_>,
    report: &mut DiskUsageBreakdown,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        mark_truncated(report, category);
        return;
    };
    for entry in entries.flatten() {
        if report.visited_entries >= ctx.limits.max_entries || Instant::now() >= ctx.deadline {
            mark_truncated(report, category);
            return;
        }
        report.visited_entries += 1;
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            mark_truncated(report, category);
            continue;
        };
        if is_symlink_or_reparse(&meta) {
            if let Some(c) = report.categories.get_mut(&category) {
                c.skipped_symlinks += 1;
            }
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_thread: Option<String> = if in_threads_root && depth == 1 {
            if meta.is_dir()
                && !name.starts_with(".trash-")
                && !name.starts_with(".restore-staging-")
                && !name.starts_with(".restore-intent-")
                && is_valid_thread_id(&name)
            {
                Some(name.clone())
            } else {
                None
            }
        } else {
            thread_id.map(ToOwned::to_owned)
        };
        let child_cat = if depth == 2
            && category == DiskUsageCategory::ThreadDbsWal
            && child_thread.is_some()
            && name == "blobs"
        {
            DiskUsageCategory::AttachmentsBlobs
        } else {
            category
        };
        if meta.is_file() {
            let size = meta.len();
            if let Some(c) = report.categories.get_mut(&child_cat) {
                c.bytes = c.bytes.saturating_add(size);
                c.file_count += 1;
            }
            if let Some(tid) = child_thread.as_deref() {
                let is_active = ctx.normalized_active.contains(&tid.to_ascii_lowercase());
                let t = report
                    .threads
                    .entry(tid.to_owned())
                    .or_insert_with(|| ThreadDiskUsage {
                        thread_id: tid.to_owned(),
                        db_wal_bytes: 0,
                        blob_bytes: 0,
                        total_bytes: 0,
                        file_count: 0,
                        is_active,
                    });
                if child_cat == DiskUsageCategory::AttachmentsBlobs {
                    t.blob_bytes = t.blob_bytes.saturating_add(size);
                } else {
                    t.db_wal_bytes = t.db_wal_bytes.saturating_add(size);
                }
                t.total_bytes = t.total_bytes.saturating_add(size);
                t.file_count += 1;
            }
        } else if meta.is_dir() {
            if depth >= ctx.limits.max_depth.min(32) {
                mark_truncated(report, child_cat);
                continue;
            }
            if let Some(c) = report.categories.get_mut(&child_cat) {
                c.dir_count += 1;
            }
            walk_non_unix(
                &path,
                depth + 1,
                child_cat,
                false,
                child_thread.as_deref(),
                ctx,
                report,
            );
        }
    }
}

pub(super) fn cleanup_target(
    scope: CleanupScope,
    rel_display: &str,
    _budget: RemainingBudget,
) -> CleanupItemReport {
    CleanupItemReport {
        scope,
        relative_path: rel_display.to_owned(),
        outcome: CleanupOutcome::RefusedUnsupportedPlatform,
        reason: "dirfd-confined TOCTOU-safe bounded cleanup is only supported on Unix platforms"
            .to_owned(),
        bytes: 0,
        removed_files: 0,
        removed_dirs: 0,
    }
}
