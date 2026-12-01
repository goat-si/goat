//! Deterministic Last-Write-Wins (LWW) resolution and conflict preservation.

use std::cmp::Ordering;

use goat2_contracts::MemoryHlc;

use crate::hlc::compare_hlc_origin;
use crate::paths::{path_to_slug, sanitize_slug};

/// Stored LWW winning version metadata for one logical path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LwwRecord {
    pub path: String,
    pub hlc: MemoryHlc,
    pub origin: String,
    pub content_sha256: String,
    pub deleted: bool,
}

/// Resolution decision when applying an incoming remote version against an existing LWW record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LwwDecision {
    /// No prior record, or same-origin forward update, or identical content hash: install incoming as canonical.
    AcceptNoConflict,
    /// Incoming strictly wins over a different origin's distinct content:
    /// preserve the previous canonical content at `loser_conflict_path`, then install incoming.
    IncomingWinsWithConflict { loser_conflict_path: String },
    /// Existing strictly wins over a different origin's distinct content:
    /// keep current canonical content and preserve incoming content at `loser_conflict_path`.
    ExistingWinsWithConflict { loser_conflict_path: String },
    /// Incoming is older or equal from the same origin (or identical content already present): ignore.
    IgnoreStale,
}

/// Deterministic conflict file path: `conflicts/<pathSlug>/<hlcMs>-<hlcC>-<deviceId>.md`.
pub fn conflict_path_for(logical_path: &str, loser_hlc: &MemoryHlc, loser_origin: &str) -> String {
    let slug = path_to_slug(logical_path);
    let dev = sanitize_slug(loser_origin);
    format!("conflicts/{slug}/{}-{}-{dev}.md", loser_hlc.ms, loser_hlc.c)
}

/// Resolves an incoming `(hlc, origin, content_sha256, deleted)` against `existing`.
pub fn resolve_lww(
    logical_path: &str,
    existing: Option<&LwwRecord>,
    incoming_hlc: &MemoryHlc,
    incoming_origin: &str,
    incoming_sha256: &str,
    incoming_deleted: bool,
    incoming_base: Option<(&MemoryHlc, &str)>,
) -> LwwDecision {
    let Some(cur) = existing else {
        return LwwDecision::AcceptNoConflict;
    };

    let ord = compare_hlc_origin(incoming_hlc, incoming_origin, &cur.hlc, &cur.origin);

    // Identical content/deletion state: advance metadata if incoming is newer, never emit conflict.
    if cur.deleted == incoming_deleted && cur.content_sha256 == incoming_sha256 {
        return match ord {
            Ordering::Greater => LwwDecision::AcceptNoConflict,
            Ordering::Equal | Ordering::Less => LwwDecision::IgnoreStale,
        };
    }

    // Same origin sequential updates never produce a conflict against themselves.
    if cur.origin == incoming_origin {
        return match ord {
            Ordering::Greater => LwwDecision::AcceptNoConflict,
            Ordering::Equal | Ordering::Less => LwwDecision::IgnoreStale,
        };
    }

    // Causal descendant from another device (the writer already synced `cur` before editing):
    // accept cleanly without emitting a spurious conflict file.
    if ord == Ordering::Greater
        && let Some((base_hlc, base_origin)) = incoming_base
        && *base_hlc == cur.hlc
        && base_origin == cur.origin
    {
        return LwwDecision::AcceptNoConflict;
    }

    // Distinct origins with distinct content: deterministic LWW winner + loser conflict preservation.
    match ord {
        Ordering::Greater => {
            if cur.deleted {
                LwwDecision::AcceptNoConflict
            } else {
                LwwDecision::IncomingWinsWithConflict {
                    loser_conflict_path: conflict_path_for(logical_path, &cur.hlc, &cur.origin),
                }
            }
        }
        Ordering::Less => {
            if incoming_deleted || cur.deleted {
                LwwDecision::IgnoreStale
            } else {
                LwwDecision::ExistingWinsWithConflict {
                    loser_conflict_path: conflict_path_for(
                        logical_path,
                        incoming_hlc,
                        incoming_origin,
                    ),
                }
            }
        }
        Ordering::Equal => LwwDecision::IgnoreStale,
    }
}
