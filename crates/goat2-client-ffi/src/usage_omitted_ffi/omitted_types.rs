//! UniFFI record/enum types for Wave 20-R R-20F (Omitted-Output Hydration, Deferred-Work
//! `read_page` Range Planner, `TurnDiffStat`, and 400-Line `file_change` Inline Diff).

use goat2_client_core::usage_omitted as core;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeferredTurnRange {
    pub run_id: String,
    pub from_seq: u64,
    pub to_seq: u64,
    pub omitted_items: u32,
    pub duration_ms: Option<u64>,
    pub turn_index: Option<u32>,
}

impl From<core::DeferredTurnRange> for FfiDeferredTurnRange {
    fn from(v: core::DeferredTurnRange) -> Self {
        Self {
            run_id: v.run_id,
            from_seq: v.from_seq,
            to_seq: v.to_seq,
            omitted_items: v.omitted_items,
            duration_ms: v.duration_ms,
            turn_index: v.turn_index,
        }
    }
}

impl From<FfiDeferredTurnRange> for core::DeferredTurnRange {
    fn from(v: FfiDeferredTurnRange) -> Self {
        Self {
            run_id: v.run_id,
            from_seq: v.from_seq,
            to_seq: v.to_seq,
            omitted_items: v.omitted_items,
            duration_ms: v.duration_ms,
            turn_index: v.turn_index,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTurnSeqAnchor {
    pub run_id: Option<String>,
    pub seq: Option<u64>,
}

impl From<FfiTurnSeqAnchor> for core::TurnSeqAnchor {
    fn from(v: FfiTurnSeqAnchor) -> Self {
        Self {
            run_id: v.run_id,
            seq: v.seq,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeferredWorkReadPagePlanInput {
    pub thread_id: String,
    pub machine_id: Option<String>,
    pub run_id: String,
    pub from_seq: u64,
    pub to_seq: u64,
    pub transport_environment_id: Option<String>,
    pub remote_machine_node_id: Option<String>,
    pub remote_machine_name: Option<String>,
    pub max_limit: Option<u32>,
}

impl From<FfiDeferredWorkReadPagePlanInput> for core::DeferredWorkReadPagePlanInput {
    fn from(v: FfiDeferredWorkReadPagePlanInput) -> Self {
        Self {
            thread_id: v.thread_id,
            machine_id: v.machine_id,
            run_id: v.run_id,
            from_seq: v.from_seq,
            to_seq: v.to_seq,
            transport_environment_id: v.transport_environment_id,
            remote_machine_node_id: v.remote_machine_node_id,
            remote_machine_name: v.remote_machine_name,
            max_limit: v.max_limit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeferredWorkReadPagePlan {
    pub method: String,
    pub transport_environment_id: Option<String>,
    pub wire_thread_id: String,
    pub run_id: String,
    pub before: u64,
    pub limit: u32,
    pub from_seq: u64,
    pub to_seq: u64,
    pub remote_machine_node_id: Option<String>,
    pub remote_machine_name: Option<String>,
    pub has_more_pages_possible: bool,
    pub params_json: String,
}

impl From<core::DeferredWorkReadPagePlan> for FfiDeferredWorkReadPagePlan {
    fn from(v: core::DeferredWorkReadPagePlan) -> Self {
        Self {
            method: v.method,
            transport_environment_id: v.transport_environment_id,
            wire_thread_id: v.wire_thread_id,
            run_id: v.run_id,
            before: v.before,
            limit: v.limit,
            from_seq: v.from_seq,
            to_seq: v.to_seq,
            remote_machine_node_id: v.remote_machine_node_id,
            remote_machine_name: v.remote_machine_name,
            has_more_pages_possible: v.has_more_pages_possible,
            params_json: v.params_json,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeferredWorkNextPageCursor {
    pub before: u64,
    pub limit: u32,
    pub next_page_index: u32,
}

impl From<core::DeferredWorkNextPageCursor> for FfiDeferredWorkNextPageCursor {
    fn from(v: core::DeferredWorkNextPageCursor) -> Self {
        Self {
            before: v.before,
            limit: v.limit,
            next_page_index: v.next_page_index,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMergedTurnLinesResult {
    pub merged_lines_json: String,
    pub line_count: u32,
    pub oldest_seq: Option<u64>,
    pub newest_seq: Option<u64>,
    pub has_any_lines: bool,
}

impl From<core::MergedTurnLinesResult> for FfiMergedTurnLinesResult {
    fn from(v: core::MergedTurnLinesResult) -> Self {
        Self {
            merged_lines_json: v.merged_lines_json,
            line_count: v.line_count,
            oldest_seq: v.oldest_seq,
            newest_seq: v.newest_seq,
            has_any_lines: v.has_any_lines,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiParsedTurnItemKind {
    CommandExecution,
    DynamicTool,
    WebSearch,
    FileSearch,
    FileChange,
    Checkpoint,
    ScreenCell,
    Unknown,
}

impl From<core::ParsedTurnItemKind> for FfiParsedTurnItemKind {
    fn from(v: core::ParsedTurnItemKind) -> Self {
        match v {
            core::ParsedTurnItemKind::CommandExecution => Self::CommandExecution,
            core::ParsedTurnItemKind::DynamicTool => Self::DynamicTool,
            core::ParsedTurnItemKind::WebSearch => Self::WebSearch,
            core::ParsedTurnItemKind::FileSearch => Self::FileSearch,
            core::ParsedTurnItemKind::FileChange => Self::FileChange,
            core::ParsedTurnItemKind::Checkpoint => Self::Checkpoint,
            core::ParsedTurnItemKind::ScreenCell => Self::ScreenCell,
            core::ParsedTurnItemKind::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSearchResultKind {
    Web,
    File,
}

impl From<core::SearchResultKind> for FfiSearchResultKind {
    fn from(v: core::SearchResultKind) -> Self {
        match v {
            core::SearchResultKind::Web => Self::Web,
            core::SearchResultKind::File => Self::File,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchResultEntry {
    pub kind: FfiSearchResultKind,
    pub title: Option<String>,
    pub url: Option<String>,
    pub snippet: Option<String>,
    pub file_name: Option<String>,
    pub line: Option<i32>,
    pub column: Option<i32>,
    pub preview: Option<String>,
}

impl From<core::SearchResultEntry> for FfiSearchResultEntry {
    fn from(v: core::SearchResultEntry) -> Self {
        Self {
            kind: v.kind.into(),
            title: v.title,
            url: v.url,
            snippet: v.snippet,
            file_name: v.file_name,
            line: v.line,
            column: v.column,
            preview: v.preview,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiToolOutputLink {
    pub uri: String,
    pub name: String,
}

impl From<core::ToolOutputLink> for FfiToolOutputLink {
    fn from(v: core::ToolOutputLink) -> Self {
        Self {
            uri: v.uri,
            name: v.name,
        }
    }
}

/// Where the bytes of an image come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiToolOutputImageSource {
    /// Kept by the host: ask for it by `attachment_id` (`create_asset_url`).
    Attachment,
    /// The bytes are in `base64_data`.
    InlineBase64,
    /// A file the agent viewed: ask for it by `viewed_image_path` (`workspace_asset_url`).
    ViewedFile,
}

impl From<core::ToolOutputImageSource> for FfiToolOutputImageSource {
    fn from(v: core::ToolOutputImageSource) -> Self {
        match v {
            core::ToolOutputImageSource::Attachment => Self::Attachment,
            core::ToolOutputImageSource::InlineBase64 => Self::InlineBase64,
            core::ToolOutputImageSource::ViewedFile => Self::ViewedFile,
        }
    }
}

/// Whether an image can be asked for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiToolOutputImageState {
    Loadable,
    /// The tool is still running, so the file may not exist yet. Show a placeholder.
    PendingTool,
    /// The log line left the output out. Fetch the item with `get_turn_item` and use its list.
    PendingFetch,
}

impl From<core::ToolOutputImageState> for FfiToolOutputImageState {
    fn from(v: core::ToolOutputImageState) -> Self {
        match v {
            core::ToolOutputImageState::Loadable => Self::Loadable,
            core::ToolOutputImageState::PendingTool => Self::PendingTool,
            core::ToolOutputImageState::PendingFetch => Self::PendingFetch,
        }
    }
}

/// One image of a work item. SVG is never listed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiToolOutputImage {
    pub index: u32,
    pub source: FfiToolOutputImageSource,
    pub state: FfiToolOutputImageState,
    pub attachment_id: Option<String>,
    pub viewed_image_path: Option<String>,
    pub mime_type: String,
    pub base64_data: Option<String>,
}

impl From<core::ToolOutputImage> for FfiToolOutputImage {
    fn from(v: core::ToolOutputImage) -> Self {
        Self {
            index: v.index,
            source: v.source.into(),
            state: v.state.into(),
            attachment_id: v.attachment_id,
            viewed_image_path: v.viewed_image_path,
            mime_type: v.mime_type,
            base64_data: v.base64_data,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScreenCellStatus {
    Running,
    Completed,
    Failed,
    Blocked,
    Cancelled,
}

impl From<core::ScreenCellStatus> for FfiScreenCellStatus {
    fn from(v: core::ScreenCellStatus) -> Self {
        match v {
            core::ScreenCellStatus::Running => Self::Running,
            core::ScreenCellStatus::Completed => Self::Completed,
            core::ScreenCellStatus::Failed => Self::Failed,
            core::ScreenCellStatus::Blocked => Self::Blocked,
            core::ScreenCellStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScreenCellTargetKind {
    Browser,
    Desktop,
    Site,
    App,
    Phone,
}

impl From<core::ScreenCellTargetKind> for FfiScreenCellTargetKind {
    fn from(v: core::ScreenCellTargetKind) -> Self {
        match v {
            core::ScreenCellTargetKind::Browser => Self::Browser,
            core::ScreenCellTargetKind::Desktop => Self::Desktop,
            core::ScreenCellTargetKind::Site => Self::Site,
            core::ScreenCellTargetKind::App => Self::App,
            core::ScreenCellTargetKind::Phone => Self::Phone,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiScreenCellImage {
    pub attachment_id: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_len: Option<u64>,
}

impl From<core::ScreenCellImage> for FfiScreenCellImage {
    fn from(v: core::ScreenCellImage) -> Self {
        Self {
            attachment_id: v.attachment_id,
            mime_type: v.mime_type,
            width: v.width,
            height: v.height,
            byte_len: v.byte_len,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiScreenCellReceipt {
    pub action: String,
    pub target: Option<String>,
    pub status: Option<String>,
    pub detail: Option<String>,
}

impl From<core::ScreenCellReceipt> for FfiScreenCellReceipt {
    fn from(v: core::ScreenCellReceipt) -> Self {
        Self {
            action: v.action,
            target: v.target,
            status: v.status,
            detail: v.detail,
        }
    }
}

/// Display-ready facts of one screen cell. Its text is already cleaned of secrets and internals.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiScreenCellDetail {
    /// The item's own title, or a phrase for `action` when `uses_action_fallback_title` is set.
    pub title: String,
    pub uses_action_fallback_title: bool,
    pub target_label: Option<String>,
    pub target_kind: Option<FfiScreenCellTargetKind>,
    pub activity_label: Option<String>,
    pub action_count: Option<u32>,
    pub action: String,
    pub status: FfiScreenCellStatus,
    /// The cell's status token before normalization, for example `deadline`.
    pub reported_status: Option<String>,
    pub duration_ms: Option<u64>,
    pub duration_label: Option<String>,
    pub images: Vec<FfiScreenCellImage>,
    pub receipts: Vec<FfiScreenCellReceipt>,
    pub diagnostic_note: Option<String>,
    /// The engine token before labelling, for example `builtin`.
    pub engine: Option<String>,
    pub engine_label: Option<String>,
    pub engine_reason: Option<String>,
}

impl From<core::ScreenCellDetail> for FfiScreenCellDetail {
    fn from(v: core::ScreenCellDetail) -> Self {
        Self {
            title: v.title,
            uses_action_fallback_title: v.uses_action_fallback_title,
            target_label: v.target_label,
            target_kind: v.target_kind.map(Into::into),
            activity_label: v.activity_label,
            action_count: v.action_count,
            action: v.action,
            status: v.status.into(),
            reported_status: v.reported_status,
            duration_ms: v.duration_ms,
            duration_label: v.duration_label,
            images: v.images.into_iter().map(Into::into).collect(),
            receipts: v.receipts.into_iter().map(Into::into).collect(),
            diagnostic_note: v.diagnostic_note,
            engine: v.engine,
            engine_label: v.engine_label,
            engine_reason: v.engine_reason,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiParsedTurnItemSummary {
    pub kind: FfiParsedTurnItemKind,
    pub item_id: Option<String>,
    /// Lowercase item status as the host sent it, for example `running`.
    pub status: Option<String>,
    pub tool_name: Option<String>,
    /// The host's one-line outcome of a dynamic tool.
    pub tool_summary: Option<String>,
    pub call_text: Option<String>,
    /// Text to show: the output without the links in `output_links`, else a summary of it.
    pub output_text: Option<String>,
    /// The item's own output with link addresses kept, never a summary. Nil when omitted.
    pub full_output_text: Option<String>,
    /// Short label from `outputMeta` for an omitted output.
    pub output_meta_summary: Option<String>,
    pub exit_code: Option<i32>,
    pub indicates_failure: bool,
    pub output_omitted: bool,
    pub input_summarized: bool,
    pub needs_lazy_fetch: bool,
    pub can_expand: bool,
    pub search_query: Option<String>,
    pub search_patterns: Vec<String>,
    pub search_glob: Option<String>,
    pub search_target: Option<String>,
    pub search_results: Vec<FfiSearchResultEntry>,
    pub output_links: Vec<FfiToolOutputLink>,
    /// Every image of the item, from kept attachments, inline bytes and files the agent viewed.
    pub output_images: Vec<FfiToolOutputImage>,
    /// Set for `screen_cell` items and `screen_run` tools.
    pub screen_cell: Option<FfiScreenCellDetail>,
}

impl From<core::ParsedTurnItemSummary> for FfiParsedTurnItemSummary {
    fn from(v: core::ParsedTurnItemSummary) -> Self {
        Self {
            kind: v.kind.into(),
            item_id: v.item_id,
            status: v.status,
            tool_name: v.tool_name,
            tool_summary: v.tool_summary,
            call_text: v.call_text,
            output_text: v.output_text,
            full_output_text: v.full_output_text,
            output_meta_summary: v.output_meta_summary,
            exit_code: v.exit_code,
            indicates_failure: v.indicates_failure,
            output_omitted: v.output_omitted,
            input_summarized: v.input_summarized,
            needs_lazy_fetch: v.needs_lazy_fetch,
            can_expand: v.can_expand,
            search_query: v.search_query,
            search_patterns: v.search_patterns,
            search_glob: v.search_glob,
            search_target: v.search_target,
            search_results: v.search_results.into_iter().map(Into::into).collect(),
            output_links: v.output_links.into_iter().map(Into::into).collect(),
            output_images: v.output_images.into_iter().map(Into::into).collect(),
            screen_cell: v.screen_cell.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHydratedTurnItemStatus {
    Loaded,
    Empty,
}

impl From<core::HydratedTurnItemStatus> for FfiHydratedTurnItemStatus {
    fn from(v: core::HydratedTurnItemStatus) -> Self {
        match v {
            core::HydratedTurnItemStatus::Loaded => Self::Loaded,
            core::HydratedTurnItemStatus::Empty => Self::Empty,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHydratedTurnItemDetail {
    pub status: FfiHydratedTurnItemStatus,
    pub item_type: Option<String>,
    pub call_text: Option<String>,
    pub output_text: Option<String>,
    pub exit_code: Option<i32>,
    pub output_still_omitted: bool,
    pub empty_note: Option<String>,
    pub links: Vec<FfiToolOutputLink>,
    /// Every image of the item, from kept attachments, inline bytes and files the agent viewed.
    pub images: Vec<FfiToolOutputImage>,
    /// Set for `screen_cell` items and `screen_run` tools, also when `status` is `Empty`.
    pub screen_cell: Option<FfiScreenCellDetail>,
}

impl From<core::HydratedTurnItemDetail> for FfiHydratedTurnItemDetail {
    fn from(v: core::HydratedTurnItemDetail) -> Self {
        Self {
            status: v.status.into(),
            item_type: v.item_type,
            call_text: v.call_text,
            output_text: v.output_text,
            exit_code: v.exit_code,
            output_still_omitted: v.output_still_omitted,
            empty_note: v.empty_note,
            links: v.links.into_iter().map(Into::into).collect(),
            images: v.images.into_iter().map(Into::into).collect(),
            screen_cell: v.screen_cell.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTurnDiffStat {
    pub run_id: Option<String>,
    pub file_count: u32,
    pub additions: u32,
    pub deletions: u32,
    pub turn_count: Option<u32>,
    pub files_label: String,
    pub compact_label: String,
    pub full_label: String,
    pub accessibility_label: String,
}

impl From<core::TurnDiffStat> for FfiTurnDiffStat {
    fn from(v: core::TurnDiffStat) -> Self {
        Self {
            run_id: v.run_id,
            file_count: v.file_count,
            additions: v.additions,
            deletions: v.deletions,
            turn_count: v.turn_count,
            files_label: v.files_label,
            compact_label: v.compact_label,
            full_label: v.full_label,
            accessibility_label: v.accessibility_label,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFileChangeInlineDiffStatus {
    Loaded,
    OmittedNeedsFetch,
    Failed,
    Empty,
}

impl From<core::FileChangeInlineDiffStatus> for FfiFileChangeInlineDiffStatus {
    fn from(v: core::FileChangeInlineDiffStatus) -> Self {
        match v {
            core::FileChangeInlineDiffStatus::Loaded => Self::Loaded,
            core::FileChangeInlineDiffStatus::OmittedNeedsFetch => Self::OmittedNeedsFetch,
            core::FileChangeInlineDiffStatus::Failed => Self::Failed,
            core::FileChangeInlineDiffStatus::Empty => Self::Empty,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileChangeInlineDiffResult {
    pub status: FfiFileChangeInlineDiffStatus,
    pub display_path: String,
    pub changed_paths: Vec<String>,
    pub patch: Option<String>,
    pub rendered_lines: Vec<String>,
    pub total_lines: u32,
    pub hunk_line_count: u32,
    pub truncated: bool,
    pub exceeds_inline_limit: bool,
    pub patch_omitted: bool,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    pub failure_detail: Option<String>,
    pub empty_note: Option<String>,
}

impl From<core::FileChangeInlineDiffResult> for FfiFileChangeInlineDiffResult {
    fn from(v: core::FileChangeInlineDiffResult) -> Self {
        Self {
            status: v.status.into(),
            display_path: v.display_path,
            changed_paths: v.changed_paths,
            patch: v.patch,
            rendered_lines: v.rendered_lines,
            total_lines: v.total_lines,
            hunk_line_count: v.hunk_line_count,
            truncated: v.truncated,
            exceeds_inline_limit: v.exceeds_inline_limit,
            patch_omitted: v.patch_omitted,
            additions: v.additions,
            deletions: v.deletions,
            failure_detail: v.failure_detail,
            empty_note: v.empty_note,
        }
    }
}

/// Sections of a multi-file patch chosen by `file_change_extract_file_patch`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFilePatchExtraction {
    /// `true` only when a requested path matched a section, so `patch` holds the matching files.
    pub matched: bool,
    /// The matching sections, or the whole patch when `matched` is `false`.
    pub patch: String,
}

impl From<core::FilePatchExtraction> for FfiFilePatchExtraction {
    fn from(v: core::FilePatchExtraction) -> Self {
        Self {
            matched: v.matched,
            patch: v.patch,
        }
    }
}
