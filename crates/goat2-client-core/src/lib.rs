//! GOAT 2 client projection core: the pure, deterministic reducer for live item text that every
//! client applies to `text_append` frames, in Rust, for the native mobile shell (Part 12).
//!
//! It is a port of `packages/goat2-client/src/threadSync.ts` (`appendStream`, `keepTail`,
//! `applyTextAppendUpdate`, `finishToolOutputMap`) and of the stream handling in
//! `packages/client-runtime/src/goat2/threadProjection.ts`, kept equal by shared golden vectors
//! (`tests/fixtures/thread-stream.json`, replayed here and in `threadSync.test.ts`). Offsets are
//! UTF-16 code units, as on the wire (`crates/goat2-host-ws/src/ws/streams.rs`).
//!
//! No I/O, clocks, threads or async: state changes only through [ClientCore] calls, and every change
//! is queued as a revisioned [Change] the UI drains in batches ([ClientCore::drain_changes]). The data
//! types a client exchanges ([ThreadKey], [StreamScope], [ItemKey], [TextAppendInput], [LogEvent],
//! [AppendOutcome], [Change], [ChangeBatch] and the snapshots) are owned, flat records and enums with
//! fixed-width integers, ready for UniFFI; the binding layer (P12-8) holds [ClientCore] behind a lock
//! and passes owned arguments. [Utf16Text] and [decide_append] are Rust-side helpers, not part of
//! that interface.
//!
//! [indexes] holds the incremental child-card and follower indexes ([CardIndexes]), a port of the
//! child-card indexes of the phone's former TypeScript runtime, held to its behaviour by
//! golden vectors (`tests/fixtures/card-indexes.json`).
//!
//! [thread_window] holds the rules for opening a thread: joining a saved page with the host's, and how much to ask for.
//!
//! [projection] turns both, plus the caller's structural row list, into revisioned row batches for the native thread
//! feed (`apps/mobile/modules/goat-thread-feed`): [RowProjector], one per scope.

pub mod activity;
pub mod batcher;
pub mod card_sync_cursor;
pub mod changes;
pub mod cloud_auth;
pub mod composer;
pub mod composer_subagent;
pub mod contract_verify;
pub mod contracts;
pub mod cursor;
pub mod diagnostics;
pub mod domains;
pub mod feed_projection;
pub mod fleet_projector;
pub mod inbox_requests;
pub mod indexes;
pub mod ingest;
pub mod inline_marks;
pub mod internal_delivery;
pub mod links;
pub mod mobile_ui_contracts;
pub mod notifications;
pub mod outbox_delivery;
pub mod pipeline;
pub mod preferences;
pub mod projection;
pub mod prompt_suggestions;
pub mod quoted_reply;
pub mod routing;
pub mod rpc;
pub mod scope;
pub mod steer_order;
pub mod stream;
pub mod supervisor;
pub mod text_util;
pub mod thread_control;
pub mod thread_window;
pub mod usage_omitted;
pub mod workspace;

pub use batcher::{BatcherStats, CoalescedBatch, CoalescedFrameBatcher};
pub use card_sync_cursor::{
    MAX_CARD_CURSOR_JSON_BYTES, MAX_CARD_CURSOR_REMOTES, apply_cards_caught_up_cursor,
    card_cursors_semantically_equal, drop_remote_from_card_cursor, sanitize_subscribe_cards_params,
};
pub use changes::{CHANGE_OVERHEAD_BYTES, Change, ChangeBatch};
pub use contracts::{
    AppLifecyclePhase, ClientSurface, CoreContractError, DEFAULT_DRAIN_BATCH_BYTES,
    DpopPublicKeyJwk, DpopSigner, DpopSignerError, ES256_COMPACT_SIGNATURE_LEN, RpcErrorPayload,
    RpcRequestSpec, RpcResponseEnvelope, SecretStore, SecretStoreError,
};
pub use cursor::{EventLogCursor, ThreadCursor, Utf16Text, utf16_len};
pub use fleet_projector::{FleetChange, FleetCounts, FleetDeltaProjector, FleetMachineEntry};
pub use indexes::{
    CardIndexes, CardKey, CardQueryCursor, CardQueryFilter, ChildCard, ChildCardsPage,
    ChildCardsSummary, FollowedThread, FollowedThreadKey, HeldCard, IndexNotifications, IndexSizes,
    LaunchedBy, LauncherCardSummary, MAX_CHILD_CARDS_PAGE, MAX_SHELL_CARDS_PAGE,
    MachineCardSummary, NodeCardCount, PRIORITY_FLAG_ACTIVE_OVERRIDE, PRIORITY_FLAG_NEEDS_YOU,
    PRIORITY_FLAG_PINNED, PRIORITY_FLAG_PROVIDER_WAIT, PRIORITY_FLAG_REMOTE_DELEGATED,
    PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD, PRIORITY_FLAG_WOKE, PRIORITY_RESCUE_MASK,
    ProjectRootSummary, ResolvedCardMetadata, ShellCardKey, ShellCardRecord, ShellCardsPage,
    ShellSummary, card_child_sort_rank, card_is_priority, effective_priority_flags,
    select_child_cards,
};
pub use projection::{
    DrainBoundsError, DrainLimits, EntryRow, FeedAppliedBatch, FeedApplyOutcome, FeedEntry,
    FeedReducer, FeedRow, FeedRowKind, FeedViewCommands, LiveBinding, MessageAction,
    ProjectionError, ProjectorOptions, RowBatch, RowBatchDiff, RowBatchInput, RowBatchRejection,
    RowBody, RowOp, RowOpInput, RowPosition, RowProjector, TextLane, TextLaneDelta, TextLaneName,
    TextLaneUpdate,
};
pub use prompt_suggestions::{
    MAX_PROMPT_SUGGESTION_FRAME_BYTES, MAX_TRACKED_PROMPT_SUGGESTION_THREADS,
    PROMPT_SUGGESTION_MAX_UTF16, PromptSuggestionApplyResult, PromptSuggestionKey,
    PromptSuggestionRecord, PromptSuggestionStore, normalize_prompt_suggestion_key,
    parse_prompt_suggestion_value, prompt_suggestion_text_fits,
};
pub use scope::{ItemKey, StreamLane, StreamScope, ThreadKey};
pub use stream::{
    AppendDecision, AppendOutcome, COMMAND_OUTPUT_TAIL_UTF16, DEFAULT_LINE_WINDOW,
    EXPANDED_LINE_WINDOW, FINISHED_OUTPUTS_KEPT, LogEvent, StreamKind, TextAppendInput,
    TextSnapshot, ToolOutputSnapshot, decide_append,
};

use changes::ChangeQueue;
use std::collections::BTreeMap;
use stream::ThreadStreams;

/// What a cursor update meant for the source thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorOutcome {
    /// The scope is not held or does not take frames from that thread.
    Ignored,
    /// The first cursor seen for the thread.
    First,
    /// Same epoch, no newer seq.
    Same,
    /// Same epoch, newer seq.
    Advanced,
    /// A new epoch: the host rewrote the log, so everything held for the thread was dropped.
    EpochChanged,
}

#[derive(Debug, Default)]
struct SourceState {
    cursor: Option<ThreadCursor>,
    streams: Option<ThreadStreams>,
}

/// Every scope a client holds, and the queue of changes not yet drained.
#[derive(Debug)]
pub struct ClientCore {
    scopes: BTreeMap<StreamScope, BTreeMap<String, SourceState>>,
    changes: ChangeQueue,
    line_window: u64,
}

impl Default for ClientCore {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientCore {
    /// An empty core holding [DEFAULT_LINE_WINDOW] log lines per thread.
    pub fn new() -> Self {
        Self::with_line_window(DEFAULT_LINE_WINDOW)
    }

    /// An empty core holding `line_window` log lines per thread (at least one).
    pub fn with_line_window(line_window: u64) -> Self {
        Self {
            scopes: BTreeMap::new(),
            changes: ChangeQueue::default(),
            line_window: line_window.max(1),
        }
    }

    /// Start holding `scope`. Frames for a scope that is not held are ignored, so a late frame never
    /// brings back a removed scope. Returns false when it was already held.
    pub fn open_scope(&mut self, scope: &StreamScope) -> bool {
        if self.scopes.contains_key(scope) {
            return false;
        }
        self.scopes.insert(scope.clone(), BTreeMap::new());
        true
    }

    /// Stop holding `scope` and forget its state (queues `ScopeRemoved`).
    pub fn remove_scope(&mut self, scope: &StreamScope) -> bool {
        if self.scopes.remove(scope).is_none() {
            return false;
        }
        self.changes.push(Change::ScopeRemoved {
            scope: scope.clone(),
        });
        true
    }

    /// Remove every scope opened under another account generation (after an account switch).
    /// Returns how many were removed.
    pub fn retain_account_generation(&mut self, account_generation: u64) -> u64 {
        let stale: Vec<StreamScope> = self
            .scopes
            .keys()
            .filter(|scope| scope.account_generation() != account_generation)
            .cloned()
            .collect();
        for scope in &stale {
            self.remove_scope(scope);
        }
        stale.len() as u64
    }

    /// The scopes held, in order.
    pub fn scopes(&self) -> Vec<StreamScope> {
        self.scopes.keys().cloned().collect()
    }

    fn source(&mut self, scope: &StreamScope, source_thread: &str) -> Option<&mut SourceState> {
        if !scope.accepts(source_thread) {
            return None;
        }
        let sources = self.scopes.get_mut(scope)?;
        Some(sources.entry(source_thread.to_owned()).or_default())
    }

    fn streams(&mut self, scope: &StreamScope, source_thread: &str) -> Option<&mut ThreadStreams> {
        let line_window = self.line_window;
        let source = self.source(scope, source_thread)?;
        Some(
            source
                .streams
                .get_or_insert_with(|| ThreadStreams::new(source_thread, line_window)),
        )
    }

    fn held(&self, scope: &StreamScope, source_thread: &str) -> Option<&ThreadStreams> {
        self.scopes.get(scope)?.get(source_thread)?.streams.as_ref()
    }

    fn queue(&mut self, changes: Vec<Change>) {
        for change in changes {
            self.changes.push(change);
        }
    }

    /// How many log lines the thread holds (`EXPANDED_LINE_WINDOW` while a folded turn is expanded).
    pub fn set_line_window(
        &mut self,
        scope: &StreamScope,
        source_thread: &str,
        line_window: u64,
    ) -> bool {
        match self.streams(scope, source_thread) {
            Some(streams) => {
                streams.set_line_window(line_window);
                true
            }
            None => false,
        }
    }

    /// Record the thread's cursor. Call it before applying the frames of that cursor's epoch: a new
    /// epoch drops everything held for the thread first (queues `SourceReset`).
    pub fn observe_cursor(
        &mut self,
        scope: &StreamScope,
        source_thread: &str,
        cursor: ThreadCursor,
    ) -> CursorOutcome {
        let Some(source) = self.source(scope, source_thread) else {
            return CursorOutcome::Ignored;
        };
        let outcome = match &source.cursor {
            None => CursorOutcome::First,
            Some(held) if held.epoch != cursor.epoch => CursorOutcome::EpochChanged,
            Some(held) if cursor.seq > held.seq => CursorOutcome::Advanced,
            Some(_) => CursorOutcome::Same,
        };
        match outcome {
            CursorOutcome::First | CursorOutcome::Advanced => source.cursor = Some(cursor),
            CursorOutcome::EpochChanged => {
                source.cursor = Some(cursor);
                self.reset_source(scope, source_thread);
            }
            CursorOutcome::Same | CursorOutcome::Ignored => {}
        }
        outcome
    }

    /// Forget the thread's lines, live text and tool outputs (`applyThreadReset`; queues
    /// `SourceReset`). Returns false when the scope does not take that thread.
    pub fn reset_source(&mut self, scope: &StreamScope, source_thread: &str) -> bool {
        let Some(streams) = self.streams(scope, source_thread) else {
            return false;
        };
        streams.reset();
        self.changes.push(Change::SourceReset {
            scope: scope.clone(),
            source_thread: source_thread.to_owned(),
        });
        true
    }

    /// Apply one log line of the thread. Returns false when the scope does not take that thread.
    pub fn apply_log_event(
        &mut self,
        scope: &StreamScope,
        source_thread: &str,
        event: &LogEvent,
    ) -> bool {
        let Some(streams) = self.streams(scope, source_thread) else {
            return false;
        };
        let mut out = Vec::new();
        streams.apply_log(scope, event, &mut out);
        self.queue(out);
        true
    }

    /// Apply one `text_append` frame.
    pub fn apply_text_append(
        &mut self,
        scope: &StreamScope,
        frame: &TextAppendInput,
    ) -> AppendOutcome {
        let Some(streams) = self.streams(scope, &frame.source_thread) else {
            return AppendOutcome::Ignored;
        };
        let mut out = Vec::new();
        let outcome = streams.apply_append(scope, frame, &mut out);
        self.queue(out);
        outcome
    }

    /// Mark one unfinished tool output (or all of them) finished under `run_id` (`finishToolOutputMap`).
    pub fn finish_tool_outputs(
        &mut self,
        scope: &StreamScope,
        source_thread: &str,
        run_id: &str,
        item_id: Option<&str>,
    ) -> bool {
        let Some(streams) = self.streams(scope, source_thread) else {
            return false;
        };
        let mut out = Vec::new();
        streams.finish(scope, run_id, item_id, &mut out);
        self.queue(out);
        true
    }

    /// The newest `run.started` the thread holds.
    pub fn newest_run_id(&self, scope: &StreamScope, source_thread: &str) -> Option<String> {
        self.held(scope, source_thread)?
            .newest_run_id()
            .map(str::to_owned)
    }

    /// True while the scope holds live text or an unfinished tool output for the thread's item (a stream it saw
    /// start and that has not ended).
    pub fn holds_live_item(&self, scope: &StreamScope, source_thread: &str, item_id: &str) -> bool {
        self.held(scope, source_thread)
            .is_some_and(|streams| streams.holds_live(item_id))
    }

    /// The thread's live item texts, by item id.
    pub fn texts(&self, scope: &StreamScope, source_thread: &str) -> Vec<TextSnapshot> {
        self.held(scope, source_thread)
            .map(ThreadStreams::texts)
            .unwrap_or_default()
    }

    /// The thread's tool outputs, in the key order JavaScript enumerates them.
    pub fn tool_outputs(
        &self,
        scope: &StreamScope,
        source_thread: &str,
    ) -> Vec<ToolOutputSnapshot> {
        self.held(scope, source_thread)
            .map(ThreadStreams::tool_outputs)
            .unwrap_or_default()
    }

    /// The source threads a scope holds state for.
    pub fn source_threads(&self, scope: &StreamScope) -> Vec<String> {
        self.scopes
            .get(scope)
            .map(|sources| {
                sources
                    .iter()
                    .filter(|(_, s)| s.streams.as_ref().is_some_and(|t| !t.is_empty()))
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The revision of the latest queued change.
    pub fn revision(&self) -> u64 {
        self.changes.revision()
    }

    /// Changes queued and not yet drained.
    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    /// Take the queued changes that fit `byte_budget` (see [changes]).
    pub fn drain_changes(&mut self, byte_budget: u64) -> ChangeBatch {
        self.changes.drain(byte_budget)
    }

    /// Memory pressure (the phone's memory warning or trim signal): compacts the text of every held stream and
    /// releases the spare capacity of the stream maps and the change queue (a burst leaves both sized for its peak).
    /// Nothing held or queued changes, and no change is queued.
    pub fn shrink_to_fit(&mut self) {
        for sources in self.scopes.values_mut() {
            for source in sources.values_mut() {
                if let Some(streams) = source.streams.as_mut() {
                    streams.shrink_to_fit();
                }
            }
        }
        self.changes.shrink_to_fit();
    }
}
