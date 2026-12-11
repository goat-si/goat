//! Crash-atomic per-bot durable memory wipe (`bots/<botId>/*`).
//!
//! Writes a durable pending-reset journal BEFORE mutating any file, index, or history so a
//! crash mid-reset is automatically completed on `MemoryStore::open`. Records durable sync
//! delete ops / LWW tombstones and clears SQLite FTS + semantic vector indexes BEFORE unlinking
//! files, fails closed on any ambiguous conflict directory slug, and scrubs `.history/` strictly
//! by exact recorded logical path. Global files (`MEMORY.md`, `USER.md`, `TAXONOMY.md`), other
//! bots' directories, and thread transcripts are never touched.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use goat2_contracts::{BotId, BotMemoryResetResult, MemoryOpKind};

use crate::history::{scrub_all_history_records, scrub_runs_ledger};
use crate::io::{atomic_remove, atomic_write, now_ms};
use crate::lww::LwwRecord;
use crate::paths::{classify_path, path_to_slug, resolve_no_symlinks};
use crate::{MemoryError, MemoryStore};

const PENDING_BOT_RESET_DIR: &str = ".goat/pending-bot-resets";

fn validate_bot_id(bot_id: &str) -> Result<(), MemoryError> {
    if bot_id.is_empty()
        || bot_id.starts_with('.')
        || bot_id.contains('/')
        || bot_id.contains('\\')
        || bot_id.contains('\0')
        || bot_id.contains("..")
    {
        return Err(MemoryError::InvalidPath {
            path: format!("bots/{bot_id}"),
            reason: "invalid bot id for memory reset".to_owned(),
        });
    }
    Ok(())
}

fn pending_reset_rel_path(bot_id: &str) -> String {
    format!("{PENDING_BOT_RESET_DIR}/{}.pending", path_to_slug(bot_id))
}

/// Whether a durable reset journal for `bot_id` exists under `memory_root`: a reset got past its
/// preflight and may have changed memory, so it must be completed, never abandoned. `false` after a
/// failed [MemoryStore::reset_bot_memory] means it refused before changing anything. Anything at
/// the journal path, and any lookup error other than "not found" (permission, I/O), counts as
/// pending, so an uncertain answer keeps the reset fenced.
pub fn bot_reset_journal_pending(memory_root: &Path, bot_id: &str) -> bool {
    match fs::symlink_metadata(memory_root.join(pending_reset_rel_path(bot_id))) {
        Ok(_) => true,
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}

fn collect_bot_files_recursive(
    root: &Path,
    rel_dir: &str,
    out: &mut Vec<String>,
) -> Result<(), MemoryError> {
    let dir = resolve_no_symlinks(root, Path::new(rel_dir))?;
    if !dir.exists() {
        return Ok(());
    }
    let meta = fs::symlink_metadata(&dir)?;
    if meta.file_type().is_symlink() {
        return Err(MemoryError::SymlinkRefused {
            path: rel_dir.to_owned(),
        });
    }
    if !meta.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let child_rel = format!("{rel_dir}/{name}");
        let child_meta = fs::symlink_metadata(entry.path())?;
        if child_meta.file_type().is_symlink() {
            return Err(MemoryError::SymlinkRefused { path: child_rel });
        }
        if child_meta.is_dir() {
            collect_bot_files_recursive(root, &child_rel, out)?;
        } else if child_meta.is_file() {
            out.push(child_rel);
        }
    }
    Ok(())
}

fn prune_empty_dirs(root: &Path, rel_dir: &str) {
    let Ok(dir) = resolve_no_symlinks(root, Path::new(rel_dir)) else {
        return;
    };
    if !dir.exists() {
        return;
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if let Ok(ft) = entry.file_type()
                && ft.is_dir()
                && let Some(name) = entry.file_name().to_str()
            {
                prune_empty_dirs(root, &format!("{rel_dir}/{name}"));
            }
        }
    }
    let _ = fs::remove_dir(&dir);
}

/// Legacy conflict directories encode `bots/<a>/<b>` as `bots__<a>__<b>`. That encoding is
/// bijective (unambiguous even if another bot's original files and LWW records are completely
/// absent) ONLY when `bot_id` contains no `"__"` and the slug splits on `"__"` into exactly three
/// segments `["bots", bot_id, filename]`. Any deeper or multi-`__` slug (e.g.
/// `bots__alpha__routines__MEMORY.md`, which collides between `bots/alpha/routines/MEMORY.md` and
/// `bots/alpha__routines/MEMORY.md`) fails closed.
fn is_unambiguous_bot_conflict_slug(slug: &str, bot_id: &str) -> bool {
    if bot_id.contains("__") {
        return false;
    }
    let mut parts = slug.split("__");
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some("bots"), Some(b), Some(file), None) if b == bot_id && !file.is_empty()
    )
}

/// Collects every slug produced by paths under `bots/<other>/...` for all bots other than
/// `target_bot_id` (both on disk and in durable LWW metadata) as defense-in-depth alongside
/// [`is_unambiguous_bot_conflict_slug`].
fn collect_other_bot_slugs(
    root: &Path,
    target_bot_id: &str,
    lww_records: &[LwwRecord],
) -> Result<BTreeSet<String>, MemoryError> {
    let target_prefix = format!("bots/{target_bot_id}/");
    let mut other_slugs = BTreeSet::new();
    for rec in lww_records {
        if rec.path.starts_with("bots/") && !rec.path.starts_with(&target_prefix) {
            other_slugs.insert(path_to_slug(&rec.path));
        }
    }
    let bots_dir = resolve_no_symlinks(root, Path::new("bots"))?;
    if bots_dir.exists() && bots_dir.is_dir() {
        for entry in fs::read_dir(&bots_dir)? {
            let entry = entry?;
            let Some(other_id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if other_id.starts_with('.') || other_id == target_bot_id {
                continue;
            }
            if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                let mut files = Vec::new();
                collect_bot_files_recursive(root, &format!("bots/{other_id}"), &mut files)?;
                for f in files {
                    other_slugs.insert(path_to_slug(&f));
                }
                other_slugs.insert(path_to_slug(&format!("bots/{other_id}/MEMORY.md")));
            }
        }
    }
    Ok(other_slugs)
}

impl MemoryStore {
    /// Replays any durable bot-memory-reset journals left behind by a crash mid-reset.
    pub(crate) fn resume_pending_bot_resets(&mut self) -> Result<(), MemoryError> {
        let dir = resolve_no_symlinks(&self.root, Path::new(PENDING_BOT_RESET_DIR))?;
        if !dir.exists() || !dir.is_dir() {
            return Ok(());
        }
        let mut pending_bots = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("pending") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path) {
                let bot_id = raw.trim().to_owned();
                if !bot_id.is_empty() {
                    pending_bots.push(bot_id);
                }
            }
        }
        for bot_id in pending_bots {
            self.reset_bot_memory(&bot_id)?;
        }
        Ok(())
    }

    /// Crash-atomic wipe of all durable memory scoped to `bot_id` (`bots/<botId>/**`).
    pub fn reset_bot_memory(&mut self, bot_id: &str) -> Result<BotMemoryResetResult, MemoryError> {
        validate_bot_id(bot_id)?;
        let bot_prefix = format!("bots/{bot_id}");
        let bot_prefix_slash = format!("bots/{bot_id}/");

        let mut disk_bot_files = Vec::new();
        collect_bot_files_recursive(&self.root, &bot_prefix, &mut disk_bot_files)?;
        disk_bot_files.sort();
        disk_bot_files.dedup();

        let all_lww = self.sync_db.list_lww()?;
        let lww_bot_records: Vec<&LwwRecord> = all_lww
            .iter()
            .filter(|rec| rec.path.starts_with(&bot_prefix_slash))
            .collect();
        let other_bot_slugs = collect_other_bot_slugs(&self.root, bot_id, &all_lww)?;

        let mut owned_logical_paths: BTreeSet<String> = BTreeSet::new();
        for p in &disk_bot_files {
            owned_logical_paths.insert(p.clone());
        }
        for rec in &lww_bot_records {
            owned_logical_paths.insert(rec.path.clone());
        }

        let mut owned_exact_slugs: BTreeSet<String> = BTreeSet::new();
        owned_exact_slugs.insert(path_to_slug(&format!("bots/{bot_id}/MEMORY.md")));
        for p in &owned_logical_paths {
            owned_exact_slugs.insert(path_to_slug(p));
        }
        let bot_slug_prefix = format!("bots__{}__", path_to_slug(bot_id));
        let potentially_target_owned =
            |slug: &str| owned_exact_slugs.contains(slug) || slug.starts_with(&bot_slug_prefix);

        // Preflight conflict ownership BEFORE mutating anything:
        // - Unambiguous target-owned conflicts are queued for wipe.
        // - Conflicts proven to belong exclusively to other bots are ignored.
        // - Any conflict directory that could belong to `bot_id` (including orphaned conflicts
        //   whose original file and LWW record are already absent) AND has an ambiguous legacy
        //   slug (`!is_unambiguous_bot_conflict_slug` or collides with `other_bot_slugs`) refuses
        //   BEFORE mutating so we neither delete another bot's conflict nor report a successful
        //   wipe while target-bot conflict data remains indexed.
        let mut owned_conflict_files: Vec<String> = Vec::new();
        let mut owned_conflict_slugs: Vec<String> = Vec::new();
        let conflicts_dir = resolve_no_symlinks(&self.root, Path::new("conflicts"))?;
        if conflicts_dir.exists() && conflicts_dir.is_dir() {
            for slug_entry in fs::read_dir(&conflicts_dir)? {
                let slug_entry = slug_entry?;
                let Ok(ft) = slug_entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() {
                    continue;
                }
                let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !potentially_target_owned(&slug) {
                    continue;
                }
                let mut dir_files: Vec<String> = Vec::new();
                for file_entry in fs::read_dir(slug_entry.path())? {
                    let file_entry = file_entry?;
                    let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    if !fname.starts_with('.') && file_entry.file_type()?.is_file() {
                        dir_files.push(format!("conflicts/{slug}/{fname}"));
                    }
                }
                if dir_files.is_empty() {
                    continue;
                }
                if !is_unambiguous_bot_conflict_slug(&slug, bot_id)
                    || other_bot_slugs.contains(&slug)
                {
                    return Err(MemoryError::InvalidPath {
                        path: format!("conflicts/{slug}"),
                        reason: "ambiguous legacy conflict directory cannot be safely attributed to a single bot; resolve conflicts before resetting bot memory".to_owned(),
                    });
                }
                owned_conflict_slugs.push(slug);
                owned_conflict_files.extend(dir_files);
            }
        }
        owned_conflict_files.sort();
        owned_conflict_files.dedup();

        // Preflight legacy `.history/` entries without an explicit `path` field before mutating.
        let history_dir = resolve_no_symlinks(&self.root, Path::new(".history"))?;
        if history_dir.exists() && history_dir.is_dir() {
            for entry in fs::read_dir(&history_dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some(key) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !potentially_target_owned(key) {
                    continue;
                }
                if !is_unambiguous_bot_conflict_slug(key, bot_id) || other_bot_slugs.contains(key) {
                    let raw = fs::read_to_string(&path)?;
                    let has_unpathed_legacy =
                        raw.lines().filter(|l| !l.trim().is_empty()).any(|l| {
                            serde_json::from_str::<serde_json::Value>(l)
                                .ok()
                                .is_some_and(|v| v.get("path").and_then(|p| p.as_str()).is_none())
                        });
                    if has_unpathed_legacy {
                        return Err(MemoryError::InvalidPath {
                            path: format!(".history/{key}.jsonl"),
                            reason: "ambiguous legacy history log cannot be safely attributed to a single bot before resetting bot memory".to_owned(),
                        });
                    }
                }
            }
        }

        // Durable recovery journal: written AFTER preflight passes and BEFORE mutating any files,
        // indexes, or history so a crash at any point completes automatically on reopen.
        let journal_rel = pending_reset_rel_path(bot_id);
        atomic_write(&self.root, Path::new(&journal_rel), bot_id.as_bytes())?;

        let mut removed_files: Vec<String> = Vec::new();
        let ts_ms = now_ms();

        // Phase 1: Durable sync tombstones + FTS/vector index removal BEFORE unlinking files.
        for rel in &owned_logical_paths {
            let exists_on_disk = disk_bot_files.binary_search(rel).is_ok();
            let existing_lww = self.sync_db.get_lww(rel)?;
            let needs_tombstone =
                exists_on_disk || existing_lww.as_ref().is_some_and(|rec| !rec.deleted);

            if needs_tombstone
                && let Ok(info) = classify_path(rel)
                && info.synced
            {
                let prior_base = existing_lww.map(|r| (r.hlc, r.origin));
                let op = self.sync_db.append_local_op(
                    &info.path,
                    MemoryOpKind::Delete,
                    None,
                    None,
                    None,
                    prior_base,
                    ts_ms,
                )?;
                self.sync_db.set_lww(&LwwRecord {
                    path: info.path,
                    hlc: op.hlc,
                    origin: self.device_id.clone(),
                    content_sha256: String::new(),
                    deleted: true,
                })?;
            }

            self.index.remove_doc(rel)?;
            if self.vector_index.is_available() {
                self.vector_index.remove_path(rel)?;
            }

            if exists_on_disk && atomic_remove(&self.root, Path::new(rel))? {
                removed_files.push(rel.clone());
            }
        }

        // Phase 2: Unambiguously owned conflict files (index first, then unlink).
        for rel in &owned_conflict_files {
            self.index.remove_doc(rel)?;
            if self.vector_index.is_available() {
                self.vector_index.remove_path(rel)?;
            }
            if atomic_remove(&self.root, Path::new(rel))? {
                removed_files.push(rel.clone());
            }
        }

        prune_empty_dirs(&self.root, &bot_prefix);
        for slug in &owned_conflict_slugs {
            prune_empty_dirs(&self.root, &format!("conflicts/{slug}"));
        }

        // Phase 3: Scrub `.history/` strictly by exact recorded logical path (`bots/<botId>/...`),
        // applying the same bijective fail-closed ownership guard when a legacy record has no path.
        let page_scrubbed =
            scrub_all_history_records(&self.root, |key, rec| match rec.path.as_deref() {
                Some(path) => path.starts_with(&bot_prefix_slash),
                None => {
                    is_unambiguous_bot_conflict_slug(key, bot_id)
                        && potentially_target_owned(key)
                        && !other_bot_slugs.contains(key)
                }
            })?;

        let runs_scrubbed = scrub_runs_ledger(
            &self.root,
            |_run, diff| diff.path.starts_with(&bot_prefix_slash),
            |_run| false,
        )?;

        if !removed_files.is_empty() || page_scrubbed > 0 || runs_scrubbed > 0 {
            self.bump_mutation_epoch();
        }

        // Commit: remove the pending-reset journal ONLY AFTER every phase succeeded.
        let _ = atomic_remove(&self.root, Path::new(&journal_rel))?;

        let removed_count = u32::try_from(removed_files.len()).unwrap_or(u32::MAX);
        Ok(BotMemoryResetResult {
            bot_id: BotId::new(bot_id.to_owned()),
            removed_files,
            removed_count,
            scrubbed_history_entries: page_scrubbed.saturating_add(runs_scrubbed),
            sessions_invalidated: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EditRequest, SearchRequest};
    use tempfile::tempdir;

    fn open_store(dir: &Path) -> MemoryStore {
        MemoryStore::open(dir, "dev-test").expect("open memory store")
    }

    fn write_doc(store: &mut MemoryStore, path: &str, content: &str) {
        store
            .write_file(EditRequest {
                path: path.to_owned(),
                content: content.to_owned(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: true,
                actor: "test".to_owned(),
                source: None,
            })
            .expect("write doc");
    }

    #[test]
    fn reset_bot_memory_wipes_only_target_bot_and_clears_search_and_history() {
        let dir = tempdir().expect("tempdir");
        let mut store = open_store(dir.path());

        write_doc(
            &mut store,
            "MEMORY.md",
            "# Global Rules\n- Keep global rule alpha-keep.\n",
        );
        write_doc(
            &mut store,
            "USER.md",
            "# User Profile\n- Prefers concise output.\n",
        );
        write_doc(
            &mut store,
            "bots/alpha/MEMORY.md",
            "# Alpha Memory\n- UniqueAlphaSecretToken991\n",
        );
        let alpha_ep = dir
            .path()
            .join("bots/alpha/episodic/2026-12-11/dev-test.md");
        fs::create_dir_all(alpha_ep.parent().unwrap()).unwrap();
        fs::write(&alpha_ep, "# Alpha Episodic\n- UniqueAlphaEpisodic774\n").unwrap();
        write_doc(
            &mut store,
            "bots/beta/MEMORY.md",
            "# Beta Memory\n- UniqueBetaKeepToken882\n",
        );
        let beta_ep = dir.path().join("bots/beta/episodic/2026-12-11/dev-test.md");
        fs::create_dir_all(beta_ep.parent().unwrap()).unwrap();
        fs::write(&beta_ep, "# Beta Episodic\n- UniqueBetaEpisodic663\n").unwrap();
        store.rebuild_index().expect("rebuild index");

        let before = store
            .search(SearchRequest {
                query: "UniqueAlphaSecretToken991".to_owned(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
                byte_budget: None,
                time_budget_ms: None,
            })
            .unwrap();
        assert!(!before.hits.is_empty());

        let res = store.reset_bot_memory("alpha").expect("reset alpha memory");
        assert_eq!(res.bot_id.as_str(), "alpha");
        assert!(
            res.removed_files
                .contains(&"bots/alpha/MEMORY.md".to_owned())
        );
        assert!(
            res.removed_files
                .contains(&"bots/alpha/episodic/2026-12-11/dev-test.md".to_owned())
        );
        assert!(!dir.path().join("bots/alpha/MEMORY.md").exists());
        assert!(
            !dir.path()
                .join("bots/alpha/episodic/2026-12-11/dev-test.md")
                .exists()
        );
        assert!(
            !dir.path().join(pending_reset_rel_path("alpha")).exists(),
            "journal must be removed after commit"
        );

        let after = store
            .search(SearchRequest {
                query: "UniqueAlphaSecretToken991".to_owned(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
                byte_budget: None,
                time_budget_ms: None,
            })
            .unwrap();
        assert!(
            after.hits.is_empty(),
            "wiped alpha memory must not appear in FTS"
        );

        assert!(
            store
                .read_file("MEMORY.md", false)
                .unwrap()
                .content
                .contains("alpha-keep")
        );
        assert!(
            store
                .read_file("USER.md", false)
                .unwrap()
                .content
                .contains("concise output")
        );
        assert!(
            store
                .read_file("bots/beta/MEMORY.md", false)
                .unwrap()
                .content
                .contains("UniqueBetaKeepToken882")
        );
        assert!(
            dir.path()
                .join("bots/beta/episodic/2026-12-11/dev-test.md")
                .exists()
        );
    }

    #[test]
    fn reset_bot_memory_fails_closed_on_ambiguous_bot_slugs_and_shared_frontmatter_ids() {
        let dir = tempdir().expect("tempdir");
        let mut store = open_store(dir.path());

        write_doc(
            &mut store,
            "bots/alpha/MEMORY.md",
            "---\nid: shared-page-id-42\n---\n# Alpha\n- AlphaOnlySecret\n",
        );
        write_doc(
            &mut store,
            "bots/alpha__routines/MEMORY.md",
            "# AlphaRoutines\n- KeepAlphaRoutines\n",
        );
        write_doc(
            &mut store,
            "bots/alpha__beta/MEMORY.md",
            "# AlphaBeta\n- AlphaBetaKeepSecret\n",
        );
        write_doc(
            &mut store,
            "concepts/shared.md",
            "---\nid: shared-page-id-42\n---\n# Shared\n- SharedConceptKeep\n",
        );
        write_doc(
            &mut store,
            "concepts/shared.md",
            "---\nid: shared-page-id-42\n---\n# Shared\n- SharedConceptKeepV2\n",
        );

        let alpha_conflict = dir
            .path()
            .join("conflicts/bots__alpha__MEMORY.md/1000-0-peer.md");
        let beta_other_conflict = dir
            .path()
            .join("conflicts/bots__beta__MEMORY.md/1000-0-peer.md");
        fs::create_dir_all(alpha_conflict.parent().unwrap()).unwrap();
        fs::create_dir_all(beta_other_conflict.parent().unwrap()).unwrap();
        fs::write(&alpha_conflict, "alpha conflict").unwrap();
        fs::write(&beta_other_conflict, "beta conflict").unwrap();

        let res = store.reset_bot_memory("alpha").expect("reset alpha");
        assert!(
            res.removed_files
                .contains(&"bots/alpha/MEMORY.md".to_owned())
        );
        assert!(
            res.removed_files
                .contains(&"conflicts/bots__alpha__MEMORY.md/1000-0-peer.md".to_owned())
        );
        assert!(!alpha_conflict.exists(), "alpha conflict must be wiped");
        assert!(
            beta_other_conflict.exists(),
            "unrelated beta conflict must NOT be wiped when resetting alpha"
        );
        assert!(
            store
                .read_file("bots/alpha__routines/MEMORY.md", false)
                .unwrap()
                .content
                .contains("KeepAlphaRoutines")
        );
        assert!(
            store
                .read_file("bots/alpha__beta/MEMORY.md", false)
                .unwrap()
                .content
                .contains("AlphaBetaKeepSecret")
        );

        // If an ambiguous conflict exists under `bots__alpha__*` (even when `alpha__routines`
        // exists on disk/LWW and `alpha` has no live `routines/MEMORY.md`), reset_bot_memory MUST
        // refuse before mutating anything so it neither deletes another bot's conflict nor
        // reports success while potentially retaining target-bot conflict data.
        write_doc(
            &mut store,
            "bots/alpha/MEMORY.md",
            "# Alpha2\n- KeepUntilResolved\n",
        );
        let routines_collision_conflict = dir
            .path()
            .join("conflicts/bots__alpha__routines__MEMORY.md/1000-0-peer.md");
        fs::create_dir_all(routines_collision_conflict.parent().unwrap()).unwrap();
        fs::write(&routines_collision_conflict, "ambiguous routines conflict").unwrap();
        assert!(
            matches!(
                store.reset_bot_memory("alpha"),
                Err(MemoryError::InvalidPath { .. })
            ),
            "ambiguous prefix-colliding conflict must fail closed even when other bot exists"
        );
        assert!(
            dir.path().join("bots/alpha/MEMORY.md").exists()
                && routines_collision_conflict.exists(),
            "refused reset must not partially mutate files or conflicts"
        );
        fs::remove_file(&routines_collision_conflict).unwrap();

        // Even when NO other bot exists (`bots/alpha/routines/daily.md` is absent and no
        // `alpha__routines` conflict remains), an orphaned ambiguous conflict under
        // `bots__alpha__*` must STILL refuse before mutating.
        let orphaned_conflict = dir
            .path()
            .join("conflicts/bots__alpha__routines__daily.md/1000-0-peer.md");
        fs::create_dir_all(orphaned_conflict.parent().unwrap()).unwrap();
        fs::write(&orphaned_conflict, "orphaned routine conflict").unwrap();
        assert!(
            matches!(
                store.reset_bot_memory("alpha"),
                Err(MemoryError::InvalidPath { .. })
            ),
            "orphaned potentially target-owned ambiguous conflict must fail closed even without live original/LWW"
        );
        assert!(orphaned_conflict.exists());
        assert!(
            store
                .read_file("bots/alpha__routines/MEMORY.md", false)
                .unwrap()
                .content
                .contains("KeepAlphaRoutines")
        );
        let shared_doc = store.read_file("concepts/shared.md", true).unwrap();
        assert!(
            !shared_doc.history.unwrap_or_default().is_empty(),
            "shared frontmatter id history for concepts/shared.md must not be scrubbed"
        );
    }

    #[test]
    fn reset_bot_memory_resumes_interrupted_pending_journal_on_reopen() {
        let dir = tempdir().expect("tempdir");
        {
            let mut store = open_store(dir.path());
            write_doc(
                &mut store,
                "bots/gamma/MEMORY.md",
                "# Gamma\n- CrashTestToken\n",
            );
            // Simulate a crash right after writing the durable pending-reset journal.
            let journal = dir.path().join(pending_reset_rel_path("gamma"));
            fs::create_dir_all(journal.parent().unwrap()).unwrap();
            fs::write(&journal, "gamma").unwrap();
        }
        // Reopening the store must automatically finish the interrupted reset!
        let store = open_store(dir.path());
        assert!(!dir.path().join("bots/gamma/MEMORY.md").exists());
        assert!(!dir.path().join(pending_reset_rel_path("gamma")).exists());
        let lww = store.sync_db.get_lww("bots/gamma/MEMORY.md").unwrap();
        assert!(
            lww.is_some_and(|r| r.deleted),
            "recovered reset must record LWW tombstone"
        );
    }

    #[test]
    fn reset_bot_memory_rejects_traversal_bot_ids() {
        let dir = tempdir().expect("tempdir");
        let mut store = open_store(dir.path());
        for bad in ["", ".", "..", "../global", "a/b", "a\\b"] {
            assert!(
                matches!(
                    store.reset_bot_memory(bad),
                    Err(MemoryError::InvalidPath { .. })
                ),
                "expected InvalidPath for {bad:?}"
            );
        }
    }

    #[test]
    fn journal_pending_is_false_only_when_the_journal_is_absent() {
        let dir = tempdir().expect("tempdir");
        let mut store = open_store(dir.path());
        write_doc(&mut store, "bots/alpha/MEMORY.md", "# Alpha\n- AlphaNote\n");
        assert!(!bot_reset_journal_pending(dir.path(), "alpha"));

        // A reset refused by its preflight writes no journal and changes nothing.
        let conflict = dir.path().join("conflicts/bots__alpha__routines__daily.md");
        fs::create_dir_all(&conflict).expect("conflict dir");
        fs::write(conflict.join("1000-0-peer.md"), "conflict").expect("conflict file");
        assert!(store.reset_bot_memory("alpha").is_err());
        assert!(!bot_reset_journal_pending(dir.path(), "alpha"));
        assert!(dir.path().join("bots/alpha/MEMORY.md").exists());

        let journal = dir.path().join(pending_reset_rel_path("alpha"));
        fs::create_dir_all(journal.parent().expect("journal dir")).expect("journal dir");
        fs::write(&journal, "alpha").expect("journal");
        assert!(bot_reset_journal_pending(dir.path(), "alpha"));
    }

    #[cfg(unix)]
    #[test]
    fn journal_pending_fails_closed_when_the_lookup_errors() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().expect("tempdir");
        let journal_dir = dir.path().join(PENDING_BOT_RESET_DIR);
        fs::create_dir_all(&journal_dir).expect("journal dir");
        fs::set_permissions(&journal_dir, fs::Permissions::from_mode(0o000)).expect("chmod");
        let denied = fs::symlink_metadata(journal_dir.join("probe"))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
        if denied {
            assert!(
                bot_reset_journal_pending(dir.path(), "alpha"),
                "a lookup that cannot tell must count as pending"
            );
        }
        fs::set_permissions(&journal_dir, fs::Permissions::from_mode(0o700)).expect("chmod back");
    }
}
