//! In-turn stream retry partial-response recovery.
//!
//! When an engine encounters a transient error mid-turn (`EngineEvent::ProviderRetry`) after
//! partial assistant text has already been streamed, the retry attempt may:
//! - replay an overlapping prefix on the same `ItemId` (possibly split across small chunks),
//! - continue with a suffix-prefix overlap or divergent text on the same `ItemId`,
//! - abandon the pre-retry `ItemId` and replay or continue on a new `ItemId`, or
//! - exhaust retries (or emit a blank completion) without finishing the partial response.
//!
//! [`StreamRetryRecovery`] reconciles these transitions deterministically so emitted progress is
//! never lost, overlapping prefixes are deduplicated without duplicating paragraphs, and
//! non-superseded pre-retry partials are preserved in chronological order.

use goat2_contracts::{
    ContentStreamKind, ItemCompleted, ItemId, MessageId, PlanId, RunId, ThreadId, TurnItem,
    TurnItemBody, TurnItemStatus,
};

/// Maximum number of uncompleted assistant streams tracked concurrently per active run.
pub const MAX_TRACKED_STREAMS: usize = 16;

/// Maximum bytes tracked per assistant stream for prefix/suffix deduplication.
pub const MAX_TRACKED_BYTES: usize = 512 * 1024;

/// Minimum character length for suffix-prefix boundary overlap matching (prevents false matches on
/// single characters or punctuation like `"a"` or `"."`).
pub const MIN_BOUNDARY_OVERLAP_CHARS: usize = 4;

/// Live-stream actions produced when an assistant text delta arrives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeltaPlan {
    /// Pre-retry streams superseded by this delta; caller should call `stream_done` for each.
    pub retire_streams: Vec<ItemId>,
    /// Delta text to forward to live streaming (`None` when fully deduplicated or buffered).
    pub emit_text: Option<String>,
}

/// Build an interrupted [`ItemCompleted`] for an unfinished stream cut off by a retry or run end.
///
/// Covers assistant text, reasoning, and proposed-plan streams; command/file-change output and
/// unknown stream kinds return `None`.
#[allow(clippy::too_many_arguments)] // reason: pure constructor forwarding explicit item metadata fields without coupling to host-core actor types
pub fn cut_off_stream_item(
    thread_id: &ThreadId,
    run_id: &RunId,
    turn_id: &str,
    item_id: ItemId,
    kind: ContentStreamKind,
    text: String,
    started_at: Option<String>,
    now: &str,
) -> Option<ItemCompleted> {
    if text.trim().is_empty() {
        return None;
    }
    let body = match kind {
        ContentStreamKind::AssistantText => TurnItemBody::AssistantMessage {
            phase: None,
            delivery: None,
            message_id: MessageId::new(item_id.as_str()),
            text,
            attachments: None,
            streaming: false,
        },
        ContentStreamKind::ReasoningText | ContentStreamKind::ReasoningSummaryText => {
            TurnItemBody::Reasoning {
                text,
                streaming: false,
            }
        }
        ContentStreamKind::PlanText => TurnItemBody::ProposedPlan {
            plan_id: PlanId::new(item_id.as_str()),
            markdown: text,
            streaming: false,
        },
        ContentStreamKind::CommandOutput
        | ContentStreamKind::FileChangeOutput
        | ContentStreamKind::WidgetHtml
        | ContentStreamKind::Unknown => return None,
    };
    Some(ItemCompleted {
        run_id: run_id.clone(),
        item: TurnItem {
            id: item_id,
            thread_id: thread_id.clone(),
            run_id: Some(run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: (!turn_id.is_empty()).then(|| turn_id.to_owned()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Interrupted,
            title: None,
            started_at: started_at.filter(|s| !s.is_empty()),
            completed_at: Some(now.to_owned()),
            updated_at: now.to_owned(),
            body,
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    })
}

/// A preserved pre-retry partial stream to persist chronologically before a newer completed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreservedPartial {
    pub item_id: ItemId,
    pub text: String,
}

impl PreservedPartial {
    /// Build the interrupted `ItemCompleted` log payload for this preserved partial response.
    pub fn into_item_completed(
        self,
        thread_id: &ThreadId,
        run_id: &RunId,
        turn_id: &str,
        now: &str,
    ) -> ItemCompleted {
        ItemCompleted {
            run_id: run_id.clone(),
            item: TurnItem {
                id: self.item_id.clone(),
                thread_id: thread_id.clone(),
                run_id: Some(run_id.clone()),
                provider_thread_id: None,
                provider_turn_id: (!turn_id.is_empty()).then(|| turn_id.to_owned()),
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: TurnItemStatus::Interrupted,
                title: None,
                started_at: None,
                completed_at: Some(now.to_owned()),
                updated_at: now.to_owned(),
                body: TurnItemBody::AssistantMessage {
                    phase: None,
                    delivery: None,
                    message_id: MessageId::new(self.item_id.as_str()),
                    text: self.text,
                    attachments: None,
                    streaming: false,
                },
            },
            engine_locator: None,
            blob: None,
            full_item: None,
        }
    }
}

/// Reconciliation actions produced when an assistant message item completes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompletionPlan {
    /// Superseded pre-retry streams to drop via `stream_done` without persisting a duplicate item.
    pub retire_streams: Vec<ItemId>,
    /// Non-superseded pre-retry partial streams to persist as interrupted items BEFORE this item.
    pub flush_partials: Vec<PreservedPartial>,
    /// Replacement text for the completed item when reconciliation changed it.
    pub reconciled_text: Option<String>,
    /// True when a blank completion was restored from preserved pre-retry partial text.
    pub restored_from_partial: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamState {
    /// Normal active stream (no retry awaiting reconciliation on this stream).
    Active,
    /// Active stream that emitted text before a `ProviderRetry` and awaits post-retry output.
    AwaitingRetry { replay_matched: usize },
    /// Post-retry stream reconciled on the same `ItemId`.
    Reconciled { pre_retry_len: usize },
    /// New `ItemId` arriving after a retry whose deltas so far strictly match a prefix of `prior`.
    /// Held in `buffered` until it either overtakes `prior` (superseding it cleanly) or diverges.
    BufferedAgainstPrior { prior_id: ItemId, buffered: String },
}

#[derive(Debug, Clone)]
struct TrackedStream {
    item_id: ItemId,
    /// Full text emitted live to subscribers for this `ItemId` (bounded to `MAX_TRACKED_BYTES`).
    emitted: String,
    /// True if `emitted` exceeded `MAX_TRACKED_BYTES` and prefix tracking was capped.
    truncated: bool,
    state: StreamState,
}

impl TrackedStream {
    fn append_emitted(&mut self, text: &str) {
        if self.truncated || text.is_empty() {
            return;
        }
        if self.emitted.len().saturating_add(text.len()) > MAX_TRACKED_BYTES {
            self.truncated = true;
            return;
        }
        self.emitted.push_str(text);
    }
}

/// Per-run state machine reconciling assistant text streams across in-turn provider retries.
#[derive(Debug, Default)]
pub struct StreamRetryRecovery {
    retry_seen: bool,
    streams: Vec<TrackedStream>,
    /// Messages whose text nobody sees ([Self::ignore_stream]).
    ignored: Vec<ItemId>,
}

impl StreamRetryRecovery {
    /// Record that the active turn entered a provider retry (`EngineEvent::ProviderRetry`).
    ///
    /// Transitions every uncompleted assistant stream with emitted text to `AwaitingRetry` (and
    /// drops any unemitted speculative prefix buffer from an earlier failed retry attempt).
    pub fn on_provider_retry(&mut self) {
        self.retry_seen = true;
        self.streams
            .retain(|s| !matches!(s.state, StreamState::BufferedAgainstPrior { .. }));
        for stream in &mut self.streams {
            if !stream.emitted.is_empty() && !stream.truncated {
                stream.state = StreamState::AwaitingRetry { replay_matched: 0 };
            }
        }
    }

    /// Never track this message: a bot's working note. A cut one would be stored without its phase
    /// and then read as an answer.
    pub fn ignore_stream(&mut self, item_id: &ItemId) {
        if !self.ignored.contains(item_id) {
            self.ignored.push(item_id.clone());
        }
    }

    /// Process an incoming assistant text delta (`TextDelta` or `ContentDelta(AssistantText)`).
    pub fn on_assistant_delta(&mut self, item_id: &ItemId, delta: &str) -> DeltaPlan {
        if delta.is_empty() || self.ignored.contains(item_id) {
            return DeltaPlan::default();
        }
        if let Some(idx) = self.streams.iter().position(|s| &s.item_id == item_id) {
            return self.on_existing_stream_delta(idx, delta);
        }

        // New `ItemId`: fast path when no pre-retry stream is waiting.
        if !self.retry_seen || self.latest_awaiting_retry_idx().is_none() {
            self.push_stream(TrackedStream {
                item_id: item_id.clone(),
                emitted: String::new(),
                truncated: false,
                state: StreamState::Active,
            });
            if let Some(s) = self.streams.last_mut() {
                s.append_emitted(delta);
            }
            return DeltaPlan {
                retire_streams: Vec::new(),
                emit_text: Some(delta.to_owned()),
            };
        }

        // New `ItemId` arriving after `ProviderRetry` while a prior stream awaits reconciliation.
        let prior_idx = self.latest_awaiting_retry_idx().unwrap_or(0);
        let prior_id = self.streams[prior_idx].item_id.clone();
        let prior_text = self.streams[prior_idx].emitted.clone();

        if delta.starts_with(&prior_text) {
            // Immediate full superseding replay: retire prior and emit full new text on new item.
            let retired = self.retire_prior(prior_idx);
            let mut stream = TrackedStream {
                item_id: item_id.clone(),
                emitted: String::new(),
                truncated: false,
                state: StreamState::Active,
            };
            stream.append_emitted(delta);
            self.push_stream(stream);
            return DeltaPlan {
                retire_streams: vec![retired],
                emit_text: Some(delta.to_owned()),
            };
        }

        if prior_text.starts_with(delta) {
            // Strict prefix match of `prior_text`: buffer until we overtake or diverge so live UI
            // never shows duplicate paragraphs and retry exhaustion keeps the fuller `prior`.
            self.push_stream(TrackedStream {
                item_id: item_id.clone(),
                emitted: String::new(),
                truncated: false,
                state: StreamState::BufferedAgainstPrior {
                    prior_id,
                    buffered: delta.to_owned(),
                },
            });
            return DeltaPlan::default();
        }

        // Non-prefix start on new `ItemId`: check suffix-prefix boundary continuation against prior.
        let overlap = suffix_prefix_boundary_overlap(&prior_text, delta);
        let emit = &delta[overlap..];
        let mut stream = TrackedStream {
            item_id: item_id.clone(),
            emitted: String::new(),
            truncated: false,
            state: StreamState::Active,
        };
        stream.append_emitted(emit);
        self.push_stream(stream);
        DeltaPlan {
            retire_streams: Vec::new(),
            emit_text: (!emit.is_empty()).then(|| emit.to_owned()),
        }
    }

    fn on_existing_stream_delta(&mut self, idx: usize, delta: &str) -> DeltaPlan {
        enum Transition {
            PlainEmit,
            SameItemAwaiting { replay_matched: usize },
            BufferedAgainst { prior_id: ItemId },
        }
        let transition = match &self.streams[idx].state {
            StreamState::Active | StreamState::Reconciled { .. } => Transition::PlainEmit,
            StreamState::AwaitingRetry { replay_matched } => Transition::SameItemAwaiting {
                replay_matched: *replay_matched,
            },
            StreamState::BufferedAgainstPrior { prior_id, .. } => Transition::BufferedAgainst {
                prior_id: prior_id.clone(),
            },
        };

        match transition {
            Transition::PlainEmit => {
                self.streams[idx].append_emitted(delta);
                DeltaPlan {
                    retire_streams: Vec::new(),
                    emit_text: Some(delta.to_owned()),
                }
            }
            Transition::SameItemAwaiting { replay_matched } => {
                self.reconcile_same_item_delta(idx, replay_matched, delta)
            }
            Transition::BufferedAgainst { prior_id } => {
                self.reconcile_buffered_new_item_delta(idx, &prior_id, delta)
            }
        }
    }

    fn reconcile_same_item_delta(
        &mut self,
        idx: usize,
        replay_matched: usize,
        delta: &str,
    ) -> DeltaPlan {
        let stream = &mut self.streams[idx];
        let prior_len = stream.emitted.len();
        let remaining = &stream.emitted[replay_matched..];

        if remaining.starts_with(delta) {
            // Chunk still matches the already-emitted pre-retry prefix.
            let next_matched = replay_matched + delta.len();
            if next_matched == prior_len {
                stream.state = StreamState::Reconciled {
                    pre_retry_len: prior_len,
                };
            } else {
                stream.state = StreamState::AwaitingRetry {
                    replay_matched: next_matched,
                };
            }
            return DeltaPlan::default();
        }

        if let Some(suffix) = delta.strip_prefix(remaining) {
            // Chunk finishes matching the pre-retry prefix and advances into new text.
            stream.append_emitted(suffix);
            stream.state = StreamState::Reconciled {
                pre_retry_len: prior_len,
            };
            return DeltaPlan {
                retire_streams: Vec::new(),
                emit_text: (!suffix.is_empty()).then(|| suffix.to_owned()),
            };
        }

        // Diverged from full-prefix replay: recover any previously absorbed prefix bytes into
        // `candidate` so zero post-retry bytes are dropped, then check suffix-prefix boundary
        // overlap against `stream.emitted`.
        let candidate = if replay_matched > 0 {
            format!("{}{}", &stream.emitted[..replay_matched], delta)
        } else {
            delta.to_owned()
        };
        let overlap = suffix_prefix_boundary_overlap(&stream.emitted, &candidate);
        let tail = &candidate[overlap..];
        if tail.is_empty() {
            stream.state = StreamState::Reconciled {
                pre_retry_len: prior_len,
            };
            return DeltaPlan::default();
        }

        let out = if overlap == 0 && needs_paragraph_separator(&stream.emitted, tail) {
            format!("\n\n{tail}")
        } else {
            tail.to_owned()
        };
        stream.append_emitted(&out);
        stream.state = StreamState::Reconciled {
            pre_retry_len: prior_len,
        };
        DeltaPlan {
            retire_streams: Vec::new(),
            emit_text: Some(out),
        }
    }

    fn reconcile_buffered_new_item_delta(
        &mut self,
        idx: usize,
        prior_id: &ItemId,
        delta: &str,
    ) -> DeltaPlan {
        let prior_idx = self.streams.iter().position(|s| &s.item_id == prior_id);
        let prior_text = prior_idx.map(|i| self.streams[i].emitted.clone());

        let combined = match &mut self.streams[idx].state {
            StreamState::BufferedAgainstPrior { buffered, .. } => {
                if buffered.len().saturating_add(delta.len()) <= MAX_TRACKED_BYTES {
                    buffered.push_str(delta);
                    buffered.clone()
                } else {
                    let mut out = std::mem::take(buffered);
                    out.push_str(delta);
                    out
                }
            }
            _ => delta.to_owned(),
        };

        let Some(prior_text) = prior_text else {
            self.streams[idx].state = StreamState::Active;
            self.streams[idx].append_emitted(&combined);
            return DeltaPlan {
                retire_streams: Vec::new(),
                emit_text: Some(combined),
            };
        };

        if combined.starts_with(&prior_text) {
            // New item overtook prior: retire prior cleanly and flush full new text.
            let retired = prior_id.clone();
            self.streams[idx].state = StreamState::Active;
            self.streams[idx].append_emitted(&combined);
            self.streams.retain(|s| &s.item_id != prior_id);
            return DeltaPlan {
                retire_streams: vec![retired],
                emit_text: Some(combined),
            };
        }

        if prior_text.starts_with(&combined) && combined.len() <= MAX_TRACKED_BYTES {
            // Still strictly matching a prefix of prior; keep buffering.
            return DeltaPlan::default();
        }

        // Diverged from prior prefix: preserve prior and emit deduplicated continuation on new item.
        let overlap = suffix_prefix_boundary_overlap(&prior_text, &combined);
        let emit = &combined[overlap..];
        self.streams[idx].state = StreamState::Active;
        self.streams[idx].append_emitted(emit);
        DeltaPlan {
            retire_streams: Vec::new(),
            emit_text: (!emit.is_empty()).then(|| emit.to_owned()),
        }
    }

    /// Reconcile a completed assistant message item against tracked pre-retry partial state.
    pub fn on_assistant_completed(
        &mut self,
        item_id: &ItemId,
        completed_text: &str,
    ) -> CompletionPlan {
        let mut plan = CompletionPlan::default();

        // First handle the tracked entry for `item_id` itself, if any.
        let own = self
            .streams
            .iter()
            .position(|s| &s.item_id == item_id)
            .map(|i| self.streams.remove(i));

        if let Some(stream) = own {
            match stream.state {
                StreamState::AwaitingRetry { .. } => {
                    if completed_text.trim().is_empty() && !stream.emitted.trim().is_empty() {
                        plan.reconciled_text = Some(stream.emitted);
                        plan.restored_from_partial = true;
                        return plan;
                    }
                    if !stream.emitted.trim().is_empty()
                        && !completed_text.starts_with(&stream.emitted)
                    {
                        let merged = merge_prior_and_completion(&stream.emitted, completed_text);
                        if merged != completed_text {
                            plan.reconciled_text = Some(merged);
                        }
                    }
                }
                StreamState::Reconciled { pre_retry_len } => {
                    if completed_text.trim().is_empty() && !stream.emitted.trim().is_empty() {
                        plan.reconciled_text = Some(stream.emitted);
                        plan.restored_from_partial = true;
                        return plan;
                    }
                    if pre_retry_len <= stream.emitted.len()
                        && stream.emitted.is_char_boundary(pre_retry_len)
                    {
                        let pre_retry = &stream.emitted[..pre_retry_len];
                        if !pre_retry.trim().is_empty() && !completed_text.starts_with(pre_retry) {
                            let merged = merge_prior_and_completion(pre_retry, completed_text);
                            if merged != completed_text {
                                plan.reconciled_text = Some(merged);
                            }
                        }
                    }
                }
                StreamState::BufferedAgainstPrior { prior_id, .. } => {
                    if let Some(p_idx) = self.streams.iter().position(|s| s.item_id == prior_id) {
                        let prior = self.streams.remove(p_idx);
                        if completed_text.trim().is_empty() && !prior.emitted.trim().is_empty() {
                            plan.retire_streams.push(prior.item_id);
                            plan.reconciled_text = Some(prior.emitted);
                            plan.restored_from_partial = true;
                            return plan;
                        }
                        if completed_text.starts_with(&prior.emitted) {
                            plan.retire_streams.push(prior.item_id);
                            return plan;
                        }
                        if prior.emitted.starts_with(completed_text) {
                            // Completed item is a shorter prefix of the richer prior text: keep
                            // the richer text cleanly without duplicating.
                            plan.retire_streams.push(prior.item_id);
                            plan.reconciled_text = Some(prior.emitted);
                            return plan;
                        }
                        let overlap =
                            suffix_prefix_boundary_overlap(&prior.emitted, completed_text);
                        plan.flush_partials.push(PreservedPartial {
                            item_id: prior.item_id,
                            text: prior.emitted,
                        });
                        if overlap > 0 {
                            plan.reconciled_text = Some(completed_text[overlap..].to_owned());
                        }
                        return plan;
                    }
                }
                StreamState::Active => {
                    if self.retry_seen
                        && completed_text.trim().is_empty()
                        && !stream.emitted.trim().is_empty()
                    {
                        plan.reconciled_text = Some(stream.emitted);
                        plan.restored_from_partial = true;
                    }
                }
            }
        }

        // Next reconcile any lingering uncompleted pre-retry streams from earlier attempts.
        if !self.retry_seen {
            return plan;
        }
        let awaiting_indices: Vec<usize> = self
            .streams
            .iter()
            .enumerate()
            .filter_map(|(i, s)| matches!(s.state, StreamState::AwaitingRetry { .. }).then_some(i))
            .collect();
        if awaiting_indices.is_empty() {
            return plan;
        }

        let mut remaining_text = plan
            .reconciled_text
            .clone()
            .unwrap_or_else(|| completed_text.to_owned());
        let mut text_changed = plan.reconciled_text.is_some();

        // Remove in reverse index order, then restore chronological order for flushes.
        let mut priors: Vec<TrackedStream> = awaiting_indices
            .into_iter()
            .rev()
            .map(|i| self.streams.remove(i))
            .collect();
        priors.reverse();

        for prior in priors {
            if prior.emitted.trim().is_empty() {
                plan.retire_streams.push(prior.item_id);
                continue;
            }
            if remaining_text.starts_with(&prior.emitted) {
                plan.retire_streams.push(prior.item_id);
            } else if prior.emitted.starts_with(&remaining_text) && !remaining_text.is_empty() {
                plan.retire_streams.push(prior.item_id);
                remaining_text = prior.emitted;
                text_changed = true;
            } else {
                let overlap = suffix_prefix_boundary_overlap(&prior.emitted, &remaining_text);
                plan.flush_partials.push(PreservedPartial {
                    item_id: prior.item_id,
                    text: prior.emitted,
                });
                if overlap > 0 {
                    remaining_text = remaining_text[overlap..].to_owned();
                    text_changed = true;
                }
            }
        }

        if text_changed {
            plan.reconciled_text = Some(remaining_text);
        }
        plan
    }

    /// Reconcile an active `TurnItem` in place if it is an `AssistantMessage`, returning
    /// `(retired_stream_ids, flushed_partial_items)` for the caller to finish and prepend.
    pub fn reconcile_assistant_item(
        &mut self,
        thread_id: &ThreadId,
        run_id: &RunId,
        turn_id: &str,
        item: &mut TurnItem,
        now_fn: impl FnOnce() -> String,
    ) -> (Vec<ItemId>, Vec<ItemCompleted>) {
        let TurnItemBody::AssistantMessage { text, .. } = &mut item.body else {
            return (Vec::new(), Vec::new());
        };
        let plan = self.on_assistant_completed(&item.id, text);
        let flushed = if plan.flush_partials.is_empty() {
            Vec::new()
        } else {
            let now = now_fn();
            plan.flush_partials
                .into_iter()
                .map(|p| p.into_item_completed(thread_id, run_id, turn_id, &now))
                .collect()
        };
        if let Some(reconciled) = plan.reconciled_text {
            *text = reconciled;
        }
        if plan.restored_from_partial {
            item.status = TurnItemStatus::Interrupted;
        }
        (plan.retire_streams, flushed)
    }

    /// Reconcile unfinished streams right before `finish_run` collects `unfinished_streams`.
    ///
    /// Returns redundant stream IDs that should be retired via `stream_done` so retry exhaustion
    /// keeps the richest partial response without writing duplicate cut-off items.
    pub fn unfinished_retirements(&mut self) -> Vec<ItemId> {
        let mut retire = Vec::new();
        // Buffered speculative streams were never emitted live (or strictly duplicate a richer
        // prior stream), so always drop them cleanly on run end.
        self.streams.retain(|s| {
            if matches!(s.state, StreamState::BufferedAgainstPrior { .. }) {
                retire.push(s.item_id.clone());
                false
            } else {
                true
            }
        });

        // If any unfinished stream's text is a prefix of another unfinished stream's text (e.g.
        // multi-retry partial overlap across two ItemIds), retire the strictly shorter duplicate.
        let mut redundant = vec![false; self.streams.len()];
        for i in 0..self.streams.len() {
            if self.streams[i].emitted.trim().is_empty() {
                continue;
            }
            for j in 0..self.streams.len() {
                if i == j || redundant[j] {
                    continue;
                }
                let a = &self.streams[i].emitted;
                let b = &self.streams[j].emitted;
                if b.starts_with(a) && (b.len() > a.len() || i < j) {
                    redundant[i] = true;
                    break;
                }
            }
        }
        let mut kept = Vec::with_capacity(self.streams.len());
        for (idx, stream) in self.streams.drain(..).enumerate() {
            if redundant[idx] {
                retire.push(stream.item_id);
            } else {
                kept.push(stream);
            }
        }
        self.streams = kept;
        retire
    }

    fn latest_awaiting_retry_idx(&self) -> Option<usize> {
        self.streams
            .iter()
            .rposition(|s| matches!(s.state, StreamState::AwaitingRetry { .. }))
    }

    fn retire_prior(&mut self, idx: usize) -> ItemId {
        self.streams.remove(idx).item_id
    }

    fn push_stream(&mut self, stream: TrackedStream) {
        if self.streams.len() >= MAX_TRACKED_STREAMS {
            self.streams.remove(0);
        }
        self.streams.push(stream);
    }
}

/// Longest suffix of `prior` that equals a prefix of `next`, restricted to UTF-8 char boundaries
/// that start at byte 0 or immediately after whitespace, and have at least
/// [`MIN_BOUNDARY_OVERLAP_CHARS`] characters (unless matching the entire `prior`).
pub fn suffix_prefix_boundary_overlap(prior: &str, next: &str) -> usize {
    if prior.is_empty() || next.is_empty() {
        return 0;
    }
    let max_len = prior.len().min(next.len());
    let start_floor = prior.len().saturating_sub(max_len);
    for (idx, _) in prior.char_indices() {
        if idx < start_floor {
            continue;
        }
        // Only consider byte 0 or a word/line boundary (preceded by whitespace).
        if idx > 0 {
            let Some(prev) = prior[..idx].chars().next_back() else {
                continue;
            };
            if !prev.is_whitespace() {
                continue;
            }
        }
        let candidate = &prior[idx..];
        if !next.starts_with(candidate) {
            continue;
        }
        let char_len = candidate.chars().count();
        if idx == 0 || char_len >= MIN_BOUNDARY_OVERLAP_CHARS {
            return candidate.len();
        }
    }
    0
}

fn needs_paragraph_separator(prior: &str, next: &str) -> bool {
    let Some(last) = prior.chars().next_back() else {
        return false;
    };
    let Some(first) = next.chars().next() else {
        return false;
    };
    if last.is_whitespace() || first.is_whitespace() {
        return false;
    }
    !matches!(first, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
}

fn merge_prior_and_completion(prior: &str, completion: &str) -> String {
    if completion.trim().is_empty() {
        return prior.to_owned();
    }
    if completion.starts_with(prior) {
        return completion.to_owned();
    }
    if prior.starts_with(completion) {
        return prior.to_owned();
    }
    let overlap = suffix_prefix_boundary_overlap(prior, completion);
    let tail = &completion[overlap..];
    if tail.is_empty() {
        return prior.to_owned();
    }
    if overlap == 0 && needs_paragraph_separator(prior, tail) {
        format!("{prior}\n\n{tail}")
    } else {
        format!("{prior}{tail}")
    }
}
