//! Compute query vectors before taking the store lock so a slow Bekko worker or vector rebuild
//! cannot stall unrelated operations. [`PrecomputedQueryEmbedder`] serves those vectors without
//! locking during search.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use goat2_memory::MemoryError;
use goat2_memory::search::build_query_terms;
use goat2_memory::semantic::{Embedder, with_embed_deadline};

use super::model_manager::BekkoModelManager;

/// The query vectors of one search (or batch) plus the identity of the embedder that made them,
/// which the vector index checks for compatibility.
pub struct PrecomputedQueryEmbedder {
    model_id: String,
    model_sha256: String,
    dimension: usize,
    provider: Option<String>,
    vectors: HashMap<String, Vec<f32>>,
}

impl Embedder for PrecomputedQueryEmbedder {
    fn execution_provider(&self) -> Option<&str> {
        self.provider.as_deref()
    }
    fn model_id(&self) -> &str {
        &self.model_id
    }
    fn model_sha256(&self) -> &str {
        &self.model_sha256
    }
    fn dimension(&self) -> usize {
        self.dimension
    }
    fn is_ready(&self) -> bool {
        true
    }
    /// Answers only the texts embedded beforehand; anything else is an error (Exact + FTS5).
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        texts
            .iter()
            .map(|text| {
                self.vectors.get(text).cloned().ok_or_else(|| {
                    MemoryError::IndexUnavailable("query was not embedded in time".to_owned())
                })
            })
            .collect()
    }
}

/// Spend at most half of `budget` waiting for the embedder and embedding normalized queries.
/// Deduct elapsed time from search. `None` leaves Exact and FTS5 available.
pub fn precompute_query_vectors(
    mm: &BekkoModelManager,
    queries: &[String],
    budget: Duration,
) -> (Option<PrecomputedQueryEmbedder>, Duration) {
    let started = Instant::now();
    let mut texts: Vec<String> = queries
        .iter()
        .map(|q| build_query_terms(q).raw_trimmed)
        .filter(|t| !t.is_empty())
        .collect();
    texts.sort();
    texts.dedup();
    if texts.is_empty() {
        return (None, started.elapsed());
    }
    let share = budget / 2;
    let precomputed = mm.with_ready_embedder_within(share, |embedder, _waited| {
        let embedder = embedder?;
        let vectors = with_embed_deadline(started + share, || embedder.embed(&texts)).ok()?;
        (vectors.len() == texts.len()).then(|| PrecomputedQueryEmbedder {
            model_id: embedder.model_id().to_owned(),
            model_sha256: embedder.model_sha256().to_owned(),
            dimension: embedder.dimension(),
            provider: embedder.execution_provider().map(str::to_owned),
            vectors: texts.iter().cloned().zip(vectors).collect(),
        })
    });
    (precomputed, started.elapsed())
}
