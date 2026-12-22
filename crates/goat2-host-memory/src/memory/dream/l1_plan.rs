//! Prompt-budget-aligned L1 deduplication, dream-owned demotion planning, and L2 `## History`
//! archive helpers for `USER.md` and `MEMORY.md`.

use super::*;

/// On-disk maintenance threshold for `USER.md`, aligned to its prompt slot budget.
pub const USER_L1_MAX_CHARS: usize = MEMORY_USER_L1_MAX_CHARS;
/// Target size after demoting dream-owned `USER.md` bullets (90% of slot budget).
pub const USER_L1_DEMOTION_TARGET_CHARS: usize = 1_800;

/// Returns `(max_chars, target_chars)` aligned to the prompt slot budget for an L1 file.
pub(super) fn l1_budget_for_path(path: &str) -> (usize, usize) {
    if path == "USER.md" {
        (USER_L1_MAX_CHARS, USER_L1_DEMOTION_TARGET_CHARS)
    } else {
        (L1_MAX_CHARS, L1_DEMOTION_TARGET_CHARS)
    }
}

/// `(max_chars, target_chars)` for an L1 file: the slot budget, or the 80% -> 70% Pressure Dream
/// band of that budget when `pressure` is set.
fn l1_plan_budget(path: &str, pressure: bool) -> (usize, usize) {
    let budget = l1_budget_for_path(path);
    if pressure {
        goat2_memory::l1_pressure::pressure_demotion_budget(budget.0)
    } else {
        budget
    }
}

/// Planned L1 maintenance + consolidation update (pure in-memory, staged before commit).
#[derive(Debug, Clone)]
pub(super) struct L1PlanResult {
    pub new_l1_content: String,
    pub facts_added: u32,
    pub duplicates_pruned: u32,
    pub demoted_bullets: Vec<ParsedBullet>,
    pub budget_full: bool,
}

/// Plans bounded L1 consolidation for `USER.md` or `MEMORY.md`:
/// preserves pinned items, deduplicates non-History bullets, appends clean `src:user` claims, and
/// demotes oldest non-pinned bullets (dream-owned first, then non-pinned hand-written bullets if
/// still over budget) to L2 `## History` down to `target_chars`.
pub(super) fn plan_l1_consolidation(
    path: &str,
    heading: &str,
    base_content: &str,
    new_user_claims: &[(String, String)],
    tombstones: &[ForgetTombstone],
    pressure: bool,
) -> L1PlanResult {
    let (max_chars, target_chars) = l1_plan_budget(path, pressure);
    let raw_items = parse_file_items(base_content);

    // Track `## History` lines so they are never deduplicated or demoted.
    let mut in_history = false;
    let mut history_flags = vec![false; raw_items.len()];
    for (idx, item) in raw_items.iter().enumerate() {
        if let FileItem::RawLine(line) = item
            && line.trim().starts_with("## ")
        {
            in_history = line.trim() == "## History";
        }
        history_flags[idx] = in_history;
    }

    // 1. Scrub tombstoned items and identify exact/ordered-equivalent duplicate bullets outside
    //    `## History`.
    let mut keep = vec![true; raw_items.len()];
    for (idx, item) in raw_items.iter().enumerate() {
        let tombstoned = match item {
            FileItem::RawLine(line) => {
                let t = line.trim();
                !t.is_empty()
                    && tombstones
                        .iter()
                        .any(|ts| ts.matches_item(Some(path), None, None, t))
            }
            FileItem::Bullet(b) => {
                let joined = b.raw_lines.join(" ");
                tombstones.iter().any(|ts| {
                    ts.matches_item(Some(path), b.memory_id.as_deref(), None, &b.clean_text)
                        || ts.matches_item(Some(path), b.memory_id.as_deref(), None, &joined)
                })
            }
        };
        if tombstoned {
            keep[idx] = false;
        }
    }

    // Group non-History, non-tombstoned bullets by conservative ordered equivalence.
    // Pinned bullets are NEVER removed; unpinned duplicates of a pinned bullet lose to the pin.
    let mut dup_groups: Vec<Vec<usize>> = Vec::new();
    for (idx, item) in raw_items.iter().enumerate() {
        if !keep[idx] || history_flags[idx] {
            continue;
        }
        let FileItem::Bullet(b) = item else {
            continue;
        };
        if canonical_dedup_key(&b.clean_text).is_empty() {
            continue;
        }
        let matching_group = dup_groups.iter_mut().find(|group| {
            let FileItem::Bullet(rep) = &raw_items[group[0]] else {
                return false;
            };
            are_ordered_equivalent_claims(&rep.clean_text, &b.clean_text)
        });
        if let Some(group) = matching_group {
            group.push(idx);
        } else {
            dup_groups.push(vec![idx]);
        }
    }

    let mut duplicates_pruned: u32 = 0;
    for group in dup_groups {
        if group.len() <= 1 {
            continue;
        }
        let Some(winner) = group.iter().copied().max_by(|&a, &b| {
            let pa = item_is_pinned(&raw_items, a);
            let pb = item_is_pinned(&raw_items, b);
            let (ba, bb) = match (&raw_items[a], &raw_items[b]) {
                (FileItem::Bullet(x), FileItem::Bullet(y)) => (x, y),
                _ => unreachable!(),
            };
            let date_a = ba.dream_date.or_else(|| {
                ba.raw_lines
                    .first()
                    .and_then(|l| extract_leading_date_tag(strip_bullet_prefix(l.trim())))
            });
            let date_b = bb.dream_date.or_else(|| {
                bb.raw_lines
                    .first()
                    .and_then(|l| extract_leading_date_tag(strip_bullet_prefix(l.trim())))
            });
            pa.cmp(&pb)
                .then_with(|| (!ba.owned_by_dream).cmp(&(!bb.owned_by_dream)))
                .then_with(|| date_a.cmp(&date_b))
                .then_with(|| a.cmp(&b))
        }) else {
            continue;
        };

        for idx in group {
            if idx != winner && !item_is_pinned(&raw_items, idx) {
                keep[idx] = false;
                duplicates_pruned = duplicates_pruned.saturating_add(1);
            }
        }
    }

    // Materialize surviving items, preserving original order.
    let mut items: Vec<FileItem> = raw_items
        .into_iter()
        .zip(keep)
        .filter_map(|(item, k)| k.then_some(item))
        .collect();

    // Collect existing surviving claims (both active and `## History`, decoded safely) for
    // duplicate screening of incoming `src:user` claims so stale/already-archived lines are never
    // re-proposed.
    let mut existing_all_claims: Vec<String> = Vec::new();
    let mut existing_canonical_keys: BTreeSet<String> = BTreeSet::new();
    for item in &items {
        let text_opt = match item {
            FileItem::Bullet(b) => Some(decode_safe_html_entities(&b.clean_text)),
            FileItem::RawLine(l) if !l.trim().is_empty() && !l.trim().starts_with("## ") => {
                Some(decode_safe_html_entities(l.trim()))
            }
            _ => None,
        };
        if let Some(claim_text) = text_opt {
            let key = canonical_dedup_key(&claim_text);
            if !key.is_empty() {
                existing_canonical_keys.insert(key);
            }
            existing_all_claims.push(claim_text);
        }
    }

    // 2. Prepare clean, entity-decoded, deduplicated incoming `src:user` dream bullets.
    let mut incoming_items: Vec<FileItem> = Vec::new();
    for (observed, claim) in new_user_claims {
        let decoded = decode_safe_html_entities(claim.trim());
        let without_dup_date = strip_leading_date_tag(decoded.trim()).trim();
        let clean = neutralize_memory_tags(without_dup_date);
        let substantive_chars = clean
            .chars()
            .filter(|c| c.is_alphanumeric() || is_cjk_char(*c))
            .count();
        if clean.is_empty()
            || substantive_chars < 5
            || is_low_signal_markdown_fragment(&clean)
            || is_ephemeral_session_imperative(&clean)
            || (path == "USER.md" && is_unsuitable_for_user_l1(&clean))
            || (path == "MEMORY.md" && is_unsuitable_for_rules_l1(&clean))
            || scan_for_secrets_and_pii(&clean).is_err()
            || MemoryTrustGate::check_episodic_bullet(&clean).is_err()
        {
            continue;
        }
        let lower = clean.to_lowercase();
        if lower.contains("update supersedes")
            || lower.starts_with("dream run ")
            || lower.starts_with("dreaming execution")
        {
            continue;
        }
        if tombstones
            .iter()
            .any(|t| t.matches_item(Some(path), None, None, &clean))
        {
            continue;
        }
        let dedup_key = canonical_dedup_key(&clean);
        if dedup_key.is_empty() {
            continue;
        }
        if existing_canonical_keys.contains(&dedup_key)
            || existing_all_claims
                .iter()
                .any(|existing| are_ordered_equivalent_claims(existing, &clean))
        {
            continue;
        }
        existing_canonical_keys.insert(dedup_key);
        existing_all_claims.push(clean.clone());

        let (comment, bullet_line) = if parse_iso_date(observed).is_some() {
            (
                format!("<!-- dream:l1 observed:{observed} -->"),
                format!("- [{observed}] {clean}"),
            )
        } else {
            ("<!-- dream:l1 -->".to_owned(), format!("- {clean}"))
        };
        incoming_items.push(FileItem::Bullet(build_parsed_bullet(
            Some(comment),
            vec![bullet_line],
        )));
    }

    if items.is_empty() && !incoming_items.is_empty() {
        items.push(FileItem::RawLine(heading.to_owned()));
        items.push(FileItem::RawLine(String::new()));
    }

    // 3. Demote oldest unpinned non-`## History` bullets if the existing file already exceeds
    //    `max_chars` (or byte cap) so L1 fits within its prompt slot budget. Prefer dream-owned
    //    bullets first (oldest date first), then non-pinned hand-written bullets if still over
    //    budget — NEVER touching pinned bullets (`<!-- dream:pin -->`, `[pinned]`, etc.).
    let mut demoted_bullets: Vec<ParsedBullet> = Vec::new();
    let current_rendered = render_file_items(&items);
    if current_rendered.chars().count() > max_chars
        || current_rendered.len() > goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
    {
        let mut hist = false;
        let mut candidates: Vec<(bool, Option<NaiveDate>, usize)> = Vec::new();
        for (idx, item) in items.iter().enumerate() {
            if let FileItem::RawLine(line) = item
                && line.trim().starts_with("## ")
            {
                hist = line.trim() == "## History";
            }
            if !hist
                && let FileItem::Bullet(b) = item
                && !item_is_pinned(&items, idx)
                && (!pressure || b.owned_by_dream)
            {
                let date = b.dream_date.or_else(|| {
                    b.raw_lines
                        .first()
                        .and_then(|l| extract_leading_date_tag(strip_bullet_prefix(l.trim())))
                });
                // Dream-owned (`!b.owned_by_dream == false`) sorts before hand-written (`true`).
                candidates.push((!b.owned_by_dream, date, idx));
            }
        }
        candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });

        let mut keep_after_demote = vec![true; items.len()];
        for (_, _, idx) in candidates {
            let rendered = render_filtered_items(&items, &keep_after_demote);
            if rendered.chars().count() <= target_chars
                && rendered.len() <= goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
            {
                break;
            }
            keep_after_demote[idx] = false;
            if let FileItem::Bullet(b) = &items[idx] {
                demoted_bullets.push(b.clone());
            }
        }
        items = items
            .into_iter()
            .zip(keep_after_demote)
            .filter_map(|(item, k)| k.then_some(item))
            .collect();
    }

    // 4. Append incoming bullets before any `## History` section while keeping L1 strictly within
    //    `max_chars` (2,500 chars for `MEMORY.md`, 2,000 for `USER.md`) and `MEMORY_L1_FILE_MAX_BYTES`.
    //    Track which bullets came from this run so newly added rules are never immediately evicted
    //    to make room for another bullet in the same batch; older pre-existing dream-owned unpinned
    //    bullets MAY be demoted to L2 `## History` so newest user rules fit without truncation.
    let mut pre_existing_dream_keys: BTreeSet<String> = BTreeSet::new();
    {
        let mut hist = false;
        for (idx, item) in items.iter().enumerate() {
            if let FileItem::RawLine(line) = item
                && line.trim().starts_with("## ")
            {
                hist = line.trim() == "## History";
            }
            if !hist
                && let FileItem::Bullet(b) = item
                && b.owned_by_dream
                && !item_is_pinned(&items, idx)
            {
                let key = canonical_dedup_key(&b.clean_text);
                if !key.is_empty() {
                    pre_existing_dream_keys.insert(key);
                }
            }
        }
    }

    let mut facts_added: u32 = 0;
    let mut budget_full = false;
    let base_rendered = render_file_items(&items);
    if base_rendered.chars().count() > max_chars
        || base_rendered.len() > goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
    {
        budget_full = true;
    } else if !incoming_items.is_empty() {
        for incoming in incoming_items {
            let insert_pos = items
                .iter()
                .position(|it| matches!(it, FileItem::RawLine(line) if line.trim() == "## History"))
                .unwrap_or(items.len());
            let mut trial = items.clone();
            trial.insert(insert_pos, incoming.clone());
            let candidate_rendered = render_file_items(&trial);
            if candidate_rendered.chars().count() <= max_chars
                && candidate_rendered.len() <= goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
            {
                items = trial;
                facts_added = facts_added.saturating_add(1);
                continue;
            }

            // Try demoting oldest pre-existing unpinned dream-owned bullets to make room for the
            // newer rule within `max_chars` (commit only if the incoming rule actually fits).
            let mut hist = false;
            let mut evictable: Vec<(Option<NaiveDate>, usize)> = Vec::new();
            for (idx, item) in items.iter().enumerate() {
                if let FileItem::RawLine(line) = item
                    && line.trim().starts_with("## ")
                {
                    hist = line.trim() == "## History";
                }
                if !hist
                    && let FileItem::Bullet(b) = item
                    && b.owned_by_dream
                    && !item_is_pinned(&items, idx)
                    && pre_existing_dream_keys.contains(&canonical_dedup_key(&b.clean_text))
                {
                    evictable.push((b.dream_date, idx));
                }
            }
            evictable.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

            let mut keep_mask = vec![true; items.len()];
            let mut newly_demoted: Vec<ParsedBullet> = Vec::new();
            let mut fitted = None;
            for (_, evict_idx) in evictable {
                keep_mask[evict_idx] = false;
                if let FileItem::Bullet(b) = &items[evict_idx] {
                    newly_demoted.push(b.clone());
                }
                let mut reduced: Vec<FileItem> = items
                    .iter()
                    .zip(keep_mask.iter())
                    .filter_map(|(it, &k)| k.then_some(it.clone()))
                    .collect();
                let pos = reduced
                    .iter()
                    .position(
                        |it| matches!(it, FileItem::RawLine(line) if line.trim() == "## History"),
                    )
                    .unwrap_or(reduced.len());
                reduced.insert(pos, incoming.clone());
                let rendered = render_file_items(&reduced);
                if rendered.chars().count() <= max_chars
                    && rendered.len() <= goat2_contracts::limits::MEMORY_L1_FILE_MAX_BYTES
                {
                    fitted = Some(reduced);
                    break;
                }
            }

            if let Some(updated_items) = fitted {
                for b in &newly_demoted {
                    pre_existing_dream_keys.remove(&canonical_dedup_key(&b.clean_text));
                }
                demoted_bullets.extend(newly_demoted);
                items = updated_items;
                facts_added = facts_added.saturating_add(1);
            } else {
                budget_full = true;
                break;
            }
        }
    }

    let final_rendered = if facts_added == 0 && duplicates_pruned == 0 && demoted_bullets.is_empty()
    {
        base_content.to_owned()
    } else {
        render_file_items(&items)
    };

    L1PlanResult {
        new_l1_content: final_rendered,
        facts_added,
        duplicates_pruned,
        demoted_bullets,
        budget_full,
    }
}

/// Groups demoted L1 bullets into their target L2 topic pages using the same routing rules as
/// episodic consolidation.
pub(super) async fn route_demoted_l1_bullets(
    service: &MemoryService,
    moved: Vec<ParsedBullet>,
) -> Result<BTreeMap<String, Vec<ParsedBullet>>, MemoryError> {
    let mut groups: BTreeMap<String, Vec<ParsedBullet>> = BTreeMap::new();
    if moved.is_empty() {
        return Ok(groups);
    }
    let page_exists = memory_page_exists(service);
    let facts = ConceptFactIndex::load(service).await?;
    for bullet in moved {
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
    Ok(groups)
}

/// Pure helper appending demoted L1 bullets into an L2 topic page's `## History` section with
/// idempotent `<!-- demoted:<sha256> -->` markers. Returns `(updated_content, changed)`.
pub(super) fn append_demoted_bullets_to_l2_content(
    existing_l2: &str,
    bullets: &[ParsedBullet],
) -> (String, bool) {
    let mut l2 = existing_l2.to_owned();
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
        let block = render_file_items(&[FileItem::Bullet(bullet.clone())]);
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
    if blocks.is_empty() {
        return (l2, false);
    }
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
    (l2, true)
}

/// Collects canonical keys of bullets archived under `## History` with `<!-- demoted:... -->`
/// across all topic directories on disk (used to verify archive proof on pending L1 approval).
pub(super) fn collect_archived_demoted_keys_from_disk(memory_root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for &sub in goat2_memory::paths::SCOPED_PAGE_DIRS {
        let Ok(dir) = resolve_no_symlinks(memory_root, Path::new(sub)) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            if !entry.file_name().to_string_lossy().ends_with(".md") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            if !raw.contains("<!-- demoted:") {
                continue;
            }
            collect_demoted_keys_from_markdown(&raw, &mut out);
        }
    }
    out
}

fn parse_demoted_marker_digest(trimmed: &str) -> Option<&str> {
    let digest = trimmed
        .strip_prefix("<!-- demoted:")?
        .strip_suffix("-->")?
        .trim();
    if digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Some(digest)
    } else {
        None
    }
}

pub(super) fn collect_demoted_keys_from_markdown(content: &str, out: &mut BTreeSet<String>) {
    let items = parse_file_items(content);
    let mut in_history = false;
    let mut pending_digest: Option<String> = None;
    for item in items {
        match item {
            FileItem::RawLine(line) => {
                let trimmed = line.trim();
                if trimmed.starts_with("## ") {
                    in_history = trimmed == "## History";
                    pending_digest = None;
                    continue;
                }
                if !in_history || trimmed.is_empty() {
                    continue;
                }
                if let Some(digest) = parse_demoted_marker_digest(trimmed) {
                    pending_digest = Some(digest.to_owned());
                } else {
                    pending_digest = None;
                }
            }
            FileItem::Bullet(bullet) => {
                if let Some(expected_digest) = pending_digest.take()
                    && in_history
                {
                    let rendered = render_file_items(&[FileItem::Bullet(bullet.clone())]);
                    if sha256_str_hex(&rendered) == expected_digest {
                        let key = canonical_dedup_key(&bullet.clean_text);
                        if !key.is_empty() {
                            out.insert(key);
                        }
                    }
                }
            }
        }
    }
}

/// Candidate file mutation staged during Stage 2 of transactional dreaming.
pub(super) struct CandidateFilePlan {
    pub path: String,
    pub is_l1: bool,
    pub base_content: String,
    pub base_revision: Option<String>,
    pub base_sha256: String,
    pub new_content: String,
    pub facts_added: u32,
    pub facts_moved_to_history: u32,
    pub facts_removed: u32,
    /// Main page of the page family this file belongs to (all members commit together, in
    /// `family_order`, and are skipped together).
    pub family: Option<String>,
    pub family_order: u32,
    /// `(base, new)` the claim gate checks instead of this file alone: the whole family.
    pub gate: Option<(String, String)>,
    pub allow_shrink: bool,
    /// Canonical keys of dream-owned L1 bullets archived into L2 `## History` in this run.
    pub archived_demoted_keys: BTreeSet<String>,
    /// L2 target paths whose commit MUST succeed before this L1 file may shrink.
    pub archive_deps: BTreeSet<String>,
    /// Non-tombstoned `## History` entries to append to `.archive/<path>` under store lock.
    pub archive_entries: Vec<Vec<String>>,
    /// True when this plan retires an emptied redundant `part-<n>.md` page.
    pub retire: bool,
}

/// Stage 2 L1 consolidation output (USER.md plan, MEMORY.md plan or pending approval, and L2
/// archive plans).
pub(super) struct StagedL1Outcome {
    pub pending_l1: Option<PendingL1Approval>,
    pub pending_l1_archived_keys: BTreeSet<String>,
    pub pending_l1_archive_deps: BTreeSet<String>,
    pub prior_pending_run_id: Option<String>,
    pub duplicates_pruned: u32,
    pub conflicts: Vec<MemoryDreamConflict>,
}

/// Stages bounded L1 consolidation for `USER.md` and `MEMORY.md` alongside their L2 `## History`
/// demotion archive plans (which always commit before L1).
#[allow(clippy::too_many_arguments)] // -- internal stage-2 helper aggregating transactional run inputs
pub(super) async fn stage_l1_and_archive_plans(
    engine: &MemoryDreamEngine,
    service: &MemoryService,
    opts: &TransactionalDreamOptions,
    run_id: &str,
    ts_str: &str,
    today: &str,
    user_l1_candidates: &[(String, String)],
    rules_l1_candidates: &[(String, String)],
    tombstones: &[ForgetTombstone],
    plans: &mut Vec<CandidateFilePlan>,
) -> Result<StagedL1Outcome, MemoryError> {
    let mut conflicts = Vec::new();
    let mut duplicates_pruned: u32 = 0;
    let mut demoted_l2_groups: BTreeMap<String, Vec<ParsedBullet>> = BTreeMap::new();
    // A Pressure Dream tightens the demotion budget only for files whose own slot is pressured.
    let pressured: BTreeSet<&'static str> = if opts.pressure_only {
        let root = service.memory_root().to_path_buf();
        tokio::task::spawn_blocking(move || {
            goat2_memory::l1_pressure::measure_shared_l1_pressure(&root)
                .into_iter()
                .filter(|p| p.is_over_threshold())
                .map(|p| p.path)
                .collect()
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))?
    } else {
        BTreeSet::new()
    };

    // 1. Consolidate USER.md (<= 2,000 chars).
    // When `opts.require_l1_approval` is enabled, never silently append unapproved new dream
    // additions directly into USER.md (maintenance: tombstone scrubbing, duplicate pruning, and
    // pressure demotion still run safely on existing USER.md content).
    let effective_user_candidates: &[(String, String)] = if opts.require_l1_approval {
        &[]
    } else {
        user_l1_candidates
    };
    let user_base_doc = match service.read_file("USER.md".to_owned(), false).await {
        Ok(doc) => Some(doc),
        Err(MemoryError::NotFound { .. }) => None,
        Err(e) => return Err(e),
    };
    if user_base_doc.is_some() || !effective_user_candidates.is_empty() {
        let (base_content, base_revision) = match user_base_doc {
            Some(doc) => (doc.content, Some(doc.revision)),
            None => (String::new(), None),
        };
        let base_sha256 = sha256_str_hex(&base_content);
        let l1_plan = plan_l1_consolidation(
            "USER.md",
            "# User Profile",
            &base_content,
            effective_user_candidates,
            tombstones,
            pressured.contains("USER.md"),
        );
        duplicates_pruned = duplicates_pruned.saturating_add(l1_plan.duplicates_pruned);
        if l1_plan.budget_full {
            conflicts.push(MemoryDreamConflict {
                path: "USER.md".to_owned(),
                kind: MemoryDreamConflictKind::Duplicate,
                existing_fact: String::new(),
                candidate_fact: String::new(),
                source_turn_id: None,
                resolution: "l1_budget_full".to_owned(),
            });
        }
        let mut user_archived_keys = BTreeSet::new();
        let mut user_archive_deps = BTreeSet::new();
        if !l1_plan.demoted_bullets.is_empty() {
            for b in &l1_plan.demoted_bullets {
                let key = canonical_dedup_key(&b.clean_text);
                if !key.is_empty() {
                    user_archived_keys.insert(key);
                }
            }
            let routed = route_demoted_l1_bullets(service, l1_plan.demoted_bullets).await?;
            for (target, bullets) in routed {
                user_archive_deps.insert(target.clone());
                demoted_l2_groups.entry(target).or_default().extend(bullets);
            }
        }
        if l1_plan.new_l1_content != base_content {
            plans.push(CandidateFilePlan {
                path: "USER.md".to_owned(),
                is_l1: true,
                base_content,
                base_revision,
                base_sha256,
                new_content: l1_plan.new_l1_content,
                facts_added: l1_plan.facts_added,
                facts_moved_to_history: u32::try_from(user_archived_keys.len()).unwrap_or(u32::MAX),
                facts_removed: l1_plan.duplicates_pruned,
                family: None,
                family_order: 0,
                gate: None,
                allow_shrink: true,
                archived_demoted_keys: user_archived_keys,
                archive_deps: user_archive_deps,
                archive_entries: Vec::new(),
                retire: false,
            });
        }
    }

    // 2. Consolidate MEMORY.md (<= 2,500 chars), honoring `opts.require_l1_approval`.
    let mut pending_l1: Option<PendingL1Approval> = None;
    let mut pending_l1_archived_keys = BTreeSet::new();
    let mut pending_l1_archive_deps = BTreeSet::new();
    let existing_pending_l1 = if opts.require_l1_approval {
        engine
            .pending_l1_approvals_settled()
            .await?
            .into_iter()
            .find(|p| p.path.as_deref().unwrap_or("MEMORY.md") == "MEMORY.md")
    } else {
        None
    };
    let prior_pending_run_id = existing_pending_l1.as_ref().map(|p| p.run_id.clone());
    let mem_base_doc = match service.read_file("MEMORY.md".to_owned(), false).await {
        Ok(doc) => Some(doc),
        Err(MemoryError::NotFound { .. }) => None,
        Err(e) => return Err(e),
    };
    if mem_base_doc.is_some() || !rules_l1_candidates.is_empty() || existing_pending_l1.is_some() {
        let (base_content, base_revision) = match mem_base_doc {
            Some(doc) => (doc.content, Some(doc.revision)),
            None => (String::new(), None),
        };
        let base_sha256 = sha256_str_hex(&base_content);
        let mut seed_content = base_content.clone();
        let mut combined_candidates: Vec<(String, String)> = Vec::new();
        // When an existing pending MEMORY.md matches the on-disk base:
        // - If it is purely additive (every non-empty line of `base_content` is preserved),
        //   re-seed from `base_content` and re-filter the added bullets so stale junk/HTML-entity
        //   proposals are pruned cleanly across upgrades.
        // - If it removes, condenses, or rewrites on-disk lines (e.g. an Agentic cleanup),
        //   keep `seed_content = existing.proposed_content` so valid removals/condensations are
        //   never dropped or deleted by a subsequent deterministic/semantic run.
        if let Some(ref existing) = existing_pending_l1 {
            if existing.base_sha256 == base_sha256 {
                let proposed_lines: BTreeSet<&str> = existing
                    .proposed_content
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                let is_purely_additive = base_content
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .all(|line| proposed_lines.contains(line));
                if is_purely_additive {
                    let base_keys: BTreeSet<String> = parse_file_items(&base_content)
                        .into_iter()
                        .filter_map(|it| match it {
                            FileItem::Bullet(b) => Some(canonical_dedup_key(&b.clean_text)),
                            FileItem::RawLine(_) => None,
                        })
                        .filter(|k| !k.is_empty())
                        .collect();
                    for item in parse_file_items(&existing.proposed_content) {
                        if let FileItem::Bullet(b) = item {
                            let key = canonical_dedup_key(&b.clean_text);
                            if !key.is_empty() && !base_keys.contains(&key) {
                                let observed = b
                                    .dream_date
                                    .or_else(|| {
                                        b.raw_lines.first().and_then(|l| {
                                            extract_leading_date_tag(strip_bullet_prefix(l.trim()))
                                        })
                                    })
                                    .map(|d| d.format("%Y-%m-%d").to_string())
                                    .unwrap_or_else(|| today.to_owned());
                                combined_candidates.push((observed, b.clean_text));
                            }
                        }
                    }
                } else {
                    seed_content = existing.proposed_content.clone();
                }
            } else {
                for diff_line in existing.unified_diff.lines() {
                    if let Some(added_bullet) = diff_line.strip_prefix("+- ") {
                        let trimmed = added_bullet.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Some(rest) = trimmed.strip_prefix('[')
                            && let Some((date_part, body)) = rest.split_once("] ")
                            && date_part.len() == 10
                            && !body.trim().is_empty()
                        {
                            combined_candidates
                                .push((date_part.to_owned(), body.trim().to_owned()));
                        } else {
                            combined_candidates.push((today.to_owned(), trimmed.to_owned()));
                        }
                    }
                }
            }
        }
        combined_candidates.extend(rules_l1_candidates.iter().cloned());
        let l1_plan = plan_l1_consolidation(
            "MEMORY.md",
            "# Global Operating Rules",
            &seed_content,
            &combined_candidates,
            tombstones,
            pressured.contains("MEMORY.md"),
        );
        duplicates_pruned = duplicates_pruned.saturating_add(l1_plan.duplicates_pruned);
        if l1_plan.budget_full {
            conflicts.push(MemoryDreamConflict {
                path: "MEMORY.md".to_owned(),
                kind: MemoryDreamConflictKind::Duplicate,
                existing_fact: String::new(),
                candidate_fact: String::new(),
                source_turn_id: None,
                resolution: "l1_budget_full".to_owned(),
            });
        }
        let mut mem_archived_keys = BTreeSet::new();
        let mut mem_archive_deps = BTreeSet::new();
        if !l1_plan.demoted_bullets.is_empty() {
            for b in &l1_plan.demoted_bullets {
                let key = canonical_dedup_key(&b.clean_text);
                if !key.is_empty() {
                    mem_archived_keys.insert(key);
                }
            }
            let routed = route_demoted_l1_bullets(service, l1_plan.demoted_bullets).await?;
            for (target, bullets) in routed {
                mem_archive_deps.insert(target.clone());
                demoted_l2_groups.entry(target).or_default().extend(bullets);
            }
        }
        if l1_plan.new_l1_content != base_content {
            if opts.require_l1_approval {
                let diff =
                    build_simple_unified_diff("MEMORY.md", &base_content, &l1_plan.new_l1_content);
                pending_l1_archived_keys = mem_archived_keys;
                pending_l1_archive_deps = mem_archive_deps;
                pending_l1 = Some(PendingL1Approval {
                    run_id: run_id.to_owned(),
                    at: ts_str.to_owned(),
                    base_sha256,
                    proposed_content: l1_plan.new_l1_content,
                    unified_diff: diff,
                    path: Some("MEMORY.md".to_owned()),
                });
            } else {
                plans.push(CandidateFilePlan {
                    path: "MEMORY.md".to_owned(),
                    is_l1: true,
                    base_content,
                    base_revision,
                    base_sha256,
                    new_content: l1_plan.new_l1_content,
                    facts_added: l1_plan.facts_added,
                    facts_moved_to_history: u32::try_from(mem_archived_keys.len())
                        .unwrap_or(u32::MAX),
                    facts_removed: l1_plan.duplicates_pruned,
                    family: None,
                    family_order: 0,
                    gate: None,
                    allow_shrink: true,
                    archived_demoted_keys: mem_archived_keys,
                    archive_deps: mem_archive_deps,
                    archive_entries: Vec::new(),
                    retire: false,
                });
            }
        }
    }

    // 3. Merge demoted bullets into L2 `## History` archive plans (committed before L1).
    for (target, bullets) in demoted_l2_groups {
        if let Some(existing_plan) = plans.iter_mut().find(|p| p.path == target) {
            let (updated, changed) =
                append_demoted_bullets_to_l2_content(&existing_plan.new_content, &bullets);
            if changed {
                existing_plan.new_content = updated;
                if let Some((_, ref mut gate_new)) = existing_plan.gate {
                    let (gate_upd, _) = append_demoted_bullets_to_l2_content(gate_new, &bullets);
                    *gate_new = gate_upd;
                }
            }
        } else {
            let (base_content, base_revision) = match service.read_file(target.clone(), false).await
            {
                Ok(doc) => (doc.content, Some(doc.revision)),
                Err(MemoryError::NotFound { .. }) => (String::new(), None),
                Err(e) => return Err(e),
            };
            let (updated, changed) = append_demoted_bullets_to_l2_content(&base_content, &bullets);
            if changed {
                let base_sha256 = sha256_str_hex(&base_content);
                plans.push(CandidateFilePlan {
                    path: target,
                    is_l1: false,
                    base_content,
                    base_revision,
                    base_sha256,
                    new_content: updated,
                    facts_added: 0,
                    facts_moved_to_history: u32::try_from(bullets.len()).unwrap_or(u32::MAX),
                    facts_removed: 0,
                    family: None,
                    family_order: 0,
                    gate: None,
                    allow_shrink: false,
                    archived_demoted_keys: BTreeSet::new(),
                    archive_deps: BTreeSet::new(),
                    archive_entries: Vec::new(),
                    retire: false,
                });
            }
        }
    }

    Ok(StagedL1Outcome {
        pending_l1,
        pending_l1_archived_keys,
        pending_l1_archive_deps,
        prior_pending_run_id,
        duplicates_pruned,
        conflicts,
    })
}
