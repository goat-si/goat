//! UniFFI value types (`Ffi*` prefix avoids Swift module symbol collisions) and error enum for
//! `FeedReducerHandle` and `RowProjectorHandle`.

/// Error returned by `RowProjectorHandle` calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum RowProjectorError {
    #[error("invalid row {id:?}: {reason}")]
    InvalidRow { id: String, reason: String },
    #[error("duplicate row id {id:?}")]
    DuplicateRow { id: String },
    #[error("duplicate section {key:?}")]
    DuplicateSection { key: String },
    #[error("change batch from {got}, expected {expected}")]
    ChangeGap { expected: u64, got: u64 },
    #[error("append does not continue {item_id:?}")]
    TextMismatch { item_id: String },
    #[error("{pending} core changes not drained")]
    PendingChanges { pending: u64 },
    #[error("scope removed")]
    ScopeRemoved,
    #[error("batch payload exceeds FFI limit: {reason}")]
    BatchTooLarge { reason: String },
    #[error("an internal panic poisoned the handle; rebuild it and resync")]
    Poisoned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFeedRowKind {
    User,
    Assistant,
    Reasoning,
    Tool,
    Diff,
    Plan,
    Approval,
    Subagent,
    Artifact,
    Media,
    Status,
    Separator,
    BotActivity,
    HtmlRender,
    McpApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTextLaneName {
    Text,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkStatus {
    Running,
    Waiting,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStatusTone {
    Info,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlanItemState {
    Pending,
    Active,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaItemKind {
    Image,
    Video,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiTextLane {
    pub base: u64,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiMessageAction {
    pub id: String,
    pub label: String,
    pub symbol: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlanItem {
    pub text: String,
    pub state: FfiPlanItemState,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaItem {
    pub id: String,
    pub kind: FfiMediaItemKind,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum FfiRowBody {
    User {
        pending: Option<bool>,
        timestamp: Option<String>,
        meta: Option<String>,
        actions: Option<Vec<FfiMessageAction>>,
    },
    Assistant {
        streaming: Option<bool>,
        model: Option<String>,
        meta: Option<String>,
        actions: Option<Vec<FfiMessageAction>>,
    },
    Reasoning {
        collapsed: Option<bool>,
        label: Option<String>,
    },
    Tool {
        title: String,
        status: FfiWorkStatus,
        summary: Option<String>,
        collapsed: Option<bool>,
        finished: Option<bool>,
    },
    Diff {
        path: String,
        additions: u64,
        deletions: u64,
        turn_id: Option<String>,
    },
    Plan {
        title: String,
        items: Vec<FfiPlanItem>,
    },
    Approval {
        request_id: String,
        title: String,
        detail: Option<String>,
        command: Option<String>,
        decisions: Vec<FfiApprovalDecision>,
        labels: Vec<String>,
        resolved: Option<bool>,
    },
    Subagent {
        thread_id: String,
        title: String,
        status: FfiWorkStatus,
        detail: Option<String>,
        can_steer: Option<bool>,
        steer_label: Option<String>,
    },
    Artifact {
        artifact_id: String,
        title: String,
        subtitle: Option<String>,
        template_id: Option<String>,
        template_label: Option<String>,
    },
    Media {
        items: Vec<FfiMediaItem>,
    },
    Status {
        tone: FfiStatusTone,
    },
    Separator {
        label: String,
    },
    BotActivity {
        thread_id: String,
        title: String,
        status: FfiWorkStatus,
        machine: Option<String>,
        detail: Option<String>,
    },
    HtmlRender {
        uri: String,
        title: String,
        height: f64,
        preload_script: Option<String>,
        theme_script: Option<String>,
        restore_label: Option<String>,
    },
    McpApp {
        title: String,
        app_uri: String,
        document: String,
        frame_domains: Vec<String>,
        height: f64,
        restore_label: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiFeedRow {
    pub id: String,
    pub body: FfiRowBody,
    pub text: Option<FfiTextLane>,
    pub output: Option<FfiTextLane>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
pub enum FfiRowOp {
    Insert {
        after_id: Option<String>,
        rows: Vec<FfiFeedRow>,
    },
    AppendText {
        id: String,
        lane: FfiTextLaneName,
        offset: u64,
        text: String,
        base: u64,
    },
    ReplaceText {
        id: String,
        lane: FfiTextLaneName,
        base: u64,
        text: String,
    },
    UpdateItem {
        row: FfiFeedRow,
    },
    Remove {
        ids: Vec<String>,
    },
    ResetWindow {
        rows: Vec<FfiFeedRow>,
    },
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
pub enum FfiRowOpInput {
    Valid { op: FfiRowOp },
    Invalid,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiRowBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<FfiRowOp>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiRowBatchInput {
    pub header_valid: bool,
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<FfiRowOpInput>,
    pub has_more: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRowBatchRejection {
    RevisionGap,
    OffsetMismatch,
    UnknownId,
    DuplicateId,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiRowBatchDiff {
    pub reset: bool,
    pub inserted: Vec<String>,
    pub removed: Vec<String>,
    pub reloaded: Vec<String>,
    pub updated: Vec<String>,
    pub text: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiRowPosition {
    pub id: String,
    pub position: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiTextLaneUpdate {
    pub id: String,
    pub lane: FfiTextLaneName,
    pub position: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTextLaneDelta {
    Append {
        id: String,
        lane: FfiTextLaneName,
        position: u32,
        text: String,
        base: u64,
    },
    Replace {
        id: String,
        lane: FfiTextLaneName,
        position: u32,
        base: u64,
        value: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiFeedViewCommands {
    pub reset: bool,
    pub structural: bool,
    pub reset_forgotten_ids: Vec<String>,
    pub reset_kind_changed_ids: Vec<String>,
    pub reset_kept_same_kind_count: u32,
    pub reset_removed_positions_desc: Vec<u32>,
    pub reset_inserted_positions_asc: Vec<FfiRowPosition>,
    pub reset_rebound_positions_asc: Vec<u32>,
    pub removed_positions_desc: Vec<u32>,
    pub inserted_positions_asc: Vec<FfiRowPosition>,
    pub updated_positions: Vec<FfiRowPosition>,
    pub text_updates: Vec<FfiTextLaneUpdate>,
    pub prepended: bool,
    pub changes_content_size: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiFeedAppliedBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub diff: FfiRowBatchDiff,
    pub commands: FfiFeedViewCommands,
    pub reset_rows: Vec<FfiFeedRow>,
    pub ordered_ids: Vec<String>,
    pub changed_rows: Vec<FfiFeedRow>,
    pub text_deltas: Vec<FfiTextLaneDelta>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
pub enum FfiFeedApplyOutcome {
    Applied {
        batch: FfiFeedAppliedBatch,
    },
    Rejected {
        reason: FfiRowBatchRejection,
        op_index: i32,
        revision: u64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectorOptions {
    pub markdown: bool,
    pub show_unlisted_replies: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveBinding {
    pub source_thread: String,
    pub item_id: String,
    pub run_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiEntryRow {
    pub key: String,
    pub body: FfiRowBody,
    pub text: Option<FfiTextLane>,
    pub output: Option<FfiTextLane>,
    pub live: Option<FfiLiveBinding>,
    pub hide_while_blank: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiFollowTitle {
    pub environment_id: String,
    pub thread_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
pub enum FfiFeedEntry {
    Row {
        row: FfiEntryRow,
    },
    ChildCards {
        parent_thread_id: String,
        steer_label: Option<String>,
    },
    ChildCard {
        parent_thread_id: String,
        thread_id: String,
        node_id: Option<String>,
        steer_label: Option<String>,
    },
    FollowedThreads {
        bot_id: String,
        titles: Vec<FfiFollowTitle>,
        fallback_title: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiOpCounts {
    pub insert: u64,
    pub append_text: u64,
    pub replace_text: u64,
    pub update_item: u64,
    pub remove: u64,
    pub reset_window: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectorStats {
    pub rows: u64,
    pub streams: u64,
    pub queued_ops: u64,
    pub revision: u64,
    pub ops: FfiOpCounts,
    pub order_diffs: u64,
}

/// Outcome of an atomic `RowProjectorHandle::drain_into_store` step.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
pub enum FfiDrainOutcome {
    /// Nothing was queued in the projector.
    Empty,
    /// The drained batch was accepted and committed by the store.
    Applied { batch: FfiFeedAppliedBatch },
    /// The drained batch was refused by the store; the projector immediately reset its window to
    /// `revision` inside the same transaction so the next drain recovers cleanly.
    RejectedAndReset {
        reason: FfiRowBatchRejection,
        op_index: i32,
        revision: u64,
    },
}
