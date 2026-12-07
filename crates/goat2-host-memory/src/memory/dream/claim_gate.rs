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

/// Validates a proposed topic or L1 file mutation against all Memory v2 safety gates:
/// 1. Secret & PII scan (zero credentials or PII).
/// 2. Byte shrink-gate (>50% drop on >4 KiB file).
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
    if let Err(rules) = scan_for_secrets_and_pii(new_content) {
        return Err(ClaimGateFailure::SecretOrPii { rules });
    }

    if violates_shrink_gate(base_content.len(), new_content.len()) {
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

    // L1 non-deletion gate: every non-empty line from prior USER.md / MEMORY.md (headings,
    // prose paragraphs, numbered lists, and bullets) MUST survive verbatim unless tombstoned.
    if matches!(path, "USER.md" | "MEMORY.md") && !base_content.is_empty() {
        let new_lines: BTreeSet<String> = new_content
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        for old_line in base_content.lines() {
            let trimmed = old_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let is_tombstoned = tombstones
                .iter()
                .any(|t| t.matches_item(Some(path), None, None, trimmed));
            if !is_tombstoned && !new_lines.contains(trimmed) {
                return Err(ClaimGateFailure::L1ContentDeleted {
                    path: path.to_owned(),
                    missing_line: trimmed.to_owned(),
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
            .map(|l| normalize_for_dedup(strip_leading_date_tag(strip_bullet_prefix(l.trim()))))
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
            let is_tombstoned = tombstones
                .iter()
                .any(|t| t.matches_item(Some(path), None, None, &old_claim.text));
            if !is_tombstoned {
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
            .map(|l| normalize_for_dedup(strip_leading_date_tag(strip_bullet_prefix(l.trim()))))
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
                if !norm.is_empty() && new_history_norms.contains(&norm) {
                    continue;
                }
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
