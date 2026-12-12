//! The core's data types, exposed to Swift and Kotlin as they are.
//!
//! Each item below re-declares a `goat2-client-core` type for UniFFI (`#[uniffi::remote]`): the macro emits only
//! the FFI conversions for the imported type, never a second Rust type, and it builds and destructures every
//! field. A field added, removed or renamed in the core therefore fails this crate's build instead of drifting
//! from the bindings.

use goat2_client_core::{
    AppendOutcome, Change, ChangeBatch, CursorOutcome, ItemKey, LogEvent, StreamKind, StreamLane,
    StreamScope, TextAppendInput, TextSnapshot, ThreadCursor, ThreadKey, ToolOutputSnapshot,
};

#[uniffi::remote(Record)]
pub struct ThreadKey {
    pub account_generation: u64,
    pub environment_id: String,
    pub machine_id: Option<String>,
    pub thread_id: String,
}

#[uniffi::remote(Enum)]
pub enum StreamScope {
    Thread {
        key: ThreadKey,
    },
    GoatBot {
        account_generation: u64,
        environment_id: String,
        machine_id: Option<String>,
        bot_id: String,
    },
}

#[uniffi::remote(Record)]
pub struct ItemKey {
    pub source_thread: String,
    pub run_id: Option<String>,
    pub item_id: String,
}

#[uniffi::remote(Enum)]
pub enum StreamLane {
    Text,
    ToolOutput,
}

#[uniffi::remote(Enum)]
pub enum StreamKind {
    AssistantText,
    ReasoningText,
    ReasoningSummaryText,
    PlanText,
    CommandOutput,
    FileChangeOutput,
    WidgetHtml,
    Unknown,
    Other { name: String },
}

#[uniffi::remote(Record)]
pub struct ThreadCursor {
    pub epoch: String,
    pub seq: u64,
}

#[uniffi::remote(Record)]
pub struct TextAppendInput {
    pub source_thread: String,
    pub item_id: String,
    pub offset: u64,
    pub text: String,
    pub replace: bool,
    pub stream_kind: Option<StreamKind>,
}

#[uniffi::remote(Enum)]
pub enum LogEvent {
    RunStarted {
        seq: u64,
        run_id: String,
    },
    ItemCompleted {
        seq: u64,
        run_id: String,
        item_id: String,
        output_persisted: bool,
    },
    RunFinished {
        seq: u64,
        run_id: String,
    },
    Other {
        seq: u64,
    },
}

#[uniffi::remote(Enum)]
pub enum CursorOutcome {
    Ignored,
    First,
    Same,
    Advanced,
    EpochChanged,
}

#[uniffi::remote(Enum)]
pub enum AppendOutcome {
    Ignored,
    Noop,
    Resync,
    ToolOutput {
        item: ItemKey,
        kind: StreamKind,
        base: u64,
        rev: u64,
    },
    Streaming {
        item: ItemKey,
        kind: StreamKind,
        kind_changed: bool,
        first_delta: bool,
    },
}

#[uniffi::remote(Enum)]
pub enum Change {
    TextAppended {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
        kind: StreamKind,
        offset: u64,
        text: String,
        base: u64,
        rev: u64,
    },
    TextReplaced {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
        kind: StreamKind,
        base: u64,
        text: String,
        rev: u64,
    },
    ResyncNeeded {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
    },
    ItemCleared {
        scope: StreamScope,
        item: ItemKey,
        lane: StreamLane,
    },
    ToolOutputFinished {
        scope: StreamScope,
        item: ItemKey,
        finished_run_id: String,
    },
    SourceReset {
        scope: StreamScope,
        source_thread: String,
    },
    ScopeRemoved {
        scope: StreamScope,
    },
}

#[uniffi::remote(Record)]
pub struct ChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<Change>,
    pub has_more: bool,
}

#[uniffi::remote(Record)]
pub struct TextSnapshot {
    pub item: ItemKey,
    pub kind: StreamKind,
    pub base_utf16: u64,
    pub text: String,
}

#[uniffi::remote(Record)]
pub struct ToolOutputSnapshot {
    pub item: ItemKey,
    pub kind: StreamKind,
    pub base: u64,
    pub text: String,
    pub rev: u64,
    pub finished_run_id: Option<String>,
}
