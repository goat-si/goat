//! Maintenance: L1 demotion, prune and decay, the maintenance plan and the shrink gate.

use super::*;

/// Copy verified dream-owned facts to L2 `## History` first; an interrupted or refused L1 edit can
/// only leave duplicates. Operates on both `USER.md` (`2,000 / 1,800`) and `MEMORY.md`
/// (`2,500 / 2,250`) aligned to their prompt slot budgets, validating L1 rewrites through the
/// claim-level diff gate with archive proof.
#[cfg(test)]
pub(super) async fn demote_oversized_l1(
    service: &MemoryService,
    dry_run: bool,
) -> Result<(), MemoryError> {
    demote_oversized_l1_file(service, "USER.md", dry_run).await?;
    demote_oversized_l1_file(service, "MEMORY.md", dry_run).await?;
    Ok(())
}

async fn demote_oversized_l1_file(
    service: &MemoryService,
    l1_path: &str,
    dry_run: bool,
) -> Result<(), MemoryError> {
    let (max_chars, target_chars) = l1_budget_for_path(l1_path);
    let doc = match service.read_file(l1_path.to_owned(), false).await {
        Ok(doc) => doc,
        Err(MemoryError::NotFound { .. }) => return Ok(()),
        Err(err) => return Err(err),
    };
    if doc.content.chars().count() <= max_chars
        && doc.content.len() <= goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
    {
        return Ok(());
    }
    let items = parse_file_items(&doc.content);
    let mut history = false;
    let mut candidates = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        if let FileItem::RawLine(line) = item
            && line.trim().starts_with("## ")
        {
            history = line.trim() == "## History";
        }
        if let FileItem::Bullet(b) = item
            && !history
            && !item_is_pinned(&items, idx)
        {
            let date = b.dream_date.or_else(|| {
                b.raw_lines
                    .first()
                    .and_then(|l| extract_leading_date_tag(strip_bullet_prefix(l.trim())))
            });
            candidates.push((!b.owned_by_dream, date, idx));
        }
    }
    candidates.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let mut keep = vec![true; items.len()];
    let mut moved = Vec::new();
    for (_, _, idx) in candidates {
        let remaining = render_filtered_items(&items, &keep);
        if remaining.chars().count() <= target_chars
            && remaining.len() <= goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
        {
            break;
        }
        keep[idx] = false;
        if let FileItem::Bullet(b) = &items[idx] {
            moved.push(b.clone());
        }
    }
    if moved.is_empty() || dry_run {
        return Ok(());
    }
    let archived_keys: BTreeSet<String> = moved
        .iter()
        .map(|b| canonical_dedup_key(&b.clean_text))
        .filter(|k| !k.is_empty())
        .collect();
    let groups = route_demoted_l1_bullets(service, moved).await?;
    for (target, bullets) in groups {
        let (existing_l2, revision) = match service.read_file(target.clone(), false).await {
            Ok(existing) => (existing.content, Some(existing.revision)),
            Err(MemoryError::NotFound { .. }) => (String::new(), None),
            Err(err) => return Err(err),
        };
        let (updated_l2, changed) = append_demoted_bullets_to_l2_content(&existing_l2, &bullets);
        if changed {
            service
                .write_file(EditRequest {
                    path: target,
                    content: updated_l2,
                    base_revision: revision,
                    require_base_if_exists: true,
                    allow_shrink: false,
                    actor: DREAM_ACTOR.into(),
                    source: Some("dream:demotion".into()),
                })
                .await?;
        }
    }
    let next_l1 = render_filtered_items(&items, &keep);
    let root = service.memory_root().to_path_buf();
    let tombstones = tokio::task::spawn_blocking(move || read_tombstones(&root))
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
    if validate_claim_level_diff_gate_with_archive(
        l1_path,
        &doc.content,
        &next_l1,
        &tombstones,
        &archived_keys,
    )
    .is_err()
    {
        return Ok(());
    }
    service
        .write_file(EditRequest {
            path: l1_path.to_owned(),
            content: next_l1,
            base_revision: Some(doc.revision),
            require_base_if_exists: true,
            allow_shrink: true,
            actor: DREAM_ACTOR.into(),
            source: Some("dream:demotion".into()),
        })
        .await?;
    Ok(())
}

pub(super) async fn prune_and_decay_memory_files(
    service: &MemoryService,
    config: &DreamConfig,
    now: DateTime<Utc>,
) -> Result<MaintenanceOutcome, MemoryError> {
    let mut outcome = MaintenanceOutcome::default();
    let require_l1_approval = service.dream_require_l1_approval();
    demote_oversized_l1_file(service, "USER.md", config.dry_run).await?;
    if !require_l1_approval {
        demote_oversized_l1_file(service, "MEMORY.md", config.dry_run).await?;
    }
    let entries = service.list_files(None, false).await?;
    let cutoff = now
        .date_naive()
        .checked_sub_days(Days::new(config.stale_decay_days));

    for entry in entries {
        let is_memory_rules = entry.path == "MEMORY.md";
        let managed = entry.path == "USER.md"
            || (is_memory_rules && !require_l1_approval)
            || matches!(entry.kind, MemoryFileKind::Project | MemoryFileKind::Thread);
        if !managed {
            continue;
        }

        let doc = match service.read_file(entry.path.clone(), false).await {
            Ok(d) => d,
            Err(MemoryError::NotFound { .. }) => continue,
            Err(err) => return Err(err),
        };

        let items = parse_file_items(&doc.content);
        let plan = build_maintenance_plan(&items, &doc.content, cutoff, now.date_naive());
        if plan.duplicates_pruned == 0 && plan.stale_entries_decayed == 0 {
            if plan.bounded {
                outcome.bounded = true;
            }
            continue;
        }

        if config.dry_run {
            outcome.duplicates_pruned = outcome
                .duplicates_pruned
                .saturating_add(plan.duplicates_pruned);
            outcome.stale_entries_decayed = outcome
                .stale_entries_decayed
                .saturating_add(plan.stale_entries_decayed);
            if plan.bounded {
                outcome.bounded = true;
            }
            continue;
        }

        let req = EditRequest {
            path: entry.path.clone(),
            content: plan.rendered,
            base_revision: Some(doc.revision),
            require_base_if_exists: true,
            allow_shrink: true,
            actor: DREAM_ACTOR.to_owned(),
            source: Some("dream:maintenance".to_owned()),
        };

        match service.write_file(req).await {
            Ok(_) => {
                outcome.duplicates_pruned = outcome
                    .duplicates_pruned
                    .saturating_add(plan.duplicates_pruned);
                outcome.stale_entries_decayed = outcome
                    .stale_entries_decayed
                    .saturating_add(plan.stale_entries_decayed);
                if plan.bounded {
                    outcome.bounded = true;
                }
            }
            Err(MemoryError::ShrinkGateRefused { .. }) => {
                outcome.bounded = true;
            }
            Err(MemoryError::Conflict { .. } | MemoryError::Forgotten { .. }) => {
                tracing::debug!(target: "goat2_host_memory::memory::dream", path = %entry.path, "skipped maintenance write due to concurrent edit or tombstone");
            }
            Err(err) if is_fatal_store_error(&err) => return Err(err),
            Err(err) => {
                tracing::debug!(target: "goat2_host_memory::memory::dream", path = %entry.path, %err, "skipped non-fatal maintenance write error");
            }
        }
    }

    Ok(outcome)
}

pub(super) fn build_maintenance_plan(
    items: &[FileItem],
    original_content: &str,
    cutoff_date: Option<NaiveDate>,
    today: NaiveDate,
) -> MaintenancePlan {
    let old_bytes = original_content.len();
    let enforce_shrink_gate = old_bytes > MEMORY_SHRINK_GATE_MIN_BYTES;

    // History is an archive: never deduplicate or decay archived facts.
    let mut in_history = false;
    let mut archived = BTreeSet::new();
    for (idx, item) in items.iter().enumerate() {
        if let FileItem::RawLine(line) = item
            && line.trim().starts_with("## ")
        {
            in_history = line.trim() == "## History";
        }
        if in_history {
            archived.insert(idx);
        }
    }
    let expired: BTreeSet<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let FileItem::Bullet(b) = item else {
                return None;
            };
            if archived.contains(&idx) || b.pinned {
                return None;
            }
            let preceding = idx.checked_sub(1).and_then(|i| match &items[i] {
                FileItem::RawLine(line) if line.trim().starts_with("<!--") => Some(line.as_str()),
                _ => None,
            });
            if item_is_pinned(items, idx) {
                return None;
            }
            let text = format!(
                "{} {} {}",
                b.clean_text,
                b.comment_line.as_deref().unwrap_or(""),
                preceding.unwrap_or("")
            );
            text.find("until:")
                .and_then(|i| text.get(i + 6..i + 16))
                .and_then(parse_iso_date)
                .filter(|d| *d < today)
                .map(|_| idx)
        })
        .collect();
    let pinned: BTreeSet<usize> = (0..items.len())
        .filter(|&idx| item_is_pinned(items, idx))
        .collect();
    // Identify duplicate bullet item indices using strictly ordered equivalence (keeping newest
    // provenance / latest occurrence).
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        if let FileItem::Bullet(b) = item
            && !archived.contains(&idx)
            && !expired.contains(&idx)
            && !pinned.contains(&idx)
        {
            if canonical_dedup_key(&b.clean_text).is_empty() {
                continue;
            }
            let existing_group = groups.iter_mut().find(|g| {
                let FileItem::Bullet(rep) = &items[g[0]] else {
                    return false;
                };
                are_ordered_equivalent_claims(&rep.clean_text, &b.clean_text)
            });
            if let Some(g) = existing_group {
                g.push(idx);
            } else {
                groups.push(vec![idx]);
            }
        }
    }

    let mut dup_indices: Vec<usize> = Vec::new();
    for indices in &groups {
        if indices.len() <= 1 {
            continue;
        }
        // Choose winner: prefer user-owned entries over dream-owned duplicates, then newest
        // dream provenance date, then pinned, then latest item index.
        let Some(winner) = indices.iter().copied().max_by(|&a, &b| {
            let ba = match &items[a] {
                FileItem::Bullet(x) => x,
                FileItem::RawLine(_) => unreachable!(),
            };
            let bb = match &items[b] {
                FileItem::Bullet(x) => x,
                FileItem::RawLine(_) => unreachable!(),
            };
            (!ba.owned_by_dream)
                .cmp(&(!bb.owned_by_dream))
                .then_with(|| ba.dream_date.cmp(&bb.dream_date))
                .then_with(|| ba.pinned.cmp(&bb.pinned))
                .then_with(|| a.cmp(&b))
        }) else {
            continue;
        };

        for &idx in indices {
            if idx != winner {
                dup_indices.push(idx);
            }
        }
    }
    dup_indices.sort_unstable();

    // Identify stale bullet item indices (oldest dream provenance date first).
    // Strictly decay ONLY bullets owned by dreaming (`provenance:dream_verified@<YYYY-MM-DD>`),
    // never user-authored or pinned entries, and never read decay dates from free-form fact text.
    let dup_set: BTreeSet<usize> = dup_indices.iter().copied().collect();
    let mut stale_candidates: Vec<(NaiveDate, usize)> = Vec::new();
    if let Some(cutoff) = cutoff_date {
        for (idx, item) in items.iter().enumerate() {
            if dup_set.contains(&idx)
                || archived.contains(&idx)
                || expired.contains(&idx)
                || pinned.contains(&idx)
            {
                continue;
            }
            if let FileItem::Bullet(b) = item
                && b.owned_by_dream
                && !b.pinned
                && let Some(date) = b.dream_date
                && date < cutoff
            {
                stale_candidates.push((date, idx));
            }
        }
    }
    stale_candidates.sort_by_key(|&(date, idx)| (date, idx));

    let mut keep = vec![true; items.len()];
    let mut duplicates_pruned: u32 = 0;
    let mut stale_entries_decayed: u32 = 0;
    let mut bounded = false;

    for idx in dup_indices {
        keep[idx] = false;
        let candidate_rendered = render_filtered_items(items, &keep);
        if enforce_shrink_gate && violates_shrink_gate(old_bytes, candidate_rendered.len()) {
            keep[idx] = true;
            bounded = true;
            break;
        }
        duplicates_pruned = duplicates_pruned.saturating_add(1);
    }

    if !bounded {
        for (_, idx) in stale_candidates {
            keep[idx] = false;
            let candidate_rendered = render_filtered_items(items, &keep);
            if enforce_shrink_gate && violates_shrink_gate(old_bytes, candidate_rendered.len()) {
                keep[idx] = true;
                bounded = true;
                break;
            }
            stale_entries_decayed = stale_entries_decayed.saturating_add(1);
        }
    }

    let mut working: Vec<FileItem> = items
        .iter()
        .zip(&keep)
        .filter_map(|(item, keep)| keep.then_some(item.clone()))
        .collect();
    let mut idx = 0;
    let mut history = false;
    while idx < working.len() {
        if let FileItem::RawLine(line) = &working[idx]
            && line.trim().starts_with("## ")
        {
            history = line.trim() == "## History";
        }
        let expiry = if !history {
            if let FileItem::Bullet(b) = &working[idx] {
                let preceding = idx.checked_sub(1).and_then(|i| match &working[i] {
                    FileItem::RawLine(line) if line.trim().starts_with("<!--") => {
                        Some(line.as_str())
                    }
                    _ => None,
                });
                let text = format!(
                    "{} {} {}",
                    b.clean_text,
                    b.comment_line.as_deref().unwrap_or(""),
                    preceding.unwrap_or("")
                );
                let pinned = item_is_pinned(&working, idx);
                if !pinned {
                    text.find("until:")
                        .and_then(|i| text.get(i + 6..i + 16))
                        .and_then(parse_iso_date)
                        .filter(|d| *d < today)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if expiry.is_none() {
            idx += 1;
            continue;
        }
        let mut next = working.clone();
        let bullet = next.remove(idx);
        let preceding = if idx > 0
            && matches!(&next[idx-1], FileItem::RawLine(line) if line.trim().starts_with("<!--") && line.contains("until:"))
        {
            Some(next.remove(idx - 1))
        } else {
            None
        };
        let history_idx = next.iter().position(
            |item| matches!(item, FileItem::RawLine(line) if line.trim() == "## History"),
        );
        let insert = if let Some(h) = history_idx {
            next.iter()
                .enumerate()
                .skip(h + 1)
                .find_map(|(i, item)| {
                    matches!(item, FileItem::RawLine(line) if line.trim().starts_with("## "))
                        .then_some(i)
                })
                .unwrap_or(next.len())
        } else {
            next.push(FileItem::RawLine("## History".into()));
            next.len()
        };
        let preceding_was_removed = preceding.is_some();
        let mut moved = vec![FileItem::RawLine(format!("<!-- expired:{today} -->"))];
        if let Some(comment) = preceding {
            moved.push(comment);
        }
        moved.push(bullet);
        next.splice(insert..insert, moved);
        let rendered = render_file_items(&next);
        if enforce_shrink_gate && violates_shrink_gate(old_bytes, rendered.len()) {
            bounded = true;
            break;
        }
        if preceding_was_removed {
            idx = idx.saturating_sub(1);
        }
        working = next;
        stale_entries_decayed = stale_entries_decayed.saturating_add(1);
    }
    let rendered = render_file_items(&working);
    MaintenancePlan {
        rendered,
        duplicates_pruned,
        stale_entries_decayed,
        bounded,
    }
}

pub(super) fn violates_shrink_gate(old_bytes: usize, new_bytes: usize) -> bool {
    if old_bytes <= MEMORY_SHRINK_GATE_MIN_BYTES || new_bytes >= old_bytes {
        return false;
    }
    let dropped = old_bytes - new_bytes;
    let drop_percent = (dropped * 100) / old_bytes;
    drop_percent > MEMORY_SHRINK_GATE_MAX_DROP_PERCENT
}
