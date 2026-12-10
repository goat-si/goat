use super::*;

/// Reads all recorded runs from `.history/runs.jsonl` in chronological order (oldest first).
pub fn read_history_runs(root: &Path) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
    let rel = runs_ledger_rel_path();
    let Some(raw) = safe_read_to_string(root, &rel)? else {
        return Ok(Vec::new());
    };
    let mut runs = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(run) = serde_json::from_str::<MemoryHistoryRun>(trimmed) {
            runs.push(run);
        }
    }
    Ok(runs)
}

/// Lists history runs newest-first, optionally filtered by `kind` and capped by `limit`.
pub fn list_history_runs(
    root: &Path,
    limit: Option<usize>,
    kind: Option<MemoryHistoryRunKind>,
) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
    let mut runs = read_history_runs(root)?;
    if let Some(k) = kind {
        runs.retain(|r| r.kind == k);
    }
    runs.reverse();
    if let Some(lim) = limit {
        runs.truncate(lim);
    }
    Ok(runs)
}

/// Appends one run to `.history/runs.jsonl`.
///
/// `MemoryHistoryRunKind::Extraction` runs on the same UTC date (`YYYY-MM-DD`) and `device_id`
/// are day-grouped into a single daily extraction manifest rather than emitting one row per turn.
pub fn append_history_run(
    root: &Path,
    run: MemoryHistoryRun,
    global_max_bytes: u64,
) -> Result<MemoryHistoryRun, MemoryError> {
    let mut runs = read_history_runs(root)?;

    let recorded =
        if run.kind == MemoryHistoryRunKind::Extraction {
            let run_day = run.at.get(..10).unwrap_or("");
            if let Some(last) = runs.last_mut()
                && last.kind == MemoryHistoryRunKind::Extraction
                && last.device_id == run.device_id
                && last.reverted_by.is_none()
                && last.at.get(..10) == Some(run_day)
            {
                last.at = run.at.clone();
                for incoming_diff in run.files {
                    if let Some(existing) = last.files.iter_mut().find(|f| {
                        f.path == incoming_diff.path && f.page_id == incoming_diff.page_id
                    }) {
                        existing.after_revision = incoming_diff.after_revision;
                        if !incoming_diff.unified_diff.is_empty() {
                            if !existing.unified_diff.is_empty() {
                                existing.unified_diff.push('\n');
                            }
                            existing.unified_diff.push_str(&incoming_diff.unified_diff);
                        }
                        existing.facts_added = existing
                            .facts_added
                            .saturating_add(incoming_diff.facts_added);
                        existing.facts_moved_to_history = existing
                            .facts_moved_to_history
                            .saturating_add(incoming_diff.facts_moved_to_history);
                        existing.facts_removed = existing
                            .facts_removed
                            .saturating_add(incoming_diff.facts_removed);
                    } else {
                        last.files.push(incoming_diff);
                    }
                }
                let total_added: u32 = last.files.iter().map(|f| f.facts_added).sum();
                last.summary = format!(
                    "+{total_added} notes extracted across {} file(s) on {run_day}",
                    last.files.len()
                );
                last.clone()
            } else {
                runs.push(run.clone());
                run
            }
        } else {
            runs.push(run.clone());
            run
        };

    write_runs_ledger(root, &runs)?;
    if global_max_bytes > 0 {
        let _ = enforce_global_history_cap(root, global_max_bytes)?;
    }
    Ok(recorded)
}

/// Marks `target_run_id` as reverted by `revert_run_id` in `.history/runs.jsonl`.
pub fn mark_run_reverted(
    root: &Path,
    target_run_id: &str,
    revert_run_id: &str,
) -> Result<bool, MemoryError> {
    let mut runs = read_history_runs(root)?;
    let mut updated = false;
    for run in &mut runs {
        if run.run_id == target_run_id {
            run.reverted_by = Some(revert_run_id.to_owned());
            updated = true;
            break;
        }
    }
    if updated {
        write_runs_ledger(root, &runs)?;
    }
    Ok(updated)
}

/// Scrubs diffs and summaries matching `predicate` from `.history/runs.jsonl` (used by Permanent Forget).
/// Returns the number of scrubbed diff entries/runs.
pub fn scrub_runs_ledger<F, G>(
    root: &Path,
    file_diff_matches: F,
    summary_matches: G,
) -> Result<u32, MemoryError>
where
    F: Fn(&MemoryHistoryRun, &MemoryHistoryRunFileDiff) -> bool,
    G: Fn(&MemoryHistoryRun) -> bool,
{
    let rel = runs_ledger_rel_path();
    let Some(raw) = safe_read_to_string(root, &rel)? else {
        return Ok(0);
    };
    let mut kept_runs = Vec::new();
    let mut scrubbed: u32 = 0;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(mut run) = serde_json::from_str::<MemoryHistoryRun>(trimmed) else {
            scrubbed = scrubbed.saturating_add(1);
            continue;
        };
        let orig_files = run.files.len();
        let files = std::mem::take(&mut run.files);
        let mut kept_files = Vec::with_capacity(files.len());
        for diff in files {
            if file_diff_matches(&run, &diff) {
                scrubbed = scrubbed.saturating_add(1);
            } else {
                kept_files.push(diff);
            }
        }
        run.files = kept_files;
        let sum_hit = summary_matches(&run);
        if sum_hit {
            scrubbed = scrubbed.saturating_add(1);
            run.summary = "[redacted by permanent forget]".to_owned();
        }
        if orig_files > 0 && run.files.is_empty() {
            // All file diffs in this run were purged -> drop the run entry completely.
            continue;
        }
        if orig_files == 0 && sum_hit {
            continue;
        }
        kept_runs.push(run);
    }

    if scrubbed > 0 {
        if kept_runs.is_empty() {
            let _ = atomic_remove(root, &rel)?;
        } else {
            write_runs_ledger(root, &kept_runs)?;
        }
    }

    Ok(scrubbed)
}

pub(super) fn write_runs_ledger(root: &Path, runs: &[MemoryHistoryRun]) -> Result<(), MemoryError> {
    let rel = runs_ledger_rel_path();
    let mut out = String::new();
    for run in runs {
        out.push_str(&serde_json::to_string(run)?);
        out.push('\n');
    }
    atomic_write(root, &rel, out.as_bytes())
}
