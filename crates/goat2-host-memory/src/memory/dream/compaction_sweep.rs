//! Aside-plus automatic `## History` archival (`.archive/<path>`), pre-run bloat radar
//! (`CompactionTargets`), and active part-family defragmentation / empty-part retirement.

use std::collections::{BTreeMap, BTreeSet};

use goat2_memory::archive::{
    MEMORY_ACTIVE_HISTORY_MAX_ENTRIES, extract_removed_history_entries, history_entry_key,
    parse_history_section_entries, split_history_for_archival,
};
use goat2_memory::forget::{ForgetTombstone, read_tombstones};
use goat2_memory::parts::{FamilyMember, list_family_members, member_page_path, parse_member_path};

use super::page_family::PAGE_CURRENT_BUDGET_CHARS;
use super::*;

/// Maximum active pages swept in a single post-run compaction & history-archival pass.
pub const DEFAULT_COMPACTION_SWEEP_MAX_PAGES: usize = 24;
/// File byte size threshold above which a topic page is surfaced on the Compaction Radar.
const BLOATED_FILE_BYTES_THRESHOLD: usize = 8 * 1024;
/// Minimum `part-<n>.md` count before a page family is flagged as sprawling on the radar.
const SPRAWLING_FAMILY_MIN_PARTS: usize = 3;

/// Summary of bloated pages and oversized L1 files surfaced to Agentic Dreaming so every run
/// actively prunes and compacts instead of only appending.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactionTargets {
    /// `(path, current_chars, budget_chars)` for L1 files exceeding their prompt budget.
    pub oversized_l1: Vec<(String, usize, usize)>,
    /// `(path, current_chars)` for bloated topic/project pages (`## Current > 6,000` or file > 8 KiB).
    pub bloated_pages: Vec<(String, usize)>,
    /// `(main_path, part_count)` for page families sprawling across `>= 3` part files.
    pub sprawling_families: Vec<(String, usize)>,
    /// `(path, history_entries)` for pages with `> 10` `## History` entries.
    pub heavy_history_pages: Vec<(String, usize)>,
}

impl CompactionTargets {
    pub fn is_empty(&self) -> bool {
        self.oversized_l1.is_empty()
            && self.bloated_pages.is_empty()
            && self.sprawling_families.is_empty()
            && self.heavy_history_pages.is_empty()
    }

    pub fn format_prompt_block(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut out = String::from("\n<compaction_targets>\n");
        if !self.oversized_l1.is_empty() {
            out.push_str("Oversized L1 (must compact & demote non-pinned overflow to L2):\n");
            for (path, chars, budget) in &self.oversized_l1 {
                out.push_str(&format!(
                    "- {path}: {chars} chars (budget <= {budget} chars)\n"
                ));
            }
        }
        if !self.bloated_pages.is_empty() {
            out.push_str("Bloated pages (prune completed one-offs, merge verbose bullets toward <= 6,000 chars):\n");
            for (path, chars) in self.bloated_pages.iter().take(8) {
                out.push_str(&format!("- {path}: {chars} chars\n"));
            }
        }
        if !self.sprawling_families.is_empty() {
            out.push_str("Sprawling part families (compress surviving facts forward and empty redundant trailing part-<n>.md files so they retire):\n");
            for (main, count) in self.sprawling_families.iter().take(5) {
                out.push_str(&format!("- {main}: {count} part files\n"));
            }
        }
        if !self.heavy_history_pages.is_empty() {
            out.push_str(
                "Pages with >10 ## History entries (auto-archived to .archive/ on edit):\n",
            );
            for (path, count) in self.heavy_history_pages.iter().take(5) {
                out.push_str(&format!("- {path}: {count} history entries\n"));
            }
        }
        out.push_str("</compaction_targets>\n");
        out
    }
}

/// Scans the visible scope (either a single project family or the global non-project tree) to
/// populate [`CompactionTargets`] for the Agentic Dreaming turn prompt.
pub(super) async fn scan_compaction_targets(
    service: &MemoryService,
    project_key: Option<&str>,
) -> CompactionTargets {
    let mut targets = CompactionTargets::default();
    if let Some(key) = project_key {
        let main = format!("projects/{key}.md");
        let mut members = vec![main.clone()];
        if let Ok(found) = list_family_members(service.memory_root(), &main) {
            let part_count = found
                .iter()
                .filter(|(m, _)| matches!(m, FamilyMember::Part(_)))
                .count();
            if part_count >= SPRAWLING_FAMILY_MIN_PARTS {
                targets.sprawling_families.push((main.clone(), part_count));
            }
            for (m, p) in found {
                if matches!(m, FamilyMember::Part(_)) {
                    members.push(p);
                }
            }
        }
        for path in members.into_iter().take(16) {
            if let Ok(doc) = service.read_file(path.clone(), false).await {
                inspect_page_for_targets(&path, &doc.content, &mut targets);
            }
        }
        targets
            .bloated_pages
            .sort_by_key(|b| std::cmp::Reverse(b.1));
        targets.bloated_pages.truncate(8);
        return targets;
    }

    for (l1, budget) in [
        ("USER.md", MEMORY_USER_L1_MAX_CHARS),
        ("MEMORY.md", MEMORY_RULES_L1_MAX_CHARS),
    ] {
        if let Ok(doc) = service.read_file(l1.to_owned(), false).await {
            let chars = doc.content.chars().count();
            if chars > budget {
                targets.oversized_l1.push((l1.to_owned(), chars, budget));
            }
            let hist_n = parse_history_section_entries(&doc.content).len();
            if hist_n > MEMORY_ACTIVE_HISTORY_MAX_ENTRIES {
                targets.heavy_history_pages.push((l1.to_owned(), hist_n));
            }
        }
    }

    let Ok(entries) = service.list_files(None, false).await else {
        return targets;
    };
    let mut part_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut candidates: Vec<(String, u64)> = Vec::new();
    for entry in entries {
        let p = &entry.path;
        if p.starts_with('.')
            || p == "USER.md"
            || p == "MEMORY.md"
            || p == "TAXONOMY.md"
            || p == "forgotten.jsonl"
            || p.starts_with("projects/")
            || p.starts_with("episodic/")
            || p.starts_with("bots/")
            || p.starts_with("threads/")
            || p.starts_with("conflicts/")
            || p.starts_with("external/")
        {
            continue;
        }
        if let Some(mp) = parse_member_path(p)
            && matches!(mp.member, FamilyMember::Part(_))
        {
            *part_counts
                .entry(format!("{}/{}.md", mp.dir, mp.stem))
                .or_default() += 1;
        }
        if entry.bytes as usize >= PAGE_CURRENT_BUDGET_CHARS {
            candidates.push((entry.path, entry.bytes));
        }
    }
    for (main, count) in part_counts {
        if count >= SPRAWLING_FAMILY_MIN_PARTS {
            targets.sprawling_families.push((main, count));
        }
    }
    targets
        .sprawling_families
        .sort_by_key(|b| std::cmp::Reverse(b.1));
    candidates.sort_by_key(|b| std::cmp::Reverse(b.1));
    for (path, _) in candidates.into_iter().take(16) {
        if let Ok(doc) = service.read_file(path.clone(), false).await {
            inspect_page_for_targets(&path, &doc.content, &mut targets);
        }
    }
    targets
        .bloated_pages
        .sort_by_key(|b| std::cmp::Reverse(b.1));
    targets.bloated_pages.truncate(8);
    targets
}

fn inspect_page_for_targets(path: &str, content: &str, targets: &mut CompactionTargets) {
    let chars = content.chars().count();
    let sections = parse_topic_sections(content);
    let current_chars: usize = sections
        .current_claims
        .iter()
        .map(|c| c.text.chars().count() + 4)
        .sum();
    if current_chars > PAGE_CURRENT_BUDGET_CHARS || content.len() > BLOATED_FILE_BYTES_THRESHOLD {
        targets.bloated_pages.push((path.to_owned(), chars));
    }
    let hist_n = parse_history_section_entries(content).len();
    if hist_n > MEMORY_ACTIVE_HISTORY_MAX_ENTRIES {
        targets.heavy_history_pages.push((path.to_owned(), hist_n));
    }
}

/// Returns `true` when `path` is a `part-<n>.md` page whose `content` has zero substantive lines
/// (only frontmatter, headings, comments, blank lines, or `Continued from: [...]` link).
pub(super) fn is_emptied_part_page(path: &str, content: &str) -> bool {
    let is_part =
        parse_member_path(path).is_some_and(|m| matches!(m.member, FamilyMember::Part(_)));
    if !is_part {
        return false;
    }
    let mut in_frontmatter = false;
    for (idx, line) in content.lines().enumerate() {
        let t = line.trim();
        if idx == 0 && t == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if t == "---" || t == "..." {
                in_frontmatter = false;
            }
            continue;
        }
        if t.is_empty()
            || t.starts_with('#')
            || (t.starts_with("<!--") && t.ends_with("-->"))
            || t.starts_with("Continued from: [")
        {
            continue;
        }
        return false;
    }
    true
}

/// Returns `true` when `path`'s page family already owns a synced `<stem>/history.md` file
/// (managed by Tier 0 [`PageFamily::split`]), so `.archive/<path>` does not duplicate it.
pub(super) fn family_has_synced_history_page(memory_root: &Path, path: &str) -> bool {
    let root = goat2_memory::parts::page_family_root(path);
    let Some(hist_rel) = member_page_path(&root, FamilyMember::History) else {
        return false;
    };
    resolve_no_symlinks(memory_root, Path::new(&hist_rel)).is_ok_and(|abs| abs.is_file())
}

/// Caps `new_content`'s active `## History` to the newest [`MEMORY_ACTIVE_HISTORY_MAX_ENTRIES`]
/// (10) non-pinned entries (preserving all pinned `## History` entries) and collects all
/// non-tombstoned overflow + agent-trimmed `## History` entries for `.archive/<path>`.
pub(super) fn prepare_history_archival(
    memory_root: &Path,
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
) -> (String, Vec<Vec<String>>) {
    if family_has_synced_history_page(memory_root, path) {
        return (new_content.to_owned(), Vec::new());
    }
    let (capped, overflow) =
        split_history_for_archival(new_content, MEMORY_ACTIVE_HISTORY_MAX_ENTRIES);
    let removed = extract_removed_history_entries(base_content, &capped, tombstones, path);
    let mut combined = Vec::with_capacity(removed.len() + overflow.len());
    let mut seen = BTreeSet::new();
    for entry in removed.into_iter().chain(overflow) {
        let key = history_entry_key(&entry);
        if !key.is_empty() && seen.insert(key) {
            combined.push(entry);
        }
    }
    (capped, combined)
}

/// Updates or strips the `Continued in: [part N](...)` footer line on a family's main page to
/// reflect only `remaining_parts` (sorted part numbers).
pub(super) fn update_parent_continued_in(
    parent_content: &str,
    stem: &str,
    remaining_parts: &[u32],
) -> String {
    let mut lines: Vec<String> = parent_content
        .lines()
        .filter(|l| !l.trim().starts_with("Continued in: [part "))
        .map(str::to_owned)
        .collect();
    // Collapse trailing blank lines left right before `## History` or EOF.
    if !remaining_parts.is_empty() {
        let links: Vec<String> = remaining_parts
            .iter()
            .map(|n| format!("[part {n}]({stem}/part-{n}.md)"))
            .collect();
        let footer = format!("Continued in: {}", links.join(", "));
        if let Some(hist_idx) = lines.iter().position(|l| l.trim() == "## History") {
            let mut insert_at = hist_idx;
            while insert_at > 0 && lines[insert_at - 1].trim().is_empty() {
                insert_at -= 1;
            }
            lines.insert(insert_at, String::new());
            lines.insert(insert_at + 1, footer);
        } else {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            lines.push(String::new());
            lines.push(footer);
        }
    }
    let mut out = lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Outcome of one bounded post-run history-archival & part-family compaction sweep.
#[derive(Debug, Clone, Default)]
pub struct CompactionSweepOutcome {
    pub archived_history_entries: usize,
    pub retired_parts: Vec<String>,
    pub file_changes: Vec<DreamRunFileChange>,
}

/// Runs one bounded deterministic compaction & archival sweep:
/// 1. Offloads `> 10` non-pinned `## History` entries on active pages into `.archive/<path>`
///    atomically under the store lock (skipping families with an existing synced `history.md`).
/// 2. Retires any emptied `part-<n>.md` pages and updates their parent's `Continued in:` links
///    atomically in dependency order (parent updated FIRST, emptied parts retired AFTER).
pub(crate) async fn run_compaction_and_archive_sweep(
    service: &MemoryService,
    dry_run: bool,
    max_pages: usize,
) -> Result<CompactionSweepOutcome, MemoryError> {
    let mut outcome = CompactionSweepOutcome::default();
    if max_pages == 0 {
        return Ok(outcome);
    }
    let root = service.memory_root().to_path_buf();
    let tombstones = tokio::task::spawn_blocking(move || read_tombstones(&root))
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

    let entries = service.list_files(None, false).await?;
    let mut staged_plans: Vec<CandidateFilePlan> = Vec::new();
    let mut touched_pages = 0usize;
    let mut family_parts: BTreeMap<String, Vec<(u32, String)>> = BTreeMap::new();

    for entry in &entries {
        let p = &entry.path;
        if p.starts_with('.')
            || p == "TAXONOMY.md"
            || p == "forgotten.jsonl"
            || p.starts_with("episodic/")
            || p.starts_with("bots/")
            || p.starts_with("conflicts/")
            || p.starts_with("external/")
        {
            continue;
        }
        if let Some(mp) = parse_member_path(p)
            && let FamilyMember::Part(n) = mp.member
        {
            family_parts
                .entry(format!("{}/{}.md", mp.dir, mp.stem))
                .or_default()
                .push((n, p.clone()));
        }

        if touched_pages >= max_pages || family_has_synced_history_page(service.memory_root(), p) {
            continue;
        }
        let doc = match service.read_file(p.clone(), false).await {
            Ok(d) => d,
            Err(MemoryError::NotFound { .. }) => continue,
            Err(e) => return Err(e),
        };
        let (capped, overflow) =
            split_history_for_archival(&doc.content, MEMORY_ACTIVE_HISTORY_MAX_ENTRIES);
        if overflow.is_empty() || capped == doc.content {
            continue;
        }
        touched_pages += 1;
        outcome.archived_history_entries += overflow.len();
        if dry_run {
            continue;
        }
        let base_sha = sha256_str_hex(&doc.content);
        staged_plans.push(CandidateFilePlan {
            path: p.clone(),
            is_l1: matches!(p.as_str(), "MEMORY.md" | "USER.md"),
            base_content: doc.content,
            base_revision: Some(doc.revision),
            base_sha256: base_sha,
            new_content: capped,
            facts_added: 0,
            facts_moved_to_history: 0,
            facts_removed: 0,
            family: None,
            family_order: 0,
            gate: None,
            allow_shrink: true,
            archived_demoted_keys: BTreeSet::new(),
            archive_deps: BTreeSet::new(),
            archive_entries: overflow,
            retire: false,
        });
    }

    // Retire emptied `part-<n>.md` pages and refresh parent `Continued in:` links atomically.
    for (main_path, mut parts) in family_parts {
        if touched_pages >= max_pages {
            break;
        }
        parts.sort_by_key(|(n, _)| *n);
        let mut emptied: Vec<(u32, String, String, String)> = Vec::new();
        let mut remaining_nums: Vec<u32> = Vec::new();
        for (n, part_path) in parts {
            let Ok(doc) = service.read_file(part_path.clone(), false).await else {
                continue;
            };
            let is_managed_part = doc.content.contains("parent:")
                || doc.content.contains("Continued from: [")
                || doc.content.lines().any(|l| l.trim() == "## Current");
            if is_managed_part
                && is_emptied_part_page(&part_path, &doc.content)
                && extract_pinned_units(&doc.content).is_empty()
            {
                emptied.push((n, part_path, doc.content, doc.revision));
            } else {
                remaining_nums.push(n);
            }
        }
        if emptied.is_empty() {
            continue;
        }
        touched_pages += 1;
        if dry_run {
            outcome
                .retired_parts
                .extend(emptied.iter().map(|(_, p, _, _)| p.clone()));
            continue;
        }

        // Remove any standalone archival plan already queued for this parent so the family commits
        // once with both its archival and `Continued in:` link update.
        staged_plans.retain(|p| p.path != main_path);

        if let Ok(main_doc) = service.read_file(main_path.clone(), false).await {
            let stem = main_path
                .rsplit('/')
                .next()
                .unwrap_or(&main_path)
                .trim_end_matches(".md");
            let updated_parent =
                update_parent_continued_in(&main_doc.content, stem, &remaining_nums);
            if updated_parent != main_doc.content {
                let (capped_parent, arch) = prepare_history_archival(
                    service.memory_root(),
                    &main_path,
                    &main_doc.content,
                    &updated_parent,
                    &tombstones,
                );
                staged_plans.push(CandidateFilePlan {
                    path: main_path.clone(),
                    is_l1: false,
                    base_content: main_doc.content.clone(),
                    base_revision: Some(main_doc.revision),
                    base_sha256: sha256_str_hex(&main_doc.content),
                    new_content: capped_parent,
                    facts_added: 0,
                    facts_moved_to_history: 0,
                    facts_removed: 0,
                    family: Some(main_path.clone()),
                    family_order: 1,
                    gate: None,
                    allow_shrink: true,
                    archived_demoted_keys: BTreeSet::new(),
                    archive_deps: BTreeSet::new(),
                    archive_entries: arch,
                    retire: false,
                });
            }
        }

        for (idx, (_, part_path, part_content, part_rev)) in emptied.into_iter().enumerate() {
            let arch = extract_removed_history_entries(&part_content, "", &tombstones, &part_path);
            let (_, _, removed) = count_agentic_fact_deltas(&part_content, "");
            staged_plans.push(CandidateFilePlan {
                path: part_path,
                is_l1: false,
                base_content: part_content.clone(),
                base_revision: Some(part_rev),
                base_sha256: sha256_str_hex(&part_content),
                new_content: String::new(),
                facts_added: 0,
                facts_moved_to_history: 0,
                facts_removed: removed,
                family: Some(main_path.clone()),
                family_order: 100u32.saturating_add(u32::try_from(idx).unwrap_or(u32::MAX)),
                gate: None,
                allow_shrink: true,
                archived_demoted_keys: BTreeSet::new(),
                archive_deps: BTreeSet::new(),
                archive_entries: arch,
                retire: true,
            });
        }
    }

    if dry_run || staged_plans.is_empty() {
        return Ok(outcome);
    }

    // Stage all sweep mutations through DiskStagingSession UNDER the store lock (re-checking live
    // tombstones against racing `forget`) so crashes mid-sweep roll forward cleanly AND publish a
    // complete revertible `Dreaming` run before manifest cleanup.
    let sweep_run_id = format!(
        "dream-sweep-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let now_str = format_rfc3339(Utc::now());
    let stage_root = service.memory_root().to_path_buf();
    let stage_run_id = sweep_run_id.clone();
    let stage_ts = now_str.clone();
    let (staged_plans, mut disk_staging) = service
        .run_under_store_lock(move |_store| {
            let (clean_plans, _) =
                staging_overlay::filter_plans_against_live_tombstones(&stage_root, staged_plans)?;
            let session = DiskStagingSession::materialize_to_disk(
                &stage_root,
                &stage_run_id,
                0,
                &stage_ts,
                &clean_plans,
            )?;
            Ok((clean_plans, session))
        })
        .await?;
    if staged_plans.is_empty() {
        disk_staging.abort();
        return Ok(outcome);
    }
    disk_staging.mark_committing()?;

    let mut idx = 0;
    while idx < staged_plans.len() {
        let end = match &staged_plans[idx].family {
            Some(root) => {
                idx + staged_plans[idx..]
                    .iter()
                    .take_while(|p| p.family.as_ref() == Some(root))
                    .count()
            }
            None => idx + 1,
        };
        let group = &staged_plans[idx..end];
        idx = end;

        let writes: Vec<FamilyWrite> = group
            .iter()
            .map(|plan| FamilyWrite {
                req: EditRequest {
                    path: plan.path.clone(),
                    content: plan.new_content.clone(),
                    base_revision: None,
                    require_base_if_exists: false,
                    allow_shrink: true,
                    actor: DREAM_ACTOR.to_owned(),
                    source: Some(if plan.retire {
                        "dream:part-retire".to_owned()
                    } else {
                        "dream:history-archive".to_owned()
                    }),
                },
                base_sha256: plan.base_sha256.clone(),
                new_sha256: if plan.retire {
                    sha256_str_hex("")
                } else {
                    sha256_str_hex(&plan.new_content)
                },
                archive_entries: plan.archive_entries.clone(),
                retire: plan.retire,
            })
            .collect();

        if let Ok(results) = service
            .write_family_v2(writes, dream_commit_write_options())
            .await
        {
            for (plan, res) in group.iter().zip(results) {
                match res {
                    Ok(FamilyWriteOutcome::Written(edit_res)) => {
                        outcome.file_changes.push(DreamRunFileChange {
                            path: plan.path.clone(),
                            before_content: plan.base_content.clone(),
                            after_content: plan.new_content.clone(),
                            before_revision: plan.base_revision.clone(),
                            after_revision: Some(edit_res.revision),
                            unified_diff: build_simple_unified_diff(
                                &plan.path,
                                &plan.base_content,
                                &plan.new_content,
                            ),
                            facts_added: 0,
                            facts_moved_to_history: 0,
                            facts_removed: 0,
                            retired: false,
                        });
                    }
                    Ok(FamilyWriteOutcome::Retired {
                        before_revision,
                        unified_diff,
                        facts_removed,
                        ..
                    }) => {
                        outcome.retired_parts.push(plan.path.clone());
                        outcome.file_changes.push(DreamRunFileChange {
                            path: plan.path.clone(),
                            before_content: plan.base_content.clone(),
                            after_content: String::new(),
                            before_revision: Some(before_revision),
                            after_revision: None,
                            unified_diff,
                            facts_added: 0,
                            facts_moved_to_history: 0,
                            facts_removed,
                            retired: true,
                        });
                    }
                    Ok(FamilyWriteOutcome::AlreadyWritten) | Err(_) => {}
                }
            }
        }
    }

    let mut ledger_ok = true;
    if !outcome.file_changes.is_empty() {
        let files: Vec<goat2_contracts::MemoryHistoryRunFileDiff> = outcome
            .file_changes
            .iter()
            .filter(|f| f.after_revision.is_some() || (f.retired && f.before_revision.is_some()))
            .map(|f| goat2_contracts::MemoryHistoryRunFileDiff {
                page_id: if f.retired {
                    goat2_memory::io::resolve_page_id(&f.path, &f.before_content, None)
                } else {
                    goat2_memory::io::resolve_page_id(
                        &f.path,
                        &f.after_content,
                        Some(&f.before_content),
                    )
                },
                path: f.path.clone(),
                before_revision: f.before_revision.clone(),
                after_revision: f.after_revision.clone(),
                unified_diff: f.unified_diff.clone(),
                facts_added: f.facts_added,
                facts_moved_to_history: f.facts_moved_to_history,
                facts_removed: f.facts_removed,
            })
            .collect();
        if !files.is_empty() {
            let removed: u32 = files.iter().map(|f| f.facts_removed).sum();
            let run_record = goat2_contracts::MemoryHistoryRun {
                run_id: sweep_run_id.clone(),
                kind: MemoryHistoryRunKind::Dreaming,
                at: format_rfc3339(Utc::now()),
                actor: DREAM_ACTOR.to_owned(),
                device_id: service
                    .device_id()
                    .await
                    .unwrap_or_else(|_| "local".to_owned()),
                summary: format!(
                    "Compaction sweep · {} archived to .archive, {} parts retired, {removed} removed · {} files",
                    outcome.archived_history_entries,
                    outcome.retired_parts.len(),
                    files.len()
                ),
                revertible: true,
                reverted_by: None,
                files,
            };
            if let Err(err) = service.append_history_run(run_record).await {
                tracing::warn!(
                    run_id = %sweep_run_id,
                    %err,
                    "failed to persist compaction sweep history run; retaining staging manifest for recovery"
                );
                ledger_ok = false;
            }
        }
    }
    if ledger_ok {
        let _ = disk_staging.mark_committed();
        disk_staging.cleanup_committed();
    }

    Ok(outcome)
}
