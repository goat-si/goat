//! Typed synchronous UniFFI boundary for the mobile feed reducer (`FeedReducerHandle`) and
//! incremental projector (`RowProjectorHandle`).
//!
//! Design invariants:
//! - **Zero async UniFFI exports**: every constructor, method and free function is synchronous.
//! - **Naming isolation**: all FFI value types carry the `Ffi` prefix so single-module Swift
//!   compilation never collides with `GoatThreadFeedNative` types (`FeedRow`, `TextLane`, etc.).
//! - **Pre-lock hard bounds**: ops, rows, bytes, remove-IDs, nested items and raw JSON size are
//!   checked *before* acquiring any mutex.
//! - **Global acyclic lock order**:
//!   `RowProjectorHandle.inner` (1) -> `FeedReducerHandle.inner` (2) -> `CardIndexes.inner` (3) ->
//!   `ClientCoreEngine.state` (4). No callback is ever invoked while holding a lock.
//! - **Panic & poison safety**: every `Mutex::lock` maps poison to `ClientCoreError::Poisoned` /
//!   `RowProjectorError::Poisoned`; no `unwrap()` or `expect()` on untrusted FFI inputs.

use crate::engine::ClientCoreEngine;
use crate::error::ClientCoreError;
use crate::indexes::CardIndexes;
use goat2_client_core::projection::{
    ApprovalDecision, DrainLimits, EntryRow, FeedAppliedBatch, FeedApplyOutcome, FeedEntry,
    FeedReducer, FeedRow, FeedRowKind, FeedViewCommands, FollowTitle, LiveBinding,
    MAX_SAFE_INTEGER, MediaItem, MediaItemKind, MessageAction, OpCounts, PlanItem, PlanItemState,
    ProjectionError, ProjectorOptions, ProjectorStats, RowBatch, RowBatchDiff, RowBatchInput,
    RowBatchRejection, RowBody, RowOp, RowOpInput, RowPosition, RowProjector, StatusTone, TextLane,
    TextLaneDelta, TextLaneName, TextLaneUpdate, WorkStatus, is_http_url,
    row_fields_payload_metrics, row_payload_metrics,
};
use goat2_client_core::{Change, ChangeBatch, IndexNotifications, StreamScope};
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};

/// Hard FFI cap on operations per row batch.
pub const MAX_ROW_BATCH_OPS: usize = 65_536;
/// Hard FFI cap on total rows carried in one batch or structural entry list.
pub const MAX_ROW_BATCH_ROWS: usize = 65_536;
/// Hard FFI cap on payload bytes per batch, JSON frame, or structural entry list (32 MiB).
pub const MAX_ROW_BATCH_BYTES: usize = 32 * 1024 * 1024;
/// Hard FFI cap on row IDs in a single `remove` operation.
pub const MAX_REMOVE_IDS_PER_OP: usize = 65_536;
/// Hard FFI cap on nested items (`actions`, `items`, `decisions`/`labels`, `frameDomains`) per row.
pub const MAX_NESTED_ITEMS_PER_ROW: usize = 4_096;

const FFI_DRAIN_LIMITS: DrainLimits = DrainLimits {
    max_ops: MAX_ROW_BATCH_OPS,
    max_rows: MAX_ROW_BATCH_ROWS,
    max_bytes: MAX_ROW_BATCH_BYTES,
    max_remove_ids_per_op: MAX_REMOVE_IDS_PER_OP,
    max_nested_items_per_row: MAX_NESTED_ITEMS_PER_ROW,
};

/// Exported FFI bounds so Swift and Kotlin bridges can pre-check payloads identically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiRowBatchLimits {
    pub max_ops: u64,
    pub max_rows: u64,
    pub max_bytes: u64,
    pub max_remove_ids_per_op: u64,
    pub max_nested_items_per_row: u64,
}

/// Returns the hard FFI limits enforced by `FeedReducerHandle` and `RowProjectorHandle`.
#[uniffi::export]
pub fn row_batch_limits() -> FfiRowBatchLimits {
    FfiRowBatchLimits {
        max_ops: MAX_ROW_BATCH_OPS as u64,
        max_rows: MAX_ROW_BATCH_ROWS as u64,
        max_bytes: MAX_ROW_BATCH_BYTES as u64,
        max_remove_ids_per_op: MAX_REMOVE_IDS_PER_OP as u64,
        max_nested_items_per_row: MAX_NESTED_ITEMS_PER_ROW as u64,
    }
}

/// Validates an HTTP(S) URL using the Rust SSOT predicate (`goat2_client_core::projection::is_http_url`).
#[uniffi::export]
pub fn feed_is_http_url(url: String) -> bool {
    is_http_url(&url)
}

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

impl From<ProjectionError> for RowProjectorError {
    fn from(err: ProjectionError) -> Self {
        match err {
            ProjectionError::InvalidRow { id, reason } => Self::InvalidRow {
                id,
                reason: reason.as_str().to_owned(),
            },
            ProjectionError::DuplicateRow { id } => Self::DuplicateRow { id },
            ProjectionError::DuplicateSection { key } => Self::DuplicateSection { key },
            ProjectionError::ChangeGap { expected, got } => Self::ChangeGap { expected, got },
            ProjectionError::TextMismatch { item_id } => Self::TextMismatch { item_id },
            ProjectionError::PendingChanges { pending } => Self::PendingChanges { pending },
            ProjectionError::ScopeRemoved => Self::ScopeRemoved,
        }
    }
}

impl From<ClientCoreError> for RowProjectorError {
    fn from(err: ClientCoreError) -> Self {
        match err {
            ClientCoreError::Poisoned => Self::Poisoned,
            other => Self::BatchTooLarge {
                reason: other.to_string(),
            },
        }
    }
}

// ----- FFI value types (`Ffi*` prefix avoids Swift module symbol collisions) -----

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

impl From<FeedRowKind> for FfiFeedRowKind {
    fn from(kind: FeedRowKind) -> Self {
        match kind {
            FeedRowKind::User => Self::User,
            FeedRowKind::Assistant => Self::Assistant,
            FeedRowKind::Reasoning => Self::Reasoning,
            FeedRowKind::Tool => Self::Tool,
            FeedRowKind::Diff => Self::Diff,
            FeedRowKind::Plan => Self::Plan,
            FeedRowKind::Approval => Self::Approval,
            FeedRowKind::Subagent => Self::Subagent,
            FeedRowKind::Artifact => Self::Artifact,
            FeedRowKind::Media => Self::Media,
            FeedRowKind::Status => Self::Status,
            FeedRowKind::Separator => Self::Separator,
            FeedRowKind::BotActivity => Self::BotActivity,
            FeedRowKind::HtmlRender => Self::HtmlRender,
            FeedRowKind::McpApp => Self::McpApp,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTextLaneName {
    Text,
    Output,
}

impl From<TextLaneName> for FfiTextLaneName {
    fn from(v: TextLaneName) -> Self {
        match v {
            TextLaneName::Text => Self::Text,
            TextLaneName::Output => Self::Output,
        }
    }
}

impl From<FfiTextLaneName> for TextLaneName {
    fn from(v: FfiTextLaneName) -> Self {
        match v {
            FfiTextLaneName::Text => Self::Text,
            FfiTextLaneName::Output => Self::Output,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiWorkStatus {
    Running,
    Waiting,
    Done,
    Failed,
}

impl From<WorkStatus> for FfiWorkStatus {
    fn from(v: WorkStatus) -> Self {
        match v {
            WorkStatus::Running => Self::Running,
            WorkStatus::Waiting => Self::Waiting,
            WorkStatus::Done => Self::Done,
            WorkStatus::Failed => Self::Failed,
        }
    }
}

impl From<FfiWorkStatus> for WorkStatus {
    fn from(v: FfiWorkStatus) -> Self {
        match v {
            FfiWorkStatus::Running => Self::Running,
            FfiWorkStatus::Waiting => Self::Waiting,
            FfiWorkStatus::Done => Self::Done,
            FfiWorkStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStatusTone {
    Info,
    Warning,
    Danger,
}

impl From<StatusTone> for FfiStatusTone {
    fn from(v: StatusTone) -> Self {
        match v {
            StatusTone::Info => Self::Info,
            StatusTone::Warning => Self::Warning,
            StatusTone::Danger => Self::Danger,
        }
    }
}

impl From<FfiStatusTone> for StatusTone {
    fn from(v: FfiStatusTone) -> Self {
        match v {
            FfiStatusTone::Info => Self::Info,
            FfiStatusTone::Warning => Self::Warning,
            FfiStatusTone::Danger => Self::Danger,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlanItemState {
    Pending,
    Active,
    Done,
}

impl From<PlanItemState> for FfiPlanItemState {
    fn from(v: PlanItemState) -> Self {
        match v {
            PlanItemState::Pending => Self::Pending,
            PlanItemState::Active => Self::Active,
            PlanItemState::Done => Self::Done,
        }
    }
}

impl From<FfiPlanItemState> for PlanItemState {
    fn from(v: FfiPlanItemState) -> Self {
        match v {
            FfiPlanItemState::Pending => Self::Pending,
            FfiPlanItemState::Active => Self::Active,
            FfiPlanItemState::Done => Self::Done,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

impl From<ApprovalDecision> for FfiApprovalDecision {
    fn from(v: ApprovalDecision) -> Self {
        match v {
            ApprovalDecision::Accept => Self::Accept,
            ApprovalDecision::AcceptForSession => Self::AcceptForSession,
            ApprovalDecision::Decline => Self::Decline,
            ApprovalDecision::Cancel => Self::Cancel,
        }
    }
}

impl From<FfiApprovalDecision> for ApprovalDecision {
    fn from(v: FfiApprovalDecision) -> Self {
        match v {
            FfiApprovalDecision::Accept => Self::Accept,
            FfiApprovalDecision::AcceptForSession => Self::AcceptForSession,
            FfiApprovalDecision::Decline => Self::Decline,
            FfiApprovalDecision::Cancel => Self::Cancel,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMediaItemKind {
    Image,
    Video,
    File,
}

impl From<MediaItemKind> for FfiMediaItemKind {
    fn from(v: MediaItemKind) -> Self {
        match v {
            MediaItemKind::Image => Self::Image,
            MediaItemKind::Video => Self::Video,
            MediaItemKind::File => Self::File,
        }
    }
}

impl From<FfiMediaItemKind> for MediaItemKind {
    fn from(v: FfiMediaItemKind) -> Self {
        match v {
            FfiMediaItemKind::Image => Self::Image,
            FfiMediaItemKind::Video => Self::Video,
            FfiMediaItemKind::File => Self::File,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiTextLane {
    pub base: u64,
    pub value: String,
}

impl From<TextLane> for FfiTextLane {
    fn from(v: TextLane) -> Self {
        let TextLane { base, value } = v;
        Self { base, value }
    }
}

impl From<FfiTextLane> for TextLane {
    fn from(v: FfiTextLane) -> Self {
        let FfiTextLane { base, value } = v;
        Self { base, value }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiMessageAction {
    pub id: String,
    pub label: String,
    pub symbol: Option<String>,
}

impl From<MessageAction> for FfiMessageAction {
    fn from(v: MessageAction) -> Self {
        let MessageAction { id, label, symbol } = v;
        Self { id, label, symbol }
    }
}

impl From<FfiMessageAction> for MessageAction {
    fn from(v: FfiMessageAction) -> Self {
        let FfiMessageAction { id, label, symbol } = v;
        Self { id, label, symbol }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlanItem {
    pub text: String,
    pub state: FfiPlanItemState,
}

impl From<PlanItem> for FfiPlanItem {
    fn from(v: PlanItem) -> Self {
        let PlanItem { text, state } = v;
        Self {
            text,
            state: state.into(),
        }
    }
}

impl From<FfiPlanItem> for PlanItem {
    fn from(v: FfiPlanItem) -> Self {
        let FfiPlanItem { text, state } = v;
        Self {
            text,
            state: state.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiMediaItem {
    pub id: String,
    pub kind: FfiMediaItemKind,
    pub label: String,
}

impl From<MediaItem> for FfiMediaItem {
    fn from(v: MediaItem) -> Self {
        let MediaItem { id, kind, label } = v;
        Self {
            id,
            kind: kind.into(),
            label,
        }
    }
}

impl From<FfiMediaItem> for MediaItem {
    fn from(v: FfiMediaItem) -> Self {
        let FfiMediaItem { id, kind, label } = v;
        Self {
            id,
            kind: kind.into(),
            label,
        }
    }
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

impl From<RowBody> for FfiRowBody {
    fn from(body: RowBody) -> Self {
        match body {
            RowBody::User {
                pending,
                timestamp,
                meta,
                actions,
            } => Self::User {
                pending,
                timestamp,
                meta,
                actions: actions.map(|v| v.into_iter().map(Into::into).collect()),
            },
            RowBody::Assistant {
                streaming,
                model,
                meta,
                actions,
            } => Self::Assistant {
                streaming,
                model,
                meta,
                actions: actions.map(|v| v.into_iter().map(Into::into).collect()),
            },
            RowBody::Reasoning { collapsed, label } => Self::Reasoning { collapsed, label },
            RowBody::Tool {
                title,
                status,
                summary,
                collapsed,
                finished,
            } => Self::Tool {
                title,
                status: status.into(),
                summary,
                collapsed,
                finished,
            },
            RowBody::Diff {
                path,
                additions,
                deletions,
                turn_id,
            } => Self::Diff {
                path,
                additions,
                deletions,
                turn_id,
            },
            RowBody::Plan { title, items } => Self::Plan {
                title,
                items: items.into_iter().map(Into::into).collect(),
            },
            RowBody::Approval {
                request_id,
                title,
                detail,
                command,
                decisions,
                labels,
                resolved,
            } => Self::Approval {
                request_id,
                title,
                detail,
                command,
                decisions: decisions.into_iter().map(Into::into).collect(),
                labels,
                resolved,
            },
            RowBody::Subagent {
                thread_id,
                title,
                status,
                detail,
                can_steer,
                steer_label,
            } => Self::Subagent {
                thread_id,
                title,
                status: status.into(),
                detail,
                can_steer,
                steer_label,
            },
            RowBody::Artifact {
                artifact_id,
                title,
                subtitle,
                template_id,
                template_label,
            } => Self::Artifact {
                artifact_id,
                title,
                subtitle,
                template_id,
                template_label,
            },
            RowBody::Media { items } => Self::Media {
                items: items.into_iter().map(Into::into).collect(),
            },
            RowBody::Status { tone } => Self::Status { tone: tone.into() },
            RowBody::Separator { label } => Self::Separator { label },
            RowBody::BotActivity {
                thread_id,
                title,
                status,
                machine,
                detail,
            } => Self::BotActivity {
                thread_id,
                title,
                status: status.into(),
                machine,
                detail,
            },
            RowBody::HtmlRender {
                uri,
                title,
                height,
                preload_script,
                theme_script,
                restore_label,
            } => Self::HtmlRender {
                uri,
                title,
                height,
                preload_script,
                theme_script,
                restore_label,
            },
            RowBody::McpApp {
                title,
                app_uri,
                document,
                frame_domains,
                height,
                restore_label,
            } => Self::McpApp {
                title,
                app_uri,
                document,
                frame_domains,
                height,
                restore_label,
            },
        }
    }
}

impl From<FfiRowBody> for RowBody {
    fn from(body: FfiRowBody) -> Self {
        match body {
            FfiRowBody::User {
                pending,
                timestamp,
                meta,
                actions,
            } => Self::User {
                pending,
                timestamp,
                meta,
                actions: actions.map(|v| v.into_iter().map(Into::into).collect()),
            },
            FfiRowBody::Assistant {
                streaming,
                model,
                meta,
                actions,
            } => Self::Assistant {
                streaming,
                model,
                meta,
                actions: actions.map(|v| v.into_iter().map(Into::into).collect()),
            },
            FfiRowBody::Reasoning { collapsed, label } => Self::Reasoning { collapsed, label },
            FfiRowBody::Tool {
                title,
                status,
                summary,
                collapsed,
                finished,
            } => Self::Tool {
                title,
                status: status.into(),
                summary,
                collapsed,
                finished,
            },
            FfiRowBody::Diff {
                path,
                additions,
                deletions,
                turn_id,
            } => Self::Diff {
                path,
                additions,
                deletions,
                turn_id,
            },
            FfiRowBody::Plan { title, items } => Self::Plan {
                title,
                items: items.into_iter().map(Into::into).collect(),
            },
            FfiRowBody::Approval {
                request_id,
                title,
                detail,
                command,
                decisions,
                labels,
                resolved,
            } => Self::Approval {
                request_id,
                title,
                detail,
                command,
                decisions: decisions.into_iter().map(Into::into).collect(),
                labels,
                resolved,
            },
            FfiRowBody::Subagent {
                thread_id,
                title,
                status,
                detail,
                can_steer,
                steer_label,
            } => Self::Subagent {
                thread_id,
                title,
                status: status.into(),
                detail,
                can_steer,
                steer_label,
            },
            FfiRowBody::Artifact {
                artifact_id,
                title,
                subtitle,
                template_id,
                template_label,
            } => Self::Artifact {
                artifact_id,
                title,
                subtitle,
                template_id,
                template_label,
            },
            FfiRowBody::Media { items } => Self::Media {
                items: items.into_iter().map(Into::into).collect(),
            },
            FfiRowBody::Status { tone } => Self::Status { tone: tone.into() },
            FfiRowBody::Separator { label } => Self::Separator { label },
            FfiRowBody::BotActivity {
                thread_id,
                title,
                status,
                machine,
                detail,
            } => Self::BotActivity {
                thread_id,
                title,
                status: status.into(),
                machine,
                detail,
            },
            FfiRowBody::HtmlRender {
                uri,
                title,
                height,
                preload_script,
                theme_script,
                restore_label,
            } => Self::HtmlRender {
                uri,
                title,
                height,
                preload_script,
                theme_script,
                restore_label,
            },
            FfiRowBody::McpApp {
                title,
                app_uri,
                document,
                frame_domains,
                height,
                restore_label,
            } => Self::McpApp {
                title,
                app_uri,
                document,
                frame_domains,
                height,
                restore_label,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiFeedRow {
    pub id: String,
    pub body: FfiRowBody,
    pub text: Option<FfiTextLane>,
    pub output: Option<FfiTextLane>,
}

impl From<FeedRow> for FfiFeedRow {
    fn from(v: FeedRow) -> Self {
        let FeedRow {
            id,
            body,
            text,
            output,
        } = v;
        Self {
            id,
            body: body.into(),
            text: text.map(Into::into),
            output: output.map(Into::into),
        }
    }
}

impl From<FfiFeedRow> for FeedRow {
    fn from(v: FfiFeedRow) -> Self {
        let FfiFeedRow {
            id,
            body,
            text,
            output,
        } = v;
        Self {
            id,
            body: body.into(),
            text: text.map(Into::into),
            output: output.map(Into::into),
        }
    }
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

impl From<RowOp> for FfiRowOp {
    fn from(op: RowOp) -> Self {
        match op {
            RowOp::Insert { after_id, rows } => Self::Insert {
                after_id,
                rows: rows.into_iter().map(Into::into).collect(),
            },
            RowOp::AppendText {
                id,
                lane,
                offset,
                text,
                base,
            } => Self::AppendText {
                id,
                lane: lane.into(),
                offset,
                text,
                base,
            },
            RowOp::ReplaceText {
                id,
                lane,
                base,
                text,
            } => Self::ReplaceText {
                id,
                lane: lane.into(),
                base,
                text,
            },
            RowOp::UpdateItem { row } => Self::UpdateItem { row: row.into() },
            RowOp::Remove { ids } => Self::Remove { ids },
            RowOp::ResetWindow { rows } => Self::ResetWindow {
                rows: rows.into_iter().map(Into::into).collect(),
            },
        }
    }
}

impl From<FfiRowOp> for RowOp {
    fn from(op: FfiRowOp) -> Self {
        match op {
            FfiRowOp::Insert { after_id, rows } => Self::Insert {
                after_id,
                rows: rows.into_iter().map(Into::into).collect(),
            },
            FfiRowOp::AppendText {
                id,
                lane,
                offset,
                text,
                base,
            } => Self::AppendText {
                id,
                lane: lane.into(),
                offset,
                text,
                base,
            },
            FfiRowOp::ReplaceText {
                id,
                lane,
                base,
                text,
            } => Self::ReplaceText {
                id,
                lane: lane.into(),
                base,
                text,
            },
            FfiRowOp::UpdateItem { row } => Self::UpdateItem { row: row.into() },
            FfiRowOp::Remove { ids } => Self::Remove { ids },
            FfiRowOp::ResetWindow { rows } => Self::ResetWindow {
                rows: rows.into_iter().map(Into::into).collect(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI enum variants cannot be boxed
pub enum FfiRowOpInput {
    Valid { op: FfiRowOp },
    Invalid,
}

impl From<FfiRowOpInput> for RowOpInput {
    fn from(op: FfiRowOpInput) -> Self {
        match op {
            FfiRowOpInput::Valid { op } => Self::Valid(op.into()),
            FfiRowOpInput::Invalid => Self::Invalid,
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiRowBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<FfiRowOp>,
    pub has_more: bool,
}

impl From<RowBatch> for FfiRowBatch {
    fn from(b: RowBatch) -> Self {
        let RowBatch {
            from_revision,
            revision,
            ops,
            has_more,
        } = b;
        Self {
            from_revision,
            revision,
            ops: ops.into_iter().map(Into::into).collect(),
            has_more,
        }
    }
}

impl From<FfiRowBatch> for RowBatch {
    fn from(b: FfiRowBatch) -> Self {
        let FfiRowBatch {
            from_revision,
            revision,
            ops,
            has_more,
        } = b;
        Self {
            from_revision,
            revision,
            ops: ops.into_iter().map(Into::into).collect(),
            has_more,
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct FfiRowBatchInput {
    pub header_valid: bool,
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<FfiRowOpInput>,
    pub has_more: bool,
}

impl From<FfiRowBatchInput> for RowBatchInput {
    fn from(b: FfiRowBatchInput) -> Self {
        let FfiRowBatchInput {
            header_valid,
            from_revision,
            revision,
            ops,
            has_more,
        } = b;
        Self {
            header_valid,
            from_revision,
            revision,
            ops: ops.into_iter().map(Into::into).collect(),
            has_more,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRowBatchRejection {
    RevisionGap,
    OffsetMismatch,
    UnknownId,
    DuplicateId,
    Invalid,
}

impl From<RowBatchRejection> for FfiRowBatchRejection {
    fn from(v: RowBatchRejection) -> Self {
        match v {
            RowBatchRejection::RevisionGap => Self::RevisionGap,
            RowBatchRejection::OffsetMismatch => Self::OffsetMismatch,
            RowBatchRejection::UnknownId => Self::UnknownId,
            RowBatchRejection::DuplicateId => Self::DuplicateId,
            RowBatchRejection::Invalid => Self::Invalid,
        }
    }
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

impl From<RowBatchDiff> for FfiRowBatchDiff {
    fn from(d: RowBatchDiff) -> Self {
        let RowBatchDiff {
            reset,
            inserted,
            removed,
            reloaded,
            updated,
            text,
        } = d;
        Self {
            reset,
            inserted,
            removed,
            reloaded,
            updated,
            text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiRowPosition {
    pub id: String,
    pub position: u32,
}

impl From<RowPosition> for FfiRowPosition {
    fn from(p: RowPosition) -> Self {
        let RowPosition { id, position } = p;
        Self { id, position }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiTextLaneUpdate {
    pub id: String,
    pub lane: FfiTextLaneName,
    pub position: u32,
}

impl From<TextLaneUpdate> for FfiTextLaneUpdate {
    fn from(u: TextLaneUpdate) -> Self {
        let TextLaneUpdate { id, lane, position } = u;
        Self {
            id,
            lane: lane.into(),
            position,
        }
    }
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

impl From<TextLaneDelta> for FfiTextLaneDelta {
    fn from(d: TextLaneDelta) -> Self {
        match d {
            TextLaneDelta::Append {
                id,
                lane,
                position,
                text,
                base,
            } => Self::Append {
                id,
                lane: lane.into(),
                position,
                text,
                base,
            },
            TextLaneDelta::Replace {
                id,
                lane,
                position,
                base,
                value,
            } => Self::Replace {
                id,
                lane: lane.into(),
                position,
                base,
                value,
            },
        }
    }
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

impl From<FeedViewCommands> for FfiFeedViewCommands {
    fn from(c: FeedViewCommands) -> Self {
        let FeedViewCommands {
            reset,
            structural,
            reset_forgotten_ids,
            reset_kind_changed_ids,
            reset_kept_same_kind_count,
            reset_removed_positions_desc,
            reset_inserted_positions_asc,
            reset_rebound_positions_asc,
            removed_positions_desc,
            inserted_positions_asc,
            updated_positions,
            text_updates,
            prepended,
            changes_content_size,
        } = c;
        Self {
            reset,
            structural,
            reset_forgotten_ids,
            reset_kind_changed_ids,
            reset_kept_same_kind_count,
            reset_removed_positions_desc,
            reset_inserted_positions_asc: reset_inserted_positions_asc
                .into_iter()
                .map(Into::into)
                .collect(),
            reset_rebound_positions_asc,
            removed_positions_desc,
            inserted_positions_asc: inserted_positions_asc.into_iter().map(Into::into).collect(),
            updated_positions: updated_positions.into_iter().map(Into::into).collect(),
            text_updates: text_updates.into_iter().map(Into::into).collect(),
            prepended,
            changes_content_size,
        }
    }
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

impl From<FeedAppliedBatch> for FfiFeedAppliedBatch {
    fn from(b: FeedAppliedBatch) -> Self {
        let FeedAppliedBatch {
            from_revision,
            revision,
            diff,
            commands,
            reset_rows,
            ordered_ids,
            changed_rows,
            text_deltas,
        } = b;
        Self {
            from_revision,
            revision,
            diff: diff.into(),
            commands: commands.into(),
            reset_rows: reset_rows.into_iter().map(Into::into).collect(),
            ordered_ids,
            changed_rows: changed_rows.into_iter().map(Into::into).collect(),
            text_deltas: text_deltas.into_iter().map(Into::into).collect(),
        }
    }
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

impl From<FeedApplyOutcome> for FfiFeedApplyOutcome {
    fn from(o: FeedApplyOutcome) -> Self {
        match o {
            FeedApplyOutcome::Applied { batch } => Self::Applied {
                batch: batch.into(),
            },
            FeedApplyOutcome::Rejected {
                reason,
                op_index,
                revision,
            } => Self::Rejected {
                reason: reason.into(),
                op_index,
                revision,
            },
        }
    }
}

// ----- Projector FFI types -----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectorOptions {
    pub markdown: bool,
    pub show_unlisted_replies: bool,
}

impl From<FfiProjectorOptions> for ProjectorOptions {
    fn from(o: FfiProjectorOptions) -> Self {
        let FfiProjectorOptions {
            markdown,
            show_unlisted_replies,
        } = o;
        Self {
            markdown,
            show_unlisted_replies,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveBinding {
    pub source_thread: String,
    pub item_id: String,
    pub run_id: Option<String>,
}

impl From<FfiLiveBinding> for LiveBinding {
    fn from(b: FfiLiveBinding) -> Self {
        let FfiLiveBinding {
            source_thread,
            item_id,
            run_id,
        } = b;
        Self {
            source_thread,
            item_id,
            run_id,
        }
    }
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

impl From<FfiEntryRow> for EntryRow {
    fn from(r: FfiEntryRow) -> Self {
        let FfiEntryRow {
            key,
            body,
            text,
            output,
            live,
            hide_while_blank,
        } = r;
        Self {
            key,
            body: body.into(),
            text: text.map(Into::into),
            output: output.map(Into::into),
            live: live.map(Into::into),
            hide_while_blank,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiFollowTitle {
    pub environment_id: String,
    pub thread_id: String,
    pub title: String,
}

impl From<FfiFollowTitle> for FollowTitle {
    fn from(t: FfiFollowTitle) -> Self {
        let FfiFollowTitle {
            environment_id,
            thread_id,
            title,
        } = t;
        Self {
            environment_id,
            thread_id,
            title,
        }
    }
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

impl From<FfiFeedEntry> for FeedEntry {
    fn from(e: FfiFeedEntry) -> Self {
        match e {
            FfiFeedEntry::Row { row } => Self::Row(row.into()),
            FfiFeedEntry::ChildCards {
                parent_thread_id,
                steer_label,
            } => Self::ChildCards {
                parent_thread_id,
                steer_label,
            },
            FfiFeedEntry::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                steer_label,
            } => Self::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                steer_label,
            },
            FfiFeedEntry::FollowedThreads {
                bot_id,
                titles,
                fallback_title,
            } => Self::FollowedThreads {
                bot_id,
                titles: titles.into_iter().map(Into::into).collect(),
                fallback_title,
            },
        }
    }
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

impl From<OpCounts> for FfiOpCounts {
    fn from(c: OpCounts) -> Self {
        let OpCounts {
            insert,
            append_text,
            replace_text,
            update_item,
            remove,
            reset_window,
        } = c;
        Self {
            insert,
            append_text,
            replace_text,
            update_item,
            remove,
            reset_window,
        }
    }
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

impl From<ProjectorStats> for FfiProjectorStats {
    fn from(s: ProjectorStats) -> Self {
        let ProjectorStats {
            rows,
            streams,
            queued_ops,
            revision,
            ops,
            order_diffs,
        } = s;
        Self {
            rows,
            streams,
            queued_ops,
            revision,
            ops: ops.into(),
            order_diffs,
        }
    }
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

// ----- Pre-lock bounds checking -----

fn check_row_fields_bounds(
    id: &str,
    body: &RowBody,
    text: Option<&TextLane>,
    output: Option<&TextLane>,
    total_rows: &mut usize,
    total_bytes: &mut usize,
) -> Result<(), ClientCoreError> {
    *total_rows = total_rows.saturating_add(1);
    if *total_rows > MAX_ROW_BATCH_ROWS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_rows as u64,
            max: MAX_ROW_BATCH_ROWS as u64,
        });
    }
    let (bytes, nested) = row_fields_payload_metrics(id, body, text, output);
    if nested > MAX_NESTED_ITEMS_PER_ROW {
        return Err(ClientCoreError::BatchTooLarge {
            frames: nested as u64,
            max: MAX_NESTED_ITEMS_PER_ROW as u64,
        });
    }
    *total_bytes = total_bytes.saturating_add(bytes);
    if *total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_bytes as u64,
            max: MAX_ROW_BATCH_BYTES as u64,
        });
    }
    Ok(())
}

fn check_row_bounds(
    row: &FeedRow,
    total_rows: &mut usize,
    total_bytes: &mut usize,
) -> Result<(), ClientCoreError> {
    *total_rows = total_rows.saturating_add(1);
    if *total_rows > MAX_ROW_BATCH_ROWS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_rows as u64,
            max: MAX_ROW_BATCH_ROWS as u64,
        });
    }
    let (bytes, nested) = row_payload_metrics(row);
    if nested > MAX_NESTED_ITEMS_PER_ROW {
        return Err(ClientCoreError::BatchTooLarge {
            frames: nested as u64,
            max: MAX_NESTED_ITEMS_PER_ROW as u64,
        });
    }
    *total_bytes = total_bytes.saturating_add(bytes);
    if *total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(ClientCoreError::BatchTooLarge {
            frames: *total_bytes as u64,
            max: MAX_ROW_BATCH_BYTES as u64,
        });
    }
    Ok(())
}

fn check_batch_input_bounds(batch: &RowBatchInput) -> Result<(), ClientCoreError> {
    if batch.ops.len() > MAX_ROW_BATCH_OPS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: batch.ops.len() as u64,
            max: MAX_ROW_BATCH_OPS as u64,
        });
    }
    let mut total_rows = 0usize;
    let mut total_bytes = 0usize;
    for op in &batch.ops {
        let RowOpInput::Valid(op) = op else {
            continue;
        };
        match op {
            RowOp::Insert { after_id, rows } => {
                total_bytes = total_bytes.saturating_add(after_id.as_ref().map_or(0, String::len));
                if total_bytes > MAX_ROW_BATCH_BYTES {
                    return Err(ClientCoreError::BatchTooLarge {
                        frames: total_bytes as u64,
                        max: MAX_ROW_BATCH_BYTES as u64,
                    });
                }
                for row in rows {
                    check_row_bounds(row, &mut total_rows, &mut total_bytes)?;
                }
            }
            RowOp::ResetWindow { rows } => {
                for row in rows {
                    check_row_bounds(row, &mut total_rows, &mut total_bytes)?;
                }
            }
            RowOp::UpdateItem { row } => {
                check_row_bounds(row, &mut total_rows, &mut total_bytes)?;
            }
            RowOp::AppendText { id, text, .. } | RowOp::ReplaceText { id, text, .. } => {
                total_bytes = total_bytes
                    .saturating_add(id.len())
                    .saturating_add(text.len());
                if total_bytes > MAX_ROW_BATCH_BYTES {
                    return Err(ClientCoreError::BatchTooLarge {
                        frames: total_bytes as u64,
                        max: MAX_ROW_BATCH_BYTES as u64,
                    });
                }
            }
            RowOp::Remove { ids } => {
                if ids.len() > MAX_REMOVE_IDS_PER_OP {
                    return Err(ClientCoreError::BatchTooLarge {
                        frames: ids.len() as u64,
                        max: MAX_REMOVE_IDS_PER_OP as u64,
                    });
                }
                for id in ids {
                    total_bytes = total_bytes.saturating_add(id.len());
                    if total_bytes > MAX_ROW_BATCH_BYTES {
                        return Err(ClientCoreError::BatchTooLarge {
                            frames: total_bytes as u64,
                            max: MAX_ROW_BATCH_BYTES as u64,
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

fn check_entries_bounds(entries: &[FeedEntry]) -> Result<(), RowProjectorError> {
    if entries.len() > MAX_ROW_BATCH_ROWS {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "entries {} exceeds max {}",
                entries.len(),
                MAX_ROW_BATCH_ROWS
            ),
        });
    }
    let mut total_rows = 0usize;
    let mut total_bytes = 0usize;
    for entry in entries {
        match entry {
            FeedEntry::Row(row) => {
                check_row_fields_bounds(
                    &row.key,
                    &row.body,
                    row.text.as_ref(),
                    row.output.as_ref(),
                    &mut total_rows,
                    &mut total_bytes,
                )?;
                if let Some(live) = &row.live {
                    total_bytes = total_bytes
                        .saturating_add(live.source_thread.len())
                        .saturating_add(live.item_id.len())
                        .saturating_add(live.run_id.as_ref().map_or(0, String::len));
                }
            }
            FeedEntry::ChildCards {
                parent_thread_id,
                steer_label,
            } => {
                total_bytes = total_bytes
                    .saturating_add(parent_thread_id.len())
                    .saturating_add(steer_label.as_ref().map_or(0, String::len));
            }
            FeedEntry::ChildCard {
                parent_thread_id,
                thread_id,
                node_id,
                steer_label,
            } => {
                total_bytes = total_bytes
                    .saturating_add(parent_thread_id.len())
                    .saturating_add(thread_id.len())
                    .saturating_add(node_id.as_ref().map_or(0, String::len))
                    .saturating_add(steer_label.as_ref().map_or(0, String::len));
            }
            FeedEntry::FollowedThreads {
                bot_id,
                titles,
                fallback_title,
            } => {
                if titles.len() > MAX_ROW_BATCH_ROWS {
                    return Err(RowProjectorError::BatchTooLarge {
                        reason: format!(
                            "follow titles {} exceeds max {}",
                            titles.len(),
                            MAX_ROW_BATCH_ROWS
                        ),
                    });
                }
                total_bytes = total_bytes
                    .saturating_add(bot_id.len())
                    .saturating_add(fallback_title.len());
                for t in titles {
                    total_bytes = total_bytes
                        .saturating_add(t.environment_id.len())
                        .saturating_add(t.thread_id.len())
                        .saturating_add(t.title.len());
                }
            }
        }
        if total_bytes > MAX_ROW_BATCH_BYTES {
            return Err(RowProjectorError::BatchTooLarge {
                reason: format!(
                    "entries payload {} exceeds max {}",
                    total_bytes, MAX_ROW_BATCH_BYTES
                ),
            });
        }
    }
    Ok(())
}

// ----- Legacy JSON compatibility decoder (for OTA pre-refactor JS bundles & tests) -----

fn json_safe_count(value: &Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return (n <= MAX_SAFE_INTEGER).then_some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f.fract() == 0.0 && f >= 0.0 && f <= MAX_SAFE_INTEGER as f64 {
        Some(f as u64)
    } else {
        None
    }
}

fn json_lane_name(value: &Value) -> Option<TextLaneName> {
    match value.as_str()? {
        "text" => Some(TextLaneName::Text),
        "output" => Some(TextLaneName::Output),
        _ => None,
    }
}

fn json_lane(value: &Value) -> Option<TextLane> {
    let obj = value.as_object()?;
    Some(TextLane {
        base: json_safe_count(obj.get("base")?)?,
        value: obj.get("value")?.as_str()?.to_owned(),
    })
}

fn json_status(value: &Value) -> Option<WorkStatus> {
    match value.as_str()? {
        "running" => Some(WorkStatus::Running),
        "waiting" => Some(WorkStatus::Waiting),
        "done" => Some(WorkStatus::Done),
        "failed" => Some(WorkStatus::Failed),
        _ => None,
    }
}

fn json_tone(value: &Value) -> Option<StatusTone> {
    match value.as_str()? {
        "info" => Some(StatusTone::Info),
        "warning" => Some(StatusTone::Warning),
        "danger" => Some(StatusTone::Danger),
        _ => None,
    }
}

fn json_opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => v.as_str().map(|s| Some(s.to_owned())).ok_or(()),
    }
}

fn json_opt_bool(obj: &Map<String, Value>, key: &str) -> Result<Option<bool>, ()> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(()),
    }
}

fn json_opt_actions(obj: &Map<String, Value>) -> Result<Option<Vec<MessageAction>>, ()> {
    let Some(raw) = obj.get("actions") else {
        return Ok(None);
    };
    let arr = raw.as_array().ok_or(())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let o = item.as_object().ok_or(())?;
        let id = o.get("id").and_then(Value::as_str).ok_or(())?.to_owned();
        let label = o.get("label").and_then(Value::as_str).ok_or(())?.to_owned();
        let symbol = json_opt_str(o, "symbol")?;
        out.push(MessageAction { id, label, symbol });
    }
    Ok(Some(out))
}

fn json_strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

fn json_decode_row(value: &Value) -> Option<FeedRow> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?.to_owned();
    let kind = obj.get("kind")?.as_str()?;
    let text = match obj.get("text") {
        None => None,
        Some(v) => Some(json_lane(v)?),
    };
    let output = match obj.get("output") {
        None => None,
        Some(v) => Some(json_lane(v)?),
    };
    let body = match kind {
        "user" => RowBody::User {
            pending: json_opt_bool(obj, "pending").ok()?,
            timestamp: json_opt_str(obj, "timestamp").ok()?,
            meta: json_opt_str(obj, "meta").ok()?,
            actions: json_opt_actions(obj).ok()?,
        },
        "assistant" => RowBody::Assistant {
            streaming: json_opt_bool(obj, "streaming").ok()?,
            model: json_opt_str(obj, "model").ok()?,
            meta: json_opt_str(obj, "meta").ok()?,
            actions: json_opt_actions(obj).ok()?,
        },
        "reasoning" => RowBody::Reasoning {
            collapsed: json_opt_bool(obj, "collapsed").ok()?,
            label: json_opt_str(obj, "label").ok()?,
        },
        "tool" => RowBody::Tool {
            title: obj.get("title")?.as_str()?.to_owned(),
            status: json_status(obj.get("status")?)?,
            summary: json_opt_str(obj, "summary").ok()?,
            collapsed: json_opt_bool(obj, "collapsed").ok()?,
            finished: json_opt_bool(obj, "finished").ok()?,
        },
        "diff" => RowBody::Diff {
            path: obj.get("path")?.as_str()?.to_owned(),
            additions: json_safe_count(obj.get("additions")?)?,
            deletions: json_safe_count(obj.get("deletions")?)?,
            turn_id: json_opt_str(obj, "turnId").ok()?,
        },
        "plan" => {
            let title = obj.get("title")?.as_str()?.to_owned();
            let raw_items = obj.get("items")?.as_array()?;
            let mut items = Vec::with_capacity(raw_items.len());
            for item in raw_items {
                let o = item.as_object()?;
                let text = o.get("text")?.as_str()?.to_owned();
                let state = match o.get("state")?.as_str()? {
                    "pending" => PlanItemState::Pending,
                    "active" => PlanItemState::Active,
                    "done" => PlanItemState::Done,
                    _ => return None,
                };
                items.push(PlanItem { text, state });
            }
            RowBody::Plan { title, items }
        }
        "approval" => {
            let request_id = obj.get("requestId")?.as_str()?.to_owned();
            let title = obj.get("title")?.as_str()?.to_owned();
            let raw_decisions = obj.get("decisions")?.as_array()?;
            let mut decisions = Vec::with_capacity(raw_decisions.len());
            for d in raw_decisions {
                let parsed = match d.as_str()? {
                    "accept" => ApprovalDecision::Accept,
                    "acceptForSession" => ApprovalDecision::AcceptForSession,
                    "decline" => ApprovalDecision::Decline,
                    "cancel" => ApprovalDecision::Cancel,
                    _ => return None,
                };
                decisions.push(parsed);
            }
            let labels = json_strings(obj.get("labels")?)?;
            RowBody::Approval {
                request_id,
                title,
                detail: json_opt_str(obj, "detail").ok()?,
                command: json_opt_str(obj, "command").ok()?,
                decisions,
                labels,
                resolved: json_opt_bool(obj, "resolved").ok()?,
            }
        }
        "subagent" => RowBody::Subagent {
            thread_id: obj.get("threadId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            status: json_status(obj.get("status")?)?,
            detail: json_opt_str(obj, "detail").ok()?,
            can_steer: json_opt_bool(obj, "canSteer").ok()?,
            steer_label: json_opt_str(obj, "steerLabel").ok()?,
        },
        "artifact" => RowBody::Artifact {
            artifact_id: obj.get("artifactId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            subtitle: json_opt_str(obj, "subtitle").ok()?,
            template_id: json_opt_str(obj, "templateId").ok()?,
            template_label: json_opt_str(obj, "templateLabel").ok()?,
        },
        "media" => {
            let raw_items = obj.get("items")?.as_array()?;
            let mut items = Vec::with_capacity(raw_items.len());
            for item in raw_items {
                let o = item.as_object()?;
                let id = o.get("id")?.as_str()?.to_owned();
                let label = o.get("label")?.as_str()?.to_owned();
                let kind = match o.get("kind")?.as_str()? {
                    "image" => MediaItemKind::Image,
                    "video" => MediaItemKind::Video,
                    "file" => MediaItemKind::File,
                    _ => return None,
                };
                items.push(MediaItem { id, kind, label });
            }
            RowBody::Media { items }
        }
        "status" => RowBody::Status {
            tone: json_tone(obj.get("tone")?)?,
        },
        "separator" => RowBody::Separator {
            label: obj.get("label")?.as_str()?.to_owned(),
        },
        "botActivity" => RowBody::BotActivity {
            thread_id: obj.get("threadId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            status: json_status(obj.get("status")?)?,
            machine: json_opt_str(obj, "machine").ok()?,
            detail: json_opt_str(obj, "detail").ok()?,
        },
        "htmlRender" => RowBody::HtmlRender {
            uri: obj.get("uri")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            height: obj.get("height")?.as_f64()?,
            preload_script: json_opt_str(obj, "preloadScript").ok()?,
            theme_script: json_opt_str(obj, "themeScript").ok()?,
            restore_label: json_opt_str(obj, "restoreLabel").ok()?,
        },
        "mcpApp" => RowBody::McpApp {
            title: obj.get("title")?.as_str()?.to_owned(),
            app_uri: obj.get("appUri")?.as_str()?.to_owned(),
            document: obj.get("document")?.as_str()?.to_owned(),
            frame_domains: json_strings(obj.get("frameDomains")?)?,
            height: obj.get("height")?.as_f64()?,
            restore_label: json_opt_str(obj, "restoreLabel").ok()?,
        },
        _ => return None,
    };
    Some(FeedRow {
        id,
        body,
        text,
        output,
    })
}

fn json_decode_op(op: &Value) -> RowOpInput {
    let Some(o) = op.as_object() else {
        return RowOpInput::Invalid;
    };
    let parsed = match o.get("op").and_then(Value::as_str) {
        Some("insert") => (|| {
            let after = o.get("afterId")?;
            let after_id = if after.is_null() {
                None
            } else {
                Some(after.as_str()?.to_owned())
            };
            let rows = o
                .get("rows")?
                .as_array()?
                .iter()
                .map(json_decode_row)
                .collect::<Option<Vec<_>>>()?;
            Some(RowOp::Insert { after_id, rows })
        })(),
        Some("appendText") => (|| {
            Some(RowOp::AppendText {
                id: o.get("id")?.as_str()?.to_owned(),
                lane: json_lane_name(o.get("lane")?)?,
                offset: json_safe_count(o.get("offset")?)?,
                text: o.get("text")?.as_str()?.to_owned(),
                base: json_safe_count(o.get("base")?)?,
            })
        })(),
        Some("replaceText") => (|| {
            Some(RowOp::ReplaceText {
                id: o.get("id")?.as_str()?.to_owned(),
                lane: json_lane_name(o.get("lane")?)?,
                base: json_safe_count(o.get("base")?)?,
                text: o.get("text")?.as_str()?.to_owned(),
            })
        })(),
        Some("updateItem") => (|| {
            Some(RowOp::UpdateItem {
                row: json_decode_row(o.get("row")?)?,
            })
        })(),
        Some("remove") => (|| {
            Some(RowOp::Remove {
                ids: json_strings(o.get("ids")?)?,
            })
        })(),
        Some("resetWindow") => (|| {
            let rows = o
                .get("rows")?
                .as_array()?
                .iter()
                .map(json_decode_row)
                .collect::<Option<Vec<_>>>()?;
            Some(RowOp::ResetWindow { rows })
        })(),
        _ => None,
    };
    match parsed {
        Some(op) => RowOpInput::Valid(op),
        None => RowOpInput::Invalid,
    }
}

fn json_decode_batch_input(raw_json: &str) -> Result<RowBatchInput, ClientCoreError> {
    if raw_json.len() > MAX_ROW_BATCH_BYTES {
        return Err(ClientCoreError::BatchTooLarge {
            frames: raw_json.len() as u64,
            max: MAX_ROW_BATCH_BYTES as u64,
        });
    }
    let Ok(value) = serde_json::from_str::<Value>(raw_json) else {
        return Ok(RowBatchInput {
            header_valid: false,
            from_revision: 0,
            revision: 0,
            ops: Vec::new(),
            has_more: false,
        });
    };
    let Some(obj) = value.as_object() else {
        return Ok(RowBatchInput {
            header_valid: false,
            from_revision: 0,
            revision: 0,
            ops: Vec::new(),
            has_more: false,
        });
    };
    let from = obj.get("fromRevision").and_then(json_safe_count);
    let rev = obj.get("revision").and_then(json_safe_count);
    let ops_arr = obj.get("ops").and_then(Value::as_array);
    let has_more = obj.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
    let (Some(from_revision), Some(revision), Some(ops_arr)) = (from, rev, ops_arr) else {
        return Ok(RowBatchInput {
            header_valid: false,
            from_revision: 0,
            revision: 0,
            ops: Vec::new(),
            has_more: false,
        });
    };
    if ops_arr.len() > MAX_ROW_BATCH_OPS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: ops_arr.len() as u64,
            max: MAX_ROW_BATCH_OPS as u64,
        });
    }
    let ops = ops_arr.iter().map(json_decode_op).collect();
    let input = RowBatchInput {
        header_valid: true,
        from_revision,
        revision,
        ops,
        has_more,
    };
    check_batch_input_bounds(&input)?;
    Ok(input)
}

// ----- UniFFI Objects -----

/// Thread-safe Rust SSOT feed reducer (Level 2 in the FFI lock hierarchy).
#[derive(uniffi::Object)]
pub struct FeedReducerHandle {
    pub(crate) inner: Mutex<FeedReducer>,
}

impl std::fmt::Debug for FeedReducerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedReducerHandle").finish_non_exhaustive()
    }
}

impl FeedReducerHandle {
    fn lock_reducer(&self) -> Result<std::sync::MutexGuard<'_, FeedReducer>, ClientCoreError> {
        self.inner.lock().map_err(|_| ClientCoreError::Poisoned)
    }
}

#[uniffi::export]
impl FeedReducerHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(FeedReducer::new()),
        })
    }

    pub fn revision(&self) -> Result<u64, ClientCoreError> {
        Ok(self.lock_reducer()?.revision())
    }

    pub fn row_count(&self) -> Result<u32, ClientCoreError> {
        Ok(self.lock_reducer()?.row_count() as u32)
    }

    pub fn rows(&self) -> Result<Vec<FfiFeedRow>, ClientCoreError> {
        Ok(self
            .lock_reducer()?
            .rows()
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn row_by_id(&self, id: String) -> Result<Option<FfiFeedRow>, ClientCoreError> {
        Ok(self.lock_reducer()?.row_by_id(&id).cloned().map(Into::into))
    }

    pub fn row_at(&self, index: u32) -> Result<Option<FfiFeedRow>, ClientCoreError> {
        Ok(self
            .lock_reducer()?
            .row_at(index as usize)
            .cloned()
            .map(Into::into))
    }

    pub fn position_of(&self, id: String) -> Result<Option<u32>, ClientCoreError> {
        Ok(self.lock_reducer()?.position_of(&id).map(|p| p as u32))
    }

    /// Applies a typed `FfiRowBatch` atomically. Validates hard FFI bounds before locking.
    pub fn apply_batch(&self, batch: FfiRowBatch) -> Result<FfiFeedApplyOutcome, ClientCoreError> {
        let input = RowBatchInput::from(RowBatch::from(batch));
        check_batch_input_bounds(&input)?;
        let mut reducer = self.lock_reducer()?;
        Ok(reducer.apply_batch_input(input).into())
    }

    /// Applies a structured ingress batch preserving per-op `Invalid` sentinels for exact
    /// first-error ordering parity. Validates hard FFI bounds before locking.
    pub fn apply_batch_input(
        &self,
        batch: FfiRowBatchInput,
    ) -> Result<FfiFeedApplyOutcome, ClientCoreError> {
        let input = RowBatchInput::from(batch);
        check_batch_input_bounds(&input)?;
        let mut reducer = self.lock_reducer()?;
        Ok(reducer.apply_batch_input(input).into())
    }

    /// Legacy JSON compatibility path (OTA pre-refactor JS bundles). Checks raw byte length and
    /// decodes *before* acquiring the mutex.
    pub fn apply_batch_json(
        &self,
        raw_json: String,
    ) -> Result<FfiFeedApplyOutcome, ClientCoreError> {
        let input = json_decode_batch_input(&raw_json)?;
        let mut reducer = self.lock_reducer()?;
        Ok(reducer.apply_batch_input(input).into())
    }

    pub fn reset(&self) -> Result<(), ClientCoreError> {
        self.lock_reducer()?.reset();
        Ok(())
    }
}

/// Thread-safe Rust `RowProjector` handle (Level 1 in the FFI lock hierarchy).
#[derive(uniffi::Object)]
pub struct RowProjectorHandle {
    inner: Mutex<RowProjector>,
}

impl std::fmt::Debug for RowProjectorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RowProjectorHandle").finish_non_exhaustive()
    }
}

impl RowProjectorHandle {
    fn lock_projector(&self) -> Result<std::sync::MutexGuard<'_, RowProjector>, RowProjectorError> {
        self.inner.lock().map_err(|_| RowProjectorError::Poisoned)
    }
}

fn check_scope_bytes(
    scope: &StreamScope,
    total_bytes: &mut usize,
) -> Result<(), RowProjectorError> {
    let added = match scope {
        StreamScope::Thread { key } => key
            .environment_id
            .len()
            .saturating_add(key.machine_id.as_ref().map_or(0, String::len))
            .saturating_add(key.thread_id.len()),
        StreamScope::GoatBot {
            environment_id,
            machine_id,
            bot_id,
            ..
        } => environment_id
            .len()
            .saturating_add(machine_id.as_ref().map_or(0, String::len))
            .saturating_add(bot_id.len()),
    };
    *total_bytes = total_bytes.saturating_add(added);
    if *total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "projector input bytes {} exceeds max {}",
                *total_bytes, MAX_ROW_BATCH_BYTES
            ),
        });
    }
    Ok(())
}

fn check_change_batch_bounds(batch: &ChangeBatch) -> Result<(), RowProjectorError> {
    if batch.changes.len() > MAX_ROW_BATCH_OPS {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "change batch len {} exceeds max {}",
                batch.changes.len(),
                MAX_ROW_BATCH_OPS
            ),
        });
    }
    let mut total_bytes = 0usize;
    for change in &batch.changes {
        check_scope_bytes(change.scope(), &mut total_bytes)?;
        let extra = match change {
            Change::TextAppended {
                item, kind, text, ..
            }
            | Change::TextReplaced {
                item, kind, text, ..
            } => {
                let kind_bytes = match kind {
                    goat2_client_core::StreamKind::Other { name } => name.len(),
                    _ => 0,
                };
                item.source_thread
                    .len()
                    .saturating_add(item.run_id.as_ref().map_or(0, String::len))
                    .saturating_add(item.item_id.len())
                    .saturating_add(kind_bytes)
                    .saturating_add(text.len())
            }
            Change::ResyncNeeded { item, .. } | Change::ItemCleared { item, .. } => item
                .source_thread
                .len()
                .saturating_add(item.run_id.as_ref().map_or(0, String::len))
                .saturating_add(item.item_id.len()),
            Change::ToolOutputFinished {
                item,
                finished_run_id,
                ..
            } => item
                .source_thread
                .len()
                .saturating_add(item.run_id.as_ref().map_or(0, String::len))
                .saturating_add(item.item_id.len())
                .saturating_add(finished_run_id.len()),
            Change::SourceReset { source_thread, .. } => source_thread.len(),
            Change::ScopeRemoved { .. } => 0,
        };
        total_bytes = total_bytes.saturating_add(extra);
        if total_bytes > MAX_ROW_BATCH_BYTES {
            return Err(RowProjectorError::BatchTooLarge {
                reason: format!(
                    "change batch bytes {} exceeds max {}",
                    total_bytes, MAX_ROW_BATCH_BYTES
                ),
            });
        }
    }
    Ok(())
}

fn check_index_notifications_bounds(
    notifications: &IndexNotifications,
) -> Result<(), RowProjectorError> {
    let total_items = notifications
        .child_lists
        .len()
        .saturating_add(notifications.bots.len())
        .saturating_add(notifications.followed_threads.len());
    if total_items > MAX_ROW_BATCH_OPS {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "index notifications count {} exceeds max {}",
                total_items, MAX_ROW_BATCH_OPS
            ),
        });
    }
    let mut total_bytes = 0usize;
    for s in &notifications.child_lists {
        total_bytes = total_bytes.saturating_add(s.len());
    }
    for s in &notifications.bots {
        total_bytes = total_bytes.saturating_add(s.len());
    }
    for key in &notifications.followed_threads {
        total_bytes = total_bytes
            .saturating_add(key.environment_id.len())
            .saturating_add(key.thread_id.len());
    }
    if total_bytes > MAX_ROW_BATCH_BYTES {
        return Err(RowProjectorError::BatchTooLarge {
            reason: format!(
                "index notifications bytes {} exceeds max {}",
                total_bytes, MAX_ROW_BATCH_BYTES
            ),
        });
    }
    Ok(())
}

#[uniffi::export]
impl RowProjectorHandle {
    #[uniffi::constructor]
    pub fn new(scope: StreamScope, options: FfiProjectorOptions) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RowProjector::with_options(scope, options.into())),
        })
    }

    /// Creates a projector taking over an existing native feed view at `native_revision` with
    /// monotonic floor `issued_floor` so late batches from an older projector are refused as gaps.
    #[uniffi::constructor]
    pub fn for_view(
        scope: StreamScope,
        options: FfiProjectorOptions,
        native_revision: u64,
        issued_floor: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(RowProjector::for_view(
                scope,
                options.into(),
                native_revision,
                issued_floor,
            )),
        })
    }

    pub fn is_inert(&self) -> Result<bool, RowProjectorError> {
        Ok(self.lock_projector()?.is_inert())
    }

    pub fn stats(&self) -> Result<FfiProjectorStats, RowProjectorError> {
        Ok(self.lock_projector()?.stats().into())
    }

    /// Sets structural entries against `indexes` (validates bounds before locking; lock order: Level 1 -> Level 3).
    pub fn set_entries(
        &self,
        entries: Vec<FfiFeedEntry>,
        indexes: Arc<CardIndexes>,
    ) -> Result<(), RowProjectorError> {
        let core_entries: Vec<FeedEntry> = entries.into_iter().map(Into::into).collect();
        check_entries_bounds(&core_entries)?;
        let mut projector = self.lock_projector()?;
        let res = indexes.with_core(|idx| projector.set_entries(core_entries, idx))?;
        res.map_err(Into::into)
    }

    /// Bounded, lossless drain: returns `BatchTooLarge` without mutating the queue or
    /// `issued_revision` if `byte_budget` or the planned batch exceeds hard FFI limits.
    pub fn drain(&self, byte_budget: u64) -> Result<Option<FfiRowBatch>, RowProjectorError> {
        let mut projector = self.lock_projector()?;
        let drained = projector
            .try_drain_bounded(byte_budget, &FFI_DRAIN_LIMITS)
            .map_err(|e| RowProjectorError::BatchTooLarge { reason: e.reason })?;
        Ok(drained.map(Into::into))
    }

    pub fn reset_window(&self, native_revision: u64) -> Result<(), RowProjectorError> {
        self.lock_projector()?.reset_window(native_revision);
        Ok(())
    }

    /// Atomically drains one bounded batch from the projector and commits it into `store`
    /// (lock order: Level 1 -> Level 2). On refusal, immediately resets the projector window to
    /// the store's reported revision inside the same transaction.
    pub fn drain_into_store(
        &self,
        store: Arc<FeedReducerHandle>,
        byte_budget: u64,
    ) -> Result<FfiDrainOutcome, RowProjectorError> {
        let mut projector = self.lock_projector()?;
        let mut reducer = store.lock_reducer()?;
        let Some(batch) = projector
            .try_drain_bounded(byte_budget, &FFI_DRAIN_LIMITS)
            .map_err(|e| RowProjectorError::BatchTooLarge { reason: e.reason })?
        else {
            return Ok(FfiDrainOutcome::Empty);
        };
        match reducer.apply_batch(batch) {
            FeedApplyOutcome::Applied { batch } => Ok(FfiDrainOutcome::Applied {
                batch: batch.into(),
            }),
            FeedApplyOutcome::Rejected {
                reason,
                op_index,
                revision,
            } => {
                projector.reset_window(revision);
                Ok(FfiDrainOutcome::RejectedAndReset {
                    reason: reason.into(),
                    op_index,
                    revision,
                })
            }
        }
    }
}

/// Not called by an app today, so not exported.
impl RowProjectorHandle {
    pub fn issued_revision(&self) -> Result<u64, RowProjectorError> {
        Ok(self.lock_projector()?.issued_revision())
    }

    /// Seeds live streams from `engine` (lock order: Level 1 -> Level 4).
    pub fn seed_streams(&self, engine: Arc<ClientCoreEngine>) -> Result<(), RowProjectorError> {
        let mut projector = self.lock_projector()?;
        let res = engine.with_core_ref(|core| projector.seed_streams(core))?;
        res.map_err(Into::into)
    }

    pub fn apply_change_batch(&self, batch: ChangeBatch) -> Result<(), RowProjectorError> {
        check_change_batch_bounds(&batch)?;
        let mut projector = self.lock_projector()?;
        projector.apply_change_batch(&batch).map_err(Into::into)
    }

    /// Applies card/follower index notifications (validates bounds before locking; lock order: Level 1 -> Level 3).
    pub fn apply_index_notifications(
        &self,
        indexes: Arc<CardIndexes>,
        notifications: IndexNotifications,
    ) -> Result<(), RowProjectorError> {
        check_index_notifications_bounds(&notifications)?;
        let mut projector = self.lock_projector()?;
        indexes.with_core(|idx| projector.apply_index_notifications(idx, &notifications))?;
        Ok(())
    }

    /// Refreshes all card/follower sections from `indexes` (lock order: Level 1 -> Level 3).
    pub fn refresh_cards(&self, indexes: Arc<CardIndexes>) -> Result<(), RowProjectorError> {
        let mut projector = self.lock_projector()?;
        indexes.with_core(|idx| projector.refresh_cards(idx))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_client_core::ThreadKey;

    #[test]
    fn poisoned_reducer_and_projector_handles_return_poisoned_error() {
        let reducer = FeedReducerHandle::new();
        let r = Arc::clone(&reducer);
        let _ = std::thread::spawn(move || {
            let _guard = r.inner.lock().unwrap();
            panic!("intentional poison");
        })
        .join();
        assert_eq!(reducer.revision(), Err(ClientCoreError::Poisoned));
        assert_eq!(reducer.reset(), Err(ClientCoreError::Poisoned));

        let scope = StreamScope::Thread {
            key: ThreadKey {
                account_generation: 1,
                environment_id: "env".into(),
                machine_id: None,
                thread_id: "t-poison".into(),
            },
        };
        let projector = RowProjectorHandle::new(scope, FfiProjectorOptions::default());
        let p = Arc::clone(&projector);
        let _ = std::thread::spawn(move || {
            let _guard = p.inner.lock().unwrap();
            panic!("intentional poison");
        })
        .join();
        assert_eq!(
            projector.issued_revision(),
            Err(RowProjectorError::Poisoned)
        );
        assert_eq!(
            projector.drain_into_store(FeedReducerHandle::new(), 1024),
            Err(RowProjectorError::Poisoned)
        );
    }

    #[test]
    fn concurrent_drain_into_store_is_serialized_and_monotonic() {
        let scope = StreamScope::Thread {
            key: ThreadKey {
                account_generation: 1,
                environment_id: "env".into(),
                machine_id: None,
                thread_id: "t-concurrent".into(),
            },
        };
        let indexes = CardIndexes::new(None);
        let store = FeedReducerHandle::new();
        let projector = RowProjectorHandle::new(scope, FfiProjectorOptions::default());
        let entries: Vec<FfiFeedEntry> = (0..120)
            .map(|i| FfiFeedEntry::Row {
                row: FfiEntryRow {
                    key: format!("row-{i}"),
                    body: FfiRowBody::User {
                        pending: None,
                        timestamp: None,
                        meta: None,
                        actions: None,
                    },
                    text: Some(FfiTextLane {
                        base: 0,
                        value: format!("payload-{i}-{}", "x".repeat(64)),
                    }),
                    output: None,
                    live: None,
                    hide_while_blank: false,
                },
            })
            .collect();
        projector.set_entries(entries, indexes).unwrap();

        let mut threads = Vec::new();
        for _ in 0..4 {
            let p = Arc::clone(&projector);
            let s = Arc::clone(&store);
            threads.push(std::thread::spawn(move || {
                let mut applied = 0usize;
                loop {
                    match p.drain_into_store(Arc::clone(&s), 256).unwrap() {
                        FfiDrainOutcome::Empty => break,
                        FfiDrainOutcome::Applied { .. } => applied += 1,
                        FfiDrainOutcome::RejectedAndReset { .. } => {
                            panic!("concurrent serialized drains must never diverge");
                        }
                    }
                }
                applied
            }));
        }
        let total_applied: usize = threads.into_iter().map(|t| t.join().unwrap()).sum();
        assert!(
            total_applied > 1,
            "small budget should split into multiple batches"
        );
        assert_eq!(store.row_count().unwrap(), 120);
        assert_eq!(
            store.revision().unwrap(),
            projector.issued_revision().unwrap()
        );
    }
}
