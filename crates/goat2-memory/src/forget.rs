//! Full multi-layer memory forget, salted-shingle tombstone persistence (`forgotten.jsonl`),
//! `.history/` + `runs.jsonl` + episodic `.md`/`.jsonl` scrubbing, and anti-resurrection.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use goat2_contracts::{MemoryForgetTarget, MemoryHlc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;

use crate::MemoryError;
use crate::episodic::{EpisodicRecord, parse_shard_records, render_markdown_shard};
use crate::history::{scrub_all_history_records, scrub_runs_ledger};
use crate::io::{atomic_remove, atomic_write, page_id_for_doc, safe_read_to_string, sha256_hex};
use crate::paths::{
    FORGOTTEN_PATH, L1_FILES, conflict_target_slug, path_to_slug, resolve_no_symlinks,
};

mod markdown;
mod purge;
mod shingles;
mod tombstones;
#[allow(unused_imports, reason = "the parent re-exports what markdown defines")]
pub use markdown::*;
#[allow(unused_imports, reason = "the parent re-exports what purge defines")]
pub use purge::*;
#[allow(unused_imports, reason = "the parent re-exports what shingles defines")]
pub use shingles::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what tombstones defines"
)]
pub use tombstones::*;

/// One durable tombstone line stored in `forgotten.jsonl`.
///
/// For sentence forgets, `forgotten.jsonl` stores ONLY salted shingle hashes
/// (`salt` + `shingle_hashes`) and a non-sensitive `redacted_label` (`sentence` is cleared to
/// `None`) so forgotten plaintext is never persisted in `forgotten.jsonl`.
/// Legacy v1 tombstones carrying plaintext `sentence` remain readable and are automatically
/// migrated to salted shingle hashes on store open.
///
/// Note: cross-device `MemoryOpKind::Forget` sync ops currently use the frozen v1
/// `MemoryForgetTarget` contract in `goat2-contracts/src/memory_sync.rs` (outside Lane M1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgetTombstone {
    pub tombstone_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Stable frontmatter ULID `id` of the forgotten page when known (survives renames).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// Per-tombstone random salt paired with `shingle_hashes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salt: Option<String>,
    /// Salted SHA-256 shingle hashes of the forgotten sentence/phrase (zero plaintext on disk).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shingle_hashes: Vec<String>,
    /// Redacted human-safe audit label (e.g. `"[redacted 34 chars]"`), never containing plaintext.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_label: Option<String>,
    /// For a path-only forget, the SHA-256 of the purged file content so anti-resurrection blocks
    /// only re-inserting that forgotten content rather than permanently bricking future writes to
    /// the path (e.g. `MEMORY.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    /// Causal HLC stamp of the forget op (used to reject pre-forget stale remote Puts even
    /// after a newer post-forget write replaces the path's LWW record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hlc: Option<MemoryHlc>,
    /// Origin device ID of the forget op, paired with `hlc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Devices that have ACKed purging this tombstone locally (for `N/M devices` UI reporting).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub purged_devices: BTreeSet<String>,
    pub at: String,
    pub actor: String,
}

impl ForgetTombstone {
    /// Builds a `MemoryForgetTarget` wire payload for syncing to peers.
    pub fn to_target(&self) -> MemoryForgetTarget {
        MemoryForgetTarget {
            tombstone_id: self.tombstone_id.clone(),
            memory_id: self.memory_id.clone(),
            sentence: self.sentence.clone(),
            source_id: self.source_id.clone(),
            path: self.path.clone(),
        }
    }

    /// Reconstructs a `ForgetTombstone` from a remote `MemoryForgetTarget` and immediately computes
    /// salted shingle hashes + redacted label when `target.sentence` is present.
    pub fn from_target(target: &MemoryForgetTarget, at: String, actor: String) -> Self {
        let mut ts = Self {
            tombstone_id: target.tombstone_id.clone(),
            memory_id: target.memory_id.clone(),
            sentence: target.sentence.clone(),
            source_id: target.source_id.clone(),
            path: target.path.clone(),
            page_id: None,
            salt: None,
            shingle_hashes: Vec::new(),
            redacted_label: None,
            content_sha256: None,
            hlc: None,
            origin: None,
            purged_devices: BTreeSet::new(),
            at,
            actor,
        };
        ts.populate_salted_shingles_from_sentence();
        ts
    }

    /// Populates `salt`, `shingle_hashes`, and `redacted_label` from `self.sentence` if not already set.
    pub fn populate_salted_shingles_from_sentence(&mut self) {
        let Some(ref raw) = self.sentence else {
            return;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.salt.is_none() || self.shingle_hashes.is_empty() {
            let salt = self
                .salt
                .clone()
                .unwrap_or_else(|| crate::io::generated_hex_id("s-"));
            let hashes = compute_salted_shingles(&salt, trimmed);
            if !hashes.is_empty() {
                self.salt = Some(salt);
                self.shingle_hashes = hashes;
            }
        }
        if self.redacted_label.is_none() {
            let char_len = trimmed.chars().count();
            self.redacted_label = Some(format!("[redacted {char_len} chars]"));
        }
    }

    /// Returns a disk-safe clone for `forgotten.jsonl` with plaintext `sentence` stripped whenever
    /// salted shingle hashes are populated.
    pub fn redacted_for_disk(&self) -> Self {
        let mut clone = self.clone();
        clone.populate_salted_shingles_from_sentence();
        if !clone.shingle_hashes.is_empty() {
            clone.sentence = None;
        }
        clone
    }

    pub fn has_selector(&self) -> bool {
        self.memory_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self
                .sentence
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || !self.shingle_hashes.is_empty()
            || self
                .source_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || self.path.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .page_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    /// True if this tombstone targets an entire path (with no narrower selector).
    pub fn is_whole_path_tombstone(&self) -> bool {
        self.path.is_some()
            && self.memory_id.is_none()
            && self.sentence.is_none()
            && self.shingle_hashes.is_empty()
            && self.source_id.is_none()
    }

    /// Checks whether a text matches this tombstone's salted shingle hashes OR legacy plaintext sentence.
    pub fn matches_text_selector(&self, text: &str) -> bool {
        self.matches_text(&Candidate::new(text))
    }

    fn matches_text(&self, candidate: &Candidate) -> bool {
        if let Some(ref salt) = self.salt
            && !self.shingle_hashes.is_empty()
            && candidate.matches_salted_shingles(salt, &self.shingle_hashes)
        {
            return true;
        }
        if let Some(ref sent) = self.sentence {
            let needle = normalize_ws(sent);
            if !needle.is_empty() && normalize_ws(candidate.text).contains(&needle) {
                return true;
            }
        }
        false
    }

    /// Checks whether a candidate text/metadata tuple is forbidden by this tombstone.
    pub fn matches_item(
        &self,
        path: Option<&str>,
        memory_id: Option<&str>,
        source_id: Option<&str>,
        text: &str,
    ) -> bool {
        self.matches_candidate(path, memory_id, source_id, &Candidate::new(text))
    }

    fn matches_candidate(
        &self,
        path: Option<&str>,
        memory_id: Option<&str>,
        source_id: Option<&str>,
        candidate: &Candidate,
    ) -> bool {
        let text = candidate.text;
        if let Some(tp) = &self.path {
            if self.is_whole_path_tombstone() {
                let path_matches = path == Some(tp.as_str())
                    || self
                        .page_id
                        .as_deref()
                        .is_some_and(|pid| crate::io::parse_frontmatter(text).id() == Some(pid));
                if !path_matches {
                    return false;
                }
                // Suppress re-inserting the exact forgotten content, never permanently bricking
                // unrelated future writes to the same path (e.g. `MEMORY.md`).
                if let Some(ref hash) = self.content_sha256 {
                    return sha256_hex(text.as_bytes()) == *hash;
                }
                return false;
            }
            if let Some(p) = path
                && !crate::parts::same_page_family(p, tp)
                && conflict_target_slug(p) != Some(path_to_slug(tp).as_str())
            {
                // Narrower selector scoped to a specific path: check path match first.
                return false;
            }
        }
        if let Some(mid) = &self.memory_id
            && (memory_id == Some(mid.as_str()) || contains_memory_marker(text, mid))
        {
            return true;
        }
        if let Some(sid) = &self.source_id
            && (source_id == Some(sid.as_str()) || contains_source_marker(text, sid))
        {
            return true;
        }
        if self.matches_text(candidate) {
            return true;
        }
        false
    }
}
