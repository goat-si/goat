use unicode_normalization::UnicodeNormalization;

use super::super::render::{extract_attr, extract_inline_iso_date, is_hangul_syllable};
use super::super::terms::is_generic_common_term;
use super::scope::{EpisodicEntryMeta, parse_episodic_comment_meta};

pub(super) struct SectionLineMatch {
    pub(super) line: u32,
    pub(super) section: Option<String>,
    pub(super) entry_meta: Option<EpisodicEntryMeta>,
    pub(super) is_history: bool,
    pub(super) observed: Option<String>,
    pub(super) superseded: Option<String>,
    pub(super) text: String,
    pub(super) exact_match: bool,
    pub(super) overlap: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineStep {
    Structural,
    SkippedUnverified,
    Content,
}

/// Shared state machine for scanning verified markdown body lines, enforcing `provenance: unverified`
/// block suppression and tracking `## Heading`, `## History`, episodic comment metadata, and
/// explicit `observed:` / `superseded:` date attributes.
pub(super) struct BodyLineState {
    pub(super) current_section: Option<String>,
    pub(super) current_meta: Option<EpisodicEntryMeta>,
    pub(super) in_history: bool,
    pending_observed: Option<String>,
    pending_superseded: Option<String>,
    skip_unverified: bool,
    is_shard: bool,
    track_pending_dates: bool,
}

impl BodyLineState {
    pub(super) fn new(is_shard: bool, track_pending_dates: bool) -> Self {
        Self {
            current_section: None,
            current_meta: None,
            in_history: false,
            pending_observed: None,
            pending_superseded: None,
            skip_unverified: false,
            is_shard,
            track_pending_dates,
        }
    }

    pub(super) fn step(&mut self, line: &str) -> LineStep {
        let structural_ok = !self.is_shard || !line.starts_with(char::is_whitespace);
        let trimmed = line.trim();
        let lower_trimmed = trimmed.to_ascii_lowercase();
        if structural_ok
            && (lower_trimmed.contains("provenance: unverified")
                || lower_trimmed.contains("provenance=unverified"))
        {
            self.skip_unverified = true;
            return LineStep::Structural;
        }
        if self.skip_unverified {
            if trimmed.is_empty()
                || (structural_ok
                    && (trimmed.starts_with("<!-- e:")
                        || trimmed.starts_with("<!-- mem:")
                        || trimmed.starts_with("<!-- fact:")
                        || trimmed.starts_with('#')))
            {
                self.skip_unverified = false;
            } else {
                return LineStep::SkippedUnverified;
            }
        }
        if trimmed.is_empty() || (structural_ok && trimmed == "---") {
            return LineStep::Structural;
        }
        if structural_ok && let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim().to_owned();
            self.in_history = name.eq_ignore_ascii_case("history");
            self.current_section = Some(name);
            self.current_meta = None;
            self.pending_observed = None;
            self.pending_superseded = None;
            return LineStep::Structural;
        }
        if structural_ok && trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
            if let Some(meta) = parse_episodic_comment_meta(trimmed) {
                self.current_meta = Some(meta);
            }
            if self.track_pending_dates {
                if let Some(obs) = extract_attr(trimmed, "observed:") {
                    self.pending_observed = Some(obs);
                }
                if let Some(sup) = extract_attr(trimmed, "superseded:") {
                    self.pending_superseded = Some(sup);
                }
            }
            return LineStep::Structural;
        }
        if structural_ok && trimmed.starts_with('#') {
            return LineStep::Structural;
        }
        LineStep::Content
    }

    pub(super) fn take_observed(&mut self, trimmed: &str) -> Option<String> {
        self.pending_observed
            .take()
            .or_else(|| self.current_meta.as_ref().and_then(|m| m.observed.clone()))
            .or_else(|| extract_inline_iso_date(trimmed))
    }

    pub(super) fn take_superseded(&mut self) -> Option<String> {
        self.pending_superseded.take()
    }
}

/// For semantic hits without lexical overlap, read section and observed/superseded dates at the
/// target or next verified content line.
pub(super) fn enrich_line_at(
    raw: &str,
    body_start_offset: usize,
    target_line: u32,
    is_shard: bool,
) -> Option<SectionLineMatch> {
    let target = target_line.max(1);
    let mut state = BodyLineState::new(is_shard, true);
    let mut fallback_before: Option<SectionLineMatch> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if (line.as_ptr() as usize).saturating_sub(raw.as_ptr() as usize) < body_start_offset {
            continue;
        }
        match state.step(line) {
            LineStep::Structural => continue,
            LineStep::SkippedUnverified => {
                if line_no == target {
                    return None;
                }
                continue;
            }
            LineStep::Content => {}
        }

        let trimmed = line.trim();
        let obs = state.take_observed(trimmed);
        let sup = state.take_superseded();
        let cand = SectionLineMatch {
            line: line_no,
            section: state.current_section.clone(),
            entry_meta: state.current_meta.clone(),
            is_history: state.in_history,
            observed: obs,
            superseded: sup,
            text: trimmed.to_owned(),
            exact_match: false,
            overlap: 0,
        };
        if line_no >= target {
            return Some(cand);
        }
        fallback_before = Some(cand);
    }

    fallback_before
}

pub(super) fn find_matching_section_lines(
    raw: &str,
    body_start_offset: usize,
    substantive_terms: &[String],
    is_shard: bool,
    visible: impl Fn(Option<&str>, Option<&EpisodicEntryMeta>) -> bool,
) -> Vec<SectionLineMatch> {
    let mut state = BodyLineState::new(is_shard, true);
    let mut best_current: Option<SectionLineMatch> = None;
    let mut best_history: Option<SectionLineMatch> = None;

    for (idx, line) in raw.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if (line.as_ptr() as usize).saturating_sub(raw.as_ptr() as usize) < body_start_offset {
            continue;
        }
        if state.step(line) != LineStep::Content {
            continue;
        }

        if !visible(
            state.current_section.as_deref(),
            state.current_meta.as_ref(),
        ) {
            continue;
        }
        let trimmed = line.trim();
        let stats = evaluate_term_matches(trimmed, substantive_terms);
        let obs = state.take_observed(trimmed);
        let sup = state.take_superseded();
        if stats.matched_total == 0 {
            continue;
        }
        let cand = SectionLineMatch {
            line: line_no,
            section: state.current_section.clone(),
            entry_meta: state.current_meta.clone(),
            is_history: state.in_history,
            observed: obs,
            superseded: sup,
            text: trimmed.to_owned(),
            exact_match: stats.matched_specific > 0,
            overlap: stats.matched_specific * 3 + stats.matched_total,
        };
        let slot = if state.in_history {
            &mut best_history
        } else {
            &mut best_current
        };
        if slot.as_ref().is_none_or(|prev| {
            cand.overlap > prev.overlap || (cand.overlap == prev.overlap && cand.line > prev.line)
        }) {
            *slot = Some(cand);
        }
    }

    let mut out = Vec::new();
    if let Some(cur) = best_current {
        out.push(cur);
    }
    if let Some(hist) = best_history {
        out.push(hist);
    }
    out
}

pub(in super::super) struct TermMatchStats {
    pub(in super::super) matched_total: usize,
    pub(in super::super) matched_specific: usize,
    pub(in super::super) matched_high_signal_entity: bool,
}

pub(in super::super) fn evaluate_term_matches(
    text: &str,
    substantive_terms: &[String],
) -> TermMatchStats {
    let text_terms = crate::bot::notes::recall_terms(text);
    let norm_text: String = text.nfc().collect::<String>().to_lowercase();
    let mut matched_total = 0usize;
    let mut matched_specific = 0usize;
    let mut matched_high_signal_entity = false;

    for q in substantive_terms {
        let is_ko = q.chars().any(is_hangul_syllable);
        let q_len = q.chars().count();
        // Exact stem equality (no loose 4-char prefix matching across unrelated words!).
        let exact_token = text_terms.iter().any(|t| t == q);
        let exact_ko_substr = is_ko && q_len >= 2 && norm_text.contains(q.as_str());
        if exact_token || exact_ko_substr {
            matched_total += 1;
            if !is_generic_common_term(q) {
                matched_specific += 1;
                let is_identifier = q.contains('_')
                    || q.contains('-')
                    || q.contains('/')
                    || q.contains('.')
                    || q.contains(':');
                if is_ko || is_identifier {
                    matched_high_signal_entity = true;
                }
            }
        }
    }
    TermMatchStats {
        matched_total,
        matched_specific,
        matched_high_signal_entity,
    }
}
