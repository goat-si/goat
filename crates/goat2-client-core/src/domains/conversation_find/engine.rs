//! Stateful `ConversationFindEngine` with stale-request generation fencing,
//! bounded plain-text LRU cache, and in-thread match navigation (`BS-2` + RN parity).

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ConversationFindError;
use super::find_text::{
    ConversationFindEntry, ConversationFindMatch, DEFAULT_EXCERPT_RADIUS, PLAIN_CACHE_MAX_BYTES,
    PLAIN_CACHE_MAX_ENTRIES, clamp_utf16_safely, find_excerpt, find_utf16_highlight_spans,
    plain_find_text, step_find_index,
};
use super::wire::{
    FindInThreadRequestInput, HISTORY_DEBOUNCE_MS, HISTORY_QUERY_MAX_UTF16, HistorySearchHit,
    HistorySearchProjectedResult, HistorySearchProjectionFilter, HistorySearchRequestInput,
    HistorySearchScope, ThreadFindResult, UnavailableSearchHost, build_find_in_thread_frame,
    build_find_in_thread_params, build_history_search_frame, build_history_search_params,
    decode_remote_thread_id, normalize_find_in_thread_query, normalize_history_query,
    parse_find_in_thread_response, parse_history_search_response,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySearchStatus {
    Idle,
    Searching,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchState {
    pub generation: i64,
    pub query: String,
    pub scope: HistorySearchScope,
    pub status: HistorySearchStatus,
    pub hits: Vec<HistorySearchHit>,
    pub total_count: i32,
    pub has_more: bool,
    pub next_offset: Option<i32>,
    pub local_only: bool,
    pub truncated: bool,
    pub index_complete: bool,
    pub error_message: Option<String>,
    /// Host error code of a `Failed` search, such as `not_available`.
    #[serde(default)]
    pub error_code: Option<String>,
    /// Machines missing from a `Done` search: no hits from them does not mean no matches there.
    #[serde(default)]
    pub unavailable_hosts: Vec<UnavailableSearchHost>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchTicket {
    pub generation: i64,
    pub should_dispatch: bool,
    pub debounce_ms: i64,
    pub frame: Option<Value>,
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum HistorySearchApplyOutcome {
    Applied {
        generation: i64,
        result: HistorySearchProjectedResult,
    },
    FailedApplied {
        generation: i64,
        cancelled: bool,
        message: Option<String>,
    },
    StaleIgnored {
        expected_generation: i64,
        received_generation: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindInThreadState {
    pub generation: i64,
    pub status: HistorySearchStatus,
    pub result: Option<ThreadFindResult>,
    pub error_message: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindInThreadTicket {
    pub generation: i64,
    pub should_dispatch: bool,
    pub frame: Option<Value>,
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum FindInThreadApplyOutcome {
    Applied {
        generation: i64,
        result: ThreadFindResult,
    },
    FailedApplied {
        generation: i64,
        cancelled: bool,
        message: Option<String>,
    },
    StaleIgnored {
        expected_generation: i64,
        received_generation: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InThreadFindSnapshot {
    pub is_open: bool,
    pub open_generation: i64,
    pub conversation_key: Option<String>,
    pub query: String,
    pub matches: Vec<ConversationFindMatch>,
    pub active_index: i32,
    pub counter_label: String,
    pub compact_counter_label: String,
    pub pending_start_entry_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExplicitSelection {
    query: String,
    entry_id: String,
    occurrence: i32,
}

#[derive(Debug, Default)]
struct PlainTextCache {
    map: HashMap<String, String>,
    order: VecDeque<String>,
    total_bytes: usize,
}

impl PlainTextCache {
    fn get_or_compute(&mut self, markdown: &str) -> String {
        if let Some(cached) = self.map.get(markdown) {
            return cached.clone();
        }
        let plain = plain_find_text(markdown);
        let entry_bytes = markdown.len().saturating_add(plain.len());
        if entry_bytes <= PLAIN_CACHE_MAX_BYTES {
            while (self.map.len() >= PLAIN_CACHE_MAX_ENTRIES
                || self.total_bytes.saturating_add(entry_bytes) > PLAIN_CACHE_MAX_BYTES)
                && !self.order.is_empty()
            {
                if let Some(evicted_key) = self.order.pop_front()
                    && let Some(evicted_val) = self.map.remove(&evicted_key)
                {
                    let cost = evicted_key.len().saturating_add(evicted_val.len());
                    self.total_bytes = self.total_bytes.saturating_sub(cost);
                }
            }
            self.order.push_back(markdown.to_owned());
            self.map.insert(markdown.to_owned(), plain.clone());
            self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        }
        plain
    }
}

#[derive(Debug)]
pub struct ConversationFindEngine {
    history: HistorySearchState,
    find_in_thread: FindInThreadState,
    is_open: bool,
    open_generation: i64,
    conversation_key: Option<String>,
    query: String,
    entries: Vec<ConversationFindEntry>,
    matches: Vec<ConversationFindMatch>,
    active_index: i32,
    explicit_selection: Option<ExplicitSelection>,
    pending_start_entry_id: Option<String>,
    revealed_query: Option<String>,
    plain_cache: PlainTextCache,
}

impl Default for ConversationFindEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ConversationFindEngine {
    pub fn new() -> Self {
        Self {
            history: HistorySearchState {
                generation: 0,
                query: String::new(),
                scope: HistorySearchScope::Thread,
                status: HistorySearchStatus::Idle,
                hits: Vec::new(),
                total_count: 0,
                has_more: false,
                next_offset: None,
                local_only: false,
                truncated: false,
                index_complete: true,
                error_message: None,
                error_code: None,
                unavailable_hosts: Vec::new(),
            },
            find_in_thread: FindInThreadState {
                generation: 0,
                status: HistorySearchStatus::Idle,
                result: None,
                error_message: None,
                error_code: None,
            },
            is_open: false,
            open_generation: 0,
            conversation_key: None,
            query: String::new(),
            entries: Vec::new(),
            matches: Vec::new(),
            active_index: 0,
            explicit_selection: None,
            pending_start_entry_id: None,
            revealed_query: None,
            plain_cache: PlainTextCache::default(),
        }
    }

    /// Starts a new generation-fenced cross-thread / scoped history search request.
    /// Returns `should_dispatch: false` (and resets to `Idle`) when the trimmed query is below
    /// 2 UTF-16 units or when `thread`/`subtree` scope targets a remote/empty thread.
    /// Validates and builds wire frames BEFORE advancing `generation` or mutating state so
    /// invalid inputs never poison an in-flight search.
    pub fn begin_history_search(
        &mut self,
        input: &HistorySearchRequestInput,
        immediate: bool,
    ) -> Result<HistorySearchTicket, ConversationFindError> {
        let scope_blocks_dispatch = matches!(
            input.scope,
            Some(HistorySearchScope::Thread | HistorySearchScope::Subtree)
        ) && {
            let tid = input.thread_id.as_deref().unwrap_or_default().trim();
            tid.is_empty() || decode_remote_thread_id(tid).is_some()
        };

        if normalize_history_query(&input.query).is_none() || scope_blocks_dispatch {
            self.history.generation = self.history.generation.saturating_add(1);
            let generation = self.history.generation;
            self.history.query = clamp_utf16_safely(&input.query, HISTORY_QUERY_MAX_UTF16);
            self.history.scope = input.scope.unwrap_or(HistorySearchScope::All);
            self.history.error_message = None;
            self.history.error_code = None;
            self.history.status = HistorySearchStatus::Idle;
            self.history.hits.clear();
            self.history.total_count = 0;
            self.history.has_more = false;
            self.history.next_offset = None;
            self.history.local_only = false;
            self.history.truncated = false;
            self.history.unavailable_hosts.clear();
            return Ok(HistorySearchTicket {
                generation,
                should_dispatch: false,
                debounce_ms: 0,
                frame: None,
                params: None,
            });
        }

        // Validate and build wire payloads BEFORE mutating generation/state.
        let frame = build_history_search_frame(input)?;
        let params = build_history_search_params(input)?;

        self.history.generation = self.history.generation.saturating_add(1);
        let generation = self.history.generation;
        self.history.query = clamp_utf16_safely(&input.query, HISTORY_QUERY_MAX_UTF16);
        self.history.scope = input.scope.unwrap_or(HistorySearchScope::All);
        self.history.error_message = None;
        self.history.error_code = None;
        self.history.status = HistorySearchStatus::Searching;

        Ok(HistorySearchTicket {
            generation,
            should_dispatch: true,
            debounce_ms: if immediate { 0 } else { HISTORY_DEBOUNCE_MS },
            frame: Some(frame),
            params: Some(params),
        })
    }

    /// Applies a `search_threads` response only if `generation` matches the current active search.
    ///
    /// A host error or unreadable answer settles the state at `Failed` and is also returned as
    /// `Err`: callers treat every outcome but `Applied` as empty, so an `Ok` would hide the failure.
    pub fn apply_history_search_response(
        &mut self,
        generation: i64,
        raw_json: &str,
        filter: &HistorySearchProjectionFilter,
    ) -> Result<HistorySearchApplyOutcome, ConversationFindError> {
        if generation != self.history.generation
            || self.history.status != HistorySearchStatus::Searching
        {
            return Ok(HistorySearchApplyOutcome::StaleIgnored {
                expected_generation: self.history.generation,
                received_generation: generation,
            });
        }
        let projected = match parse_history_search_response(raw_json, filter) {
            Ok(projected) => projected,
            Err(err) => {
                self.fail_history_search(err.user_message(), err.host_code().map(str::to_owned));
                return Err(err);
            }
        };
        self.history.hits = projected.hits.clone();
        self.history.total_count = projected.total_count;
        self.history.has_more = projected.has_more;
        self.history.next_offset = projected.next_offset;
        self.history.local_only = projected.local_only;
        self.history.truncated = projected.truncated;
        self.history.index_complete = projected.index_complete;
        self.history.unavailable_hosts = projected.unavailable_hosts.clone();
        self.history.error_message = None;
        self.history.error_code = None;
        self.history.status = HistorySearchStatus::Done;
        Ok(HistorySearchApplyOutcome::Applied {
            generation,
            result: projected,
        })
    }

    /// Applies a search failure or cancellation only if `generation` matches the current active search.
    /// Cancelled requests return to `Idle` without flashing a false error (`BS-2` fix).
    pub fn apply_history_search_error(
        &mut self,
        generation: i64,
        message: String,
        cancelled: bool,
    ) -> HistorySearchApplyOutcome {
        if generation != self.history.generation
            || self.history.status != HistorySearchStatus::Searching
        {
            return HistorySearchApplyOutcome::StaleIgnored {
                expected_generation: self.history.generation,
                received_generation: generation,
            };
        }
        if cancelled {
            self.history.status = HistorySearchStatus::Idle;
            self.history.error_message = None;
            self.history.error_code = None;
            return HistorySearchApplyOutcome::FailedApplied {
                generation,
                cancelled: true,
                message: None,
            };
        }
        self.fail_history_search(message.clone(), None);
        HistorySearchApplyOutcome::FailedApplied {
            generation,
            cancelled: false,
            message: Some(message),
        }
    }

    fn fail_history_search(&mut self, message: String, code: Option<String>) {
        self.history.status = HistorySearchStatus::Failed;
        self.history.hits.clear();
        self.history.total_count = 0;
        self.history.has_more = false;
        self.history.next_offset = None;
        self.history.local_only = false;
        self.history.truncated = false;
        self.history.unavailable_hosts.clear();
        self.history.error_message = Some(message);
        self.history.error_code = code;
    }

    /// Cancels any in-flight history search by advancing the generation fence and resetting to `Idle`.
    pub fn cancel_history_search(&mut self) -> i64 {
        self.history.generation = self.history.generation.saturating_add(1);
        self.history.status = HistorySearchStatus::Idle;
        self.history.error_message = None;
        self.history.error_code = None;
        self.history.generation
    }

    pub fn history_state(&self) -> HistorySearchState {
        self.history.clone()
    }

    /// Starts a generation-fenced host-side `find_in_thread` scan.
    /// Validates and builds wire frames BEFORE advancing `generation` or mutating state.
    pub fn begin_find_in_thread(
        &mut self,
        input: &FindInThreadRequestInput,
    ) -> Result<FindInThreadTicket, ConversationFindError> {
        if normalize_find_in_thread_query(&input.query).is_none() {
            self.find_in_thread.generation = self.find_in_thread.generation.saturating_add(1);
            let generation = self.find_in_thread.generation;
            self.find_in_thread.error_message = None;
            self.find_in_thread.error_code = None;
            self.find_in_thread.status = HistorySearchStatus::Idle;
            self.find_in_thread.result = None;
            return Ok(FindInThreadTicket {
                generation,
                should_dispatch: false,
                frame: None,
                params: None,
            });
        }

        let frame = build_find_in_thread_frame(input)?;
        let params = build_find_in_thread_params(input)?;

        self.find_in_thread.generation = self.find_in_thread.generation.saturating_add(1);
        let generation = self.find_in_thread.generation;
        self.find_in_thread.error_message = None;
        self.find_in_thread.error_code = None;
        self.find_in_thread.status = HistorySearchStatus::Searching;
        Ok(FindInThreadTicket {
            generation,
            should_dispatch: true,
            frame: Some(frame),
            params: Some(params),
        })
    }

    /// Fails like [`Self::apply_history_search_response`]: `Failed` state plus `Err`.
    pub fn apply_find_in_thread_response(
        &mut self,
        generation: i64,
        raw_json: &str,
    ) -> Result<FindInThreadApplyOutcome, ConversationFindError> {
        if generation != self.find_in_thread.generation
            || self.find_in_thread.status != HistorySearchStatus::Searching
        {
            return Ok(FindInThreadApplyOutcome::StaleIgnored {
                expected_generation: self.find_in_thread.generation,
                received_generation: generation,
            });
        }
        let parsed = match parse_find_in_thread_response(raw_json) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.fail_find_in_thread(err.user_message(), err.host_code().map(str::to_owned));
                return Err(err);
            }
        };
        self.find_in_thread.result = Some(parsed.clone());
        self.find_in_thread.error_message = None;
        self.find_in_thread.error_code = None;
        self.find_in_thread.status = HistorySearchStatus::Done;
        Ok(FindInThreadApplyOutcome::Applied {
            generation,
            result: parsed,
        })
    }

    pub fn apply_find_in_thread_error(
        &mut self,
        generation: i64,
        message: String,
        cancelled: bool,
    ) -> FindInThreadApplyOutcome {
        if generation != self.find_in_thread.generation
            || self.find_in_thread.status != HistorySearchStatus::Searching
        {
            return FindInThreadApplyOutcome::StaleIgnored {
                expected_generation: self.find_in_thread.generation,
                received_generation: generation,
            };
        }
        if cancelled {
            self.find_in_thread.status = HistorySearchStatus::Idle;
            self.find_in_thread.error_message = None;
            self.find_in_thread.error_code = None;
            return FindInThreadApplyOutcome::FailedApplied {
                generation,
                cancelled: true,
                message: None,
            };
        }
        self.fail_find_in_thread(message.clone(), None);
        FindInThreadApplyOutcome::FailedApplied {
            generation,
            cancelled: false,
            message: Some(message),
        }
    }

    fn fail_find_in_thread(&mut self, message: String, code: Option<String>) {
        self.find_in_thread.status = HistorySearchStatus::Failed;
        self.find_in_thread.result = None;
        self.find_in_thread.error_message = Some(message);
        self.find_in_thread.error_code = code;
    }

    pub fn cancel_find_in_thread(&mut self) -> i64 {
        self.find_in_thread.generation = self.find_in_thread.generation.saturating_add(1);
        self.find_in_thread.status = HistorySearchStatus::Idle;
        self.find_in_thread.error_message = None;
        self.find_in_thread.error_code = None;
        self.find_in_thread.generation
    }

    pub fn find_in_thread_state(&self) -> FindInThreadState {
        self.find_in_thread.clone()
    }

    pub fn open_find(
        &mut self,
        conversation_key: String,
        initial_query: Option<String>,
        start_entry_id: Option<String>,
    ) -> InThreadFindSnapshot {
        let same_conversation = self.conversation_key.as_deref() == Some(conversation_key.as_str());
        self.is_open = true;
        self.open_generation = self.open_generation.saturating_add(1);
        self.conversation_key = Some(conversation_key);
        if !same_conversation {
            self.entries.clear();
            self.matches.clear();
            self.active_index = 0;
            self.explicit_selection = None;
            self.revealed_query = None;
        }
        if let Some(q) = initial_query {
            self.query = clamp_utf16_safely(&q, HISTORY_QUERY_MAX_UTF16);
            self.explicit_selection = None;
            self.revealed_query = None;
        } else if !same_conversation {
            self.query.clear();
        }
        self.pending_start_entry_id = start_entry_id;
        if self.pending_start_entry_id.is_some() {
            self.explicit_selection = None;
        }
        self.recompute_matches();
        self.in_thread_snapshot()
    }

    pub fn close_find(&mut self, conversation_key: Option<&str>) -> InThreadFindSnapshot {
        if let Some(key) = conversation_key
            && self.conversation_key.as_deref() != Some(key)
        {
            return self.in_thread_snapshot();
        }
        self.is_open = false;
        self.conversation_key = None;
        self.query.clear();
        self.entries.clear();
        self.explicit_selection = None;
        self.pending_start_entry_id = None;
        self.revealed_query = None;
        self.matches.clear();
        self.active_index = 0;
        self.in_thread_snapshot()
    }

    pub fn update_find_query(&mut self, query: String) -> InThreadFindSnapshot {
        let clamped = clamp_utf16_safely(&query, HISTORY_QUERY_MAX_UTF16);
        if clamped != self.query {
            self.query = clamped;
            self.pending_start_entry_id = None;
            self.explicit_selection = None;
            self.revealed_query = None;
            self.recompute_matches();
        }
        self.in_thread_snapshot()
    }

    pub fn update_find_entries(
        &mut self,
        entries: Vec<ConversationFindEntry>,
    ) -> InThreadFindSnapshot {
        self.entries = entries;
        self.recompute_matches();
        self.in_thread_snapshot()
    }

    pub fn step_find(&mut self, delta: i32) -> InThreadFindSnapshot {
        let count = i32::try_from(self.matches.len()).unwrap_or(i32::MAX);
        if count > 0 {
            let next = step_find_index(self.active_index, count, delta);
            return self.select_find_match(next);
        }
        self.in_thread_snapshot()
    }

    pub fn select_find_match(&mut self, index: i32) -> InThreadFindSnapshot {
        if let Ok(idx) = usize::try_from(index)
            && let Some(matched) = self.matches.get(idx)
        {
            self.pending_start_entry_id = None;
            self.active_index = index;
            self.explicit_selection = Some(ExplicitSelection {
                query: self.query.clone(),
                entry_id: matched.entry_id.clone(),
                occurrence: matched.occurrence,
            });
        }
        self.in_thread_snapshot()
    }

    pub fn consume_auto_reveal(&mut self) -> Option<ConversationFindMatch> {
        if self.query.trim().is_empty() {
            return None;
        }
        let active = usize::try_from(self.active_index)
            .ok()
            .and_then(|idx| self.matches.get(idx))
            .cloned()?;
        if self.revealed_query.as_deref() == Some(self.query.as_str()) {
            return None;
        }
        self.revealed_query = Some(self.query.clone());
        if self.pending_start_entry_id.is_some() {
            return None;
        }
        Some(active)
    }

    pub fn in_thread_snapshot(&self) -> InThreadFindSnapshot {
        let has_query = !self.query.trim().is_empty();
        let total = self.matches.len();
        let (counter_label, compact_counter_label) = if !has_query {
            (String::new(), String::new())
        } else if total == 0 {
            ("0 of 0".into(), "0/0".into())
        } else {
            let pos = self.active_index.saturating_add(1);
            (format!("{pos} of {total}"), format!("{pos}/{total}"))
        };
        InThreadFindSnapshot {
            is_open: self.is_open,
            open_generation: self.open_generation,
            conversation_key: self.conversation_key.clone(),
            query: self.query.clone(),
            matches: self.matches.clone(),
            active_index: self.active_index,
            counter_label,
            compact_counter_label,
            pending_start_entry_id: self.pending_start_entry_id.clone(),
        }
    }

    fn recompute_matches(&mut self) {
        self.matches.clear();
        if self.query.trim().is_empty() {
            self.active_index = 0;
            return;
        }
        for entry in &self.entries {
            if entry.text.is_empty() {
                continue;
            }
            let plain = self.plain_cache.get_or_compute(&entry.text);
            let spans = find_utf16_highlight_spans(&plain, &self.query);
            for (occ, span) in spans.into_iter().enumerate() {
                if let Ok(occurrence) = i32::try_from(occ) {
                    let excerpt = find_excerpt(
                        &plain,
                        span.start_utf16,
                        span.length_utf16,
                        DEFAULT_EXCERPT_RADIUS,
                    );
                    self.matches.push(ConversationFindMatch {
                        entry_id: entry.id.clone(),
                        occurrence,
                        offset_utf16: span.start_utf16,
                        length_utf16: span.length_utf16,
                        excerpt,
                    });
                }
            }
        }
        if self.matches.is_empty() {
            self.active_index = 0;
            return;
        }
        if let Some(anchor) = &self.explicit_selection
            && anchor.query == self.query
            && let Some(pos) = self
                .matches
                .iter()
                .position(|m| m.entry_id == anchor.entry_id && m.occurrence == anchor.occurrence)
        {
            self.active_index = i32::try_from(pos).unwrap_or(0);
            return;
        }
        if let Some(target_entry_id) = self.pending_start_entry_id.clone()
            && let Some(pos) = self
                .matches
                .iter()
                .position(|m| m.entry_id == target_entry_id)
        {
            self.active_index = i32::try_from(pos).unwrap_or(0);
            if let Some(matched) = self.matches.get(pos) {
                self.explicit_selection = Some(ExplicitSelection {
                    query: self.query.clone(),
                    entry_id: matched.entry_id.clone(),
                    occurrence: matched.occurrence,
                });
            }
            self.pending_start_entry_id = None;
            return;
        }
        // Default to the newest match (nearest the bottom), leaving pending_start_entry_id intact.
        self.active_index = i32::try_from(self.matches.len().saturating_sub(1)).unwrap_or(0);
    }
}
