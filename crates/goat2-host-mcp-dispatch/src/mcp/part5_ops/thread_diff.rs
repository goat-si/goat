//! `thread.diff` MCP operation: checkpoint and worktree diffs with bounded patches and untracked files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::checkpoint::{
    capture::is_work_tree,
    diff::{
        CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, CHECKPOINT_DIFF_TRUNCATED_MARKER, DiffFormat,
        capped_patch, checkpoint_ref, diff_checkpoints, parse_raw_numstat,
    },
    git::{Git as CheckpointGit, Overflow},
};
use crate::core::Host;
use crate::core::commands::worktree_handoff::invalid_params;

use crate::mcp::fenced_paths;
use goat2_host_kit::data_folders::SkipList;
use goat2_host_kit::fenced_files::{FencedCaller, FencedFolder};
use goat2_host_ports::mcp::part5_ops::*;

use super::{
    DEFAULT_MAX_PATCH_BYTES, GIT_EMPTY_TREE_SHA, MAX_DIFF_FILES, MAX_UNTRACKED_INSPECT_BYTES,
    resolve_thread_target,
};

// ------------------------------------------------------------------ 5. thread.diff

pub(super) fn map_diff_status(change_type: Option<&str>) -> &'static str {
    match change_type {
        Some("new") => "added",
        Some("deleted") => "deleted",
        Some("rename-pure" | "rename-changed") => "renamed",
        _ => "modified",
    }
}

pub(super) fn truncate_patch_utf8(
    mut bytes: Vec<u8>,
    max_bytes: usize,
    force_truncated: bool,
) -> (String, bool) {
    if bytes.len() <= max_bytes && !force_truncated {
        return (String::from_utf8_lossy(&bytes).into_owned(), false);
    }
    let keep = max_bytes.saturating_sub(CHECKPOINT_DIFF_TRUNCATED_MARKER.len());
    bytes.truncate(keep);
    let mut text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let mut buf = e.into_bytes();
            if std::str::from_utf8(&buf[valid..]).is_err() && buf.len() - valid < 4 {
                buf.truncate(valid);
            }
            String::from_utf8_lossy(&buf).into_owned()
        }
    };
    text.push_str(CHECKPOINT_DIFF_TRUNCATED_MARKER);
    (text, true)
}

pub(super) struct UntrackedEntry {
    path: String,
    status: &'static str,
    additions: u64,
}

pub(super) struct UntrackedInspection {
    entries: Vec<UntrackedEntry>,
    files_truncated: bool,
    total_additions: u64,
    patch_bytes: Vec<u8>,
    patch_truncated: bool,
}

/// The work folder of a diff for a caller behind the Vault fence.
pub(super) struct FencedDiff {
    work: FencedFolder,
    hidden: SkipList,
}

impl FencedDiff {
    fn new(caller: &FencedCaller, cwd: &Path) -> Result<Self, Box<SurfaceResult>> {
        let work = fenced_paths::work_folder(caller, cwd)?;
        let hidden = work.skip_list();
        let hidden = hidden.map_err(|refused| Box::new(fenced_paths::refusal(&refused)))?;
        Ok(Self { work, hidden })
    }

    /// Whether nothing is said about a path: it lies in a hidden folder, or a link has taken the place of a folder on the way
    /// since git listed it.
    fn leaves_out(&self, relative: &str) -> bool {
        let relative = Path::new(relative);
        let is_hidden = |hidden: &PathBuf| relative.starts_with(hidden);
        let parent = relative.parent().unwrap_or(Path::new(""));
        self.hidden.paths().iter().any(is_hidden)
            || self.hidden.skips(&self.work.path().join(relative))
            || !matches!(self.work.resolve(parent), Ok(Some(real)) if real == parent)
    }

    fn read(&self, relative: &str) -> std::io::Result<Vec<u8>> {
        use std::io::Read as _;
        let file = (self.work.read(Path::new(relative))).map_err(std::io::Error::other)?;
        let mut bytes = Vec::new();
        (file.take(MAX_UNTRACKED_INSPECT_BYTES as u64 + 1)).read_to_end(&mut bytes)?;
        if bytes.len() > MAX_UNTRACKED_INSPECT_BYTES {
            return Err(std::io::Error::other("the file grew"));
        }
        Ok(bytes)
    }
}

/// Inspect untracked paths strictly inside `spawn_blocking`, using `symlink_metadata` so symlinks
/// are NEVER followed or read, skipping file reads when `include_patch` is false or once the
/// remaining patch byte budget is exhausted, and capping file entries to `remaining_file_slots`.
pub(super) fn inspect_untracked_files_blocking(
    cwd: &Path,
    untracked_paths: Vec<String>,
    include_patch: bool,
    mut remaining_patch_bytes: usize,
    patch_already_truncated: bool,
    remaining_file_slots: usize,
    fenced: Option<&FencedDiff>,
) -> UntrackedInspection {
    let mut entries = Vec::new();
    let mut files_truncated = false;
    let mut total_additions = 0u64;
    let mut patch_bytes = Vec::new();
    let mut budget_exhausted =
        patch_already_truncated || (include_patch && remaining_patch_bytes == 0);
    let mut patch_truncated = patch_already_truncated;

    for rel in untracked_paths {
        if fenced.is_some_and(|diff| diff.leaves_out(&rel)) {
            continue;
        }
        let full = cwd.join(&rel);
        let meta = std::fs::symlink_metadata(&full).ok();
        let is_symlink = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());

        let (status, additions, snippet_opt) = if is_symlink {
            let snippet = if include_patch && !budget_exhausted {
                let target_str = std::fs::read_link(&full)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                Some(format!(
                    "diff --git a/{rel} b/{rel}\nnew file mode 120000\n--- /dev/null\n+++ b/{rel}\n@@ -0,0 +1 @@\n+{target_str}\n\\ No newline at end of file\n"
                ))
            } else {
                if include_patch && budget_exhausted {
                    patch_truncated = true;
                }
                None
            };
            ("added", 1u64, snippet)
        } else if !include_patch {
            ("untracked", 0u64, None)
        } else if budget_exhausted {
            patch_truncated = true;
            ("untracked", 0u64, None)
        } else if let Some(ref m) = meta
            && m.is_file()
            && (m.len() as usize) <= MAX_UNTRACKED_INSPECT_BYTES
        {
            let read = match fenced {
                None => std::fs::read(&full),
                Some(diff) => diff.read(&rel),
            };
            match read {
                Ok(bytes) if !bytes.contains(&0) => match std::str::from_utf8(&bytes) {
                    Ok(text) => {
                        let lines: Vec<&str> = text.lines().collect();
                        let adds = lines.len() as u64;
                        let mut patch = format!(
                            "diff --git a/{rel} b/{rel}\nnew file mode 100644\n--- /dev/null\n+++ b/{rel}\n"
                        );
                        if !lines.is_empty() {
                            patch.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
                            for line in lines {
                                patch.push('+');
                                patch.push_str(line);
                                patch.push('\n');
                            }
                        }
                        ("untracked", adds, Some(patch))
                    }
                    Err(_) => ("untracked", 0u64, None),
                },
                _ => ("untracked", 0u64, None),
            }
        } else {
            ("untracked", 0u64, None)
        };

        total_additions = total_additions.saturating_add(additions);
        if entries.len() < remaining_file_slots {
            entries.push(UntrackedEntry {
                path: rel,
                status,
                additions,
            });
        } else {
            files_truncated = true;
        }

        if include_patch && let Some(snippet) = snippet_opt {
            let bytes = snippet.as_bytes();
            if bytes.len() > remaining_patch_bytes {
                patch_bytes.extend_from_slice(&bytes[..remaining_patch_bytes]);
                remaining_patch_bytes = 0;
                budget_exhausted = true;
                patch_truncated = true;
            } else {
                patch_bytes.extend_from_slice(bytes);
                remaining_patch_bytes -= bytes.len();
                if remaining_patch_bytes == 0 {
                    budget_exhausted = true;
                }
            }
        }
    }

    UntrackedInspection {
        entries,
        files_truncated,
        total_additions,
        patch_bytes,
        patch_truncated,
    }
}

pub(super) async fn handle_thread_diff(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: ThreadDiffArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(c) => c,
        Err(err) => return (*err).into(),
    };

    let workspace_root = card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.clone())
        .filter(|p| !p.trim().is_empty())
        .or_else(|| {
            card.workspace
                .as_ref()
                .map(|w| w.root.clone())
                .filter(|p| !p.trim().is_empty())
        })
        .unwrap_or_else(|| card.engine.cwd.clone());
    let cwd = PathBuf::from(&workspace_root);

    let fenced = match fenced_paths::fenced(caller) {
        None => None,
        Some(fence) => {
            let cwd = cwd.clone();
            let checked = tokio::task::spawn_blocking(move || FencedDiff::new(&fence, &cwd));
            match checked.await {
                Ok(Ok(diff)) => Some(diff),
                Ok(Err(refusal)) => return *refusal,
                Err(err) => {
                    return SurfaceResult::err(
                        ErrorCode::Internal,
                        "internal",
                        err.to_string(),
                        false,
                    );
                }
            }
        }
    };

    if !cwd.exists() || !is_work_tree(&cwd).await {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_a_git_repo",
            "Thread workspace is not a git repository.",
            false,
        );
    }

    let include_patch = args.include_patch.unwrap_or(true);
    let max_patch_bytes = args
        .max_patch_bytes
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_MAX_PATCH_BYTES)
        .clamp(1, MAX_PATCH_BYTES_CAP);

    if let Some(from_turn) = args.from_checkpoint {
        let from_ref = checkpoint_ref(card.id.as_str(), from_turn);
        let to_ref = match args.to_checkpoint {
            Some(to_turn) => checkpoint_ref(card.id.as_str(), to_turn),
            None => "HEAD".to_owned(),
        };
        let (raw_bytes, _) = match diff_checkpoints(
            &cwd,
            &from_ref,
            &to_ref,
            false,
            DiffFormat::RawNumstat,
            CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
            None,
        )
        .await
        {
            Ok(out) => out,
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "checkpoint_diff_failed",
                    err.to_string(),
                    false,
                );
            }
        };
        let stats = parse_raw_numstat(&raw_bytes);
        let files_truncated = stats.len() > MAX_DIFF_FILES;
        let mut total_additions = 0u64;
        let mut total_deletions = 0u64;
        let mut files: Vec<Value> = Vec::with_capacity(stats.len().min(MAX_DIFF_FILES));
        for f in &stats {
            total_additions = total_additions.saturating_add(u64::from(f.additions));
            total_deletions = total_deletions.saturating_add(u64::from(f.deletions));
            if files.len() < MAX_DIFF_FILES {
                files.push(json!({
                    "path": f.path,
                    "status": map_diff_status(f.change_type.as_deref()),
                    "additions": f.additions,
                    "deletions": f.deletions,
                }));
            }
        }

        let (patch, patch_truncated) = if include_patch {
            match capped_patch(&cwd, &from_ref, &to_ref, false, &[None], max_patch_bytes).await {
                Ok((p, t)) => (Some(p), t),
                Err(err) => {
                    return SurfaceResult::err(
                        ErrorCode::FailedPrecondition,
                        "checkpoint_diff_failed",
                        err.to_string(),
                        false,
                    );
                }
            }
        } else {
            (None, false)
        };

        return SurfaceResult::ok(json!({
            "threadId": card.id,
            "workspaceRoot": workspace_root,
            "mode": "checkpoint_range",
            "files": files,
            "totalAdditions": total_additions,
            "totalDeletions": total_deletions,
            "patch": patch,
            "truncated": patch_truncated || files_truncated,
            "filesTruncated": files_truncated,
        }));
    }

    // Working-tree mode: tracked changes vs HEAD (or empty tree on unborn HEAD) + untracked files.
    let head_exists = CheckpointGit::new(&cwd, ["rev-parse", "--verify", "HEAD"])
        .allow_nonzero()
        .run()
        .await
        .is_ok_and(|out| out.code == 0);
    let base_ref = if head_exists {
        "HEAD"
    } else {
        GIT_EMPTY_TREE_SHA
    };

    let raw_out = match CheckpointGit::new(
        &cwd,
        [
            "-c",
            "diff.relative=false",
            "-c",
            "diff.suppressBlankEmpty=false",
            "diff",
            "--raw",
            "--numstat",
            "-z",
            "--no-abbrev",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base_ref,
        ],
    )
    .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, Overflow::Error)
    .allow_nonzero()
    .run()
    .await
    {
        Ok(out) if out.code == 0 => out,
        Ok(out) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "diff_failed",
                out.stderr.trim().to_owned(),
                false,
            );
        }
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "diff_failed",
                err.to_string(),
                false,
            );
        }
    };

    let stats = parse_raw_numstat(&raw_out.stdout);
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut files: Vec<Value> = Vec::with_capacity(stats.len().min(MAX_DIFF_FILES));
    let mut files_truncated = false;
    let mut total_additions = 0u64;
    let mut total_deletions = 0u64;
    for f in stats {
        seen_paths.insert(f.path.clone());
        total_additions = total_additions.saturating_add(u64::from(f.additions));
        total_deletions = total_deletions.saturating_add(u64::from(f.deletions));
        if files.len() < MAX_DIFF_FILES {
            files.push(json!({
                "path": f.path,
                "status": map_diff_status(f.change_type.as_deref()),
                "additions": f.additions,
                "deletions": f.deletions,
            }));
        } else {
            files_truncated = true;
        }
    }

    let untracked_paths: Vec<String> =
        CheckpointGit::new(&cwd, ["ls-files", "--others", "--exclude-standard", "-z"])
            .allow_nonzero()
            .run()
            .await
            .ok()
            .filter(|out| out.code == 0)
            .map(|out| {
                out.stdout
                    .split(|b| *b == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .filter(|p| !seen_paths.contains(p))
                    .collect()
            })
            .unwrap_or_default();

    // Run tracked patch FIRST when requested so we know the exact remaining patch byte budget
    // before touching any untracked files on disk.
    let (mut combined_patch, tracked_patch_truncated) = if include_patch {
        let patch_out = match CheckpointGit::new(
            &cwd,
            [
                "-c",
                "diff.relative=false",
                "-c",
                "diff.suppressBlankEmpty=false",
                "diff",
                "--patch",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--submodule=short",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                base_ref,
            ],
        )
        .max_output(max_patch_bytes.saturating_add(1), Overflow::Truncate)
        .allow_nonzero()
        .run()
        .await
        {
            Ok(out) if out.code == 0 => out,
            Ok(out) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "diff_failed",
                    out.stderr.trim().to_owned(),
                    false,
                );
            }
            Err(err) => {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "diff_failed",
                    err.to_string(),
                    false,
                );
            }
        };
        (patch_out.stdout, patch_out.truncated)
    } else {
        (Vec::new(), false)
    };

    let remaining_file_slots = MAX_DIFF_FILES.saturating_sub(files.len());
    let remaining_patch_bytes = max_patch_bytes.saturating_sub(combined_patch.len());
    let cwd_for_blocking = cwd.clone();
    let inspection = match tokio::task::spawn_blocking(move || {
        inspect_untracked_files_blocking(
            &cwd_for_blocking,
            untracked_paths,
            include_patch,
            remaining_patch_bytes,
            tracked_patch_truncated,
            remaining_file_slots,
            fenced.as_ref(),
        )
    })
    .await
    {
        Ok(res) => res,
        Err(err) => {
            return SurfaceResult::err(ErrorCode::Internal, "internal", err.to_string(), false);
        }
    };

    files_truncated |= inspection.files_truncated;
    total_additions = total_additions.saturating_add(inspection.total_additions);
    for entry in inspection.entries {
        files.push(json!({
            "path": entry.path,
            "status": entry.status,
            "additions": entry.additions,
            "deletions": 0,
        }));
    }

    let (patch, patch_truncated) = if include_patch {
        if !tracked_patch_truncated {
            combined_patch.extend_from_slice(&inspection.patch_bytes);
        }
        let force_truncate = tracked_patch_truncated || inspection.patch_truncated;
        let (text, was_truncated) =
            truncate_patch_utf8(combined_patch, max_patch_bytes, force_truncate);
        (Some(text), force_truncate || was_truncated)
    } else {
        (None, false)
    };

    SurfaceResult::ok(json!({
        "threadId": card.id,
        "workspaceRoot": workspace_root,
        "mode": "working_tree",
        "files": files,
        "totalAdditions": total_additions,
        "totalDeletions": total_deletions,
        "patch": patch,
        "truncated": patch_truncated || files_truncated,
        "filesTruncated": files_truncated,
    }))
}

#[cfg(all(test, unix))]
#[path = "thread_diff_fenced_tests.rs"]
mod fenced_tests;
