//! Candidate collection against forget tombstones and appending entries to episodic shards.

use std::collections::HashSet;
use std::path::Path;

use goat2_contracts::limits::MEMORY_EPISODIC_SHARD_MAX_BYTES;
use goat2_memory::MemoryError;
use goat2_memory::forget::{ForgetTombstone, read_tombstones};
use goat2_memory::io::{atomic_write, safe_read_to_string};
use goat2_memory::paths::{FORGOTTEN_PATH, resolve_no_symlinks, sanitize_slug};

use super::filters::{
    has_assistant_decision_signal, has_user_durable_signal, is_low_signal_chatter,
    is_raw_dump_line, is_whole_message_dump, normalize_dedupe_key, split_candidate_sentences,
    strip_fenced_code_blocks, strip_leading_bullet,
};
use super::{
    ExtractedEpisodicEntry, compute_salted_shingles, neutralize_episodic_text,
    scan_for_secrets_and_pii,
};
use crate::memory::boilerplate::{
    is_agent_authored_message, is_mostly_boilerplate, strip_orchestration_boilerplate,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CandidateMode {
    ExplicitDecision,
    UserMessage,
    AssistantAnswer,
}

#[derive(Debug, Default)]
pub(super) struct TombstoneIndex {
    tombstones: Vec<ForgetTombstone>,
    salted_shingles: Vec<(String, HashSet<String>)>,
}

impl TombstoneIndex {
    pub(super) fn is_suppressed(&self, shard_path: &str, thread_id: &str, text: &str) -> bool {
        if self
            .tombstones
            .iter()
            .any(|ts| ts.matches_item(Some(shard_path), None, Some(thread_id), text))
        {
            return true;
        }
        for (salt, hashes) in &self.salted_shingles {
            if hashes.is_empty() {
                continue;
            }
            let cand_hashes = compute_salted_shingles(text, salt);
            if cand_hashes.iter().any(|h| hashes.contains(h)) {
                return true;
            }
        }
        false
    }
}

pub(super) fn load_tombstone_index(memory_root: &Path) -> Result<TombstoneIndex, MemoryError> {
    let tombstones = read_tombstones(memory_root)?;
    let mut salted_shingles = Vec::new();

    if let Some(raw) = safe_read_to_string(memory_root, Path::new(FORGOTTEN_PATH))? {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                continue;
            };
            let salt = val
                .get("salt")
                .or_else(|| val.get("shingleSalt"))
                .or_else(|| val.get("shingle_salt"))
                .and_then(serde_json::Value::as_str);
            let hashes_arr = val
                .get("shingleHashes")
                .or_else(|| val.get("shingle_hashes"))
                .or_else(|| val.get("shingles"))
                .and_then(serde_json::Value::as_array);

            if let (Some(salt), Some(arr)) = (salt, hashes_arr) {
                let set: HashSet<String> = arr
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !set.is_empty() {
                    salted_shingles.push((salt.to_owned(), set));
                }
            }
        }
    }

    Ok(TombstoneIndex {
        tombstones,
        salted_shingles,
    })
}

pub(super) fn resolve_shard_target(
    bot_id: Option<&str>,
    exclude_shared_memory: bool,
    observed_date: &str,
    safe_device: &str,
) -> (String, String) {
    if let Some(bid) = bot_id.map(str::trim).filter(|s| !s.is_empty())
        && exclude_shared_memory
    {
        let safe_bot = sanitize_slug(bid);
        return (
            format!("bots/{safe_bot}/episodic/{observed_date}/{safe_device}.md"),
            format!("bot:{safe_bot}"),
        );
    }
    (
        format!("episodic/{observed_date}/{safe_device}.md"),
        "shared".to_owned(),
    )
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason moved unchanged from extract.rs
pub(super) fn collect_candidates(
    raw_text: &str,
    mode: CandidateMode,
    shard_path: &str,
    thread_id: &str,
    tombstones: &TombstoneIndex,
    seen_norm: &mut HashSet<String>,
    out: &mut Vec<String>,
    blocked_by_secret: &mut bool,
    blocked_by_tombstone: &mut bool,
) {
    if mode == CandidateMode::UserMessage && is_agent_authored_message(raw_text) {
        return;
    }
    let stripped = strip_orchestration_boilerplate(raw_text);
    if is_mostly_boilerplate(raw_text, &stripped) {
        return;
    }
    let cleaned = strip_fenced_code_blocks(&stripped);
    if cleaned.trim().is_empty() || is_whole_message_dump(&cleaned) {
        return;
    }

    for piece in split_candidate_sentences(&cleaned) {
        let trimmed = strip_leading_bullet(&piece);
        if trimmed.chars().count() < 8 {
            continue;
        }
        if mode == CandidateMode::UserMessage {
            let lower_trim = trimmed.to_ascii_lowercase();
            if lower_trim.starts_with("assistant:")
                || lower_trim.starts_with("model:")
                || lower_trim.starts_with("bot:")
            {
                continue;
            }
        }
        if is_raw_dump_line(trimmed)
            || is_low_signal_chatter(trimmed)
            || crate::memory::dream::is_low_signal_markdown_fragment(trimmed)
            || crate::memory::dream::is_ephemeral_session_imperative(trimmed)
        {
            continue;
        }

        let has_signal = match mode {
            CandidateMode::ExplicitDecision => true,
            CandidateMode::UserMessage => has_user_durable_signal(trimmed),
            CandidateMode::AssistantAnswer => has_assistant_decision_signal(trimmed),
        };
        if !has_signal {
            continue;
        }

        // Scan raw candidate BEFORE neutralization so secret/PII patterns match reliably.
        if scan_for_secrets_and_pii(trimmed).is_err() {
            *blocked_by_secret = true;
            continue;
        }

        let neutralized = neutralize_episodic_text(trimmed);
        if neutralized.is_empty() {
            continue;
        }

        if tombstones.is_suppressed(shard_path, thread_id, trimmed)
            || tombstones.is_suppressed(shard_path, thread_id, &neutralized)
        {
            *blocked_by_tombstone = true;
            continue;
        }

        let dedupe_key = normalize_dedupe_key(&neutralized);
        if seen_norm.insert(dedupe_key) {
            out.push(neutralized);
        }
    }
}

#[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason moved unchanged from extract.rs
pub(super) fn append_entries_to_shard(
    memory_root: &Path,
    shard_path: &str,
    observed_date: &str,
    observed_time: &str,
    safe_device: &str,
    safe_thread: &str,
    safe_project: Option<&str>,
    entries: &[ExtractedEpisodicEntry],
) -> Result<String, MemoryError> {
    let rel = Path::new(shard_path);
    // Validate symlink safety on the full target path before reading or writing.
    let _ = resolve_no_symlinks(memory_root, rel)?;

    let mut content = safe_read_to_string(memory_root, rel)?.unwrap_or_default();
    if content.is_empty() {
        content.push_str(&format!(
            "# Episodic Log — {observed_date} (device: {safe_device})\n"
        ));
    } else if !content.ends_with('\n') {
        content.push('\n');
    }

    let mut append_block = String::new();
    for entry in entries {
        append_block.push('\n');
        match safe_project {
            Some(project) => {
                append_block.push_str(&format!(
                    "## {observed_time} · thread:{safe_thread} · project:{project}\n"
                ));
            }
            None => {
                append_block.push_str(&format!("## {observed_time} · thread:{safe_thread}\n"));
            }
        }
        append_block.push_str(&format!(
            "<!-- e:{} src:{} observed:{} scope:{} -->\n",
            entry.entry_id,
            entry.provenance.as_tag(),
            entry.observed_date,
            if safe_project.is_some() && entry.scope == "shared" {
                "project"
            } else {
                &entry.scope
            },
        ));
        for bullet in &entry.bullets {
            append_block.push_str("- ");
            append_block.push_str(bullet);
            append_block.push('\n');
        }
        if !entry.touched_paths.is_empty() {
            append_block.push_str("- Touched: ");
            for (idx, p) in entry.touched_paths.iter().enumerate() {
                if idx > 0 {
                    append_block.push_str(", ");
                }
                append_block.push('`');
                append_block.push_str(p);
                append_block.push('`');
            }
            append_block.push('\n');
        }
    }

    let new_size = content.len() + append_block.len();
    if new_size > MEMORY_EPISODIC_SHARD_MAX_BYTES {
        return Err(MemoryError::FileTooLarge {
            path: shard_path.to_owned(),
            bytes: new_size as u64,
            max_bytes: MEMORY_EPISODIC_SHARD_MAX_BYTES as u64,
        });
    }

    content.push_str(&append_block);
    atomic_write(memory_root, rel, content.as_bytes())?;
    Ok(append_block)
}
