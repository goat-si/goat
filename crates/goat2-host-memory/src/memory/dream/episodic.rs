//! Episodic retention and reading unconsumed episodic shards.

use super::*;

/// Prunes expired `episodic/YYYY-MM-DD/` shards older than the retention window (`30d` or `90d`),
/// preserving a compact provenance stub in each expired shard and appending a deletion tombstone
/// into `forgotten.jsonl`. Returns the number of shards pruned.
pub fn prune_expired_episodic(
    memory_root: &Path,
    retention: MemoryEpisodicRetention,
    now: DateTime<Utc>,
) -> Result<u32, MemoryError> {
    let retain_days: u64 = match retention {
        MemoryEpisodicRetention::Never => return Ok(0),
        MemoryEpisodicRetention::Days30 => 30,
        MemoryEpisodicRetention::Days90 => 90,
    };
    let retention_label = match retention {
        MemoryEpisodicRetention::Never => unreachable!(),
        MemoryEpisodicRetention::Days30 => "30d",
        MemoryEpisodicRetention::Days90 => "90d",
    };
    let Some(cutoff) = now.date_naive().checked_sub_days(Days::new(retain_days)) else {
        return Ok(0);
    };

    let episodic_dir = resolve_no_symlinks(memory_root, Path::new("episodic"))?;
    if !episodic_dir.exists() {
        return Ok(0);
    }

    let today = now.format("%Y-%m-%d").to_string();
    let now_ts = format_rfc3339(now);
    let mut pruned: u32 = 0;

    let mut date_entries = Vec::new();
    for entry in fs::read_dir(&episodic_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(date) = parse_iso_date(&name)
                && date < cutoff
            {
                date_entries.push((name, entry.path()));
            }
        }
    }
    date_entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (date_str, dir_path) in date_entries {
        let mut shards = Vec::new();
        for f in fs::read_dir(&dir_path)? {
            let f = f?;
            if f.file_type()?.is_symlink() || !f.file_type()?.is_file() {
                continue;
            }
            let fname = f.file_name().to_string_lossy().to_string();
            if (fname.ends_with(".md") || fname.ends_with(".jsonl")) && !fname.starts_with('.') {
                shards.push((fname, f.path()));
            }
        }
        shards.sort_by(|a, b| a.0.cmp(&b.0));

        for (fname, shard_abs) in shards {
            let raw = match fs::read_to_string(&shard_abs) {
                Ok(s) => s,
                Err(_) => continue,
            };
            if raw.contains("<!-- pruned:") {
                continue; // Already pruned into provenance stub.
            }
            let original_entries = if fname.ends_with(".jsonl") {
                raw.lines().filter(|l| !l.trim().is_empty()).count()
            } else {
                raw.lines()
                    .filter(|l| l.trim().starts_with("<!-- e:"))
                    .count()
                    .max(raw.lines().filter(|l| is_bullet_line(l)).count())
            };
            let content_hash = sha256_str_hex(&raw);
            let rel_path = format!("episodic/{date_str}/{fname}");
            let stub = format!(
                "# Episodic Log — {date_str} (pruned {today})\n<!-- pruned:{today} retention:{retention_label} original_entries:{original_entries} -->\n- [pruned] Daily notes retired under {retention_label} retention policy; provenance stub preserved.\n"
            );
            atomic_write_bytes_no_symlinks(&shard_abs, stub.as_bytes())?;

            // Emit deletion tombstone so expired raw episodic content cannot be resurrected.
            let tombstone = ForgetTombstone {
                tombstone_id: format!("ret-{}-{}", date_str, &content_hash[..12]),
                memory_id: None,
                sentence: None,
                source_id: Some(format!("episodic-retention:{rel_path}")),
                path: Some(rel_path),
                page_id: None,
                salt: None,
                shingle_hashes: Vec::new(),
                redacted_label: Some(format!("[retention-pruned episodic shard {date_str}]")),
                content_sha256: Some(content_hash),
                hlc: None,
                origin: None,
                purged_devices: BTreeSet::new(),
                at: now_ts.clone(),
                actor: "memory-retention".to_owned(),
            };
            let _ = append_tombstone(memory_root, &tombstone);
            pruned = pruned.saturating_add(1);
        }
    }

    Ok(pruned)
}

/// Total-order position key matching [`collect_unconsumed_episodic_after`]'s sort order:
/// `('0' for user | '1' for assistant/other, observed_date, entry_id)`.
///
/// Persisting this key lets fair traversal resume strictly after the last attempted position even
/// when the last attempted entry succeeded and was removed from the unconsumed set.
pub(super) fn entry_sort_key(e: &CollectedEpisodicEntry) -> String {
    format!(
        "{}|{}|{}",
        if e.provenance.is_user() { '0' } else { '1' },
        e.observed_date,
        e.entry_id
    )
}

/// Fair round-robin episodic collector: sorts unconsumed entries (`src:user` first, then
/// chronological `(observed_date, entry_id)`), and rotates so entries strictly after the durable
/// watermark (`start_after_sort_key`, or legacy `start_after_id`) are visited first (wrapping
/// around to the head at the tail). Guarantees zero starvation even when hundreds of older entries
/// fail repeatedly or when a batch's tail item succeeds and disappears from the unconsumed set.
/// Returns `(batch, bounded, reached_tail)`:
/// - `bounded`: more unconsumed entries exist beyond `max_entries`
/// - `reached_tail`: this batch reached (or wrapped past) the end of the sorted unconsumed set,
///   indicating a complete sweep of the remaining queue.
pub(super) fn collect_unconsumed_episodic_after(
    memory_root: &Path,
    consumed_ids: &BTreeSet<String>,
    max_entries: usize,
    start_after_sort_key: Option<&str>,
    start_after_id: Option<&str>,
) -> Result<(Vec<CollectedEpisodicEntry>, bool, bool), MemoryError> {
    let episodic_dir = resolve_no_symlinks(memory_root, Path::new("episodic"))?;
    if !episodic_dir.exists() {
        return Ok((Vec::new(), false, true));
    }

    let mut date_dirs = Vec::new();
    for entry in fs::read_dir(&episodic_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if parse_iso_date(&name).is_some() {
                date_dirs.push((name, entry.path()));
            }
        }
    }
    date_dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut all = Vec::new();
    for (date_str, dir_path) in date_dirs {
        let mut files = Vec::new();
        for f in fs::read_dir(&dir_path)? {
            let f = f?;
            if f.file_type()?.is_symlink() || !f.file_type()?.is_file() {
                continue;
            }
            let fname = f.file_name().to_string_lossy().to_string();
            if (fname.ends_with(".md") || fname.ends_with(".jsonl")) && !fname.starts_with('.') {
                files.push((fname, f.path()));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));

        for (fname, abs) in files {
            let Ok(raw) = fs::read_to_string(&abs) else {
                continue;
            };
            if raw.contains("<!-- pruned:") {
                continue;
            }
            if fname.ends_with(".md") {
                parse_markdown_episodic_shard(&raw, &date_str, consumed_ids, &mut all);
            } else if fname.ends_with(".jsonl") {
                parse_legacy_jsonl_episodic_shard(&raw, &date_str, consumed_ids, &mut all);
            }
        }
    }

    // Rank `src: user` decisions FIRST, then chronological `(observed_date, entry_id)`.
    all.sort_by_key(entry_sort_key);

    let start_pos = if let Some(after_key) = start_after_sort_key
        && !after_key.is_empty()
    {
        all.iter()
            .position(|e| entry_sort_key(e).as_str() > after_key)
            .unwrap_or(0)
    } else if let Some(after_id) = start_after_id
        && !after_id.is_empty()
        && let Some(pos) = all.iter().position(|e| e.entry_id == after_id)
        && pos + 1 < all.len()
    {
        pos + 1
    } else {
        0
    };
    let remaining_to_tail = all.len().saturating_sub(start_pos);
    let reached_tail = remaining_to_tail <= max_entries;
    if start_pos > 0 && start_pos < all.len() {
        all.rotate_left(start_pos);
    }

    let bounded = all.len() > max_entries;
    if bounded {
        all.truncate(max_entries);
    }
    Ok((all, bounded, reached_tail))
}

fn project_from_path(path: &str) -> Option<String> {
    let key = path.strip_prefix("projects/")?.strip_suffix(".md")?;
    goat2_memory::paths::validate_slug(key, path).ok()?;
    (sanitize_slug(key) == key).then(|| key.to_owned())
}

pub(super) fn parse_markdown_episodic_shard(
    raw: &str,
    fallback_date: &str,
    consumed_ids: &BTreeSet<String>,
    out: &mut Vec<CollectedEpisodicEntry>,
) {
    let mut current_project: Option<String> = None;
    let mut current_thread: Option<String> = None;
    let mut current: Option<CollectedEpisodicEntry> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("## ") {
            if let Some(entry) = current.take()
                && !entry.bullets.is_empty()
                && !consumed_ids.contains(&entry.entry_id)
            {
                out.push(entry);
            }
            current_project = extract_header_kv(trimmed, "project:").or_else(|| {
                extract_header_kv(trimmed, "path:")
                    .as_deref()
                    .and_then(project_from_path)
            });
            current_thread = extract_header_kv(trimmed, "thread:");
            continue;
        }
        if trimmed.starts_with("<!-- e:") && trimmed.ends_with("-->") {
            if let Some(entry) = current.take()
                && !entry.bullets.is_empty()
                && !consumed_ids.contains(&entry.entry_id)
            {
                out.push(entry);
            }
            let inner = trimmed
                .trim_start_matches("<!--")
                .trim_end_matches("-->")
                .trim();
            let mut entry_id = String::new();
            let mut provenance = EpisodicProvenance::Assistant;
            let mut observed_date = fallback_date.to_owned();
            let mut scope = "shared".to_owned();
            for tok in inner.split_whitespace() {
                if let Some(v) = tok.strip_prefix("e:") {
                    entry_id = v.to_owned();
                } else if let Some(v) = tok.strip_prefix("src:") {
                    provenance = EpisodicProvenance::parse_tag(v);
                } else if let Some(v) = tok.strip_prefix("observed:") {
                    observed_date = v.to_owned();
                } else if let Some(v) = tok.strip_prefix("scope:") {
                    scope = v.to_owned();
                }
            }
            // Thread-local and bot-private entries never belong in shared topics.
            if !entry_id.is_empty()
                && (matches!(scope.as_str(), "shared" | "user")
                    || (scope == "project"
                        && current_project.as_deref().is_some_and(|key| {
                            goat2_memory::paths::validate_slug(key, key).is_ok()
                                && sanitize_slug(key) == key
                        })))
            {
                current = Some(CollectedEpisodicEntry {
                    entry_id,
                    provenance,
                    observed_date,
                    scope,
                    project_key: current_project.clone(),
                    thread_id: current_thread.clone(),
                    bullets: Vec::new(),
                });
            }
            continue;
        }
        if is_bullet_line(line)
            && let Some(ref mut entry) = current
        {
            let text = strip_bullet_prefix(trimmed);
            if !text.is_empty() && !text.starts_with("Touched:") {
                entry.bullets.push(text.to_owned());
            }
        }
    }

    if let Some(entry) = current.take()
        && !entry.bullets.is_empty()
        && !consumed_ids.contains(&entry.entry_id)
    {
        out.push(entry);
    }
}

pub(super) fn parse_legacy_jsonl_episodic_shard(
    raw: &str,
    fallback_date: &str,
    consumed_ids: &BTreeSet<String>,
    out: &mut Vec<CollectedEpisodicEntry>,
) {
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<goat2_memory::episodic::EpisodicRecord>(t) else {
            continue;
        };
        if consumed_ids.contains(&rec.id) || rec.text.trim().is_empty() {
            continue;
        }
        let observed_date = rec
            .at
            .get(0..10)
            .filter(|d| parse_iso_date(d).is_some())
            .unwrap_or(fallback_date)
            .to_owned();
        let project_key = match rec.scope.as_str() {
            "project" => {
                let Some(key) = rec.path.as_deref().and_then(project_from_path) else {
                    continue;
                };
                Some(key)
            }
            "shared" | "user" => None,
            _ => continue,
        };
        let provenance = if rec.actor == "ui" || rec.actor.starts_with("user") {
            EpisodicProvenance::User
        } else {
            EpisodicProvenance::Assistant
        };
        out.push(CollectedEpisodicEntry {
            entry_id: rec.id,
            provenance,
            observed_date,
            scope: rec.scope,
            project_key,
            thread_id: rec.source_id,
            bullets: vec![rec.text],
        });
    }
}

pub(super) fn extract_header_kv(heading: &str, prefix: &str) -> Option<String> {
    heading.split_whitespace().find_map(|tok| {
        let cleaned = tok.trim_matches(|c: char| c == '·' || c == ',' || c == ';');
        cleaned
            .strip_prefix(prefix)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
    })
}
