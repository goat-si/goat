//! The row model of the native thread feed contract (`apps/mobile/modules/goat-thread-feed/src/contract.ts`): 15 row
//! kinds, their text lanes, the revisioned ops and batches, and [FeedRow::validate], a port of `validateRow` in
//! `reducer.ts`, so the projector refuses a row the native feed would reject instead of sending it.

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

    /// The lanes the kind may hold (`TEXT_LANES_BY_KIND`).
    pub fn lanes(self) -> &'static [TextLaneName] {
        match self {
            Self::User | Self::Assistant | Self::Reasoning | Self::Status => &[TextLaneName::Text],
            Self::Tool => &[TextLaneName::Output],
            _ => &[],
        }
    }

    /// True when the kind may hold `lane`.
    pub fn has_lane(self, lane: TextLaneName) -> bool {
        self.lanes().contains(&lane)
    }

    /// Kinds drawn by the shared WebView pool (`WEBVIEW_ROW_KINDS`).
    pub fn is_webview(self) -> bool {
        matches!(self, Self::HtmlRender | Self::McpApp)
    }
}

/// A row's text lane name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TextLaneName {
    /// The row's own text (user, assistant, reasoning, status).
    Text,
    /// A tool's command output.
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

/// A held lane: `base` is the stream offset (UTF-16 units) of the first held unit.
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowBody {
    User {
        pending: Option<bool>,
        timestamp: Option<String>,
    },
    Assistant {
        streaming: Option<bool>,
        model: Option<String>,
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
        /// Points; the contract needs a positive number.
        height: u32,
        preload_script: Option<String>,
        theme_script: Option<String>,
        restore_label: Option<String>,
    },
    McpApp {
        title: String,
        app_uri: String,
        document: String,
        frame_domains: Vec<String>,
        height: u32,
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

    /// Why the native feed would reject these fields (`validateRow`), if it would.
    pub fn invalid_reason(&self) -> Option<InvalidRowReason> {
        match self {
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
                    (*height == 0).then_some(InvalidRowReason::ZeroHeight)
                }
            }
            Self::McpApp {
                app_uri, height, ..
            } => {
                if !is_http_url(app_uri) {
                    Some(InvalidRowReason::NotHttpUrl)
                } else {
                    (*height == 0).then_some(InvalidRowReason::ZeroHeight)
                }
            }
            _ => None,
        }
    }
}

/// One row as the native feed holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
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

    /// `validateRow`: a non-empty id, lanes only where the kind has them, and the kind's own field rules.
    pub fn validate(&self) -> Result<(), InvalidRow> {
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
            let end = lane.base.checked_add(crate::cursor::utf16_len(&lane.value));
            if end.is_none_or(|end| end > MAX_SAFE_INTEGER) {
                return fail(InvalidRowReason::UnsafeInteger);
            }
        }
        match self.body.invalid_reason() {
            Some(reason) => fail(reason),
            None => Ok(()),
        }
    }
}

/// `Number.MAX_SAFE_INTEGER`: the largest count the feed accepts (`isCount`).
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// A row the native feed would refuse, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidRow {
    pub id: String,
    pub reason: InvalidRowReason,
}

/// Why the native feed would refuse a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InvalidRowReason {
    EmptyId,
    /// A text or output lane on a kind that has none.
    LaneNotOnKind,
    /// A lane offset or a count past [MAX_SAFE_INTEGER].
    UnsafeInteger,
    NoDecisions,
    RepeatedDecision,
    /// An approval needs one localized label per decision.
    LabelPerDecision,
    NotHttpUrl,
    ZeroHeight,
}

impl InvalidRowReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EmptyId => "row id is empty",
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

/// `isHttpUrl` in `reducer.ts`: http(s), a non-empty authority without user info, no control characters or
/// whitespace. Kept to the same plain string rules as the TS, Swift and Kotlin feeds.
pub fn is_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &value[8..]
    } else if lower.starts_with("http://") {
        &value[7..]
    } else {
        return false;
    };
    // JavaScript checks UTF-16 units: no unit <= 0x20 and no 0x7f; every non-ASCII unit passes.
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

/// One revisioned change to the native feed's rows (`RowOp`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowOp {
    /// `after_id: None` inserts at the top of the window.
    Insert {
        after_id: Option<String>,
        rows: Vec<FeedRow>,
    },
    /// `TextAppended`: `offset` is the held end; append `text`, then drop front units up to `base`.
    AppendText {
        id: String,
        lane: TextLaneName,
        offset: u64,
        text: String,
        base: u64,
    },
    /// `TextReplaced`: the lane becomes `{ base, value: text }`.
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

    /// True for the two text lane ops.
    pub fn is_text(&self) -> bool {
        matches!(self, Self::AppendText { .. } | Self::ReplaceText { .. })
    }
}

/// Ops drained at once. `from_revision`: the revision the native feed must hold (0 before the first batch);
/// `revision`: above `from_revision` and above every revision handed out before (`from_revision + 1` unless a
/// `reset_window` went back to an older native revision); `has_more`: ops are still queued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub ops: Vec<RowOp>,
    pub has_more: bool,
}
