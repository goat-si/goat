//! The claim-level diff gate.

use super::*;

/// Detailed claim-level diff gate error (Invariant #2 and #3).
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
}

/// Strips leading bullet/date tags, an optional leading supersession marker (`Superseded:`,
/// `Replaced:`, `Archived:`), and an optional trailing supersession/provenance parenthetical
/// (e.g. `(superseded 2026-12-12, thread:t1)`) so agentic `## History` moves with provenance
/// metadata still satisfy exact claim preservation without weakening silent-drop detection.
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
    if let Some(open) = body.rfind(" (")
        && body.ends_with(')')
    {
        let note = body[open + 2..body.len() - 1].trim();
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
            return body[..open].trim();
        }
    }
    body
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

/// Full claim-level diff gate with optional one-time legacy cleanup migration options.
pub fn validate_claim_level_diff_gate_with_cleanup(
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
    archived_demoted_keys: &BTreeSet<String>,
    cleanup: CleanupGateOptions<'_>,
) -> Result<(), ClaimGateFailure> {
    if let Err(rules) = scan_for_secrets_and_pii(new_content) {
        return Err(ClaimGateFailure::SecretOrPii { rules });
    }

    let is_l1 = matches!(path, "USER.md" | "MEMORY.md");
    let allow_archived_l1_shrink = is_l1 && !archived_demoted_keys.is_empty();
    if !allow_archived_l1_shrink && violates_shrink_gate(base_content.len(), new_content.len()) {
        return Err(ClaimGateFailure::ShrinkGate {
            old_bytes: base_content.len(),
            new_bytes: new_content.len(),
        });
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

    // L1 non-deletion gate:
    // - All non-bullet lines (headings, prose, numbered lists, standalone comments) and `## History`
    //   lines MUST survive verbatim unless tombstoned.
    // - Pinned bullets MUST survive verbatim (or as an ordered-equivalent pinned bullet).
    // - Non-pinned non-History bullets may be omitted ONLY when:
    //   (a) tombstoned, OR
    //   (b) an ordered-equivalent bullet survives in `new_content` (duplicate collapse), OR
    //   (c) the bullet is explicitly dream-owned AND proven present in `archived_demoted_keys`.
    if is_l1 && !base_content.is_empty() {
        let old_items = parse_file_items(base_content);
        let new_items = parse_file_items(new_content);
        let new_trimmed_lines: BTreeSet<String> = new_content
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();

        // Collect surviving non-History and History bullets in `new_content` with their pin status.
        let mut new_in_history = false;
        let mut new_live_bullets: Vec<(&ParsedBullet, bool)> = Vec::new();
        let mut new_history_bullets: Vec<(&ParsedBullet, bool)> = Vec::new();
        for (idx, item) in new_items.iter().enumerate() {
            if let FileItem::RawLine(line) = item
                && line.trim().starts_with("## ")
            {
                new_in_history = line.trim() == "## History";
            }
            if let FileItem::Bullet(b) = item {
                let pinned = item_is_pinned(&new_items, idx);
                if new_in_history {
                    new_history_bullets.push((b, pinned));
                } else {
                    new_live_bullets.push((b, pinned));
                }
            }
        }

        let bullets_match_raw = |a: &ParsedBullet, b: &ParsedBullet| -> bool {
            let a_lines: Vec<&str> = a
                .raw_lines
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect();
            let b_lines: Vec<&str> = b
                .raw_lines
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect();
            a_lines == b_lines
        };

        let mut old_in_history = false;
        for (idx, item) in old_items.iter().enumerate() {
            if let FileItem::RawLine(line) = item {
                let trimmed = line.trim();
                if trimmed.starts_with("## ") {
                    old_in_history = trimmed == "## History";
                }
                if trimmed.is_empty() {
                    continue;
                }
                let is_tombstoned = tombstones
                    .iter()
                    .any(|t| t.matches_item(Some(path), None, None, trimmed));
                if !is_tombstoned && !new_trimmed_lines.contains(trimmed) {
                    // During one-time legacy cleanup migration, allow dropping a `<!-- dream:l1 ... -->`
                    // comment header ONLY when its immediately following non-pinned bullet is an
                    // obviously broken fragment or was relocated to another staged file.
                    let allowed_cleanup_comment = cleanup.allow_broken_fragments
                        && trimmed.starts_with("<!-- dream:l1")
                        && !trimmed.contains("dream:pin")
                        && matches!(old_items.get(idx + 1), Some(FileItem::Bullet(b))
                        if is_obviously_broken_dream_fragment(&b.clean_text)
                            || cleanup.cross_file_preserved_claims.is_some_and(|set| {
                                set.contains(&normalize_for_dedup(&b.clean_text))
                            }));
                    if !allowed_cleanup_comment {
                        return Err(ClaimGateFailure::L1ContentDeleted {
                            path: path.to_owned(),
                            missing_line: trimmed.to_owned(),
                        });
                    }
                }
            } else if let FileItem::Bullet(old_b) = item {
                let old_pinned = item_is_pinned(&old_items, idx);
                let joined = old_b.raw_lines.join(" ");
                let pool = if old_in_history {
                    &new_history_bullets
                } else {
                    &new_live_bullets
                };
                // Exact survival MUST check pin preservation on the surviving parsed bullet;
                // stripping `<!-- mem:... pinned ... -->` while keeping raw bullet text must fail.
                let exact_survives = pool.iter().any(|(new_b, new_pinned)| {
                    (!old_pinned || *new_pinned) && bullets_match_raw(old_b, new_b)
                });
                if exact_survives {
                    continue;
                }
                let is_tombstoned = tombstones.iter().any(|t| {
                    t.matches_item(
                        Some(path),
                        old_b.memory_id.as_deref(),
                        None,
                        &old_b.clean_text,
                    ) || t.matches_item(Some(path), old_b.memory_id.as_deref(), None, &joined)
                });
                if is_tombstoned {
                    continue;
                }
                if old_in_history {
                    return Err(ClaimGateFailure::HistoryLineDeleted {
                        missing_line: old_b
                            .raw_lines
                            .first()
                            .cloned()
                            .unwrap_or_else(|| old_b.clean_text.clone()),
                    });
                }
                let equiv_survives = new_live_bullets.iter().any(|(new_b, new_pinned)| {
                    (!old_pinned || *new_pinned)
                        && are_ordered_equivalent_claims(&old_b.clean_text, &new_b.clean_text)
                });
                if equiv_survives {
                    continue;
                }
                if cleanup.allow_broken_fragments && !old_pinned {
                    let is_dream_owned = old_b.owned_by_dream
                        || matches!(
                            old_items.get(idx.saturating_sub(1)),
                            Some(FileItem::RawLine(prev))
                                if idx > 0
                                    && prev.trim().starts_with("<!-- dream:l1")
                                    && !prev.contains("dream:pin")
                        );
                    let relocated = cleanup
                        .cross_file_preserved_claims
                        .is_some_and(|set| set.contains(&normalize_for_dedup(&old_b.clean_text)));
                    if (is_dream_owned && is_obviously_broken_dream_fragment(&old_b.clean_text))
                        || relocated
                    {
                        continue;
                    }
                }
                let archived_demotion_proven = !old_pinned
                    && old_b.owned_by_dream
                    && archived_demoted_keys.contains(&canonical_dedup_key(&old_b.clean_text));
                if archived_demotion_proven {
                    continue;
                }
                return Err(ClaimGateFailure::L1ContentDeleted {
                    path: path.to_owned(),
                    missing_line: old_b
                        .raw_lines
                        .first()
                        .cloned()
                        .unwrap_or_else(|| old_b.clean_text.clone()),
                });
            }
        }
    }

    // Topic-page claim-level diff gate (`## Current` and `## History`).
    let base_sections = parse_topic_sections(base_content);
    let new_sections = parse_topic_sections(new_content);

    // 1. Invariant #3: ZERO existing `## History` lines may ever be deleted by dreaming.
    let new_history_lines: BTreeSet<String> = new_sections
        .history_lines
        .iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    for old_hist in &base_sections.history_lines {
        let trimmed = old_hist.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Allow tombstoned lines to be scrubbed, never non-tombstoned history lines.
        let is_tombstoned = tombstones
            .iter()
            .any(|t| t.matches_item(Some(path), None, None, trimmed));
        if !is_tombstoned && !new_history_lines.contains(trimmed) {
            return Err(ClaimGateFailure::HistoryLineDeleted {
                missing_line: trimmed.to_owned(),
            });
        }
    }

    // 2. Zero silent `## Current` drops: every existing `## Current` claim must either remain
    //    in `## Current`, appear in `## History` (superseded), or be tombstoned.
    if !base_sections.current_claims.is_empty() {
        let new_current_norms: BTreeSet<String> = new_sections
            .current_claims
            .iter()
            .map(|c| normalize_for_dedup(&c.text))
            .collect();
        let new_history_joined = new_sections
            .history_lines
            .iter()
            .map(|l| normalize_for_dedup(strip_history_claim_wrappers(l)))
            .collect::<Vec<_>>();

        for old_claim in &base_sections.current_claims {
            let norm = normalize_for_dedup(&old_claim.text);
            if norm.is_empty() {
                continue;
            }
            if new_current_norms.contains(&norm) {
                continue;
            }
            let moved_to_history = new_history_joined
                .iter()
                .any(|h| !h.is_empty() && h == &norm);
            if moved_to_history {
                continue;
            }
            if is_l1 {
                let equiv_in_current = new_sections
                    .current_claims
                    .iter()
                    .any(|c| are_ordered_equivalent_claims(&old_claim.text, &c.text));
                let archived_in_l2 =
                    archived_demoted_keys.contains(&canonical_dedup_key(&old_claim.text));
                if equiv_in_current || archived_in_l2 {
                    continue;
                }
            }
            let is_tombstoned = tombstones
                .iter()
                .any(|t| t.matches_item(Some(path), None, None, &old_claim.text));
            let norm_no_date = normalize_for_dedup(strip_leading_date_tag(&old_claim.text));
            let allowed_cleanup_drop = cleanup.allow_broken_fragments
                && (is_obviously_broken_dream_fragment(&old_claim.text)
                    || cleanup
                        .cross_file_preserved_claims
                        .is_some_and(|set| set.contains(&norm) || set.contains(&norm_no_date)));
            if !is_tombstoned && !allowed_cleanup_drop {
                return Err(ClaimGateFailure::SilentCurrentDrop {
                    missing_claim: old_claim.text.clone(),
                });
            }
        }
    }

    // 3. Topic-page lossless line-survival check: every non-empty line from prior topic page
    //    (headings, prose, numbered lists, sub-headings, extra sections) MUST survive verbatim
    //    unless it was a superseded bullet moved to `## History`, its attached `<!-- fact:... -->`
    //    comment, an `updated:` frontmatter timestamp, or tombstoned.
    if !matches!(path, "USER.md" | "MEMORY.md") && !base_content.is_empty() {
        let new_trimmed_lines: BTreeSet<String> = new_content
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        let new_history_norms: BTreeSet<String> = new_sections
            .history_lines
            .iter()
            .map(|l| normalize_for_dedup(strip_history_claim_wrappers(l)))
            .filter(|n| !n.is_empty())
            .collect();

        let base_lines: Vec<&str> = base_content.lines().collect();
        for (idx, old_line) in base_lines.iter().enumerate() {
            let trimmed = old_line.trim();
            if trimmed.is_empty() || trimmed.starts_with("updated:") {
                continue;
            }
            if new_trimmed_lines.contains(trimmed) {
                continue;
            }
            if tombstones
                .iter()
                .any(|t| t.matches_item(Some(path), None, None, trimmed))
            {
                continue;
            }
            if is_bullet_line(old_line) {
                let norm = normalize_for_dedup(strip_bullet_prefix(trimmed));
                let norm_no_date =
                    normalize_for_dedup(strip_leading_date_tag(strip_bullet_prefix(trimmed)));
                if (!norm.is_empty() && new_history_norms.contains(&norm))
                    || (!norm_no_date.is_empty() && new_history_norms.contains(&norm_no_date))
                {
                    continue;
                }
                if cleanup.allow_broken_fragments {
                    let survives_in_new_current = new_sections.current_claims.iter().any(|c| {
                        let cn = normalize_for_dedup(&c.text);
                        cn == norm || cn == norm_no_date
                    });
                    let relocated = cleanup
                        .cross_file_preserved_claims
                        .is_some_and(|set| set.contains(&norm) || set.contains(&norm_no_date));
                    if survives_in_new_current
                        || relocated
                        || is_obviously_broken_dream_fragment(trimmed)
                    {
                        continue;
                    }
                }
            }
            if cleanup.allow_broken_fragments && is_broken_dash_fact_marker(trimmed) {
                continue;
            }
            if trimmed.starts_with("<!-- fact:")
                && trimmed.ends_with("-->")
                && let Some(next_line) = base_lines.get(idx + 1)
                && is_bullet_line(next_line)
            {
                let next_trimmed = next_line.trim();
                let next_norm = normalize_for_dedup(strip_bullet_prefix(next_trimmed));
                let next_moved_or_tombstoned = (!next_norm.is_empty()
                    && new_history_norms.contains(&next_norm))
                    || tombstones
                        .iter()
                        .any(|t| t.matches_item(Some(path), None, None, next_trimmed));
                if next_moved_or_tombstoned {
                    continue;
                }
            }
            return Err(ClaimGateFailure::TopicContentDeleted {
                path: path.to_owned(),
                missing_line: trimmed.to_owned(),
            });
        }
    }

    Ok(())
}
