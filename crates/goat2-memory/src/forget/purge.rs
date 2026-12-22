use super::*;

/// Summary of filesystem/history purge performed by `purge_files_and_history`.
#[derive(Debug, Default)]
pub struct FilePurgeOutcome {
    pub removed_files: Vec<String>,
    pub updated_files: Vec<String>,
    pub removed_conflicts: u32,
    pub scrubbed_history_entries: u32,
    pub touched_episodic_dates: BTreeSet<String>,
}

/// Which private `threads/*.md` files a forget pass may inspect and purge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadPurgeScope<'a> {
    /// Local UI/owner forget: may purge across all local threads.
    All,
    /// Local MCP thread caller: may only inspect its own `threads/<tid>.md`.
    OnlyThread(&'a str),
    /// Remote synced forget from another device: never touches local device-private `threads/*.md`.
    None,
}

/// Controls which private `bots/<botId>/*` files and bot history a forget operation may purge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotPurgeScope<'a> {
    /// Purge across all bot directories (UI / admin / remote sync).
    All,
    /// Purge only `bots/<bot_id>/*` (in addition to allowed non-bot files); strictly skip every
    /// other bot's files, episodic shards, and history.
    OnlyBot(&'a str),
    /// Strictly skip all `bots/*` files and bot history (non-bot MCP thread caller).
    None,
}

/// Purges every matching file (including `machines/`, `companies/`, `bots/`), episodic shard
/// (both `.md` and `.jsonl`), conflict file, `.history/<pageId>.jsonl`, and `.history/runs.jsonl`
/// entry across the memory store according to `thread_scope`.
pub fn purge_files_and_history(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    preserve_canonical_path: Option<&str>,
) -> Result<FilePurgeOutcome, MemoryError> {
    purge_files_and_history_with_bot_scope(
        root,
        tombstone,
        thread_scope,
        BotPurgeScope::All,
        preserve_canonical_path,
    )
}

/// Purges matching files, episodic shards, conflicts, and `.history/` according to both
/// `thread_scope` and `bot_scope`.
pub fn purge_files_and_history_with_bot_scope(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    bot_scope: BotPurgeScope<'_>,
    preserve_canonical_path: Option<&str>,
) -> Result<FilePurgeOutcome, MemoryError> {
    let mut outcome = FilePurgeOutcome::default();
    let allowed_thread_file = match thread_scope {
        ThreadPurgeScope::OnlyThread(tid) => Some(format!("threads/{tid}.md")),
        _ => None,
    };
    let allowed_thread_slug = allowed_thread_file.as_deref().map(path_to_slug);

    // Track page IDs of affected paths so page-ID-keyed `.history/<pageId>.jsonl` files are
    // scrubbed accurately even after renames or whole-path forgets.
    let mut affected_page_ids: BTreeSet<String> = BTreeSet::new();
    if let Some(ref pid) = tombstone.page_id {
        affected_page_ids.insert(pid.clone());
    }

    // 1. Collect all user-visible markdown files (L1 + scoped pages + bots) and conflict files.
    let mut md_files = Vec::new();
    for &l1 in L1_FILES {
        if resolve_no_symlinks(root, Path::new(l1))?.exists() {
            md_files.push((l1.to_owned(), false));
        }
    }
    for &dir_name in crate::paths::SCOPED_PAGE_DIRS.iter().chain(&["threads"]) {
        if dir_name == "threads" && matches!(thread_scope, ThreadPurgeScope::None) {
            continue;
        }
        let dir = resolve_no_symlinks(root, Path::new(dir_name))?;
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.ends_with(".md") && !name.starts_with('.') {
                    let rel = format!("{dir_name}/{name}");
                    if dir_name == "threads"
                        && let Some(ref own) = allowed_thread_file
                        && rel != *own
                    {
                        continue;
                    }
                    md_files.push((rel, false));
                }
            }
        }
        // Page family members (`<dir>/<stem>/part-<n>.md`, `<dir>/<stem>/history.md`); never
        // under `threads/`.
        for rel in crate::parts::list_member_pages(root, dir_name)? {
            md_files.push((rel, false));
        }
    }

    // Bot files: `bots/<botId>/MEMORY.md` and `bots/<botId>/routines/<routineId>.md`
    let mut bot_episodic_shards: Vec<(String, String, String)> = Vec::new();
    let bots_dir = resolve_no_symlinks(root, Path::new("bots"))?;
    if bots_dir.exists() && !matches!(bot_scope, BotPurgeScope::None) {
        for bot_entry in fs::read_dir(&bots_dir)? {
            let bot_entry = bot_entry?;
            if !bot_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(bot_id) = bot_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if bot_id.starts_with('.') {
                continue;
            }
            if let BotPurgeScope::OnlyBot(allowed_bot) = bot_scope
                && bot_id != allowed_bot
            {
                continue;
            }
            let bot_mem_rel = format!("bots/{bot_id}/MEMORY.md");
            if resolve_no_symlinks(root, Path::new(&bot_mem_rel))?.exists() {
                md_files.push((bot_mem_rel, false));
            }
            for rel in crate::parts::list_bot_taxonomy_pages(root, &bot_id)? {
                md_files.push((rel, false));
            }
            let routines_rel = Path::new("bots").join(&bot_id).join("routines");
            let routines_dir = resolve_no_symlinks(root, &routines_rel)?;
            if routines_dir.exists() {
                for r_entry in fs::read_dir(&routines_dir)? {
                    let r_entry = r_entry?;
                    let Some(rname) = r_entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    if rname.ends_with(".md") && !rname.starts_with('.') {
                        md_files.push((format!("bots/{bot_id}/routines/{rname}"), false));
                    }
                }
            }
            let bot_ep_rel = Path::new("bots").join(&bot_id).join("episodic");
            let bot_ep_dir = resolve_no_symlinks(root, &bot_ep_rel)?;
            if bot_ep_dir.exists() {
                collect_episodic_shards_under(
                    &bot_ep_dir,
                    &format!("bots/{bot_id}/episodic"),
                    &mut bot_episodic_shards,
                )?;
            }
        }
    }

    // Conflict files: conflicts/<slug>/<file>.md
    let conflicts_dir = resolve_no_symlinks(root, Path::new("conflicts"))?;
    if conflicts_dir.exists() {
        for slug_entry in fs::read_dir(&conflicts_dir)? {
            let slug_entry = slug_entry?;
            if !slug_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            for file_entry in fs::read_dir(slug_entry.path())? {
                let file_entry = file_entry?;
                let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if fname.ends_with(".md") && !fname.starts_with('.') {
                    md_files.push((format!("conflicts/{slug}/{fname}"), true));
                }
            }
        }
    }

    // Process markdown + conflict files.
    for (rel_path, is_conflict) in md_files {
        if tombstone.is_whole_path_tombstone() {
            if let Some(tp) = &tombstone.path {
                if !is_conflict && preserve_canonical_path == Some(rel_path.as_str()) {
                    continue;
                }
                let path_match = rel_path == *tp
                    || (is_conflict
                        && conflict_target_slug(&rel_path) == Some(path_to_slug(tp).as_str()));
                if path_match {
                    if let Ok(Some(content)) = safe_read_to_string(root, Path::new(&rel_path)) {
                        affected_page_ids.insert(page_id_for_doc(&rel_path, &content));
                        if is_conflict
                            && preserve_canonical_path.is_some()
                            && let Some(ref forgotten_sha) = tombstone.content_sha256
                            && sha256_hex(content.as_bytes()) != *forgotten_sha
                        {
                            continue;
                        }
                    }
                    if atomic_remove(root, Path::new(&rel_path))? {
                        if is_conflict {
                            outcome.removed_conflicts = outcome.removed_conflicts.saturating_add(1);
                        }
                        outcome.removed_files.push(rel_path);
                    }
                    continue;
                }
            }
            continue;
        }

        // If tombstone scopes a narrower selector to a specific page, skip unrelated files (the
        // page's part and history pages hold the same page's claims).
        if let Some(tp) = &tombstone.path
            && !crate::parts::same_page_family(&rel_path, tp)
            && !(is_conflict && conflict_target_slug(&rel_path) == Some(path_to_slug(tp).as_str()))
        {
            continue;
        }

        let Some(raw) = safe_read_to_string(root, Path::new(&rel_path))? else {
            continue;
        };
        let (scrubbed, changed) = scrub_markdown_for_tombstone(&raw, tombstone);
        if !changed {
            continue;
        }
        affected_page_ids.insert(page_id_for_doc(&rel_path, &raw));
        if !has_substantive_markdown_content(&scrubbed) {
            if atomic_remove(root, Path::new(&rel_path))? {
                if is_conflict {
                    outcome.removed_conflicts = outcome.removed_conflicts.saturating_add(1);
                }
                outcome.removed_files.push(rel_path);
            }
        } else {
            atomic_write(root, Path::new(&rel_path), scrubbed.as_bytes())?;
            outcome.updated_files.push(rel_path);
        }
    }

    // 2. Process episodic shards: both `.md` and `.jsonl` under `episodic/` and `bots/*/episodic/`.
    let mut all_episodic_shards: Vec<(String, String, String)> = Vec::new();
    let episodic_dir = resolve_no_symlinks(root, Path::new("episodic"))?;
    if episodic_dir.exists() {
        collect_episodic_shards_under(&episodic_dir, "episodic", &mut all_episodic_shards)?;
    }
    all_episodic_shards.extend(bot_episodic_shards);

    for (rel_path, date, fname) in all_episodic_shards {
        let Some(raw) = safe_read_to_string(root, Path::new(&rel_path))? else {
            continue;
        };

        if tombstone.is_whole_path_tombstone()
            && tombstone.path.as_deref() == Some(rel_path.as_str())
        {
            let is_bot_shard = rel_path.starts_with("bots/");
            if atomic_remove(root, Path::new(&rel_path))? {
                outcome.removed_files.push(rel_path);
                if !is_bot_shard {
                    outcome.touched_episodic_dates.insert(date.clone());
                }
            }
            continue;
        }

        let is_bot_shard = rel_path.starts_with("bots/");

        if fname.ends_with(".jsonl") {
            let mut kept_lines = Vec::new();
            let mut changed = false;
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<EpisodicRecord>(trimmed) {
                    Ok(rec) => {
                        let matched = tombstone.matches_item(
                            rec.path.as_deref().or(Some(rel_path.as_str())),
                            Some(&rec.id),
                            rec.source_id.as_deref(),
                            &rec.text,
                        );
                        if matched {
                            changed = true;
                        } else {
                            kept_lines.push(trimmed.to_owned());
                        }
                    }
                    Err(_) => {
                        if tombstone.matches_item(Some(&rel_path), None, None, trimmed) {
                            changed = true;
                        } else {
                            kept_lines.push(trimmed.to_owned());
                        }
                    }
                }
            }
            if changed {
                if !is_bot_shard {
                    outcome.touched_episodic_dates.insert(date.clone());
                }
                if kept_lines.is_empty() {
                    if atomic_remove(root, Path::new(&rel_path))? {
                        outcome.removed_files.push(rel_path);
                    }
                } else {
                    let mut out = kept_lines.join("\n");
                    out.push('\n');
                    atomic_write(root, Path::new(&rel_path), out.as_bytes())?;
                    outcome.updated_files.push(rel_path);
                }
            }
        } else if fname.ends_with(".md") {
            let device_id = fname.trim_end_matches(".md");
            let parsed = parse_shard_records(&raw, &rel_path);
            let mut kept_records = Vec::with_capacity(parsed.len());
            let mut changed = false;
            for rec in parsed {
                let matched = tombstone.matches_item(
                    rec.path.as_deref().or(Some(rel_path.as_str())),
                    Some(&rec.id),
                    rec.source_id.as_deref(),
                    &rec.text,
                );
                if matched {
                    changed = true;
                } else {
                    kept_records.push(rec);
                }
            }
            if changed {
                if !is_bot_shard {
                    outcome.touched_episodic_dates.insert(date.clone());
                }
                if kept_records.is_empty() {
                    if atomic_remove(root, Path::new(&rel_path))? {
                        outcome.removed_files.push(rel_path);
                    }
                } else {
                    let rendered = render_markdown_shard(&date, device_id, &kept_records);
                    atomic_write(root, Path::new(&rel_path), rendered.as_bytes())?;
                    outcome.updated_files.push(rel_path);
                }
            }
        }
    }

    // 3. Scrub per-page `.history/<pageId>.jsonl`
    let target_slug = tombstone.path.as_deref().map(path_to_slug);
    let page_scrubbed = scrub_all_history_records(root, |key, rec| {
        let is_thread_hist = key.starts_with("threads__")
            || rec
                .path
                .as_deref()
                .is_some_and(|p| p.starts_with("threads/"));
        if is_thread_hist {
            match thread_scope {
                ThreadPurgeScope::None => return false,
                ThreadPurgeScope::OnlyThread(_) => {
                    let own_path = allowed_thread_file.as_deref();
                    let matches_own = allowed_thread_slug.as_deref() == Some(key)
                        || (own_path.is_some() && rec.path.as_deref() == own_path);
                    if !matches_own {
                        return false;
                    }
                }
                ThreadPurgeScope::All => {}
            }
        }
        let bot_owner_from_path = rec
            .path
            .as_deref()
            .and_then(|p| p.strip_prefix("bots/"))
            .and_then(|rest| rest.split('/').next());
        let bot_owner_from_key = key
            .strip_prefix("bots__")
            .and_then(|rest| rest.split("__").next());
        if let Some(bot_owner) = bot_owner_from_path.or(bot_owner_from_key) {
            match bot_scope {
                BotPurgeScope::All => {}
                BotPurgeScope::OnlyBot(allowed) if bot_owner == allowed => {}
                BotPurgeScope::OnlyBot(_) | BotPurgeScope::None => return false,
            }
        }
        if tombstone.is_whole_path_tombstone() {
            let key_matches = target_slug.as_deref() == Some(key)
                || affected_page_ids.contains(key)
                || (tombstone.path.is_some() && rec.path.as_deref() == tombstone.path.as_deref());
            if !key_matches {
                return false;
            }
            if preserve_canonical_path.is_some()
                && let Some(ref forgotten_sha) = tombstone.content_sha256
            {
                return sha256_hex(rec.content.as_bytes()) == *forgotten_sha;
            }
            return true;
        }
        if let Some(ref ts_path) = tombstone.path {
            let path_match = target_slug.as_deref() == Some(key)
                || affected_page_ids.contains(key)
                || rec
                    .path
                    .as_deref()
                    .is_some_and(|p| crate::parts::same_page_family(p, ts_path));
            if !path_match {
                return false;
            }
        }
        tombstone.matches_item(None, None, rec.source.as_deref(), &rec.content)
    })?;

    // 4. Scrub `.history/runs.jsonl` diffs and summaries so forgotten text never lingers in run diffs!
    let runs_scrubbed = scrub_runs_ledger(
        root,
        |_run, diff| {
            if diff.path.starts_with("threads/") {
                match thread_scope {
                    ThreadPurgeScope::None => return false,
                    ThreadPurgeScope::OnlyThread(_)
                        if allowed_thread_file.as_deref() != Some(diff.path.as_str()) =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
            if tombstone.is_whole_path_tombstone() {
                return tombstone.path.as_deref() == Some(diff.path.as_str())
                    || affected_page_ids.contains(&diff.page_id);
            }
            if let Some(ref tp) = tombstone.path
                && !crate::parts::same_page_family(&diff.path, tp)
                && !affected_page_ids.contains(&diff.page_id)
            {
                return false;
            }
            tombstone.matches_item(None, None, None, &diff.unified_diff)
        },
        |run| tombstone.matches_text_selector(&run.summary),
    )?;

    // 4b. Scrub device-local `.archive/<path>` under identical thread & bot scope rules.
    let archive_scrubbed =
        crate::archive::scrub_archive_for_tombstone(root, tombstone, thread_scope, bot_scope)?;

    // 4c. Scrub `.dream/` staged pre-images, staged proposals, manifests, and pending L1 approvals
    // under the exact same store lock and scope rules so permanent forget leaves zero forgotten
    // text behind in staging directories.
    let staging_scrubbed = crate::archive::scrub_dream_staging_for_tombstone(
        root,
        tombstone,
        thread_scope,
        bot_scope,
    )?;

    outcome.scrubbed_history_entries = page_scrubbed
        .saturating_add(runs_scrubbed)
        .saturating_add(archive_scrubbed)
        .saturating_add(staging_scrubbed);
    outcome.removed_files.sort();
    outcome.updated_files.sort();
    Ok(outcome)
}

pub(super) fn collect_episodic_shards_under(
    episodic_dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, String, String)>,
) -> Result<(), MemoryError> {
    for date_entry in fs::read_dir(episodic_dir)? {
        let date_entry = date_entry?;
        if !date_entry.file_type()?.is_dir() {
            continue;
        }
        let Some(date) = date_entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if date.starts_with('.') {
            continue;
        }
        for shard_entry in fs::read_dir(date_entry.path())? {
            let shard_entry = shard_entry?;
            let Some(fname) = shard_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if fname.starts_with('.') || (!fname.ends_with(".md") && !fname.ends_with(".jsonl")) {
                continue;
            }
            let rel_path = format!("{prefix}/{date}/{fname}");
            out.push((rel_path, date.clone(), fname));
        }
    }
    Ok(())
}
