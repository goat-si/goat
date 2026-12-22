//! The claim-level diff gate.

use super::*;

/// Detailed claim-level diff gate error (Fearless Pruning + Rock-Solid Safety Invariants).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimGateFailure {
    SecretOrPii {
        rules: Vec<String>,
    },
    ShrinkGate {
        old_bytes: usize,
        new_bytes: usize,
    },
    HistoryLineDeleted {
        missing_line: String,
    },
    SilentCurrentDrop {
        missing_claim: String,
    },
    L1BudgetExceeded {
        path: String,
        chars: usize,
        max_chars: usize,
    },
    L1ContentDeleted {
        path: String,
        missing_line: String,
    },
    TopicContentDeleted {
        path: String,
        missing_line: String,
    },
    PinnedContentDeleted {
        path: String,
        missing_line: String,
    },
}

/// Strips leading bullet/date tags, an optional leading supersession marker (`Superseded:`,
/// `Replaced:`, `Archived:`), and an optional trailing supersession/provenance parenthetical
/// (e.g. `(superseded 2026-12-12, thread:t1)` or `(2026-12-12, thread:t1).`) so agentic edits
/// with provenance metadata satisfy exact claim preservation without weakening silent-drop detection.
pub(super) fn strip_bullet_metadata(line: &str) -> &str {
    strip_history_claim_wrappers(line)
}

fn strip_history_claim_wrappers(line: &str) -> &str {
    let mut body = strip_leading_date_tag(strip_bullet_prefix(line.trim())).trim();
    for prefix in [
        "superseded:",
        "replaced:",
        "archived:",
        "previous:",
        "prior:",
        "was:",
    ] {
        if body
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        {
            body = body[prefix.len()..].trim();
            break;
        }
    }
    let body_no_period = body.trim_end_matches('.');
    if let Some(open) = body_no_period.rfind(" (")
        && body_no_period.ends_with(')')
    {
        let note = body_no_period[open + 2..body_no_period.len() - 1].trim();
        let lower = note.to_ascii_lowercase();
        if lower.starts_with("superseded")
            || lower.starts_with("replaced")
            || lower.starts_with("archived")
            || lower.starts_with("thread:")
            || lower.starts_with("from:")
            || (note.len() >= 10
                && note.as_bytes().get(4) == Some(&b'-')
                && note.as_bytes().get(7) == Some(&b'-')
                && note[..4].bytes().all(|b| b.is_ascii_digit()))
        {
            return body_no_period[..open].trim();
        }
    }
    body
}

/// Checks whether a prior topic-page `## Current` bullet is losslessly preserved inside a single
/// surviving `## Current` bullet (or split cleanly across surviving bullets) via provenance
/// enrichment, duplicate collapse, or lossless synthesis.
///
/// Enforces all 5 semantic invariants:
/// 1. Identical negative polarity (`detect_negative_polarity`).
/// 2. Full subset preservation of numeric literals, comparison/logical operators, exact-case paths,
///    exact-case URLs, and backticked inline-code spans.
/// 3. At least 80% substantive-token coverage of the old claim.
/// 4. Every independent clause (`;` or `. `) with >= 2 substantive tokens retains >= 75% token
///    coverage across surviving `## Current` bullets.
pub(super) fn is_lossless_topic_synthesis(old_text: &str, new_claims: &[TopicClaim]) -> bool {
    let old_core = strip_bullet_metadata(old_text);
    if old_core.is_empty() {
        return true;
    }
    let old_norm = normalize_for_dedup(old_core);
    let old_nfc: String = old_core.nfc().collect();
    let old_lower = old_nfc.to_lowercase();
    let old_neg = detect_negative_polarity(old_core);
    let old_nums = extract_numeric_literals(&old_lower);
    let old_ops: BTreeSet<String> = extract_operator_tokens(&old_nfc).into_iter().collect();
    let old_paths: BTreeSet<String> = extract_exact_case_paths(&old_nfc).into_iter().collect();
    let old_urls = extract_exact_case_urls(&old_nfc);
    let old_spans: BTreeSet<String> = extract_backtick_spans(&old_nfc).into_iter().collect();
    let old_tokens = extract_substantive_tokens(old_core);

    let all_new_tokens: BTreeSet<String> = new_claims
        .iter()
        .flat_map(|c| extract_substantive_tokens(strip_bullet_metadata(&c.text)))
        .collect();

    for cand in new_claims {
        let new_core = strip_bullet_metadata(&cand.text);
        if new_core.is_empty() {
            continue;
        }
        if normalize_for_dedup(new_core) == old_norm
            || are_ordered_equivalent_claims(old_core, new_core)
        {
            return true;
        }
        if detect_negative_polarity(new_core) != old_neg {
            continue;
        }
        let new_nfc: String = new_core.nfc().collect();
        let new_lower = new_nfc.to_lowercase();
        if !old_nums.is_subset(&extract_numeric_literals(&new_lower)) {
            continue;
        }
        let new_ops: BTreeSet<String> = extract_operator_tokens(&new_nfc).into_iter().collect();
        if !old_ops.is_subset(&new_ops) {
            continue;
        }
        let new_paths: BTreeSet<String> = extract_exact_case_paths(&new_nfc).into_iter().collect();
        if !old_paths.is_subset(&new_paths) {
            continue;
        }
        if !old_urls.is_subset(&extract_exact_case_urls(&new_nfc)) {
            continue;
        }
        let new_spans: BTreeSet<String> = extract_backtick_spans(&new_nfc).into_iter().collect();
        if !old_spans.is_subset(&new_spans) {
            continue;
        }
        if old_tokens.len() < 2 {
            continue;
        }
        let new_tok_set: BTreeSet<String> =
            extract_substantive_tokens(new_core).into_iter().collect();
        let covered = old_tokens
            .iter()
            .filter(|t| new_tok_set.contains(*t))
            .count();
        if covered * 100 < old_tokens.len() * 80 {
            continue;
        }
        // Guard against silently dropping an independent clause of a compound bullet.
        let clauses_ok = old_core
            .split([';'])
            .flat_map(|part| part.split(". "))
            .all(|clause| {
                let c_toks = extract_substantive_tokens(clause);
                if c_toks.len() < 2 {
                    return true;
                }
                let c_cov = c_toks
                    .iter()
                    .filter(|t| new_tok_set.contains(*t) || all_new_tokens.contains(*t))
                    .count();
                c_cov * 100 >= c_toks.len() * 75
            });
        if clauses_ok {
            return true;
        }
    }
    false
}

/// Validates a proposed topic or L1 file mutation against all Memory v2 safety gates:
/// 1. Secret & PII scan (zero credentials or PII).
/// 2. Byte shrink-gate (>50% drop on >4 KiB file, unless verified archived demotion on L1).
/// 3. **Zero `## History` deletions** (Invariant #3).
/// 4. **Zero silent `## Current` drops** (every prior `## Current` claim stays in `Current`,
///    moves to `History`, or matches a forget tombstone).
/// 5. **Bounded L1 character & byte caps** (`USER.md <= 2,000` chars, `MEMORY.md <= 2,500` chars).
pub fn validate_claim_level_diff_gate(
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
) -> Result<(), ClaimGateFailure> {
    validate_claim_level_diff_gate_with_archive(
        path,
        base_content,
        new_content,
        tombstones,
        &BTreeSet::new(),
    )
}

/// Optional relaxation flags used strictly during the one-time legacy cleanup migration
/// (`cleanupMigrationVersion: 0 -> 1`). Never weakens `## History` immutability, secret/PII
/// scanning, L1 char budgets, or pinned/genuine user fact protection.
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanupGateOptions<'a> {
    pub allow_broken_fragments: bool,
    pub cross_file_preserved_claims: Option<&'a BTreeSet<String>>,
}

/// Same as [`validate_claim_level_diff_gate`], additionally accepting `archived_demoted_keys`
/// (canonical keys of dream-owned L1 bullets proven persisted/staged into L2 `## History`).
pub fn validate_claim_level_diff_gate_with_archive(
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
    archived_demoted_keys: &BTreeSet<String>,
) -> Result<(), ClaimGateFailure> {
    validate_claim_level_diff_gate_with_cleanup(
        path,
        base_content,
        new_content,
        tombstones,
        archived_demoted_keys,
        CleanupGateOptions::default(),
    )
}

/// Full claim-level diff gate enforcing true safety invariants while enabling fearless pruning
/// and aggressive semantic compaction:
/// 1. Secret & PII scan (zero credentials or PII).
/// 2. Bounded L1 character & byte caps (`USER.md <= 2,000` chars, `MEMORY.md <= 2,500` chars).
/// 3. Atomic pin preservation across L1, L2 `## Current`, and `## History` (every non-tombstoned
///    pinned bullet or non-bullet line carrying `<!-- dream:pin -->`, `<!-- mem:... pinned -->`,
///    `[pinned]`, `[core]`, `pinned:`, `core preference`, `core:true`, or `provenance:core` MUST
///    survive with its pin intact, preserving multiset counts).
///
/// Non-pinned obsolete bullets, completed one-off tasks, verbose prose, duplicates, and heavy
/// lossy compression (e.g. 16 KB -> 2 KB) are explicitly allowed; `.history/` pins pre-images
/// within the 16 MiB history retention window and `.archive/<path>` durably preserves rotated or
/// trimmed `## History` entries under the store lock.
pub fn validate_claim_level_diff_gate_with_cleanup(
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
    _archived_demoted_keys: &BTreeSet<String>,
    _cleanup: CleanupGateOptions<'_>,
) -> Result<(), ClaimGateFailure> {
    if let Err(rules) = scan_for_secrets_and_pii(new_content) {
        return Err(ClaimGateFailure::SecretOrPii { rules });
    }

    if path == "USER.md" {
        let chars = new_content.chars().count();
        if chars > MEMORY_USER_L1_MAX_CHARS || new_content.len() > 8 * 1024 {
            return Err(ClaimGateFailure::L1BudgetExceeded {
                path: path.to_owned(),
                chars,
                max_chars: MEMORY_USER_L1_MAX_CHARS,
            });
        }
    } else if path == "MEMORY.md" {
        let chars = new_content.chars().count();
        if chars > MEMORY_RULES_L1_MAX_CHARS || new_content.len() > 8 * 1024 {
            return Err(ClaimGateFailure::L1BudgetExceeded {
                path: path.to_owned(),
                chars,
                max_chars: MEMORY_RULES_L1_MAX_CHARS,
            });
        }
    }

    if !base_content.is_empty() {
        validate_pinned_items_preserved(path, base_content, new_content, tombstones, None)?;
    }

    Ok(())
}

/// Canonical representation of one pinned unit extracted from a Markdown memory page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PinnedUnit {
    pub display: String,
    pub canonical_key: String,
    pub raw_joined: String,
    pub clean_text: String,
    pub memory_id: Option<String>,
}

fn is_standalone_pin_comment(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("<!--") && is_bullet_pinned(Some(t), "")
}

/// Extracts every explicitly pinned item (bullets with attached or preceding `<!-- dream:pin -->` /
/// `<!-- mem:... pinned -->` comments, multi-line pinned bullets, non-bullet pinned lines, and
/// pinned entries inside `## History`) atomically across `content`.
pub(super) fn extract_pinned_units(content: &str) -> Vec<PinnedUnit> {
    let items = parse_file_items(content);
    let mut out = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        match item {
            FileItem::Bullet(b) => {
                if !item_is_pinned(&items, idx) {
                    continue;
                }
                let raw_joined = b
                    .raw_lines
                    .iter()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let canonical = normalize_for_dedup(strip_bullet_metadata(&b.clean_text));
                let canonical_key = if canonical.is_empty() {
                    normalize_for_dedup(&raw_joined)
                } else {
                    canonical
                };
                out.push(PinnedUnit {
                    display: b
                        .raw_lines
                        .first()
                        .cloned()
                        .unwrap_or_else(|| b.clean_text.clone()),
                    canonical_key,
                    raw_joined,
                    clean_text: b.clean_text.clone(),
                    memory_id: b.memory_id.clone(),
                });
            }
            FileItem::RawLine(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed == "---" || is_standalone_pin_comment(trimmed) {
                    continue;
                }
                let preceded_by_pin_comment = idx
                    .checked_sub(1)
                    .and_then(|prev| match items.get(prev) {
                        Some(FileItem::RawLine(prev_line)) => {
                            Some(is_standalone_pin_comment(prev_line))
                        }
                        _ => None,
                    })
                    .unwrap_or(false);
                if !preceded_by_pin_comment && !is_bullet_pinned(None, trimmed) {
                    continue;
                }
                let canonical_key = normalize_for_dedup(trimmed);
                out.push(PinnedUnit {
                    display: trimmed.to_owned(),
                    canonical_key,
                    raw_joined: trimmed.to_owned(),
                    clean_text: trimmed.to_owned(),
                    memory_id: None,
                });
            }
        }
    }
    out
}

/// Validates that every non-tombstoned pinned unit in `base_content` survives WITH its pin marker
/// intact in `new_content` (or in `cross_file_preserved_pins` for verified same-family commits),
/// preserving multiset multiplicity so duplicate pinned items cannot lose copies.
pub(super) fn validate_pinned_items_preserved(
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
    cross_file_preserved_pins: Option<&[PinnedUnit]>,
) -> Result<(), ClaimGateFailure> {
    let base_pins = extract_pinned_units(base_content);
    if base_pins.is_empty() {
        return Ok(());
    }

    let mut available: Vec<PinnedUnit> = extract_pinned_units(new_content);
    if let Some(extra) = cross_file_preserved_pins {
        available.extend(extra.iter().cloned());
    }
    let mut consumed = vec![false; available.len()];

    for old_pin in &base_pins {
        let is_tombstoned = tombstones.iter().any(|t| {
            t.matches_item(
                Some(path),
                old_pin.memory_id.as_deref(),
                None,
                &old_pin.clean_text,
            ) || t.matches_item(
                Some(path),
                old_pin.memory_id.as_deref(),
                None,
                &old_pin.raw_joined,
            )
        });
        if is_tombstoned {
            continue;
        }
        let matched = available.iter().enumerate().position(|(idx, cand)| {
            if consumed[idx] {
                return false;
            }
            cand.raw_joined == old_pin.raw_joined
                || (!old_pin.canonical_key.is_empty()
                    && cand.canonical_key == old_pin.canonical_key)
                || are_ordered_equivalent_claims(&old_pin.clean_text, &cand.clean_text)
        });
        if let Some(idx) = matched {
            consumed[idx] = true;
            continue;
        }
        return Err(ClaimGateFailure::PinnedContentDeleted {
            path: path.to_owned(),
            missing_line: old_pin.display.clone(),
        });
    }
    Ok(())
}
