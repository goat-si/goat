//! Wave 22-R R1 exports for Settings > Threads > Tool calls: which activity rows a thread shows.
//! The rule is in goat2_client_core::thread_control::tool_visibility.

use goat2_client_core::thread_control::{
    self as core_tc, ToolCallVisibility, ToolVisibilityDecision, ToolVisibilityItem,
    ToolVisibilityReason,
};

use super::{FfiThreadControlError, run_contained};

/// The person's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiToolCallVisibility {
    ShowAll,
    /// Hides finished calls that worked.
    HideSuccessful,
    HideAll,
    /// Shows answers, and only the activity that explains them.
    Zen,
}

impl From<ToolCallVisibility> for FfiToolCallVisibility {
    fn from(v: ToolCallVisibility) -> Self {
        match v {
            ToolCallVisibility::ShowAll => Self::ShowAll,
            ToolCallVisibility::HideSuccessful => Self::HideSuccessful,
            ToolCallVisibility::HideAll => Self::HideAll,
            ToolCallVisibility::Zen => Self::Zen,
        }
    }
}

impl From<FfiToolCallVisibility> for ToolCallVisibility {
    fn from(v: FfiToolCallVisibility) -> Self {
        match v {
            FfiToolCallVisibility::ShowAll => Self::ShowAll,
            FfiToolCallVisibility::HideSuccessful => Self::HideSuccessful,
            FfiToolCallVisibility::HideAll => Self::HideAll,
            FfiToolCallVisibility::Zen => Self::Zen,
        }
    }
}

/// What decided whether a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiToolVisibilityReason {
    ShowAll,
    /// The setting does not cover this kind of row.
    NotAToolCall,
    /// An approval or a question waits for the person. An app that docks it elsewhere can skip the row.
    OpenRequest,
    AnsweredQuestion,
    FailedCall,
    /// The call runs, or was stopped.
    UnfinishedCall,
    SuccessfulCall,
    /// Hide all is on.
    AnyCall,
    ZenKept,
    ZenHidden,
}

impl From<ToolVisibilityReason> for FfiToolVisibilityReason {
    fn from(v: ToolVisibilityReason) -> Self {
        match v {
            ToolVisibilityReason::ShowAll => Self::ShowAll,
            ToolVisibilityReason::NotAToolCall => Self::NotAToolCall,
            ToolVisibilityReason::OpenRequest => Self::OpenRequest,
            ToolVisibilityReason::AnsweredQuestion => Self::AnsweredQuestion,
            ToolVisibilityReason::FailedCall => Self::FailedCall,
            ToolVisibilityReason::UnfinishedCall => Self::UnfinishedCall,
            ToolVisibilityReason::SuccessfulCall => Self::SuccessfulCall,
            ToolVisibilityReason::AnyCall => Self::AnyCall,
            ToolVisibilityReason::ZenKept => Self::ZenKept,
            ToolVisibilityReason::ZenHidden => Self::ZenHidden,
        }
    }
}

/// Whether a row shows, and why.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiToolVisibilityDecision {
    pub visible: bool,
    pub reason: FfiToolVisibilityReason,
    /// The row reads as a failure, also when the provider reported the call as completed.
    pub indicates_failure: bool,
}

impl From<ToolVisibilityDecision> for FfiToolVisibilityDecision {
    fn from(v: ToolVisibilityDecision) -> Self {
        Self {
            visible: v.visible,
            reason: v.reason.into(),
            indicates_failure: v.indicates_failure,
        }
    }
}

/// The facts of one activity row, for an app that already parsed its item.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiToolVisibilityItem {
    /// Turn item type such as command_execution.
    pub item_type: String,
    /// Turn item status such as completed.
    pub status: String,
    pub indicates_failure: bool,
    /// A question the person answered.
    pub has_answer: bool,
    /// Severity of a system_notice.
    #[uniffi(default = None)]
    pub severity: Option<String>,
    /// A computer use cell that is running, which shows live.
    #[uniffi(default = false)]
    pub is_running_screen_cell: bool,
}

impl From<FfiToolVisibilityItem> for ToolVisibilityItem {
    fn from(v: FfiToolVisibilityItem) -> Self {
        Self {
            item_type: v.item_type,
            status: v.status,
            indicates_failure: v.indicates_failure,
            has_answer: v.has_answer,
            severity: v.severity,
            is_running_screen_cell: v.is_running_screen_cell,
        }
    }
}

/// Reads the saved toolCallVisibility setting. An unknown value reads as Show all.
#[uniffi::export]
pub fn tool_call_visibility_from_setting(
    raw: String,
) -> Result<FfiToolCallVisibility, FfiThreadControlError> {
    run_contained(|| Ok(ToolCallVisibility::from_setting(&raw).into()))
}

/// The value to save for a choice, such as hideSuccessful.
#[uniffi::export]
pub fn tool_call_visibility_setting(
    visibility: FfiToolCallVisibility,
) -> Result<String, FfiThreadControlError> {
    run_contained(|| Ok(ToolCallVisibility::from(visibility).setting().to_owned()))
}

/// Whether a row shows. Assistant replies in Zen are chosen by the feed, not by this rule.
#[uniffi::export]
pub fn tool_visibility(
    item: FfiToolVisibilityItem,
    visibility: FfiToolCallVisibility,
) -> Result<FfiToolVisibilityDecision, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::tool_visibility(&item.into(), visibility.into()).into()))
}

/// tool_visibility for a turn item as the host sent it.
#[uniffi::export]
pub fn tool_visibility_json(
    item_json: String,
    visibility: FfiToolCallVisibility,
) -> Result<FfiToolVisibilityDecision, FfiThreadControlError> {
    run_contained(|| {
        core_tc::tool_visibility_json(&item_json, visibility.into())
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// tool_visibility_json for a JSON array of items, one decision per entry in the same order.
#[uniffi::export]
pub fn tool_visibilities_json(
    items_json: String,
    visibility: FfiToolCallVisibility,
) -> Result<Vec<FfiToolVisibilityDecision>, FfiThreadControlError> {
    run_contained(|| {
        core_tc::tool_visibilities_json(&items_json, visibility.into())
            .map(|decisions| decisions.into_iter().map(Into::into).collect())
            .map_err(Into::into)
    })
}
