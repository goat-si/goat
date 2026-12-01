//! Hybrid memory search: exact scan FIRST + FTS5 trigram BM25 candidates,
//! Hangul particle-aware query builder, scope/recency ranking, and `incomplete` reporting.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use goat2_contracts::limits::{MEMORY_SEARCH_DEFAULT_LIMIT, MEMORY_SEARCH_MAX_LIMIT};
use goat2_contracts::{
    MemoryFileKind, MemoryIncompleteReason, MemoryIndexState, MemoryMatchKind, MemoryScope,
    MemorySearchHit, MemorySearchResult,
};
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;

use crate::index::MemoryIndex;
use crate::{MemoryError, SearchRequest};

/// One searchable document loaded from the memory store.
#[derive(Debug, Clone)]
pub struct SearchableDoc {
    pub path: String,
    pub kind: MemoryFileKind,
    pub revision: String,
    pub updated_at: String,
    pub content: String,
}

/// Extracted query terms with Hangul particle-stripped stems and FTS5 trigram expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryTerms {
    pub raw_trimmed: String,
    pub raw_lower: String,
    pub tokens: Vec<String>,
    pub stemmed_tokens: Vec<String>,
    pub fts_expr: Option<String>,
}

/// Grammatical requirement on the syllable immediately preceding a Korean particle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchimRule {
    Any,
    /// Must have a final consonant (받침).
    WithBatchim,
    /// Must have NO final consonant (받침 없음).
    WithoutBatchim,
    /// Must have a final consonant OTHER than ㄹ (for 으로/으로서/으로써/으로부터/으로는/으로도).
    NonRieulBatchim,
    /// Must have NO final consonant OR ㄹ final consonant (for 로/로서/로써/로부터/로는/로도).
    NoBatchimOrRieul,
}

/// Ordered Korean particles (longest first so compound particles strip cleanly before shorter ones).
const KOREAN_PARTICLES: &[(&str, BatchimRule)] = &[
    // 4-char particles
    ("에서부터", BatchimRule::Any),
    ("에서까지", BatchimRule::Any),
    ("으로부터", BatchimRule::NonRieulBatchim),
    ("이야말로", BatchimRule::WithBatchim),
    // 3-char particles
    ("로부터", BatchimRule::NoBatchimOrRieul),
    ("으로서", BatchimRule::NonRieulBatchim),
    ("으로써", BatchimRule::NonRieulBatchim),
    ("으로는", BatchimRule::NonRieulBatchim),
    ("으로도", BatchimRule::NonRieulBatchim),
    ("께서는", BatchimRule::Any),
    ("께서도", BatchimRule::Any),
    ("에서는", BatchimRule::Any),
    ("에서도", BatchimRule::Any),
    ("에서의", BatchimRule::Any),
    ("에게서", BatchimRule::Any),
    ("에게는", BatchimRule::Any),
    ("에게도", BatchimRule::Any),
    ("한테서", BatchimRule::Any),
    ("한테는", BatchimRule::Any),
    ("한테도", BatchimRule::Any),
    ("부터는", BatchimRule::Any),
    ("부터도", BatchimRule::Any),
    ("까지는", BatchimRule::Any),
    ("까지도", BatchimRule::Any),
    ("처럼은", BatchimRule::Any),
    ("처럼도", BatchimRule::Any),
    ("보다는", BatchimRule::Any),
    ("보다도", BatchimRule::Any),
    ("이라는", BatchimRule::WithBatchim),
    ("이라도", BatchimRule::WithBatchim),
    ("이나마", BatchimRule::WithBatchim),
    ("야말로", BatchimRule::WithoutBatchim),
    // 2-char particles
    ("께서", BatchimRule::Any),
    ("에서", BatchimRule::Any),
    ("에게", BatchimRule::Any),
    ("한테", BatchimRule::Any),
    ("부터", BatchimRule::Any),
    ("까지", BatchimRule::Any),
    ("처럼", BatchimRule::Any),
    ("보다", BatchimRule::Any),
    ("하고", BatchimRule::Any),
    ("마저", BatchimRule::Any),
    ("조차", BatchimRule::Any),
    ("밖에", BatchimRule::Any),
    ("대로", BatchimRule::Any),
    ("만큼", BatchimRule::Any),
    ("에는", BatchimRule::Any),
    ("에도", BatchimRule::Any),
    ("에만", BatchimRule::Any),
    ("만은", BatchimRule::Any),
    ("만도", BatchimRule::Any),
    ("으로", BatchimRule::NonRieulBatchim),
    ("로서", BatchimRule::NoBatchimOrRieul),
    ("로써", BatchimRule::NoBatchimOrRieul),
    ("로는", BatchimRule::NoBatchimOrRieul),
    ("로도", BatchimRule::NoBatchimOrRieul),
    ("이랑", BatchimRule::WithBatchim),
    ("이나", BatchimRule::WithBatchim),
    ("이며", BatchimRule::WithBatchim),
    ("이고", BatchimRule::WithBatchim),
    ("이다", BatchimRule::WithBatchim),
    ("과는", BatchimRule::WithBatchim),
    ("과도", BatchimRule::WithBatchim),
    ("라는", BatchimRule::WithoutBatchim),
    ("라도", BatchimRule::WithoutBatchim),
    ("나마", BatchimRule::WithoutBatchim),
    ("와는", BatchimRule::WithoutBatchim),
    ("와도", BatchimRule::WithoutBatchim),
    // 1-char particles
    ("은", BatchimRule::WithBatchim),
    ("이", BatchimRule::WithBatchim),
    ("을", BatchimRule::WithBatchim),
    ("과", BatchimRule::WithBatchim),
    ("아", BatchimRule::WithBatchim),
    ("는", BatchimRule::WithoutBatchim),
    ("가", BatchimRule::WithoutBatchim),
    ("를", BatchimRule::WithoutBatchim),
    ("와", BatchimRule::WithoutBatchim),
    ("야", BatchimRule::WithoutBatchim),
    ("랑", BatchimRule::WithoutBatchim),
    ("로", BatchimRule::NoBatchimOrRieul),
    ("께", BatchimRule::Any),
    ("도", BatchimRule::Any),
    ("만", BatchimRule::Any),
    ("의", BatchimRule::Any),
    ("에", BatchimRule::Any),
];

const KOREAN_HONORIFICS: &[char] = &['님', '씨'];

#[inline]
fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

/// Returns the Hangul jongseong (final consonant) index: 0 = no 받침, 8 = ㄹ, 1..=27 = 받침 present.
#[inline]
fn hangul_jongseong(c: char) -> Option<u32> {
    if is_hangul_syllable(c) {
        Some((c as u32 - 0xAC00) % 28)
    } else {
        None
    }
}

fn matches_batchim_rule(prev: char, rule: BatchimRule) -> bool {
    let Some(jong) = hangul_jongseong(prev) else {
        return false;
    };
    match rule {
        BatchimRule::Any => true,
        BatchimRule::WithBatchim => jong != 0,
        BatchimRule::WithoutBatchim => jong == 0,
        BatchimRule::NonRieulBatchim => jong != 0 && jong != 8,
        BatchimRule::NoBatchimOrRieul => jong == 0 || jong == 8,
    }
}

fn is_all_hangul(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_hangul_syllable)
}

/// Strips Korean honorifics (`님`, `씨`) and/or grammatical particles respecting 받침 rules
/// (including the ㄹ exception for `로`/`으로`), requiring a Hangul stem of at least 2 syllables.
pub fn strip_hangul_suffix(token: &str) -> String {
    let nfc: String = token.nfc().collect();
    if !is_all_hangul(&nfc) {
        return nfc;
    }

    // Step 1: Try stripping a grammatical particle while keeping stem >= 2 Hangul syllables.
    let mut stem = nfc.as_str();
    for &(particle, rule) in KOREAN_PARTICLES {
        if let Some(prefix) = stem.strip_suffix(particle)
            && prefix.chars().count() >= 2
            && let Some(last_char) = prefix.chars().last()
        {
            if matches_batchim_rule(last_char, rule) {
                stem = prefix;
                break;
            }
            // If an allomorph beginning with `으` or `이` (e.g. `으로`, `이랑`) matched on
            // suffix but failed its 받침 rule (such as `ㄹ` before `으로`), stop rather than
            // falling through to strip the shorter vowel-initial tail (`로`, `랑`) off `으`/`이`.
            if matches!(
                rule,
                BatchimRule::NonRieulBatchim | BatchimRule::WithBatchim
            ) && (particle.starts_with('으') || particle.starts_with('이'))
            {
                break;
            }
        }
    }

    // Step 2: If stem ends with an honorific (`님` or `씨`) AND removing it still leaves >= 2
    // Hangul syllables, strip the honorific as well.
    if let Some(last_char) = stem.chars().last()
        && KOREAN_HONORIFICS.contains(&last_char)
    {
        let prefix_len = stem.len() - last_char.len_utf8();
        let prefix = &stem[..prefix_len];
        if prefix.chars().count() >= 2 {
            stem = prefix;
        }
    }

    stem.to_owned()
}

fn is_word_char(c: char) -> bool {
    c == '_'
        || matches!(
            get_general_category(c),
            Gc::UppercaseLetter
                | Gc::LowercaseLetter
                | Gc::TitlecaseLetter
                | Gc::ModifierLetter
                | Gc::OtherLetter
                | Gc::DecimalNumber
                | Gc::LetterNumber
                | Gc::OtherNumber
        )
}

/// Extracts tokens, applies Hangul particle stripping, and builds the FTS5 trigram expression.
pub fn build_query_terms(query: &str) -> QueryTerms {
    let raw_trimmed = query.trim().nfc().collect::<String>();
    let raw_lower = raw_trimmed.to_lowercase();

    let mut tokens = Vec::new();
    let mut cur = String::new();
    for c in raw_lower.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut stemmed_tokens = Vec::with_capacity(tokens.len());
    let mut seen = BTreeSet::new();
    for tok in &tokens {
        let stripped = strip_hangul_suffix(tok);
        if seen.insert(stripped.clone()) {
            stemmed_tokens.push(stripped);
        }
    }

    // Build FTS5 trigram query using tokens of length >= 3 Unicode chars (FTS5 trigram minimum).
    let trigram_terms: Vec<String> = stemmed_tokens
        .iter()
        .filter(|t| t.chars().count() >= 3)
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();

    let fts_expr = if !trigram_terms.is_empty() {
        let joined = trigram_terms.join(" AND ");
        if raw_lower.chars().count() >= 3 && trigram_terms.len() > 1 {
            let exact_phrase = format!("\"{}\"", raw_lower.replace('"', "\"\""));
            Some(format!("({exact_phrase}) OR ({joined})"))
        } else {
            Some(joined)
        }
    } else if raw_lower.chars().count() >= 3 {
        Some(format!("\"{}\"", raw_lower.replace('"', "\"\"")))
    } else {
        None
    };

    QueryTerms {
        raw_trimmed,
        raw_lower,
        tokens,
        stemmed_tokens,
        fts_expr,
    }
}

/// Executes hybrid search: exact scan FIRST, then FTS5 trigram BM25 candidates,
/// with scope filtering/boosting, recency boost, and deterministic budget/incomplete flags.
pub fn run_hybrid_search(
    req: &SearchRequest,
    docs: &[SearchableDoc],
    index: &mut MemoryIndex,
    default_time_budget_ms: u64,
    default_byte_budget: u64,
) -> Result<MemorySearchResult, MemoryError> {
    let limit = req
        .limit
        .unwrap_or(MEMORY_SEARCH_DEFAULT_LIMIT)
        .clamp(1, MEMORY_SEARCH_MAX_LIMIT);

    let terms = build_query_terms(&req.query);
    if terms.raw_trimmed.is_empty() {
        return Ok(MemorySearchResult {
            query: req.query.clone(),
            hits: Vec::new(),
            incomplete: false,
            incomplete_reasons: Vec::new(),
            scanned_files: 0,
        });
    }

    let time_budget = Duration::from_millis(req.time_budget_ms.unwrap_or(default_time_budget_ms));
    let byte_budget = req.byte_budget.unwrap_or(default_byte_budget);
    let started = Instant::now();
    let now = Utc::now();

    let mut reasons: Vec<MemoryIncompleteReason> = Vec::new();
    let mut add_reason = |r: MemoryIncompleteReason| {
        if !reasons.contains(&r) {
            reasons.push(r);
        }
    };

    // Filter eligible documents by scope/project/thread if requested.
    let eligible: Vec<&SearchableDoc> = docs
        .iter()
        .filter(|doc| doc_matches_filter(doc, req))
        .collect();

    let mut best_by_path: BTreeMap<String, MemorySearchHit> = BTreeMap::new();
    let mut scanned_files: u32 = 0;
    let mut scanned_bytes: u64 = 0;

    // Phase 1: Exact scan FIRST (substring + Hangul-stemmed line/document matching).
    for doc in &eligible {
        if started.elapsed() >= time_budget {
            add_reason(MemoryIncompleteReason::TimeBudget);
            break;
        }
        let doc_bytes = doc.content.len() as u64;
        if scanned_files > 0 && scanned_bytes.saturating_add(doc_bytes) > byte_budget {
            add_reason(MemoryIncompleteReason::ByteBudget);
            break;
        }
        scanned_files = scanned_files.saturating_add(1);
        scanned_bytes = scanned_bytes.saturating_add(doc_bytes);

        if let Some((line, end_line, excerpt, base_score)) = exact_match_doc(&doc.content, &terms) {
            let score = base_score + scope_boost(doc, req) + recency_boost(&doc.updated_at, now);
            best_by_path.insert(
                doc.path.clone(),
                MemorySearchHit {
                    path: doc.path.clone(),
                    kind: doc.kind,
                    line,
                    end_line,
                    excerpt,
                    match_kind: MemoryMatchKind::Exact,
                    score,
                    revision: doc.revision.clone(),
                    updated_at: doc.updated_at.clone(),
                },
            );
        }
    }

    // Phase 2: FTS5 trigram BM25 candidates.
    match index.state() {
        MemoryIndexState::Building => {
            add_reason(MemoryIncompleteReason::IndexBuilding);
        }
        MemoryIndexState::Stale | MemoryIndexState::Error => {
            add_reason(MemoryIncompleteReason::IndexUnavailable);
        }
        MemoryIndexState::Ready => {
            if let Some(fts_expr) = &terms.fts_expr {
                if started.elapsed() >= time_budget {
                    add_reason(MemoryIncompleteReason::TimeBudget);
                } else {
                    match index.query_fts(fts_expr, limit.saturating_mul(4).max(50)) {
                        Ok(candidates) => {
                            let eligible_map: BTreeMap<&str, &SearchableDoc> =
                                eligible.iter().map(|d| (d.path.as_str(), *d)).collect();
                            for cand in candidates {
                                let Some(doc) = eligible_map.get(cand.path.as_str()) else {
                                    continue;
                                };
                                if best_by_path.contains_key(&cand.path) {
                                    continue;
                                }
                                let (line, end_line, excerpt) =
                                    best_excerpt_for_fts(&cand.content, &terms);
                                // SQLite bm25() returns negative numbers where more negative = better match.
                                let bm25_bonus = ((-cand.bm25).clamp(0.0, 20.0) * 100.0) as i64;
                                let score = 5_000
                                    + bm25_bonus
                                    + scope_boost(doc, req)
                                    + recency_boost(&doc.updated_at, now);
                                best_by_path.insert(
                                    cand.path.clone(),
                                    MemorySearchHit {
                                        path: doc.path.clone(),
                                        kind: doc.kind,
                                        line,
                                        end_line,
                                        excerpt,
                                        match_kind: MemoryMatchKind::Fts,
                                        score,
                                        revision: doc.revision.clone(),
                                        updated_at: doc.updated_at.clone(),
                                    },
                                );
                            }
                        }
                        Err(_) => {
                            add_reason(MemoryIncompleteReason::IndexUnavailable);
                        }
                    }
                }
            }
        }
    }

    let mut hits: Vec<MemorySearchHit> = best_by_path.into_values().collect();
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });

    if hits.len() > limit {
        hits.truncate(limit);
        add_reason(MemoryIncompleteReason::ResultCap);
    }

    let incomplete = !reasons.is_empty();
    Ok(MemorySearchResult {
        query: req.query.clone(),
        hits,
        incomplete,
        incomplete_reasons: reasons,
        scanned_files,
    })
}

fn doc_matches_filter(doc: &SearchableDoc, req: &SearchRequest) -> bool {
    if let Some(scope) = req.scope {
        match scope {
            MemoryScope::User => {
                if matches!(doc.kind, MemoryFileKind::Thread) {
                    return false;
                }
            }
            MemoryScope::Project => {
                if doc.kind != MemoryFileKind::Project {
                    return false;
                }
                if let Some(pk) = &req.project_key {
                    let expected = format!("projects/{pk}.md");
                    if doc.path != expected {
                        return false;
                    }
                }
            }
            MemoryScope::Thread => {
                if doc.kind != MemoryFileKind::Thread {
                    return false;
                }
                if let Some(tid) = &req.thread_id {
                    let expected = format!("threads/{tid}.md");
                    if doc.path != expected {
                        return false;
                    }
                }
            }
        }
    } else {
        // Without explicit scope filter, still hide unrelated thread memories if thread_id is set.
        if doc.kind == MemoryFileKind::Thread
            && let Some(tid) = &req.thread_id
        {
            let expected = format!("threads/{tid}.md");
            if doc.path != expected {
                return false;
            }
        }
    }
    true
}

fn scope_boost(doc: &SearchableDoc, req: &SearchRequest) -> i64 {
    let mut boost = 0i64;
    if let Some(tid) = &req.thread_id
        && doc.path == format!("threads/{tid}.md")
    {
        boost += 1_500;
    }
    if let Some(pk) = &req.project_key
        && doc.path == format!("projects/{pk}.md")
    {
        boost += 1_200;
    }
    if let Some(scope) = req.scope {
        let kind_matches = match scope {
            MemoryScope::User => matches!(
                doc.kind,
                MemoryFileKind::L1
                    | MemoryFileKind::Concept
                    | MemoryFileKind::Agent
                    | MemoryFileKind::People
                    | MemoryFileKind::Site
                    | MemoryFileKind::Episodic
            ),
            MemoryScope::Project => doc.kind == MemoryFileKind::Project,
            MemoryScope::Thread => doc.kind == MemoryFileKind::Thread,
        };
        if kind_matches {
            boost += 500;
        }
    }
    if doc.kind == MemoryFileKind::L1 {
        boost += 200;
    }
    boost
}

fn recency_boost(updated_at: &str, now: DateTime<Utc>) -> i64 {
    let Ok(parsed) = DateTime::parse_from_rfc3339(updated_at) else {
        return 0;
    };
    let age_secs = (now - parsed.with_timezone(&Utc)).num_seconds().max(0);
    let thirty_days = 30 * 24 * 3600i64;
    if age_secs >= thirty_days {
        return 0;
    }
    ((thirty_days - age_secs) * 500) / thirty_days
}

fn exact_match_doc(content: &str, terms: &QueryTerms) -> Option<(u32, u32, String, i64)> {
    let lines: Vec<&str> = content.lines().collect();

    // 1. Exact raw phrase match on a single line (highest precision).
    for (idx, line) in lines.iter().enumerate() {
        let lower: String = line.nfc().collect::<String>().to_lowercase();
        if lower.contains(&terms.raw_lower) {
            let line_no = (idx + 1) as u32;
            return Some((line_no, line_no, clip_excerpt(line), 10_000));
        }
    }

    if terms.stemmed_tokens.is_empty() {
        return None;
    }

    // 2. All Hangul-stripped / normalized query tokens present on the same line.
    for (idx, line) in lines.iter().enumerate() {
        let lower: String = line.nfc().collect::<String>().to_lowercase();
        if terms.stemmed_tokens.iter().all(|tok| lower.contains(tok)) {
            let line_no = (idx + 1) as u32;
            return Some((line_no, line_no, clip_excerpt(line), 8_500));
        }
    }

    // 3. All Hangul-stripped / normalized query tokens present across the document (multi-line).
    let doc_lower: String = content.nfc().collect::<String>().to_lowercase();
    if terms
        .stemmed_tokens
        .iter()
        .all(|tok| doc_lower.contains(tok))
    {
        let mut first_hit: Option<usize> = None;
        let mut last_hit: Option<usize> = None;
        for (idx, line) in lines.iter().enumerate() {
            let lower: String = line.nfc().collect::<String>().to_lowercase();
            if terms.stemmed_tokens.iter().any(|tok| lower.contains(tok)) {
                if first_hit.is_none() {
                    first_hit = Some(idx);
                }
                last_hit = Some(idx);
            }
        }
        let start = first_hit.unwrap_or(0);
        let end = last_hit.unwrap_or(start);
        let excerpt = clip_excerpt(lines.get(start).copied().unwrap_or(""));
        return Some(((start + 1) as u32, (end + 1) as u32, excerpt, 7_500));
    }

    None
}

fn best_excerpt_for_fts(content: &str, terms: &QueryTerms) -> (u32, u32, String) {
    for (idx, line) in content.lines().enumerate() {
        let lower: String = line.nfc().collect::<String>().to_lowercase();
        if terms.stemmed_tokens.iter().any(|t| lower.contains(t))
            || lower.contains(&terms.raw_lower)
        {
            let ln = (idx + 1) as u32;
            return (ln, ln, clip_excerpt(line));
        }
    }
    let first = content.lines().next().unwrap_or("");
    (1, 1, clip_excerpt(first))
}

fn clip_excerpt(line: &str) -> String {
    let trimmed = line.trim();
    const MAX_EXCERPT_CHARS: usize = 240;
    if trimmed.chars().count() <= MAX_EXCERPT_CHARS {
        trimmed.to_owned()
    } else {
        let mut s: String = trimmed.chars().take(MAX_EXCERPT_CHARS - 1).collect();
        s.push('…');
        s
    }
}
