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

use crate::chunker::{ChunkSectionKind, MemoryChunk, chunk_markdown_doc};
use crate::index::MemoryIndex;
use crate::semantic::{Embedder, VectorIndex};
use crate::{MemoryError, SearchRequest};

/// Reciprocal Rank Fusion smoothing constant (`k = 60`).
pub const RRF_K: f32 = 60.0;
/// Minimum standalone cosine similarity to clear the absolute relevance gate on topic/L1/bot pages.
pub const ABSOLUTE_COSINE_GATE: f32 = 0.42;
/// Stricter standalone cosine floor for pure-semantic (zero lexical overlap) episodic chunks.
pub const ABSOLUTE_EPISODIC_COSINE_GATE: f32 = 0.50;
/// Maximum drop below the top pure-semantic cosine before pruning weak trailing pure-semantic hits.
const PURE_SEMANTIC_TAIL_DELTA: f32 = 0.12;
/// Pure-semantic hits at or above this cosine are never pruned by the relative tail margin.
const PURE_SEMANTIC_STRONG_FLOOR: f32 = 0.55;
/// Minimum normalized FTS5 BM25 score when paired with semantic support (or FTS fallback).
pub const ABSOLUTE_FTS_BM25_NORM_GATE: f32 = 0.55;
/// Minimum cosine similarity supporting an FTS5 hit when vectors are available.
pub const ABSOLUTE_FTS_COSINE_SUPPORT_GATE: f32 = 0.32;
/// Score multiplier for a chunk whose only lexical match is a generated structural heading
/// (e.g. `# Episodic Memory (2026-12-07)`) and that has no semantic support.
pub const BOILERPLATE_ONLY_PENALTY: f32 = 0.25;
/// Hits one file may place before every other file has had its turn (soft diversity cap):
/// the rest follow in score order, so a query that matches one file keeps its recall.
pub const MAX_HITS_PER_FILE_FIRST_PASS: usize = 3;

/// Whether `line` is a generated structural heading that carries no fact: `# Episodic Memory
/// (YYYY-MM-DD)` atop every merged episodic view, a bare date heading, or a fixed page title
/// (`# Memory`, `# Bot Memory`, `# User Preferences`, `# Taxonomy`). Informative headings
/// (`# GOAT deploy runbook`) are not boilerplate.
pub fn is_boilerplate_heading(line: &str) -> bool {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix('#') else {
        return false;
    };
    let rest = rest.trim_start_matches('#');
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return false;
    }
    let mut title = rest.trim().trim_end_matches('#').trim().to_lowercase();
    if title.ends_with(')')
        && let Some(open) = title.rfind('(')
        && is_iso_date(&title[open + 1..title.len() - 1])
    {
        title = title[..open].trim().to_owned();
    }
    is_iso_date(&title)
        || matches!(
            title.as_str(),
            "" | "episodic memory"
                | "episodic"
                | "memory"
                | "bot memory"
                | "user preferences"
                | "taxonomy"
        )
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..].iter().all(u8::is_ascii_digit)
}

/// `true` when every substantive query token that occurs in `body` occurs only on boilerplate
/// heading lines (and at least one does occur there).
fn lexical_match_only_in_boilerplate(body: &str, substantive_tokens: &[String]) -> bool {
    let mut in_boilerplate = false;
    for line in body.lines() {
        let lower: String = line.nfc().collect::<String>().to_lowercase();
        if !substantive_tokens
            .iter()
            .any(|t| lower.contains(t.as_str()))
        {
            continue;
        }
        if is_boilerplate_heading(line) {
            in_boilerplate = true;
        } else {
            return false;
        }
    }
    in_boilerplate
}

/// Soft per-file diversity: keeps score order but lets each file place at most
/// [MAX_HITS_PER_FILE_FIRST_PASS] hits before the overflow, which follows in score order.
fn diversify_hits_by_file(hits: Vec<HybridSearchV2Hit>) -> Vec<HybridSearchV2Hit> {
    let mut per_file: BTreeMap<String, usize> = BTreeMap::new();
    let mut first = Vec::with_capacity(hits.len());
    let mut overflow = Vec::new();
    for hit in hits {
        let seen = per_file.entry(hit.path.clone()).or_insert(0);
        *seen += 1;
        if *seen <= MAX_HITS_PER_FILE_FIRST_PASS {
            first.push(hit);
        } else {
            overflow.push(hit);
        }
    }
    first.extend(overflow);
    first
}

/// Request for 3-lane RRF hybrid search (Exact/2-char Korean + FTS5 + Bekko semantic).
#[derive(Debug, Clone)]
pub struct HybridSearchV2Request {
    pub query: String,
    pub scope: Option<MemoryScope>,
    pub project_key: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub exclude_shared_memory: bool,
    /// When `false` (default — shared thread recall), private `bots/**` files are excluded unless
    /// `bot_id` explicitly targets that bot. Set `true` for Settings > Overview "All" search.
    pub include_bots: bool,
    /// When `false` (per-turn recall), `## History` chunks are omitted unless the query carries a
    /// temporal cue (`when`, `before`, `used to`, `언제`, `전에`, `이전`, `예전`, etc.).
    pub include_history: bool,
    pub limit: Option<usize>,
    pub time_budget_ms: Option<u64>,
    pub byte_budget: Option<u64>,
}

impl Default for HybridSearchV2Request {
    fn default() -> Self {
        Self {
            query: String::new(),
            scope: None,
            project_key: None,
            thread_id: None,
            bot_id: None,
            exclude_shared_memory: false,
            include_bots: false,
            include_history: true,
            limit: None,
            time_budget_ms: None,
            byte_budget: None,
        }
    }
}

/// One chunk-level hit returned by 3-lane RRF hybrid search.
#[derive(Debug, Clone, PartialEq)]
pub struct HybridSearchV2Hit {
    pub chunk_id: String,
    pub page_id: String,
    pub path: String,
    pub kind: MemoryFileKind,
    pub section_kind: ChunkSectionKind,
    pub section_title: String,
    pub breadcrumb: String,
    pub line: u32,
    pub end_line: u32,
    pub excerpt: String,
    pub match_kind: MemoryMatchKind,
    pub rrf_score: f32,
    pub score: i64,
    pub exact_hit: bool,
    pub fts_bm25_norm: f32,
    pub cosine: f32,
    pub observed_at: Option<String>,
    pub superseded_at: Option<String>,
    pub revision: String,
    pub updated_at: String,
}

/// Result of 3-lane RRF hybrid search with absolute relevance gating.
#[derive(Debug, Clone, PartialEq)]
pub struct HybridSearchV2Result {
    pub query: String,
    pub hits: Vec<HybridSearchV2Hit>,
    pub incomplete: bool,
    pub incomplete_reasons: Vec<MemoryIncompleteReason>,
    pub scanned_files: u32,
    pub used_semantic: bool,
}

impl HybridSearchV2Result {
    /// Projects v2 chunk-level hits into the wire `MemorySearchResult` shape.
    pub fn to_memory_search_result(&self) -> MemorySearchResult {
        MemorySearchResult {
            query: self.query.clone(),
            hits: self
                .hits
                .iter()
                .map(|h| MemorySearchHit {
                    path: h.path.clone(),
                    kind: h.kind,
                    line: h.line,
                    end_line: h.end_line,
                    excerpt: h.excerpt.clone(),
                    match_kind: h.match_kind,
                    score: h.score,
                    revision: h.revision.clone(),
                    updated_at: h.updated_at.clone(),
                })
                .collect(),
            incomplete: self.incomplete,
            incomplete_reasons: self.incomplete_reasons.clone(),
            scanned_files: self.scanned_files,
        }
    }
}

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
/// A word in another script followed by a whole particle (`api를`, `goat2에서`) loses the particle.
pub fn strip_hangul_suffix(token: &str) -> String {
    let nfc: String = token.nfc().collect();
    if !is_all_hangul(&nfc) {
        return strip_particle_after_word(&nfc).unwrap_or(nfc);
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

/// `api를` -> `api`, `goat2에서는` -> `goat2`: the Hangul tail must be exactly one particle, so
/// `goat2앱` or `api문서를` stay whole. The syllable before the particle is not Hangul, so its 받침
/// cannot pick the allomorph and every form is accepted (`API를`, `rust로`). Like the Hangul rule's
/// two-syllable stem, the word must keep 3 characters, the shortest non-Hangul search term, so
/// `PR이` stays a searchable token instead of becoming the too-short `pr`.
fn strip_particle_after_word(token: &str) -> Option<String> {
    let (split, _) = token
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_hangul_syllable(c))
        .last()?;
    let (word, tail) = token.split_at(split);
    if word.chars().count() < 3 || !word.chars().last().is_some_and(char::is_alphanumeric) {
        return None;
    }
    KOREAN_PARTICLES
        .iter()
        .any(|&(particle, _)| particle == tail)
        .then(|| word.to_owned())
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
                    if crate::parts::page_family_root(&doc.path) != expected {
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
        && crate::parts::page_family_root(&doc.path) == format!("projects/{pk}.md")
    {
        boost += 1_200;
    }
    if let Some(scope) = req.scope {
        let kind_matches = match scope {
            MemoryScope::User => matches!(
                doc.kind,
                MemoryFileKind::L1
                    | MemoryFileKind::Machine
                    | MemoryFileKind::Company
                    | MemoryFileKind::Concept
                    | MemoryFileKind::Agent
                    | MemoryFileKind::People
                    | MemoryFileKind::Site
                    | MemoryFileKind::Bot
                    | MemoryFileKind::Routine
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
        if is_boilerplate_heading(line) {
            continue;
        }
        let lower: String = line.nfc().collect::<String>().to_lowercase();
        if terms.stemmed_tokens.iter().any(|t| lower.contains(t))
            || lower.contains(&terms.raw_lower)
        {
            let ln = (idx + 1) as u32;
            return (ln, ln, clip_excerpt(line));
        }
    }
    // For pure semantic hits (zero lexical term overlap), skip metadata comments, headings,
    // and blank lines so the excerpt surfaces the actual fact text rather than an HTML comment.
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let is_html_comment = trimmed.starts_with("<!--") && trimmed.ends_with("-->");
        if !trimmed.is_empty() && trimmed != "---" && !trimmed.starts_with('#') && !is_html_comment
        {
            let ln = (idx + 1) as u32;
            return (ln, ln, clip_excerpt(line));
        }
    }
    for (idx, line) in content.lines().enumerate() {
        if !line.trim().is_empty() {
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

/// English temporal cues that unlock `## History` chunks (single words match whole tokens only,
/// so "ago" never matches "chicago"; multi-word cues match as phrases).
const TEMPORAL_CUES_EN: &[&str] = &[
    "when",
    "before",
    "used to",
    "previously",
    "history",
    "historical",
    "earlier",
    "ago",
    "originally",
    "former",
    "formerly",
    "superseded",
    "last year",
    "last month",
    "last week",
    "yesterday",
];

/// Korean temporal cues (substring match: they attach to particles such as `전에는`).
const TEMPORAL_CUES_KO: &[&str] = &[
    "언제",
    "전에",
    "이전",
    "예전",
    "과거",
    "옛날",
    "원래",
    "기존",
    "작년",
    "지난달",
    "어제",
];

/// Returns `true` when `query` explicitly asks about historical/past state (unlocking `## History`
/// chunks in hybrid search and per-turn recall).
pub fn has_temporal_cue(query: &str) -> bool {
    let lower: String = query.nfc().collect::<String>().to_lowercase();
    if TEMPORAL_CUES_KO.iter().any(|cue| lower.contains(cue)) {
        return true;
    }
    TEMPORAL_CUES_EN.iter().any(|cue| {
        if cue.contains(' ') {
            lower.contains(cue)
        } else {
            lower
                .split(|c: char| !c.is_alphanumeric())
                .any(|tok| tok == *cue)
        }
    })
}

/// Executes 3-lane RRF hybrid search (`Exact/2-char Korean` + `FTS5` + `Bekko` semantic)
/// with section weighting (`Current`/L1/bot ×1.0, `Episodic` ×0.70, `History` ×0.50), `History`
/// collapse & temporal gating, an absolute relevance floor (zero noise on nonsense queries), a
/// penalty for chunks matched only through a boilerplate heading, and soft per-file diversity.
#[allow(clippy::too_many_arguments)]
pub fn run_hybrid_search_v2(
    req: &HybridSearchV2Request,
    docs: &[SearchableDoc],
    index: &mut MemoryIndex,
    vector_index: &VectorIndex,
    embedder: Option<&dyn Embedder>,
    default_time_budget_ms: u64,
    default_byte_budget: u64,
) -> Result<HybridSearchV2Result, MemoryError> {
    let limit = req
        .limit
        .unwrap_or(MEMORY_SEARCH_DEFAULT_LIMIT)
        .clamp(1, MEMORY_SEARCH_MAX_LIMIT);

    let terms = build_query_terms(&req.query);
    if terms.raw_trimmed.is_empty() {
        return Ok(HybridSearchV2Result {
            query: req.query.clone(),
            hits: Vec::new(),
            incomplete: false,
            incomplete_reasons: Vec::new(),
            scanned_files: 0,
            used_semantic: false,
        });
    }

    let time_budget = Duration::from_millis(req.time_budget_ms.unwrap_or(default_time_budget_ms));
    let byte_budget = req.byte_budget.unwrap_or(default_byte_budget);
    let started = Instant::now();

    let mut reasons: Vec<MemoryIncompleteReason> = Vec::new();
    let mut add_reason = |r: MemoryIncompleteReason| {
        if !reasons.contains(&r) {
            reasons.push(r);
        }
    };

    // Filter eligible documents respecting scope, project, thread, and bidirectional bot isolation.
    let eligible: Vec<&SearchableDoc> = docs
        .iter()
        .filter(|doc| doc_matches_filter_v2(doc, req))
        .collect();

    struct IndexedChunk<'a> {
        doc: &'a SearchableDoc,
        chunk: MemoryChunk,
    }

    let mut chunks: Vec<IndexedChunk<'_>> = Vec::new();
    let mut chunk_idx_by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut chunks_by_path: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut scanned_files: u32 = 0;
    let mut scanned_bytes: u64 = 0;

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

        let doc_chunks = chunk_markdown_doc(&doc.path, doc.kind, &doc.content);
        for chunk in doc_chunks {
            let idx = chunks.len();
            chunk_idx_by_id.insert(chunk.chunk_id.clone(), idx);
            chunks_by_path
                .entry(doc.path.as_str())
                .or_default()
                .push(idx);
            chunks.push(IndexedChunk { doc, chunk });
        }
    }

    if chunks.is_empty() {
        return Ok(HybridSearchV2Result {
            query: req.query.clone(),
            hits: Vec::new(),
            incomplete: !reasons.is_empty(),
            incomplete_reasons: reasons,
            scanned_files,
            used_semantic: false,
        });
    }

    // Filter low-signal stopword-only / ultra-short queries ("hi", "a", "is", "do it", "네")
    // before running any lane so common conversational fillers never inject recall noise.
    let substantive_tokens = extract_substantive_tokens(&terms);
    if substantive_tokens.is_empty() {
        return Ok(HybridSearchV2Result {
            query: req.query.clone(),
            hits: Vec::new(),
            incomplete: false,
            incomplete_reasons: Vec::new(),
            scanned_files: 0,
            used_semantic: false,
        });
    }

    // Lane A: Exact + 2-char Korean-safe whole-token scan over chunks.
    let mut exact_matches: Vec<(usize, i64, u32, u32, String)> = Vec::new();
    for (idx, item) in chunks.iter().enumerate() {
        if let Some((rel_start, rel_end, excerpt, raw_score)) =
            exact_match_chunk_substantive(&item.chunk.body, &substantive_tokens)
        {
            let abs_start = item
                .chunk
                .start_line
                .saturating_add(rel_start.saturating_sub(1));
            let abs_end = item
                .chunk
                .start_line
                .saturating_add(rel_end.saturating_sub(1));
            exact_matches.push((idx, raw_score, abs_start, abs_end, excerpt));
        }
    }
    exact_matches.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut exact_rank_map: BTreeMap<usize, (usize, u32, u32, String)> = BTreeMap::new();
    for (rank, (idx, _, start_line, end_line, excerpt)) in exact_matches.into_iter().enumerate() {
        exact_rank_map.insert(idx, (rank + 1, start_line, end_line, excerpt));
    }

    // Lane B: FTS5 trigram BM25 candidates mapped onto chunks (built from substantive tokens >= 3 chars).
    let fts_expr_v2 = build_substantive_fts_expr(&substantive_tokens);
    let mut fts_scored: Vec<(usize, f64, f32)> = Vec::new();
    match index.state() {
        MemoryIndexState::Building => add_reason(MemoryIncompleteReason::IndexBuilding),
        MemoryIndexState::Stale | MemoryIndexState::Error => {
            add_reason(MemoryIncompleteReason::IndexUnavailable);
        }
        MemoryIndexState::Ready => {
            if let Some(fts_expr) = &fts_expr_v2 {
                if started.elapsed() >= time_budget {
                    add_reason(MemoryIncompleteReason::TimeBudget);
                } else {
                    match index.query_fts(fts_expr, limit.saturating_mul(6).max(60)) {
                        Ok(candidates) => {
                            for cand in candidates {
                                let Some(path_chunks) = chunks_by_path.get(cand.path.as_str())
                                else {
                                    continue;
                                };
                                let bm25_norm = normalize_fts_bm25(cand.bm25);
                                let mut matched_any_chunk = false;
                                for &cidx in path_chunks {
                                    let body_lower: String = chunks[cidx]
                                        .chunk
                                        .body
                                        .nfc()
                                        .collect::<String>()
                                        .to_lowercase();
                                    let has_term =
                                        substantive_tokens.iter().any(|t| body_lower.contains(t));
                                    if has_term {
                                        fts_scored.push((cidx, cand.bm25, bm25_norm));
                                        matched_any_chunk = true;
                                    }
                                }
                                if !matched_any_chunk && let Some(&first_idx) = path_chunks.first()
                                {
                                    fts_scored.push((first_idx, cand.bm25, bm25_norm));
                                }
                            }
                        }
                        Err(_) => add_reason(MemoryIncompleteReason::IndexUnavailable),
                    }
                }
            }
        }
    }
    fts_scored.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let mut fts_rank_map: BTreeMap<usize, (usize, f32)> = BTreeMap::new();
    for (rank, (idx, _, bm25_norm)) in fts_scored.into_iter().enumerate() {
        fts_rank_map.entry(idx).or_insert((rank + 1, bm25_norm));
    }

    // Lane C: Bekko cosine similarity (gracefully degrades to Exact+FTS5 if unavailable/cold).
    let mut vec_rank_map: BTreeMap<usize, (usize, f32)> = BTreeMap::new();
    let mut used_semantic = false;
    if let Some(emb) = embedder
        && emb.is_ready()
        && vector_index.is_available()
        && vector_index.is_compatible_with(emb)
        && started.elapsed() < time_budget
        && let Ok(qvec) = crate::semantic::with_embed_deadline(started + time_budget, || {
            emb.embed_one(&terms.raw_trimmed)
        })
    {
        used_semantic = true;
        let vec_hits = vector_index.search(&qvec, limit.saturating_mul(8).max(64));
        let mut rank = 0usize;
        for vh in vec_hits {
            if let Some(&cidx) = chunk_idx_by_id.get(&vh.entry.chunk_id) {
                rank += 1;
                vec_rank_map.entry(cidx).or_insert((rank, vh.cosine));
            }
        }
    }
    let vec_unavailable = !used_semantic;

    // Lane D: frontmatter `title`/`aliases`/`tags` (never chunked). Only scanned, eligible,
    // non-episodic pages take part; a matched page whose chunks missed every other lane is
    // represented by its first non-History chunk.
    let meta_lane = crate::search_meta::MetaLane::build(
        chunks_by_path.iter().filter_map(|(path, idxs)| {
            let doc = chunks[*idxs.first()?].doc;
            let representative = idxs
                .iter()
                .copied()
                .find(|&i| chunks[i].chunk.section_kind != ChunkSectionKind::History);
            Some((*path, doc.kind, doc.content.as_str(), representative))
        }),
        &crate::search_meta::normalize_meta_text(&terms.raw_trimmed),
        &substantive_tokens,
    );
    let mut meta_rank_map: BTreeMap<usize, usize> = BTreeMap::new();
    for (rank, (_, cidx)) in meta_lane.ranked.iter().enumerate() {
        meta_rank_map.insert(*cidx, rank + 1);
    }

    // Collect union of candidate chunk indices across all 3 lanes.
    let mut candidate_indices: BTreeSet<usize> = BTreeSet::new();
    candidate_indices.extend(exact_rank_map.keys().copied());
    candidate_indices.extend(fts_rank_map.keys().copied());
    candidate_indices.extend(vec_rank_map.keys().copied());
    candidate_indices.extend(meta_rank_map.keys().copied());

    // Fuse with RRF (k = 60), apply section multiplier, and enforce the absolute relevance gate.
    const W_EXACT: f32 = 1.4;
    const W_FTS: f32 = 1.0;
    const W_VEC: f32 = 1.2;
    const W_META: f32 = 1.4;

    let mut gated_hits: Vec<HybridSearchV2Hit> = Vec::new();
    for cidx in candidate_indices {
        let item = &chunks[cidx];
        let exact_info = exact_rank_map.get(&cidx);
        let fts_info = fts_rank_map.get(&cidx);
        let vec_info = vec_rank_map.get(&cidx);
        let meta_rank = meta_rank_map.get(&cidx);
        let meta_boost = (item.chunk.section_kind != ChunkSectionKind::History)
            .then(|| meta_lane.boost_by_path.get(item.doc.path.as_str()).copied())
            .flatten();

        let exact_hit = exact_info.is_some();
        let fts_bm25_norm = fts_info.map_or(0.0, |v| v.1);
        let cosine = vec_info.map_or(0.0, |v| v.1);

        // Absolute relevance gate: drop low-signal noise completely!
        let cosine_floor = if item.doc.kind == MemoryFileKind::Episodic {
            ABSOLUTE_EPISODIC_COSINE_GATE
        } else {
            ABSOLUTE_COSINE_GATE
        };
        let passes_gate = exact_hit
            || meta_rank.is_some()
            || cosine >= cosine_floor
            || (fts_bm25_norm >= ABSOLUTE_FTS_BM25_NORM_GATE
                && (cosine >= ABSOLUTE_FTS_COSINE_SUPPORT_GATE || vec_unavailable));
        if !passes_gate {
            continue;
        }

        let mut rrf = 0.0f32;
        let mut lanes_hit = 0u8;
        if let Some((rank, _, _, _)) = exact_info {
            rrf += W_EXACT / (RRF_K + *rank as f32);
            lanes_hit += 1;
        }
        if let Some((rank, _)) = fts_info {
            rrf += W_FTS / (RRF_K + *rank as f32);
            lanes_hit += 1;
        }
        if let Some((rank, _)) = vec_info
            && cosine > 0.0
        {
            rrf += W_VEC / (RRF_K + *rank as f32);
            lanes_hit += 1;
        }
        if let Some(rank) = meta_rank {
            rrf += W_META / (RRF_K + *rank as f32);
            lanes_hit += 1;
        }

        let mut weighted_rrf = rrf * item.chunk.section_kind.weight();
        if let Some(boost) = meta_boost {
            weighted_rrf *= boost;
        } else if cosine < cosine_floor
            && lexical_match_only_in_boilerplate(&item.chunk.body, &substantive_tokens)
        {
            weighted_rrf *= BOILERPLATE_ONLY_PENALTY;
        }

        let match_kind = if lanes_hit >= 2 {
            MemoryMatchKind::Hybrid
        } else if exact_hit || meta_rank.is_some() {
            MemoryMatchKind::Exact
        } else if vec_info.is_some() && cosine >= cosine_floor {
            MemoryMatchKind::Semantic
        } else {
            MemoryMatchKind::Fts
        };

        let (line, end_line, excerpt) = if let Some((_, s, e, ex)) = exact_info {
            (*s, *e, ex.clone())
        } else {
            let (rel_s, rel_e, ex) = best_excerpt_for_fts(&item.chunk.body, &terms);
            (
                item.chunk
                    .start_line
                    .saturating_add(rel_s.saturating_sub(1)),
                item.chunk
                    .start_line
                    .saturating_add(rel_e.saturating_sub(1)),
                ex,
            )
        };

        // Scale RRF score to a monotonic integer score for wire sorting compatibility.
        let score = (weighted_rrf * 1_000_000.0).round() as i64;

        gated_hits.push(HybridSearchV2Hit {
            chunk_id: item.chunk.chunk_id.clone(),
            page_id: item.chunk.page_id.clone(),
            path: item.doc.path.clone(),
            kind: item.doc.kind,
            section_kind: item.chunk.section_kind,
            section_title: item.chunk.section_title.clone(),
            breadcrumb: item.chunk.breadcrumb.clone(),
            line,
            end_line,
            excerpt,
            match_kind,
            rrf_score: weighted_rrf,
            score,
            exact_hit,
            fts_bm25_norm,
            cosine,
            observed_at: item.chunk.observed_at.clone(),
            superseded_at: item.chunk.superseded_at.clone(),
            revision: item.doc.revision.clone(),
            updated_at: item.doc.updated_at.clone(),
        });
    }

    // Collapse `History` whenever the same page's non-History (`Current`/`L1`/`Bot`) chunk matched,
    // and omit `History` entirely in per-turn recall unless the query has a temporal cue.
    let pages_with_current: BTreeSet<String> = gated_hits
        .iter()
        .filter(|h| h.section_kind != ChunkSectionKind::History)
        .map(|h| h.page_id.clone())
        .collect();
    let allow_history = req.include_history || has_temporal_cue(&req.query);

    gated_hits.retain(|h| {
        if h.section_kind == ChunkSectionKind::History {
            if !allow_history {
                return false;
            }
            if pages_with_current.contains(&h.page_id) {
                return false;
            }
        }
        true
    });

    // Scoped relative margin: prune weak trailing pure-semantic hits (zero lexical overlap) that
    // sit far below the best pure-semantic hit, while NEVER dropping Exact, FTS, Hybrid, or
    // strong (`>= 0.55`) semantic hits.
    let top_pure_semantic_cosine = gated_hits
        .iter()
        .filter(|h| {
            !h.exact_hit && h.fts_bm25_norm == 0.0 && h.match_kind == MemoryMatchKind::Semantic
        })
        .map(|h| h.cosine)
        .fold(0.0f32, f32::max);
    if top_pure_semantic_cosine > 0.0 {
        let tail_floor =
            (top_pure_semantic_cosine - PURE_SEMANTIC_TAIL_DELTA).max(ABSOLUTE_COSINE_GATE);
        gated_hits.retain(|h| {
            let is_pure_semantic =
                !h.exact_hit && h.fts_bm25_norm == 0.0 && h.match_kind == MemoryMatchKind::Semantic;
            !is_pure_semantic || h.cosine >= PURE_SEMANTIC_STRONG_FLOOR || h.cosine >= tail_floor
        });
    }

    gated_hits.sort_by(|a, b| {
        b.rrf_score
            .total_cmp(&a.rrf_score)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.chunk_id.cmp(&b.chunk_id))
    });
    let mut gated_hits = diversify_hits_by_file(gated_hits);

    if gated_hits.len() > limit {
        gated_hits.truncate(limit);
        add_reason(MemoryIncompleteReason::ResultCap);
    }

    Ok(HybridSearchV2Result {
        query: req.query.clone(),
        hits: gated_hits,
        incomplete: !reasons.is_empty(),
        incomplete_reasons: reasons,
        scanned_files,
        used_semantic,
    })
}

fn doc_matches_filter_v2(doc: &SearchableDoc, req: &HybridSearchV2Request) -> bool {
    // Enforce bidirectional per-bot isolation.
    if let Some(bid) = req
        .bot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let own_bot_prefix = format!("bots/{bid}/");
        let sanitized_bot_prefix = format!("bots/{}/", crate::paths::sanitize_slug(bid));
        let is_own_bot =
            doc.path.starts_with(&own_bot_prefix) || doc.path.starts_with(&sanitized_bot_prefix);
        let is_any_bot = doc.path.starts_with("bots/");
        if is_any_bot && !is_own_bot {
            return false;
        }
        if req.exclude_shared_memory {
            let is_own_thread = doc.kind == MemoryFileKind::Thread
                && req
                    .thread_id
                    .as_deref()
                    .is_some_and(|tid| doc.path == format!("threads/{tid}.md"));
            if !is_own_bot && !is_own_thread {
                return false;
            }
        }
    } else if req.exclude_shared_memory {
        // Isolated mode with no bot_id -> allow only own thread if specified.
        let is_own_thread = doc.kind == MemoryFileKind::Thread
            && req
                .thread_id
                .as_deref()
                .is_some_and(|tid| doc.path == format!("threads/{tid}.md"));
        if !is_own_thread {
            return false;
        }
    } else if !req.include_bots && doc.path.starts_with("bots/") {
        // Shared threads never leak per-bot private memory unless `include_bots` is opted in.
        return false;
    }

    let legacy_req = SearchRequest {
        query: req.query.clone(),
        scope: req.scope,
        project_key: req.project_key.clone(),
        thread_id: req.thread_id.clone(),
        limit: req.limit,
        time_budget_ms: req.time_budget_ms,
        byte_budget: req.byte_budget,
    };
    doc_matches_filter(doc, &legacy_req)
}

const STOPWORDS_EN: &[&str] = &[
    "a", "an", "and", "any", "are", "as", "at", "be", "been", "but", "by", "bye", "can", "did",
    "do", "does", "for", "from", "go", "got", "had", "has", "have", "he", "hello", "her", "here",
    "hey", "hi", "him", "his", "how", "i", "if", "in", "into", "is", "it", "its", "just", "me",
    "my", "no", "not", "now", "of", "ok", "okay", "on", "or", "our", "out", "please", "she", "so",
    "than", "thank", "thanks", "that", "the", "their", "them", "then", "there", "these", "they",
    "this", "those", "to", "too", "up", "us", "was", "we", "were", "what", "when", "where", "who",
    "why", "will", "with", "yes", "you", "your",
];

const STOPWORDS_KO: &[&str] = &[
    "네",
    "예",
    "응",
    "어",
    "음",
    "아",
    "오",
    "ㅋ",
    "ㅎ",
    "ㅋㅋ",
    "ㅎㅎ",
    "감사",
    "고마워",
    "안녕",
    "알겠어",
    "그래",
    "좋아",
    "오케이",
    "맞아",
    "아니",
    "그냥",
    "정말",
    "진짜",
    "어때",
    "어떻게",
    "뭐야",
    "됐어",
    "있어",
    "없어",
    "해줘",
    "해봐",
    "알려줘",
    "보여줘",
    "지금",
    "잠깐",
    "잠깐만",
    "한번",
    "다시",
    "계속",
    "진행해",
    "확인해",
];

fn is_stopword(tok: &str) -> bool {
    STOPWORDS_EN.contains(&tok) || STOPWORDS_KO.contains(&tok)
}

/// Filters `QueryTerms` down to substantive tokens that may pass the v2 zero-noise gate:
/// excludes English/Korean filler stopwords and requires >= 2 Hangul syllables OR >= 3 chars.
fn extract_substantive_tokens(terms: &QueryTerms) -> Vec<String> {
    let mut out = Vec::new();
    for tok in &terms.stemmed_tokens {
        if is_stopword(tok) {
            continue;
        }
        let char_len = tok.chars().count();
        let qualifies = if is_all_hangul(tok) {
            char_len >= 2
        } else {
            char_len >= 3
        };
        if qualifies {
            out.push(tok.clone());
        }
    }
    out
}

fn build_substantive_fts_expr(substantive_tokens: &[String]) -> Option<String> {
    let trigram_terms: Vec<String> = substantive_tokens
        .iter()
        .filter(|t| t.chars().count() >= 3)
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    if trigram_terms.is_empty() {
        None
    } else {
        Some(trigram_terms.join(" AND "))
    }
}

fn tokenize_for_exact(text: &str) -> Vec<String> {
    let lower: String = text.nfc().collect::<String>().to_lowercase();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for c in lower.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn token_matches_substantive(doc_tokens: &[String], query_tok: &str) -> bool {
    let query_is_hangul = is_all_hangul(query_tok);
    for doc_tok in doc_tokens {
        if doc_tok == query_tok {
            return true;
        }
        // `macmini에서` in the document matches the query `macmini`.
        if doc_tok.len() > query_tok.len()
            && doc_tok.starts_with(query_tok)
            && strip_hangul_suffix(doc_tok) == query_tok
        {
            return true;
        }
        if query_is_hangul && is_all_hangul(doc_tok) {
            let stemmed = strip_hangul_suffix(doc_tok);
            if stemmed == query_tok || doc_tok.contains(query_tok) {
                return true;
            }
        }
    }
    false
}

/// Whole-token exact matching for Lane A of `run_hybrid_search_v2`:
/// prevents partial-substring false positives ("hi" in "this", "go" in "goat2", "네" in "네트워크")
/// while preserving 2-char Korean name recall ("병준", "병준이", "로마").
fn exact_match_chunk_substantive(
    body: &str,
    substantive_tokens: &[String],
) -> Option<(u32, u32, String, i64)> {
    if substantive_tokens.is_empty() {
        return None;
    }
    let lines: Vec<&str> = body.lines().collect();
    let line_tokens: Vec<Vec<String>> = lines.iter().map(|l| tokenize_for_exact(l)).collect();

    // 1. All substantive tokens present on the same line (highest precision).
    for (idx, toks) in line_tokens.iter().enumerate() {
        if substantive_tokens
            .iter()
            .all(|qt| token_matches_substantive(toks, qt))
        {
            let line_no = (idx + 1) as u32;
            return Some((line_no, line_no, clip_excerpt(lines[idx]), 10_000));
        }
    }

    // 2. All substantive tokens present across the chunk (multi-line match).
    let all_chunk_tokens: Vec<String> = line_tokens.iter().flatten().cloned().collect();
    if substantive_tokens
        .iter()
        .all(|qt| token_matches_substantive(&all_chunk_tokens, qt))
    {
        let mut first_hit: Option<usize> = None;
        let mut last_hit: Option<usize> = None;
        for (idx, toks) in line_tokens.iter().enumerate() {
            if substantive_tokens
                .iter()
                .any(|qt| token_matches_substantive(toks, qt))
            {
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

/// Maps SQLite FTS5 `bm25()` (more negative = stronger match) into `[0.0, 1.0]`.
fn normalize_fts_bm25(bm25: f64) -> f32 {
    if !bm25.is_finite() || bm25 >= 0.0 {
        return 0.0;
    }
    let mag = -bm25;
    (mag / (mag + 0.5)).clamp(0.0, 1.0) as f32
}
