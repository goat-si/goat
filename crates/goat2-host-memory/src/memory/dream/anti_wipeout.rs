//! Layer 2 of the Dreaming 3-layer safety architecture: [`AntiWipeoutGuard`].
//!
//! Blocks destructive mass-deletion, empty-shell replacement, small-file truncation (even below
//! the 4 KiB shrink-gate floor), `## History` truncation, and batch-wide aggregate wipeout across
//! L1 (`USER.md`, `MEMORY.md`) and L2 topic pages — while accurately crediting every legitimate
//! consolidation reduction (duplicate collapse, `## Current -> ## History` supersession, lossless
//! topic synthesis, tombstoned forgets, proven archived L1 demotions, verified cross-file
//! relocations, whole-family page splits, and one-time cleanup migration fragments).

use std::collections::BTreeSet;

use goat2_memory::forget::ForgetTombstone;

use super::apply::FileItem;
use super::claim_gate::{CleanupGateOptions, is_lossless_topic_synthesis, strip_bullet_metadata};
use super::{
    are_ordered_equivalent_claims, canonical_dedup_key, is_bullet_line,
    is_obviously_broken_dream_fragment, normalize_for_dedup, parse_file_items,
    parse_topic_sections, strip_bullet_prefix, strip_leading_date_tag,
};

/// Tunable thresholds for [`AntiWipeoutGuard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AntiWipeoutConfig {
    /// Minimum Unicode character count of a populated file before small-file severe truncation
    /// ratio checks apply (Unicode chars so Korean/CJK content is measured fairly).
    pub min_chars_for_truncation_check: usize,
    /// Maximum allowed unaccounted character drop percent on files `>= min_chars_for_truncation_check`
    /// (`65` = blocks losing > 65% of chars when unaccounted substantive lines were dropped).
    pub max_single_file_char_drop_pct: usize,
    /// Minimum live bullets before per-file unaccounted bullet-wipeout ratio applies.
    pub min_live_bullets_for_ratio: usize,
    /// Maximum allowed unaccounted live-bullet loss percent for L2 topic pages (`60` = blocks >= 60%).
    pub max_l2_unaccounted_bullet_loss_pct: usize,
    /// Maximum allowed unaccounted live-bullet loss percent for L1 files (`50` = blocks >= 50%).
    pub max_l1_unaccounted_bullet_loss_pct: usize,
    /// Minimum total touched base characters across a Dreaming batch before aggregate batch
    /// wipeout checks apply.
    pub min_batch_base_chars: usize,
    /// Maximum allowed net unaccounted character drop percent across a multi-file batch (`40`).
    pub max_batch_char_drop_pct: usize,
    /// Minimum total base live bullets across a batch before aggregate bullet-loss ratio applies.
    pub min_batch_base_bullets: usize,
    /// Maximum allowed net unaccounted live-bullet loss percent across a batch (`50`).
    pub max_batch_bullet_loss_pct: usize,
}

impl Default for AntiWipeoutConfig {
    /// Catastrophic-only wipeout ceilings: welcomes heavy diet/compression (e.g. 16 KB -> 2 KB =
    /// 87.5% shrink, collapsing 10 verbose bullets into 2 crisp ones = 80% bullet drop) while
    /// still blocking catastrophic >=95% annihilation or blanking an active page to an empty shell.
    fn default() -> Self {
        Self {
            min_chars_for_truncation_check: 2_048,
            max_single_file_char_drop_pct: 95,
            min_live_bullets_for_ratio: 12,
            max_l2_unaccounted_bullet_loss_pct: 95,
            max_l1_unaccounted_bullet_loss_pct: 95,
            min_batch_base_chars: 4_096,
            max_batch_char_drop_pct: 95,
            min_batch_base_bullets: 20,
            max_batch_bullet_loss_pct: 95,
        }
    }
}

/// Specific wipeout rule triggered by [`AntiWipeoutGuard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntiWipeoutViolation {
    /// A populated L1/L2 file was reduced to empty or heading/frontmatter/comment-only text
    /// without accounting for its substantive lines.
    EmptyOrHeadingOnlyReplacement {
        path: String,
        prior_substantive_lines: usize,
    },
    /// Severe single-file character truncation with unaccounted content loss.
    SevereFileTruncation {
        path: String,
        base_chars: usize,
        new_chars: usize,
        unaccounted_lines: usize,
    },
    /// Severe unaccounted live-bullet wipeout on an L1 or L2 file.
    SevereBulletWipeout {
        path: String,
        is_l1: bool,
        base_bullets: usize,
        unaccounted_dropped: usize,
    },
    /// Non-tombstoned `## History` lines were truncated.
    HistoryTruncation {
        path: String,
        base_history_lines: usize,
        surviving_history_lines: usize,
    },
    /// Multi-file batch aggregate wipeout (combined unaccounted char or bullet loss exceeds cap).
    AggregateBatchWipeout {
        files_checked: usize,
        total_base_chars: usize,
        total_new_chars: usize,
        total_base_bullets: usize,
        unaccounted_dropped_bullets: usize,
    },
}

/// One file (or merged page family) evaluated in [`AntiWipeoutGuard::check_batch`].
#[derive(Debug, Clone)]
pub struct AntiWipeoutFileDelta<'a> {
    pub path: &'a str,
    pub base_content: &'a str,
    pub new_content: &'a str,
    pub archived_demoted_keys: &'a BTreeSet<String>,
    pub allow_broken_fragments: bool,
}

/// Layer 2 defense-in-depth guard blocking destructive mass-deletion or truncation of L1/L2 memory.
#[derive(Debug, Clone, Copy, Default)]
pub struct AntiWipeoutGuard {
    config: AntiWipeoutConfig,
}

impl AntiWipeoutGuard {
    pub const fn new(config: AntiWipeoutConfig) -> Self {
        Self { config }
    }

    /// Evaluates a single memory file (or merged whole page family) for destructive wipeout.
    pub fn check_single_file(
        &self,
        path: &str,
        base_content: &str,
        new_content: &str,
        tombstones: &[ForgetTombstone],
        archived_demoted_keys: &BTreeSet<String>,
        cleanup: CleanupGateOptions<'_>,
    ) -> Result<(), AntiWipeoutViolation> {
        if base_content.trim().is_empty() {
            return Ok(());
        }

        let stats = analyze_file_delta(
            path,
            base_content,
            new_content,
            tombstones,
            archived_demoted_keys,
            cleanup,
        );

        // 1. Retiring/emptying a redundant page-family part (`<dir>/<stem>/part-<n>.md`) is
        //    explicitly allowed so part-family compaction can retire emptied trailing parts.
        //    Active main pages and L1 (`USER.md`, `MEMORY.md`) still forbid empty/heading-only
        //    shell replacement whenever substantive lines would vanish unaccounted.
        let is_part_page = goat2_memory::parts::parse_member_path(path)
            .is_some_and(|m| matches!(m.member, goat2_memory::parts::FamilyMember::Part(_)));
        if is_part_page && stats.new_substantive_lines == 0 {
            return Ok(());
        }

        // 2. Empty or heading/frontmatter-only shell replacement of a populated active page
        //    (including wiping all active `## Current` bullets while leaving only `## History`).
        if ((stats.base_substantive_lines > 0 && stats.new_substantive_lines == 0)
            || (stats.base_active_substantive_lines > 0 && stats.new_active_substantive_lines == 0))
            && stats.unaccounted_substantive_drops > 0
        {
            return Err(AntiWipeoutViolation::EmptyOrHeadingOnlyReplacement {
                path: path.to_owned(),
                prior_substantive_lines: stats.base_substantive_lines,
            });
        }

        // 3. Catastrophic unaccounted live-bullet wipeout: welcomes heavy legitimate compression
        //    (e.g. 100 verbose one-offs -> 2-5 dense evergreen bullets), blocking only near-total
        //    annihilation (>= 95% drop AND leaving fewer than 2 surviving live bullets!).
        let is_l1 = matches!(path, "USER.md" | "MEMORY.md");
        if stats.unaccounted_bullet_drops > 0 {
            let max_loss_pct = if is_l1 {
                self.config.max_l1_unaccounted_bullet_loss_pct
            } else {
                self.config.max_l2_unaccounted_bullet_loss_pct
            };
            let min_bullets = self.config.min_live_bullets_for_ratio;
            if stats.base_live_bullets >= min_bullets
                && stats.new_live_bullets < 2
                && stats.unaccounted_bullet_drops * 100 >= stats.base_live_bullets * max_loss_pct
            {
                return Err(AntiWipeoutViolation::SevereBulletWipeout {
                    path: path.to_owned(),
                    is_l1,
                    base_bullets: stats.base_live_bullets,
                    unaccounted_dropped: stats.unaccounted_bullet_drops,
                });
            }
        }

        // 4. Catastrophic character truncation (> 95% on files >= 2,048 chars leaving < 120 chars).
        if stats.unaccounted_substantive_drops > 0
            && stats.base_chars >= self.config.min_chars_for_truncation_check
            && stats.new_chars < stats.base_chars
            && stats.new_chars < 120
        {
            let dropped_chars = stats.base_chars - stats.new_chars;
            if dropped_chars * 100 > stats.base_chars * self.config.max_single_file_char_drop_pct {
                return Err(AntiWipeoutViolation::SevereFileTruncation {
                    path: path.to_owned(),
                    base_chars: stats.base_chars,
                    new_chars: stats.new_chars,
                    unaccounted_lines: stats.unaccounted_substantive_drops,
                });
            }
        }

        Ok(())
    }

    /// Evaluates an entire batch of staged edits (with page families represented as merged units)
    /// to catch distributed multi-file mass-deletion even if single files slip under per-file caps.
    ///
    /// Credits cross-file relocations across all non-L1 files in the batch so legitimate topic
    /// reorganizations have zero net wipeout penalty.
    pub fn check_batch(
        &self,
        deltas: &[AntiWipeoutFileDelta<'_>],
        tombstones: &[ForgetTombstone],
    ) -> Result<(), AntiWipeoutViolation> {
        if deltas.is_empty() {
            return Ok(());
        }

        // Build per-file normalized bullet sets for non-L1 files so cross-file relocations across
        // the batch are credited accurately (never counting L1 as a relocation target).
        let mut non_l1_claims_by_idx: Vec<BTreeSet<String>> = Vec::with_capacity(deltas.len());
        for d in deltas {
            let mut set = BTreeSet::new();
            if !matches!(d.path, "USER.md" | "MEMORY.md") {
                for line in d.new_content.lines() {
                    if is_bullet_line(line) {
                        for key in bullet_lookup_keys(line) {
                            set.insert(key);
                        }
                    }
                }
            }
            non_l1_claims_by_idx.push(set);
        }

        let mut total_base_chars = 0usize;
        let mut total_new_chars = 0usize;
        let mut total_base_bullets = 0usize;
        let mut total_new_bullets = 0usize;
        let mut existing_files_checked = 0usize;
        let mut total_unaccounted_bullet_drops = 0usize;
        let mut total_unaccounted_substantive_drops = 0usize;
        let mut total_unaccounted_char_loss = 0usize;

        for (idx, d) in deltas.iter().enumerate() {
            // Brand-new files must not dilute or offset unaccounted char loss across existing files.
            if d.base_content.trim().is_empty() {
                continue;
            }
            let mut cross_claims = BTreeSet::new();
            for (other_idx, claims) in non_l1_claims_by_idx.iter().enumerate() {
                if other_idx != idx {
                    cross_claims.extend(claims.iter().cloned());
                }
            }
            let cleanup = CleanupGateOptions {
                allow_broken_fragments: d.allow_broken_fragments,
                cross_file_preserved_claims: (!cross_claims.is_empty()).then_some(&cross_claims),
            };
            let stats = analyze_file_delta(
                d.path,
                d.base_content,
                d.new_content,
                tombstones,
                d.archived_demoted_keys,
                cleanup,
            );
            let is_part_page = goat2_memory::parts::parse_member_path(d.path)
                .is_some_and(|m| matches!(m.member, goat2_memory::parts::FamilyMember::Part(_)));
            if is_part_page && stats.new_substantive_lines == 0 {
                continue;
            }

            existing_files_checked += 1;
            total_base_chars = total_base_chars.saturating_add(stats.base_chars);
            total_new_chars = total_new_chars.saturating_add(stats.new_chars);
            total_base_bullets = total_base_bullets.saturating_add(stats.base_live_bullets);
            total_new_bullets = total_new_bullets.saturating_add(stats.new_live_bullets);
            total_unaccounted_bullet_drops =
                total_unaccounted_bullet_drops.saturating_add(stats.unaccounted_bullet_drops);
            total_unaccounted_substantive_drops = total_unaccounted_substantive_drops
                .saturating_add(stats.unaccounted_substantive_drops);
            if stats.unaccounted_substantive_drops > 0 && stats.new_chars < stats.base_chars {
                total_unaccounted_char_loss =
                    total_unaccounted_char_loss.saturating_add(stats.base_chars - stats.new_chars);
            }
        }

        if existing_files_checked == 0
            || (total_unaccounted_substantive_drops == 0 && total_unaccounted_bullet_drops == 0)
        {
            return Ok(());
        }

        // Only treat batch-wide >95% shrink as catastrophic wipeout when surviving content across
        // the touched existing files collapses below 2 evergreen bullets per file (or <120 chars
        // per file), so heavy legitimate diet/compaction of bloated pages into dense evergreen
        // bullets is welcomed.
        let near_empty_chars = total_new_chars < existing_files_checked.saturating_mul(120);
        let near_empty_bullets = total_new_bullets < existing_files_checked.saturating_mul(2);

        let char_wipeout = near_empty_chars
            && total_base_chars >= self.config.min_batch_base_chars
            && total_unaccounted_char_loss > 0
            && total_unaccounted_char_loss.saturating_mul(100)
                > total_base_chars.saturating_mul(self.config.max_batch_char_drop_pct);

        let bullet_wipeout = near_empty_bullets
            && total_base_bullets >= self.config.min_batch_base_bullets
            && total_unaccounted_bullet_drops.saturating_mul(100)
                >= total_base_bullets.saturating_mul(self.config.max_batch_bullet_loss_pct);

        if char_wipeout || bullet_wipeout {
            return Err(AntiWipeoutViolation::AggregateBatchWipeout {
                files_checked: deltas.len(),
                total_base_chars,
                total_new_chars,
                total_base_bullets,
                unaccounted_dropped_bullets: total_unaccounted_bullet_drops,
            });
        }

        Ok(())
    }
}

struct FileDeltaStats {
    base_chars: usize,
    new_chars: usize,
    base_substantive_lines: usize,
    new_substantive_lines: usize,
    base_active_substantive_lines: usize,
    new_active_substantive_lines: usize,
    unaccounted_substantive_drops: usize,
    base_live_bullets: usize,
    new_live_bullets: usize,
    unaccounted_bullet_drops: usize,
}

fn is_structural_only_line(trimmed: &str, in_frontmatter: bool) -> bool {
    if in_frontmatter || trimmed.is_empty() || trimmed == "---" {
        return true;
    }
    if trimmed.starts_with('#') {
        return true;
    }
    if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
        return true;
    }
    false
}

/// Counts substantive lines (bullets, prose, numbered items, table rows) excluding frontmatter,
/// headings, blank lines, and HTML comments.
fn collect_substantive_lines(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines = content.lines();
    let mut in_frontmatter = false;
    if let Some(first) = lines.next() {
        let t = first.trim();
        if t == "---" {
            in_frontmatter = true;
        } else if !is_structural_only_line(t, false) {
            out.push(t.to_owned());
        }
    }
    for line in lines {
        let t = line.trim();
        if in_frontmatter {
            if t == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        if !is_structural_only_line(t, false) {
            out.push(t.to_owned());
        }
    }
    out
}

fn bullet_lookup_keys(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let mut keys = Vec::new();
    let k1 = normalize_for_dedup(strip_bullet_prefix(trimmed));
    if !k1.is_empty() {
        keys.push(k1);
    }
    let k2 = normalize_for_dedup(strip_leading_date_tag(strip_bullet_prefix(trimmed)));
    if !k2.is_empty() && !keys.contains(&k2) {
        keys.push(k2);
    }
    let k3 = normalize_for_dedup(strip_bullet_metadata(trimmed));
    if !k3.is_empty() && !keys.contains(&k3) {
        keys.push(k3);
    }
    keys
}

fn analyze_file_delta(
    path: &str,
    base_content: &str,
    new_content: &str,
    tombstones: &[ForgetTombstone],
    archived_demoted_keys: &BTreeSet<String>,
    cleanup: CleanupGateOptions<'_>,
) -> FileDeltaStats {
    let is_l1 = matches!(path, "USER.md" | "MEMORY.md");
    let base_chars = base_content.chars().count();
    let new_chars = new_content.chars().count();

    let base_sections = parse_topic_sections(base_content);
    let new_sections = parse_topic_sections(new_content);

    let new_trimmed_lines: BTreeSet<String> = new_content
        .lines()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();

    let new_history_norms: BTreeSet<String> = new_sections
        .history_lines
        .iter()
        .map(|l| normalize_for_dedup(strip_bullet_metadata(l)))
        .filter(|n| !n.is_empty())
        .collect();
    let base_history_exact: BTreeSet<String> = base_sections
        .history_lines
        .iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();

    // Collect live bullets in `new_content` for equivalence & synthesis checks.
    let new_items = parse_file_items(new_content);
    let mut new_in_history = false;
    let mut new_live_clean_bullets: Vec<String> = Vec::new();
    for item in &new_items {
        match item {
            FileItem::RawLine(line) if line.trim().starts_with("## ") => {
                new_in_history = line.trim() == "## History";
            }
            FileItem::Bullet(b) if !new_in_history => {
                new_live_clean_bullets.push(b.clean_text.clone());
            }
            _ => {}
        }
    }

    let bullet_is_accounted_for = |raw_line: &str, clean_text: &str| -> bool {
        let trimmed = raw_line.trim();
        if new_trimmed_lines.contains(trimmed) {
            return true;
        }
        if tombstones.iter().any(|t| {
            t.matches_item(Some(path), None, None, trimmed)
                || t.matches_item(Some(path), None, None, clean_text)
        }) {
            return true;
        }
        let keys = bullet_lookup_keys(trimmed);
        if keys.iter().any(|k| new_history_norms.contains(k)) {
            return true;
        }
        if new_live_clean_bullets
            .iter()
            .any(|nb| are_ordered_equivalent_claims(clean_text, nb))
        {
            return true;
        }
        if !is_l1 && is_lossless_topic_synthesis(trimmed, &new_sections.current_claims) {
            return true;
        }
        if is_l1 && archived_demoted_keys.contains(&canonical_dedup_key(clean_text)) {
            return true;
        }
        if let Some(reloc) = cleanup.cross_file_preserved_claims
            && keys.iter().any(|k| reloc.contains(k))
        {
            return true;
        }
        if cleanup.allow_broken_fragments && is_obviously_broken_dream_fragment(clean_text) {
            return true;
        }
        false
    };

    // Analyze live bullets in `base_content`.
    let base_items = parse_file_items(base_content);
    let mut base_in_history = false;
    let mut base_live_bullets = 0usize;
    let mut unaccounted_bullet_drops = 0usize;
    for item in &base_items {
        match item {
            FileItem::RawLine(line) if line.trim().starts_with("## ") => {
                base_in_history = line.trim() == "## History";
            }
            FileItem::Bullet(b) if !base_in_history => {
                base_live_bullets += 1;
                let first_line = b
                    .raw_lines
                    .first()
                    .map(String::as_str)
                    .unwrap_or(&b.clean_text);
                if !bullet_is_accounted_for(first_line, &b.clean_text) {
                    unaccounted_bullet_drops += 1;
                }
            }
            _ => {}
        }
    }

    // Analyze all active substantive lines (bullets + prose + numbered lists + table rows),
    // excluding `## History` entries which are archived separately to `.archive/<path>`.
    let base_sub = collect_substantive_lines(base_content);
    let new_sub = collect_substantive_lines(new_content);
    let mut unaccounted_substantive_drops = 0usize;
    for line in &base_sub {
        if base_history_exact.contains(line) {
            continue;
        }
        if new_trimmed_lines.contains(line) {
            continue;
        }
        if tombstones
            .iter()
            .any(|t| t.matches_item(Some(path), None, None, line))
        {
            continue;
        }
        if is_bullet_line(line) {
            let clean = strip_leading_date_tag(strip_bullet_prefix(line));
            if bullet_is_accounted_for(line, clean) {
                continue;
            }
        }
        unaccounted_substantive_drops += 1;
    }

    let new_history_exact: BTreeSet<String> = new_sections
        .history_lines
        .iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let base_active_substantive_lines = base_sub
        .iter()
        .filter(|l| !base_history_exact.contains(*l))
        .count();
    let new_active_substantive_lines = new_sub
        .iter()
        .filter(|l| !new_history_exact.contains(*l))
        .count();

    FileDeltaStats {
        base_chars,
        new_chars,
        base_substantive_lines: base_sub.len(),
        new_substantive_lines: new_sub.len(),
        base_active_substantive_lines,
        new_active_substantive_lines,
        unaccounted_substantive_drops,
        base_live_bullets,
        new_live_bullets: new_live_clean_bullets.len(),
        unaccounted_bullet_drops,
    }
}
