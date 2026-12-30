//! The row model of the native thread feed contract (`apps/mobile/modules/goat-thread-feed/src/contract.ts`): 15 row

use std::fmt;

/// The 15 row kinds (`FEED_ROW_KINDS`), in contract order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FeedRowKind {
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

impl FeedRowKind {
    /// Every kind, in contract order.
    pub const ALL: [FeedRowKind; 15] = [
        Self::User,
        Self::Assistant,
        Self::Reasoning,
        Self::Tool,
        Self::Diff,
        Self::Plan,
        Self::Approval,
        Self::Subagent,
        Self::Artifact,
        Self::Media,
        Self::Status,
        Self::Separator,
        Self::BotActivity,
        Self::HtmlRender,
        Self::McpApp,
    ];

    /// The wire name.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Reasoning => "reasoning",
            Self::Tool => "tool",
            Self::Diff => "diff",
            Self::Plan => "plan",
            Self::Approval => "approval",
            Self::Subagent => "subagent",
            Self::Artifact => "artifact",
            Self::Media => "media",
            Self::Status => "status",
            Self::Separator => "separator",
            Self::BotActivity => "botActivity",
            Self::HtmlRender => "htmlRender",
            Self::McpApp => "mcpApp",
        }
    }

    pub fn lanes(self) -> &'static [TextLaneName] {
        match self {
            Self::User | Self::Assistant | Self::Reasoning | Self::Status => &[TextLaneName::Text],
            Self::Tool => &[TextLaneName::Output],
            _ => &[],
        }
    }

    pub fn has_lane(self, lane: TextLaneName) -> bool {
        self.lanes().contains(&lane)
    }

    pub fn is_webview(self) -> bool {
        matches!(self, Self::HtmlRender | Self::McpApp)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TextLaneName {
    Text,
    Output,
}

impl TextLaneName {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Output => "output",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextLane {
    pub base: u64,
    pub value: String,
}

impl TextLane {
    pub fn new(base: u64, value: impl Into<String>) -> Self {
        Self {
            base,
            value: value.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkStatus {
    Running,
    Waiting,
    Done,
    Failed,
}

impl WorkStatus {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusTone {
    Info,
    Warning,
    Danger,
}

impl StatusTone {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Danger => "danger",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanItemState {
    Pending,
    Active,
    Done,
}

impl PlanItemState {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Done => "done",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaItemKind {
    Image,
    Video,
    File,
}

impl MediaItemKind {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::File => "file",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

impl ApprovalDecision {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptForSession => "acceptForSession",
            Self::Decline => "decline",
            Self::Cancel => "cancel",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageAction {
    pub id: String,
    pub label: String,
    pub symbol: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanItem {
    pub text: String,
    pub state: PlanItemState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaItem {
    pub id: String,
    pub kind: MediaItemKind,
    pub label: String,
}

/// A row's kind and fields (every field of the contract's row interface except `id` and the lanes).
#[derive(Clone, Debug, PartialEq)]
pub enum RowBody {
    User {
        pending: Option<bool>,
        timestamp: Option<String>,
        meta: Option<String>,
        actions: Option<Vec<MessageAction>>,
    },
    Assistant {
        streaming: Option<bool>,
        model: Option<String>,
        meta: Option<String>,
        actions: Option<Vec<MessageAction>>,
    },
    Reasoning {
        collapsed: Option<bool>,
        label: Option<String>,
    },
    Tool {
        title: String,
        status: WorkStatus,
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
        items: Vec<PlanItem>,
    },
    Approval {
        request_id: String,
        title: String,
        detail: Option<String>,
        command: Option<String>,
        decisions: Vec<ApprovalDecision>,
        labels: Vec<String>,
        resolved: Option<bool>,
    },
    Subagent {
        thread_id: String,
        title: String,
        status: WorkStatus,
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
        items: Vec<MediaItem>,
    },
    Status {
        tone: StatusTone,
    },
    Separator {
        label: String,
    },
    BotActivity {
        thread_id: String,
        title: String,
        status: WorkStatus,
        machine: Option<String>,
        detail: Option<String>,
    },
    HtmlRender {
        uri: String,
        title: String,
        /// Points; the contract needs a positive finite number.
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
        /// Points; the contract needs a positive finite number.
        height: f64,
        restore_label: Option<String>,
    },
}

impl RowBody {
    pub fn kind(&self) -> FeedRowKind {
        match self {
            Self::User { .. } => FeedRowKind::User,
            Self::Assistant { .. } => FeedRowKind::Assistant,
            Self::Reasoning { .. } => FeedRowKind::Reasoning,
            Self::Tool { .. } => FeedRowKind::Tool,
            Self::Diff { .. } => FeedRowKind::Diff,
            Self::Plan { .. } => FeedRowKind::Plan,
            Self::Approval { .. } => FeedRowKind::Approval,
            Self::Subagent { .. } => FeedRowKind::Subagent,
            Self::Artifact { .. } => FeedRowKind::Artifact,
            Self::Media { .. } => FeedRowKind::Media,
            Self::Status { .. } => FeedRowKind::Status,
            Self::Separator { .. } => FeedRowKind::Separator,
            Self::BotActivity { .. } => FeedRowKind::BotActivity,
            Self::HtmlRender { .. } => FeedRowKind::HtmlRender,
            Self::McpApp { .. } => FeedRowKind::McpApp,
        }
    }

    pub fn invalid_reason(&self) -> Option<InvalidRowReason> {
        match self {
            Self::User { actions, .. } | Self::Assistant { actions, .. } => {
                if let Some(items) = actions
                    && items.iter().any(|action| action.id.is_empty())
                {
                    return Some(InvalidRowReason::EmptyActionId);
                }
                None
            }
            Self::Approval {
                decisions, labels, ..
            } => {
                if decisions.is_empty() {
                    return Some(InvalidRowReason::NoDecisions);
                }
                for (i, d) in decisions.iter().enumerate() {
                    if decisions[..i].contains(d) {
                        return Some(InvalidRowReason::RepeatedDecision);
                    }
                }
                (labels.len() != decisions.len()).then_some(InvalidRowReason::LabelPerDecision)
            }
            Self::Diff {
                additions,
                deletions,
                ..
            } => (*additions > MAX_SAFE_INTEGER || *deletions > MAX_SAFE_INTEGER)
                .then_some(InvalidRowReason::UnsafeInteger),
            Self::HtmlRender { uri, height, .. } => {
                if !is_http_url(uri) {
                    Some(InvalidRowReason::NotHttpUrl)
                } else {
                    (!(height.is_finite() && *height > 0.0)).then_some(InvalidRowReason::ZeroHeight)
                }
            }
            Self::McpApp {
                app_uri, height, ..
            } => {
                if !is_http_url(app_uri) {
                    Some(InvalidRowReason::NotHttpUrl)
                } else {
                    (!(height.is_finite() && *height > 0.0)).then_some(InvalidRowReason::ZeroHeight)
                }
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedRow {
    pub id: String,
    pub body: RowBody,
    pub text: Option<TextLane>,
    pub output: Option<TextLane>,
}

impl FeedRow {
    pub fn kind(&self) -> FeedRowKind {
        self.body.kind()
    }

    pub fn lane(&self, lane: TextLaneName) -> Option<&TextLane> {
        match lane {
            TextLaneName::Text => self.text.as_ref(),
            TextLaneName::Output => self.output.as_ref(),
        }
    }

    /// [MAX_SAFE_INTEGER], so a subsequent `appendText` offset can never overflow safe JS integers.
    pub fn validate(&self) -> Result<(), InvalidRow> {
        self.validate_with(true)
    }

    pub fn validate_for_ingress(&self) -> Result<(), InvalidRow> {
        self.validate_with(false)
    }

    fn validate_with(&self, bound_lane_end: bool) -> Result<(), InvalidRow> {
        let fail = |reason: InvalidRowReason| {
            Err(InvalidRow {
                id: self.id.clone(),
                reason,
            })
        };
        if self.id.is_empty() {
            return fail(InvalidRowReason::EmptyId);
        }
        let kind = self.kind();
        if self.text.is_some() && !kind.has_lane(TextLaneName::Text) {
            return fail(InvalidRowReason::LaneNotOnKind);
        }
        if self.output.is_some() && !kind.has_lane(TextLaneName::Output) {
            return fail(InvalidRowReason::LaneNotOnKind);
        }
        for lane in [&self.text, &self.output].into_iter().flatten() {
            if lane.base > MAX_SAFE_INTEGER {
                return fail(InvalidRowReason::UnsafeInteger);
            }
            let end = lane.base.checked_add(crate::cursor::utf16_len(&lane.value));
            if end.is_none() || (bound_lane_end && end.is_some_and(|end| end > MAX_SAFE_INTEGER)) {
                return fail(InvalidRowReason::UnsafeInteger);
            }
        }
        match self.body.invalid_reason() {
            Some(reason) => fail(reason),
            None => Ok(()),
        }
    }
}

pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidRow {
    pub id: String,
    pub reason: InvalidRowReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InvalidRowReason {
    EmptyId,
    EmptyActionId,
    LaneNotOnKind,
    UnsafeInteger,
    NoDecisions,
    RepeatedDecision,
    LabelPerDecision,
    NotHttpUrl,
    ZeroHeight,
}

impl InvalidRowReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EmptyId => "row id is empty",
            Self::EmptyActionId => "message action id is empty",
            Self::LaneNotOnKind => "lane on a kind that has none",
            Self::UnsafeInteger => "number past the largest safe integer",
            Self::NoDecisions => "approval needs at least one decision",
            Self::RepeatedDecision => "approval decisions repeat",
            Self::LabelPerDecision => "approval needs one label per decision",
            Self::NotHttpUrl => "not an http(s) URL",
            Self::ZeroHeight => "height must be positive",
        }
    }
}

impl fmt::Display for InvalidRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "row {:?}: {}", self.id, self.reason.as_str())
    }
}

pub fn is_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &value[8..]
    } else if lower.starts_with("http://") {
        &value[7..]
    } else {
        return false;
    };
    if value
        .chars()
        .any(|c| (c as u32) <= 0x20 || c as u32 == 0x7f)
    {
        return false;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    !authority.is_empty() && !authority.contains('@')
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowOp {
    Insert {
        after_id: Option<String>,
        rows: Vec<FeedRow>,
    },
    AppendText {
        id: String,
        lane: TextLaneName,
        offset: u64,
        text: String,
        base: u64,
    },
    ReplaceText {
        id: String,
        lane: TextLaneName,
        base: u64,
        text: String,
    },
    /// The row's fields; lanes absent from `row` keep their held text, and the kind never changes. The projector
    /// never sends lanes here: every lane change is an `AppendText` or `ReplaceText`.
    UpdateItem {
        row: FeedRow,
    },
    Remove {
        ids: Vec<String>,
    },
    ResetWindow {
        rows: Vec<FeedRow>,
    },
}

impl RowOp {
    /// The wire name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Insert { .. } => "insert",
            Self::AppendText { .. } => "appendText",
            Self::ReplaceText { .. } => "replaceText",
            Self::UpdateItem { .. } => "updateItem",
            Self::Remove { .. } => "remove",
            Self::ResetWindow { .. } => "resetWindow",
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self, Self::AppendText { .. } | Self::ReplaceText { .. })
    }
}

/// Ops drained at once. `from_revision`: the revision the native feed must hold (0 before the first batch);
#[derive(Clone, Debug, PartialEq)]
pub struct RowBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<RowOp>,
    pub has_more: bool,
}

/// One operation in a structured ingress batch, preserving wire-malformed ops at their exact index so Rust
/// evaluates every preceding op first (exact first-error ordering parity with `reducer.ts`).
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason ingress batches are processed immediately in O(N) without boxing
pub enum RowOpInput {
    Valid(RowOp),
    Invalid,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowBatchInput {
    pub header_valid: bool,
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<RowOpInput>,
    pub has_more: bool,
}

impl From<RowBatch> for RowBatchInput {
    fn from(batch: RowBatch) -> Self {
        Self {
            header_valid: true,
            from_revision: batch.from_revision,
            revision: batch.revision,
            ops: batch.ops.into_iter().map(RowOpInput::Valid).collect(),
            has_more: batch.has_more,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowBatchRejection {
    RevisionGap,
    OffsetMismatch,
    UnknownId,
    DuplicateId,
    Invalid,
}

impl RowBatchRejection {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::RevisionGap => "revision_gap",
            Self::OffsetMismatch => "offset_mismatch",
            Self::UnknownId => "unknown_id",
            Self::DuplicateId => "duplicate_id",
            Self::Invalid => "invalid",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowBatchDiff {
    pub reset: bool,
    pub inserted: Vec<String>,
    pub removed: Vec<String>,
    pub reloaded: Vec<String>,
    pub updated: Vec<String>,
    pub text: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPosition {
    pub id: String,
    pub position: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLaneUpdate {
    pub id: String,
    pub lane: TextLaneName,
    pub position: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextLaneDelta {
    Append {
        id: String,
        lane: TextLaneName,
        position: u32,
        text: String,
        base: u64,
    },
    Replace {
        id: String,
        lane: TextLaneName,
        position: u32,
        base: u64,
        value: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedViewCommands {
    pub reset: bool,
    pub structural: bool,
    pub reset_forgotten_ids: Vec<String>,
    pub reset_kind_changed_ids: Vec<String>,
    pub reset_kept_same_kind_count: u32,
    pub reset_removed_positions_desc: Vec<u32>,
    pub reset_inserted_positions_asc: Vec<RowPosition>,
    /// On overlapping reset: new positions of surviving LIS rows that must rebind, strictly ascending.
    pub reset_rebound_positions_asc: Vec<u32>,
    pub removed_positions_desc: Vec<u32>,
    pub inserted_positions_asc: Vec<RowPosition>,
    pub updated_positions: Vec<RowPosition>,
    pub text_updates: Vec<TextLaneUpdate>,
    pub prepended: bool,
    pub changes_content_size: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedAppliedBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub diff: RowBatchDiff,
    pub commands: FeedViewCommands,
    pub reset_rows: Vec<FeedRow>,
    pub ordered_ids: Vec<String>,
    pub changed_rows: Vec<FeedRow>,
    pub text_deltas: Vec<TextLaneDelta>,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason UniFFI/FFI records avoid Box; returned once per batch
pub enum FeedApplyOutcome {
    Applied {
        batch: FeedAppliedBatch,
    },
    Rejected {
        revision: u64,
        reason: RowBatchRejection,
        op_index: i32,
    },
}

/// Hard payload limits checked non-destructively before draining from `RowProjector`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrainLimits {
    pub max_ops: usize,
    pub max_rows: usize,
    pub max_bytes: usize,
    pub max_remove_ids_per_op: usize,
    pub max_nested_items_per_row: usize,
}

/// Why a bounded drain preflight refused a queued batch without mutating the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrainBoundsError {
    pub reason: String,
}

impl fmt::Display for DrainBoundsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}
