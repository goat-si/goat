//! Lossless migration of legacy per-bot notes files into the unified Memory v2 bot notes.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use goat2_memory::MemoryError;
use goat2_memory::io::{atomic_write, ensure_dir_no_symlinks};
use goat2_memory::paths::resolve_no_symlinks;

use super::index::map_memory_err;
use super::{BotNotesError, validate_bot_id};
use crate::bot::mcp::NOTES_LOCK;
use crate::bot::notes;

/// Outcome of migrating legacy `<data_dir>/bots/<bot_id>/MEMORY.md` into canonical
/// `<data_dir>/memory/bots/<bot_id>/MEMORY.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotNotesMigrationOutcome {
    /// No legacy file existed (fresh bot or already migrated).
    NoOp,
    /// Legacy file existed without a canonical file; copied atomically to canonical and cleaned up.
    MigratedLegacyToCanonical,
    /// Both files existed with identical normalized content; legacy duplicate removed.
    DeduplicatedIdentical,
    /// Both files existed with divergent content; merged losslessly into canonical and cleaned up.
    MergedDivergent { appended_lines: usize },
}

fn check_regular_or_missing_no_symlink(path: &Path) -> Result<bool, BotNotesError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(BotNotesError::SymlinkRefused {
                    path: path.display().to_string(),
                });
            }
            if !meta.is_file() {
                return Err(BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes path is not a regular file: {}",
                    path.display()
                ))));
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(BotNotesError::Io(err)),
    }
}

/// Keep distinct full note lines, including their provenance, under a separate heading.
fn merge_bot_notes_lossless(canonical: &str, legacy: &str) -> String {
    let mut available: HashMap<String, usize> = HashMap::new();
    for note in notes::parse_lines(canonical) {
        *available.entry(note.raw).or_default() += 1;
    }
    let crlf_header = notes::NOTES_HEADER.replace('\n', "\r\n");
    let body = legacy
        .strip_prefix(notes::NOTES_HEADER)
        .or_else(|| legacy.strip_prefix(&crlf_header))
        .unwrap_or(legacy);
    let mut remaining = String::new();
    let mut missing = 0;
    let existing_headings: HashSet<&str> = canonical.lines().map(str::trim).collect();
    for line in body.split_inclusive('\n') {
        let parsed = notes::parse_lines(line);
        if let Some(note) = parsed.first() {
            let count = available.entry(note.raw.clone()).or_default();
            if *count > 0 {
                *count -= 1;
                continue;
            }
            missing += 1;
        } else if line.trim_start().starts_with('#') {
            if existing_headings.contains(line.trim()) {
                continue;
            }
            missing += 1;
        }
        remaining.push_str(line);
    }
    if missing == 0 {
        return canonical.to_owned();
    }
    let mut merged = canonical.to_owned();
    if !merged.is_empty() && !merged.ends_with('\n') {
        merged.push('\n');
    }
    merged.push_str("\n## Earlier notes\n\n");
    merged.push_str(&remaining);
    merged
}

fn notes_cover(candidate: &str, source: &str) -> bool {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for note in notes::parse_lines(candidate) {
        *counts.entry(note.raw).or_default() += 1;
    }
    notes::parse_lines(source).into_iter().all(|note| {
        let count = counts.entry(note.raw).or_default();
        if *count == 0 {
            false
        } else {
            *count -= 1;
            true
        }
    })
}

/// Record and verify ordinary memory revisions before removing the legacy copy.
fn record_migration_history(
    root: &Path,
    logical: &str,
    page_id: &str,
    legacy: &str,
    before: Option<&str>,
    after: &str,
) -> Result<(), BotNotesError> {
    use goat2_contracts::{
        MemoryHistoryEntry, MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind,
    };
    use goat2_memory::history::{
        AppendHistoryOptions, append_history_for_page, append_history_run, compute_unified_diff,
        read_history_for_page, read_history_runs,
    };
    use goat2_memory::io::{generate_ulid, now_rfc3339, revision_for};
    let config = goat2_memory::MemoryStoreConfig::default();
    let now = now_rfc3339();
    let mut entries = read_history_for_page(root, page_id, logical)?;
    for content in [Some(legacy), before, Some(after)].into_iter().flatten() {
        let revision = revision_for(content.as_bytes());
        if !entries
            .iter()
            .any(|e| e.revision == revision && e.content == content)
        {
            append_history_for_page(
                root,
                page_id,
                logical,
                MemoryHistoryEntry {
                    revision,
                    previous_revision: None,
                    at: now.clone(),
                    actor: "migration".into(),
                    source: None,
                    content: content.into(),
                },
                config.history_max_versions,
                config.history_max_bytes_per_file,
                AppendHistoryOptions {
                    pinned: true,
                    autosave: false,
                    coalesce_window_secs: config.history_autosave_coalesce_secs,
                    global_max_bytes: config.history_global_max_bytes,
                },
            )?;
            entries = read_history_for_page(root, page_id, logical)?;
        }
    }
    for content in [Some(legacy), before, Some(after)].into_iter().flatten() {
        let revision = revision_for(content.as_bytes());
        if !entries
            .iter()
            .any(|e| e.revision == revision && e.content == content)
        {
            return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
                "bot notes migration history verification failed".into(),
            )));
        }
    }
    if before != Some(after) {
        let before_revision = before.map(|v| revision_for(v.as_bytes()));
        let after_revision = Some(revision_for(after.as_bytes()));
        let existing = read_history_runs(root)?.into_iter().any(|run| {
            run.actor == "migration"
                && run.revertible
                && run.reverted_by.is_none()
                && run.files.iter().any(|f| {
                    f.path == logical
                        && f.page_id == page_id
                        && f.before_revision == before_revision
                        && f.after_revision == after_revision
                })
        });
        if !existing {
            let diff = compute_unified_diff(logical, before.unwrap_or(""), after);
            append_history_run(
                root,
                MemoryHistoryRun {
                    run_id: format!("run-{}", generate_ulid()),
                    kind: MemoryHistoryRunKind::Edit,
                    at: now,
                    actor: "migration".into(),
                    device_id: "local".into(),
                    summary: "Migrated bot notes".into(),
                    revertible: true,
                    reverted_by: None,
                    files: vec![MemoryHistoryRunFileDiff {
                        page_id: page_id.into(),
                        path: logical.into(),
                        before_revision: before_revision.clone(),
                        after_revision: after_revision.clone(),
                        unified_diff: diff.unified_diff,
                        facts_added: diff.facts_added,
                        facts_moved_to_history: diff.facts_moved_to_history,
                        facts_removed: diff.facts_removed,
                    }],
                },
                config.history_global_max_bytes,
            )?;
        }
        if !read_history_runs(root)?.into_iter().any(|run| {
            run.actor == "migration"
                && run.revertible
                && run.reverted_by.is_none()
                && run.files.iter().any(|f| {
                    f.path == logical
                        && f.page_id == page_id
                        && f.before_revision == before_revision
                        && f.after_revision == after_revision
                })
        }) {
            return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
                "bot notes migration run verification failed".into(),
            )));
        }
    }
    // A global history trim during the run write may have evicted a revision.
    let entries = read_history_for_page(root, page_id, logical)?;
    if [Some(legacy), before, Some(after)]
        .into_iter()
        .flatten()
        .any(|content| {
            !entries
                .iter()
                .any(|e| e.revision == revision_for(content.as_bytes()) && e.content == content)
        })
    {
        return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
            "bot notes migration history verification failed".into(),
        )));
    }
    Ok(())
}

/// Idempotent, lossless migration from the legacy bot notes file.
pub fn migrate_legacy_bot_notes(
    data_dir: &Path,
    bot_id: &str,
) -> Result<BotNotesMigrationOutcome, BotNotesError> {
    migrate_legacy_bot_notes_checked(data_dir, bot_id, || Ok(()))
}

pub(super) fn migrate_legacy_bot_notes_checked(
    data_dir: &Path,
    bot_id: &str,
    verify: impl FnOnce() -> Result<(), BotNotesError>,
) -> Result<BotNotesMigrationOutcome, BotNotesError> {
    validate_bot_id(bot_id)?;
    let _notes_guard = NOTES_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let legacy_rel = Path::new("bots").join(bot_id).join("MEMORY.md");
    let canonical_rel = Path::new("memory")
        .join("bots")
        .join(bot_id)
        .join("MEMORY.md");
    let legacy_path = resolve_no_symlinks(data_dir, &legacy_rel).map_err(map_memory_err)?;
    let canonical_path = resolve_no_symlinks(data_dir, &canonical_rel).map_err(map_memory_err)?;
    if !check_regular_or_missing_no_symlink(&legacy_path)? {
        return Ok(BotNotesMigrationOutcome::NoOp);
    }
    let canonical_exists = check_regular_or_missing_no_symlink(&canonical_path)?;
    let legacy = fs::read_to_string(&legacy_path)?;
    let canonical = if canonical_exists {
        Some(fs::read_to_string(&canonical_path)?)
    } else {
        None
    };
    let root = data_dir.join("memory");
    let logical = format!("bots/{bot_id}/MEMORY.md");
    let mut before = canonical.clone();
    let mut after = match canonical.as_deref() {
        None => legacy.clone(),
        Some(current) if current.replace("\r\n", "\n") == legacy.replace("\r\n", "\n") => {
            current.to_owned()
        }
        Some(current) => merge_bot_notes_lossless(current, &legacy),
    };
    // A prior attempt may have written the file but failed before removing the legacy copy.
    // Its ordinary history run supplies the pre-image and proves exactly what was applied.
    if let Some(current) = canonical.as_deref() {
        let page_id = goat2_memory::io::resolve_page_id(&logical, current, Some(current));
        let current_rev = goat2_memory::io::revision_for(current.as_bytes());
        for run in goat2_memory::history::read_history_runs(&root)? {
            if run.actor != "migration" || !run.revertible || run.reverted_by.is_some() {
                continue;
            }
            for file in run.files {
                if file.path != logical
                    || file.page_id != page_id
                    || file.after_revision.as_deref() != Some(&current_rev)
                {
                    continue;
                }
                let previous = match file.before_revision.as_deref() {
                    Some(rev) => Some(
                        goat2_memory::history::find_revision_content(
                            &root, &page_id, &logical, rev,
                        )?
                        .ok_or_else(|| {
                            BotNotesError::Memory(MemoryError::InvalidRequest(
                                "bot notes migration preimage is missing".into(),
                            ))
                        })?,
                    ),
                    None => None,
                };
                let expected = match previous.as_deref() {
                    Some(old) if old != legacy => merge_bot_notes_lossless(old, &legacy),
                    _ => legacy.clone(),
                };
                if expected == current {
                    before = previous;
                    after = current.to_owned();
                    break;
                }
            }
        }
    }
    let page_id = goat2_memory::io::resolve_page_id(&logical, &after, before.as_deref());
    ensure_dir_no_symlinks(data_dir, &Path::new("memory").join("bots").join(bot_id))
        .map_err(map_memory_err)?;
    record_migration_history(
        &root,
        &logical,
        &page_id,
        &legacy,
        before.as_deref(),
        &after,
    )?;
    if canonical.as_deref() != Some(after.as_str()) {
        atomic_write(data_dir, &canonical_rel, after.as_bytes()).map_err(map_memory_err)?;
    }
    let verified = fs::read_to_string(&canonical_path)?;
    if verified != after
        || fs::read_to_string(&legacy_path)? != legacy
        || !notes_cover(&verified, &legacy)
        || canonical
            .as_deref()
            .is_some_and(|old| !notes_cover(&verified, old))
    {
        return Err(BotNotesError::Memory(MemoryError::InvalidRequest(
            "bot notes migration file verification failed".into(),
        )));
    }
    verify()?;
    // Recheck the durable revisions and run after the canonical file write.
    record_migration_history(
        &root,
        &logical,
        &page_id,
        &legacy,
        before.as_deref(),
        &after,
    )?;
    fs::remove_file(&legacy_path)?;
    if let Some(dir) = legacy_path.parent() {
        let _ = fs::remove_dir(dir);
    }
    Ok(match canonical {
        None => BotNotesMigrationOutcome::MigratedLegacyToCanonical,
        Some(ref value) if value.replace("\r\n", "\n") == legacy.replace("\r\n", "\n") => {
            BotNotesMigrationOutcome::DeduplicatedIdentical
        }
        Some(ref value) => BotNotesMigrationOutcome::MergedDivergent {
            appended_lines: notes::parse_lines(&after)
                .len()
                .saturating_sub(notes::parse_lines(value).len()),
        },
    })
}

/// Scans `<data_dir>/bots/*` and migrates every valid legacy bot `MEMORY.md` file into canonical
/// `<data_dir>/memory/bots/<bot_id>/MEMORY.md`.
pub fn migrate_all_legacy_bot_notes(
    data_dir: &Path,
) -> Result<Vec<(String, BotNotesMigrationOutcome)>, BotNotesError> {
    let bots_dir = resolve_no_symlinks(data_dir, Path::new("bots")).map_err(map_memory_err)?;
    let meta = match fs::symlink_metadata(&bots_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(BotNotesError::Io(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(BotNotesError::SymlinkRefused {
            path: bots_dir.display().to_string(),
        });
    }
    if !meta.is_dir() {
        return Ok(Vec::new());
    }

    let mut outcomes = Vec::new();
    for entry in fs::read_dir(&bots_dir)? {
        let entry = entry?;
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Skip regular files (e.g. `<data_dir>/bots/<botId>.json` profile files) and symlinks so
        // only real per-bot subdirectories (`<data_dir>/bots/<botId>/MEMORY.md`) are migrated.
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(bot_id) = name.to_str() else {
            continue;
        };
        if validate_bot_id(bot_id).is_err() {
            continue;
        }
        match migrate_legacy_bot_notes(data_dir, bot_id) {
            Ok(BotNotesMigrationOutcome::NoOp) => {}
            Ok(outcome) => outcomes.push((bot_id.to_owned(), outcome)),
            Err(err) => {
                tracing::warn!(
                    target: "goat2_host_memory::memory::bot_notes",
                    bot = %bot_id,
                    %err,
                    "skipped legacy bot-notes migration for bot"
                );
            }
        }
    }
    Ok(outcomes)
}
