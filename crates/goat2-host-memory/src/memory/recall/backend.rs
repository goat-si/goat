//! [`TurnRecallBackend`](super::TurnRecallBackend) for [`MemoryService`](super::MemoryService):
//! hybrid shared search, bot search and the FTS fallback.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use goat2_contracts::{MemoryMatchKind, MemorySearchHit, MemorySearchResult, ThreadId};
use goat2_memory::paths::sanitize_slug;
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::{MemoryError, SearchRequest};

use super::enrich::enrich_shared_hit;
use super::render::chunk_section_hash;
use super::terms::{extract_substantive_terms, pick_top_signal_terms};
use super::{
    MEMORY_RECALL_DEADLINE_MS, RecallScopeTag, RecallSearchHit, RecalledChunk, TurnRecallBackend,
    cosine_to_bps, primary_search_time_budget,
};
use crate::memory::bot_notes::{BotNotesError, bot_scope_key};
use crate::memory::service::MemoryService;

impl TurnRecallBackend for MemoryService {
    fn search_external<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Vec<MemorySearchHit>> + Send + 'a>> {
        Box::pin(async move {
            match self.external_search(query, limit).await {
                Ok(hits) => hits,
                Err(e) => {
                    tracing::debug!(code = e.code, "external recall search failed");
                    Vec::new()
                }
            }
        })
    }

    fn search_shared<'a>(
        &'a self,
        query: &'a str,
        project_key: Option<&'a str>,
        thread_id: &'a ThreadId,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<MemorySearchResult, MemoryError>> + Send + 'a>> {
        let budget = primary_search_time_budget(Duration::from_millis(MEMORY_RECALL_DEADLINE_MS));
        let fut = self.search_shared_v2(query, project_key, thread_id, limit, budget);
        let query_owned = query.to_owned();
        Box::pin(async move {
            let hits = fut.await?.into_iter().map(|rh| rh.hit).collect();
            Ok(MemorySearchResult {
                query: query_owned,
                hits,
                incomplete: false,
                incomplete_reasons: Vec::new(),
                scanned_files: 0,
            })
        })
    }

    fn search_shared_v2<'a>(
        &'a self,
        query: &'a str,
        project_key: Option<&'a str>,
        thread_id: &'a ThreadId,
        limit: usize,
        search_budget: Duration,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecallSearchHit>, MemoryError>> + Send + 'a>> {
        let base = HybridSearchV2Request {
            project_key: project_key.map(ToOwned::to_owned),
            thread_id: Some(thread_id.as_str().to_owned()),
            include_bots: false,
            include_history: true,
            limit: Some(limit),
            ..HybridSearchV2Request::default()
        };
        let query_owned = query.to_owned();
        Box::pin(async move {
            hybrid_multi_term_v2(self, base, &query_owned, limit, search_budget).await
        })
    }

    fn search_bot<'a>(
        &'a self,
        bot_id: &'a str,
        query: &'a str,
        limit: usize,
        include_legacy_notes: bool,
        search_budget: Duration,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecalledChunk>, BotNotesError>> + Send + 'a>> {
        let bot_id_owned = bot_id.to_owned();
        let query_owned = query.to_owned();
        let root = self.memory_root().to_path_buf();
        Box::pin(async move {
            let mut out = Vec::new();

            // 1. Memory v2 bot memory (`<dataDir>/memory/bots/<botId>/**`) via hybrid search scoped
            //    to this bot only, then line-level section/observed-date enrichment.
            let substantive = extract_substantive_terms(&query_owned);
            let base = HybridSearchV2Request {
                bot_id: Some(bot_id_owned.clone()),
                exclude_shared_memory: true,
                include_bots: true,
                include_history: true,
                limit: Some(limit),
                ..HybridSearchV2Request::default()
            };
            let bot_prefix = format!("bots/{}/", sanitize_slug(&bot_id_owned));
            let hits: Vec<RecallSearchHit> =
                hybrid_multi_term_v2(self, base, &query_owned, limit, search_budget)
                    .await
                    .map_err(|e| BotNotesError::Io(std::io::Error::other(e.to_string())))?
                    .into_iter()
                    .filter(|rh| rh.hit.path.starts_with(&bot_prefix))
                    .collect();
            let scope_label = bot_scope_key(&bot_id_owned);
            if !hits.is_empty() {
                let enriched = tokio::task::spawn_blocking(move || {
                    let mut chunks = Vec::new();
                    for rh in &hits {
                        // History chunks are kept here; the caller applies temporal gating.
                        chunks.extend(enrich_shared_hit(
                            Some(&root),
                            rh,
                            &substantive,
                            true,
                            None,
                            None,
                        ));
                    }
                    chunks
                })
                .await
                .map_err(|e| {
                    BotNotesError::Io(std::io::Error::other(format!(
                        "bot recall enrichment worker failed: {e}"
                    )))
                })?;
                for mut chunk in enriched {
                    chunk.scope = RecallScopeTag::Bot;
                    chunk.scope_label = scope_label.clone();
                    out.push(chunk);
                }
            }

            // 2. Legacy/unified bot notes (`UnifiedBotNotesStore`), skipped when a fresh bot brief
            //    already delivered those standing notes on this turn.
            if include_legacy_notes {
                let legacy = self
                    .search_bot_notes(bot_id_owned.clone(), query_owned, limit)
                    .await?;
                let path = format!("bots/{bot_id_owned}/MEMORY.md");
                let scope_label = bot_scope_key(&bot_id_owned);
                for hit in legacy.hits {
                    let sec_hash = chunk_section_hash(None, &hit.text);
                    out.push(RecalledChunk {
                        chunk_key: (path.clone(), sec_hash),
                        scope: RecallScopeTag::Bot,
                        scope_label: scope_label.clone(),
                        path: path.clone(),
                        line: hit.note_index.saturating_add(1),
                        section: None,
                        is_history: false,
                        observed_date: hit.date,
                        superseded_date: None,
                        snippet: hit.text,
                        revision: hit.revision.unwrap_or_default(),
                        score: hit.score,
                        exact_match: hit.match_kind == MemoryMatchKind::Exact,
                        match_kind: hit.match_kind,
                        semantic_cosine_bps: None,
                        source_label: None,
                        entity_kind: None,
                    });
                }
            }

            Ok(out)
        })
    }

    fn fallback_fts_shared<'a>(
        &'a self,
        query: &'a str,
        project_key: Option<&'a str>,
        thread_id: &'a ThreadId,
        limit: usize,
    ) -> Pin<Box<dyn Future<Output = Option<MemorySearchResult>> + Send + 'a>> {
        let substantive = extract_substantive_terms(query);
        let top_term = pick_top_signal_terms(&substantive, 1)
            .into_iter()
            .next()
            .unwrap_or_default();
        let project_key_owned = project_key.map(ToOwned::to_owned);
        let thread_id_owned = thread_id.as_str().to_owned();
        Box::pin(async move {
            if top_term.is_empty() {
                return None;
            }
            self.search(SearchRequest {
                query: top_term,
                scope: None,
                project_key: project_key_owned,
                thread_id: Some(thread_id_owned),
                limit: Some(limit.max(6)),
                time_budget_ms: Some(20),
                byte_budget: None,
            })
            .await
            .ok()
        })
    }

    fn memory_root_path(&self) -> Option<&Path> {
        Some(self.memory_root())
    }
}

/// Each probe's wall-clock budget in ms: the joined query (first) gets two thirds of
/// `search_budget`, the single-term probes share the last third (at least 5 ms each). With the
/// 120 ms production deadline that is 40 ms and, for three more probes, 6 ms each.
pub(super) fn probe_time_budgets_ms(search_budget: Duration, probe_count: usize) -> Vec<u64> {
    let total = u64::try_from(search_budget.as_millis()).unwrap_or(u64::MAX);
    let singles = u64::try_from(probe_count.saturating_sub(1)).unwrap_or(u64::MAX);
    (0..probe_count)
        .map(|idx| {
            if idx == 0 || singles == 0 {
                total.saturating_mul(2) / 3
            } else {
                (total / 3 / singles).max(5)
            }
        })
        .collect()
}

/// Per-turn query plan over [`MemoryService::search_hybrid_batch`]: hybrid lanes AND all
/// substantive tokens, so a conversational turn ("check alpha_codename deploy steps") is searched
/// as the joined substantive query plus its two highest-signal single terms in one batched store
/// call inside `search_budget` (half the per-turn deadline), keeping the best-scoring hit per file
/// while preserving Bekko semantic cosine similarity across probes.
async fn hybrid_multi_term_v2(
    service: &MemoryService,
    base: HybridSearchV2Request,
    query: &str,
    limit: usize,
    search_budget: Duration,
) -> Result<Vec<RecallSearchHit>, MemoryError> {
    let substantive = extract_substantive_terms(query);
    if substantive.is_empty() {
        return Ok(Vec::new());
    }
    let mut probes = vec![substantive.join(" ")];
    if substantive.len() > 1 {
        probes.extend(pick_top_signal_terms(&substantive, 2));
    }
    // Memory v3: a person, organization or service named in the message is searched on its own,
    // so its `entities/` page is found even when the rest of the message shares nothing with it.
    for name in goat2_memory::taxonomy::name_phrases(query)
        .into_iter()
        .take(2)
    {
        if !probes.iter().any(|p| p.eq_ignore_ascii_case(&name)) {
            probes.push(name);
        }
    }

    // The joined query gets most of the budget; single-term probes share the rest. All probes run
    // in one store call over one document load.
    let budgets = probe_time_budgets_ms(search_budget, probes.len());
    let reqs: Vec<HybridSearchV2Request> = probes
        .into_iter()
        .zip(budgets)
        .map(|(probe, budget_ms)| HybridSearchV2Request {
            query: probe,
            time_budget_ms: Some(budget_ms),
            ..base.clone()
        })
        .collect();
    let mut best_by_path: std::collections::BTreeMap<String, RecallSearchHit> =
        std::collections::BTreeMap::new();
    for res in service.search_hybrid_batch(reqs).await? {
        for v2_hit in res.hits {
            let cos_bps = cosine_to_bps(v2_hit.cosine);
            let wire_hit = MemorySearchHit {
                external_source: None,
                path: v2_hit.path.clone(),
                kind: v2_hit.kind,
                line: v2_hit.line,
                end_line: v2_hit.end_line,
                excerpt: v2_hit.excerpt,
                match_kind: v2_hit.match_kind,
                score: v2_hit.score,
                revision: v2_hit.revision,
                updated_at: v2_hit.updated_at,
            };
            match best_by_path.get_mut(&wire_hit.path) {
                Some(existing) if existing.hit.score >= wire_hit.score => {
                    // Never lose a stronger semantic cosine signal from the full-query probe.
                    if cos_bps > existing.semantic_cosine_bps {
                        existing.semantic_cosine_bps = cos_bps;
                    }
                }
                existing_opt => {
                    let merged_cos = existing_opt
                        .as_ref()
                        .and_then(|e| e.semantic_cosine_bps)
                        .max(cos_bps);
                    best_by_path.insert(
                        wire_hit.path.clone(),
                        RecallSearchHit {
                            hit: wire_hit,
                            semantic_cosine_bps: merged_cos,
                        },
                    );
                }
            }
        }
    }
    let mut hits: Vec<RecallSearchHit> = best_by_path.into_values().collect();
    hits.sort_by(|a, b| {
        b.hit
            .score
            .cmp(&a.hit.score)
            .then_with(|| a.hit.path.cmp(&b.hit.path))
    });
    hits.truncate(limit);
    Ok(hits)
}
