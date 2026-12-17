//! Fake recall backends shared by the recall tests.

use super::*;

pub(super) struct SlowSemanticBackend {
    pub(super) sleep_ms: u64,
    pub(super) fallback_hits: Vec<MemorySearchHit>,
}

impl TurnRecallBackend for SlowSemanticBackend {
    fn search_shared<'a>(
        &'a self,
        _query: &'a str,
        _project_key: Option<&'a str>,
        _thread_id: &'a ThreadId,
        _limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<MemorySearchResult, MemoryError>> + Send + 'a>> {
        let sleep_ms = self.sleep_ms;
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(sleep_ms)).await; // discipline-allow: test-fixed-sleep simulated slow backend, moved unchanged from recall.rs
            Ok(MemorySearchResult {
                query: String::new(),
                hits: Vec::new(),
                incomplete: false,
                incomplete_reasons: Vec::new(),
                scanned_files: 0,
            })
        })
    }

    fn search_bot<'a>(
        &'a self,
        _bot_id: &'a str,
        _query: &'a str,
        _limit: usize,
        _include_legacy_notes: bool,
        _search_budget: Duration,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecalledChunk>, BotNotesError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn fallback_fts_shared<'a>(
        &'a self,
        query: &'a str,
        _project_key: Option<&'a str>,
        _thread_id: &'a ThreadId,
        _limit: usize,
    ) -> Pin<Box<dyn Future<Output = Option<MemorySearchResult>> + Send + 'a>> {
        let query = query.to_owned();
        let hits = self.fallback_hits.clone();
        Box::pin(async move {
            Some(MemorySearchResult {
                query,
                hits,
                incomplete: false,
                incomplete_reasons: Vec::new(),
                scanned_files: 1,
            })
        })
    }
}

pub(super) struct SemanticTestBackend {
    pub(super) root: std::path::PathBuf,
    pub(super) hits: Vec<RecallSearchHit>,
}

impl TurnRecallBackend for SemanticTestBackend {
    fn search_shared<'a>(
        &'a self,
        query: &'a str,
        _project_key: Option<&'a str>,
        _thread_id: &'a ThreadId,
        _limit: usize,
    ) -> Pin<Box<dyn Future<Output = Result<MemorySearchResult, MemoryError>> + Send + 'a>> {
        let query = query.to_owned();
        let hits = self.hits.iter().map(|h| h.hit.clone()).collect();
        Box::pin(async move {
            Ok(MemorySearchResult {
                query,
                hits,
                incomplete: false,
                incomplete_reasons: Vec::new(),
                scanned_files: 1,
            })
        })
    }

    fn search_shared_v2<'a>(
        &'a self,
        _query: &'a str,
        _project_key: Option<&'a str>,
        _thread_id: &'a ThreadId,
        _limit: usize,
        _search_budget: Duration,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecallSearchHit>, MemoryError>> + Send + 'a>> {
        let hits = self.hits.clone();
        Box::pin(async move { Ok(hits) })
    }

    fn search_bot<'a>(
        &'a self,
        _bot_id: &'a str,
        _query: &'a str,
        _limit: usize,
        _include_legacy_notes: bool,
        _search_budget: Duration,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecalledChunk>, BotNotesError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn memory_root_path(&self) -> Option<&Path> {
        Some(&self.root)
    }
}
