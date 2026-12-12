//! Candidate facts: kinds, the deterministic turn extractor and verification against turns.

use super::*;

pub const PATTERN_MIN_SUPPORTING_THREADS: usize = 2;

pub const PATTERN_MIN_CONFIDENCE: f64 = 0.70;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CandidateKind {
    #[default]
    Fact,
    Pattern,
}

/// One candidate durable fact extracted from a ground-truth turn before verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateFact {
    pub fact_id: String,
    pub text: String,
    pub subject: String,
    pub polarity_negative: bool,
    pub scope: MemoryScope,
    pub project_key: Option<String>,
    pub thread_id: String,
    pub source_turn_id: String,
    pub source_seq: u64,
    pub is_correction: bool,
    pub pinned: bool,
    pub evidence_quotes: Vec<String>,
    pub supporting_thread_ids: Vec<String>,
    pub kind: CandidateKind,
    pub confidence_milli: u16,
}

/// Pluggable candidate extractor producing bounded facts from unprocessed turns.
pub trait CandidateExtractor: Send + Sync {
    fn extract(
        &self,
        thread: &DreamThreadInput,
        turns: &[&DreamTurn],
        max_facts: usize,
    ) -> Vec<CandidateFact>;
}

/// Deterministic, zero-LLM rule-based extractor supporting English and CJK turns.
#[derive(Debug, Default, Clone)]
pub struct DeterministicTurnExtractor;

impl CandidateExtractor for DeterministicTurnExtractor {
    fn extract(
        &self,
        thread: &DreamThreadInput,
        turns: &[&DreamTurn],
        max_facts: usize,
    ) -> Vec<CandidateFact> {
        if max_facts == 0 || thread.source_kind != TurnOriginKind::HumanDirect {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut seen_norm = BTreeSet::new();

        for turn in turns {
            if turn.role != DreamTurnRole::User {
                continue;
            }
            let stripped = strip_orchestration_boilerplate(&turn.text);
            if is_mostly_boilerplate(&turn.text, &stripped) {
                continue;
            }
            for raw_sentence in split_sentences(&stripped) {
                if out.len() >= max_facts {
                    return out;
                }
                let trimmed = raw_sentence.trim();
                if trimmed.is_empty()
                    || is_question(trimmed)
                    || is_ephemeral_chatter(trimmed)
                    || is_low_signal_markdown_fragment(trimmed)
                    || is_ephemeral_session_imperative(trimmed)
                    || !has_durable_signal(trimmed)
                {
                    continue;
                }
                if scan_for_secrets(trimmed).is_err() {
                    continue;
                }
                let neutralized = neutralize_memory_tags(trimmed);
                let clipped = clip_chars(&neutralized, MAX_CANDIDATE_CHARS);
                if extract_grounding_units(&clipped.nfc().collect::<String>().to_lowercase()).len()
                    < 2
                {
                    continue;
                }
                let norm = normalize_for_dedup(&clipped);
                if norm.is_empty() || !seen_norm.insert(norm) {
                    continue;
                }
                let subject = extract_subject(&clipped);
                let polarity_negative = detect_negative_polarity(&clipped);
                let is_correction = detect_correction(&clipped);
                let pinned = detect_pinned(&clipped);
                let fact_id = compute_fact_id(
                    thread.scope,
                    thread.project_key.as_deref(),
                    &thread.thread_id,
                    &subject,
                    polarity_negative,
                    &clipped,
                );
                out.push(CandidateFact {
                    evidence_quotes: Vec::new(),
                    supporting_thread_ids: Vec::new(),
                    kind: CandidateKind::Fact,
                    confidence_milli: 0,
                    fact_id,
                    text: clipped,
                    subject,
                    polarity_negative,
                    scope: thread.scope,
                    project_key: thread.project_key.clone(),
                    thread_id: thread.thread_id.clone(),
                    source_turn_id: turn.turn_id.clone(),
                    source_seq: turn.seq,
                    is_correction,
                    pinned,
                });
            }
        }
        out
    }
}

/// Detailed reason a candidate fact failed ground-truth verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerificationFailure {
    EmptyFact,
    MissingSourceTurn,
    UntrustedTurnRole,
    ContainsSecret { rules: Vec<String> },
    UngroundedNumericLiteral { literal: String },
    UngroundedPathOrIdentifier { token: String },
    UngroundedUrl { url: String },
    UnverifiedEvidenceQuote { quote: String },
    UngroundedInEvidence { token: String },
    InsufficientPatternSupport,
    InsufficientGrounding { matched: usize, total: usize },
    PolarityMismatch,
}

pub(super) fn verify_pattern_support(
    candidate: &CandidateFact,
    threads: &[DreamThreadInput],
    min_grounding_ratio: f64,
) -> Result<(), VerificationFailure> {
    if candidate.kind != CandidateKind::Pattern {
        return Ok(());
    }
    let ids: BTreeSet<_> = candidate.supporting_thread_ids.iter().collect();
    if ids.len() < PATTERN_MIN_SUPPORTING_THREADS
        || f64::from(candidate.confidence_milli) / 1000.0 < PATTERN_MIN_CONFIDENCE
    {
        return Err(VerificationFailure::InsufficientPatternSupport);
    }
    for id in ids {
        let supported = threads
            .iter()
            .filter(|thread| {
                &thread.thread_id == id && thread.source_kind == TurnOriginKind::HumanDirect
            })
            .any(|thread| {
                thread
                    .turns
                    .iter()
                    .filter(|turn| turn.role == DreamTurnRole::User)
                    .any(|turn| {
                        let text = strip_orchestration_boilerplate(&turn.text);
                        if is_mostly_boilerplate(&turn.text, &text) {
                            return false;
                        }
                        let mut clean = turn.clone();
                        clean.text = text;
                        let mut probe = candidate.clone();
                        probe.source_seq = clean.seq;
                        probe.source_turn_id = clean.turn_id.clone();
                        probe.evidence_quotes.clear();
                        verify_candidate_against_turns(&probe, &[&clean], min_grounding_ratio)
                            .is_ok()
                    })
            });
        if !supported {
            return Err(VerificationFailure::InsufficientPatternSupport);
        }
    }
    Ok(())
}

/// Strictly verifies a candidate fact against the ground-truth unprocessed turns.
///
/// A candidate passes only when:
/// 1. Its text is non-empty and contains no secret patterns.
/// 2. Its cited `(source_seq, source_turn_id)` exists in `ground_truth_turns` and is a `User` turn.
/// 3. Every numeric literal and path/file identifier in the candidate appears in the cited turn.
/// 4. Substantive token grounding meets or exceeds `min_grounding_ratio`.
/// 5. Polarity/negation agrees with the best-matching sentence in the cited turn.
pub fn verify_candidate_against_turns(
    candidate: &CandidateFact,
    ground_truth_turns: &[&DreamTurn],
    min_grounding_ratio: f64,
) -> Result<(), VerificationFailure> {
    let trimmed = candidate.text.trim();
    if trimmed.is_empty() {
        return Err(VerificationFailure::EmptyFact);
    }

    if let Err(rules) = scan_for_secrets(trimmed) {
        return Err(VerificationFailure::ContainsSecret { rules });
    }

    let Some(source_turn) = ground_truth_turns
        .iter()
        .copied()
        .find(|t| t.seq == candidate.source_seq && t.turn_id == candidate.source_turn_id)
    else {
        return Err(VerificationFailure::MissingSourceTurn);
    };

    if source_turn.role != DreamTurnRole::User {
        return Err(VerificationFailure::UntrustedTurnRole);
    }

    let cand_neutral = neutralize_memory_tags(trimmed);
    let src_neutral = neutralize_memory_tags(&source_turn.text);
    let cand_lower: String = cand_neutral.nfc().collect::<String>().to_lowercase();
    let src_lower: String = src_neutral.nfc().collect::<String>().to_lowercase();

    let source_urls = extract_url_tokens(&src_lower);
    for url in extract_url_tokens(&cand_lower) {
        if !source_urls.contains(&url) {
            return Err(VerificationFailure::UngroundedUrl { url });
        }
    }

    if !candidate.evidence_quotes.is_empty() {
        let normalize = |s: &str| {
            s.nfc()
                .collect::<String>()
                .to_lowercase()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        for quote in &candidate.evidence_quotes {
            let normalized = normalize(quote);
            if normalized.is_empty()
                || !ground_truth_turns.iter().any(|turn| {
                    turn.role == DreamTurnRole::User && normalize(&turn.text).contains(&normalized)
                })
            {
                return Err(VerificationFailure::UnverifiedEvidenceQuote {
                    quote: quote.clone(),
                });
            }
        }
        let evidence = normalize(&candidate.evidence_quotes.join(" "));
        let numbers = extract_numeric_literals(&evidence);
        for token in extract_numeric_literals(&cand_lower) {
            if !numbers.contains(&token) {
                return Err(VerificationFailure::UngroundedInEvidence { token });
            }
        }
        for token in extract_path_or_file_tokens(&cand_lower)
            .into_iter()
            .chain(extract_url_tokens(&cand_lower))
        {
            if !evidence.contains(&token) {
                return Err(VerificationFailure::UngroundedInEvidence { token });
            }
        }
    }

    // 1. Strict numeric literal grounding: zero invented numbers allowed.
    let src_numbers = extract_numeric_literals(&src_lower);
    for num in extract_numeric_literals(&cand_lower) {
        if !src_numbers.contains(&num) {
            return Err(VerificationFailure::UngroundedNumericLiteral { literal: num });
        }
    }

    // 2. Strict path and dotted file/code identifier grounding.
    for path_tok in extract_path_or_file_tokens(&cand_lower) {
        if !src_lower.contains(&path_tok) {
            return Err(VerificationFailure::UngroundedPathOrIdentifier { token: path_tok });
        }
    }

    // 3. Substantive token grounding (English + Hangul stems + Han/Kana bigrams).
    let cand_units = extract_grounding_units(&cand_lower);
    if cand_units.is_empty() {
        return Err(VerificationFailure::EmptyFact);
    }
    let src_token_set: BTreeSet<String> = extract_grounding_units(&src_lower).into_iter().collect();

    let mut matched = 0usize;
    for unit in &cand_units {
        if src_token_set.contains(unit) || src_lower.contains(unit.as_str()) {
            matched += 1;
        }
    }
    let total = cand_units.len();
    let ratio = (matched as f64) / (total as f64);
    let threshold = min_grounding_ratio.clamp(0.0, 1.0);
    if ratio + f64::EPSILON < threshold {
        return Err(VerificationFailure::InsufficientGrounding { matched, total });
    }

    // 4. Polarity agreement with the best-matching sentence in the ground-truth turn.
    let best_sentence = find_best_matching_sentence(&src_neutral, &cand_units);
    let src_polarity = detect_negative_polarity(best_sentence);
    let cand_text_polarity = detect_negative_polarity(&cand_neutral);
    if candidate.polarity_negative != src_polarity || cand_text_polarity != src_polarity {
        return Err(VerificationFailure::PolarityMismatch);
    }

    Ok(())
}
