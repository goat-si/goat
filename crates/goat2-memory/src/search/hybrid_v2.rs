use super::*;

/// Executes 3-lane RRF hybrid search (`Exact/2-char Korean` + `FTS5` + `Bekko` semantic)
/// with section weighting (`Current`/L1/bot ×1.0, `Episodic` ×0.70, `History` ×0.50), `History`
/// collapse & temporal gating, an absolute relevance floor (zero noise on nonsense queries), a
/// penalty for chunks matched only through a boilerplate heading, and soft per-file diversity.
// discipline-allow: suppression-reason existing search API preserves its argument list
#[allow(clippy::too_many_arguments, reason = "existing search API")]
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
