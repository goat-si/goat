//! Maintenance: L1 demotion, prune and decay, the maintenance plan and the shrink gate.

use super::*;

/// Copy verified facts to L2 first; an interrupted or refused L1 edit can only leave duplicates.
pub(super) async fn demote_oversized_l1(
    service: &MemoryService,
    dry_run: bool,
) -> Result<(), MemoryError> {
    let doc = match service.read_file("MEMORY.md".to_owned(), false).await {
        Ok(doc) => doc,
        Err(MemoryError::NotFound { .. }) => return Ok(()),
        Err(err) => return Err(err),
    };
    if doc.content.chars().count() <= L1_MAX_CHARS {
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
            && b.owned_by_dream
            && !item_is_pinned(&items, idx)
            && let Some(date) = b.dream_date
        {
            candidates.push((date, idx));
        }
    }
    candidates.sort_unstable();
    let mut keep = vec![true; items.len()];
    let mut moved = Vec::new();
    for (_, idx) in candidates {
        let remaining = render_filtered_items(&items, &keep);
        if remaining.chars().count() <= L1_DEMOTION_TARGET_CHARS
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
    let mut groups: BTreeMap<String, Vec<ParsedBullet>> = BTreeMap::new();
    let page_exists = memory_page_exists(service);
    let facts = ConceptFactIndex::load(service).await?;
    for bullet in moved {
        // L1 carries no project key; reuse the normal no-project topic routing.
        let entry = CollectedEpisodicEntry {
            entry_id: String::new(),
            provenance: EpisodicProvenance::User,
            observed_date: String::new(),
            scope: "shared".into(),
            project_key: None,
            thread_id: None,
            bullets: vec![bullet.clean_text.clone()],
        };
        groups
            .entry(topic_path_for_episodic(&entry, &page_exists, &facts))
            .or_default()
            .push(bullet);
    }
    for (target, bullets) in groups {
        let (mut l2, revision) = match service.read_file(target.clone(), false).await {
            Ok(existing) => (existing.content, Some(existing.revision)),
            Err(MemoryError::NotFound { .. }) => (String::new(), None),
            Err(err) => return Err(err),
        };
        let mut in_history = false;
        let mut existing_history = String::new();
        for line in l2.lines() {
            if line.trim().starts_with("## ") {
                in_history = line.trim() == "## History";
                continue;
            }
            if in_history {
                existing_history.push_str(line);
                existing_history.push('\n');
            }
        }
        let mut blocks = String::new();
        for bullet in bullets {
            let block = render_file_items(&[FileItem::Bullet(bullet)]);
            let marker = format!("<!-- demoted:{} -->", sha256_str_hex(&block));
            let complete = format!("{marker}\n{block}");
            if !existing_history.contains(&complete) && !blocks.contains(&complete) {
                blocks.push_str(&marker);
                blocks.push('\n');
                blocks.push_str(&block);
                if !blocks.ends_with('\n') {
                    blocks.push('\n');
                }
            }
        }
        if !blocks.is_empty() {
            if let Some(start) = l2
                .lines()
                .scan(0usize, |offset, line| {
                    let current = *offset;
                    *offset += line.len() + 1;
                    Some((current, line))
                })
                .find_map(|(i, line)| (line.trim() == "## History").then_some(i + line.len()))
            {
                let end = l2[start..]
                    .lines()
                    .scan(start, |offset, line| {
                        let current = *offset;
                        *offset += line.len() + 1;
                        Some((current, line))
                    })
                    .find_map(|(i, line)| line.trim().starts_with("## ").then_some(i))
                    .unwrap_or(l2.len());
                l2.insert_str(end, &format!("\n{blocks}"));
            } else {
                if !l2.is_empty() && !l2.ends_with('\n') {
                    l2.push('\n');
                }
                l2.push_str("\n## History\n");
                l2.push_str(&blocks);
            }
            service
                .write_file(EditRequest {
                    path: target,
                    content: l2,
                    base_revision: revision,
                    require_base_if_exists: true,
                    allow_shrink: false,
                    actor: DREAM_ACTOR.into(),
                    source: Some("dream:demotion".into()),
                })
                .await?;
        }
    }
    service
        .write_file(EditRequest {
            path: "MEMORY.md".into(),
            content: render_filtered_items(&items, &keep),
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
    demote_oversized_l1(service, config.dry_run).await?;
    let entries = service.list_files(None, false).await?;
    let cutoff = now
        .date_naive()
        .checked_sub_days(Days::new(config.stale_decay_days));

    for entry in entries {
        let managed = entry.path == "MEMORY.md"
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
            allow_shrink: false,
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
    // Identify duplicate bullet item indices (keeping newest provenance / latest occurrence).
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, item) in items.iter().enumerate() {
        if let FileItem::Bullet(b) = item
            && !archived.contains(&idx)
            && !expired.contains(&idx)
            && !pinned.contains(&idx)
        {
            let key = normalize_for_dedup(&b.clean_text);
            if !key.is_empty() {
                groups.entry(key).or_default().push(idx);
            }
        }
    }

    let mut dup_indices: Vec<usize> = Vec::new();
    for indices in groups.values() {
        if indices.len() <= 1 {
            continue;
        }
        // Choose winner: prefer user-owned entries over dream-owned duplicates, then newest
        // dream provenance date, then pinned, then latest item index.
        let winner = indices
            .iter()
            .copied()
            .max_by(|&a, &b| {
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
            })
            .expect("group has at least two elements");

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
