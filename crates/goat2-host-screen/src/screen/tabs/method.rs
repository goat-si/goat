//! The tab methods the relay serves and how a cell call names them.

/// The tab methods the relay serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::screen) enum TabMethod {
    Open,
    Navigate,
    Back,
    Forward,
    Close,
    Observe,
    Logs,
    ListTabs,
    SelectTab,
    Claim,
    ClaimExternalTab,
    Keep,
    Reload,
    Status,
    ReadPage,
    Fetch,
    Select,
    Evaluate,
    Dialog,
    Upload,
    FillSecret,
    FillLogin,
    FillCard,
    FillOneTimeCode,
    Screenshot,
    Click,
    RightClick,
    Hover,
    TypeText,
    Paste,
    PressKey,
    Scroll,
    SetValue,
    Drag,
    SelectText,
    VerifyState,
    WaitFor,
    ReadSiteNote,
    WriteSiteNote,
    Emulate,
    Network,
    WsFrames,
    Analyze,
    WaitForFunction,
    WaitForDownload,
    DomSettle,
    Pdf,
    ExportHar,
    Route,
    Unroute,
    ClearStorage,
    Batch,
}

impl TabMethod {
    /// The relayed method for a cell call: shared surface methods (observe, screenshot, click,
    /// etc.) route here only on a tab target (on an app target they belong to the app engine).
    pub(in crate::screen) fn route(method: &str, tab_target: bool) -> Option<Self> {
        Some(match method {
            "open_tab" => Self::Open,
            "close_tab" => Self::Close,
            "navigate_tab" => Self::Navigate,
            "back_tab" => Self::Back,
            "forward_tab" => Self::Forward,
            "tab_logs" => Self::Logs,
            "list_tabs" => Self::ListTabs,
            "select_tab" => Self::SelectTab,
            "claim_tab" => Self::Claim,
            "claim_external_tab" => Self::ClaimExternalTab,
            "keep_tab" => Self::Keep,
            "reload_tab" => Self::Reload,
            "tab_status" => Self::Status,
            "read_page" => Self::ReadPage,
            "fetch_tab" => Self::Fetch,
            "select" => Self::Select,
            "tab_evaluate" => Self::Evaluate,
            "tab_dialog" => Self::Dialog,
            "tab_upload" => Self::Upload,
            "tab_fill_secret" => Self::FillSecret,
            "tab_fill_login" => Self::FillLogin,
            "tab_fill_card" => Self::FillCard,
            "tab_fill_one_time_code" => Self::FillOneTimeCode,
            "tab_emulate" => Self::Emulate,
            "tab_network" => Self::Network,
            "tab_ws_frames" => Self::WsFrames,
            "tab_analyze" => Self::Analyze,
            "tab_wait_for_function" => Self::WaitForFunction,
            "tab_wait_for_download" => Self::WaitForDownload,
            "tab_dom_settle" => Self::DomSettle,
            "tab_pdf" => Self::Pdf,
            "tab_export_har" => Self::ExportHar,
            "tab_route" => Self::Route,
            "tab_unroute" => Self::Unroute,
            "tab_clear_storage" => Self::ClearStorage,
            "tab_batch" => Self::Batch,
            "read_site_note" if tab_target => Self::ReadSiteNote,
            "write_site_note" if tab_target => Self::WriteSiteNote,
            "observe" if tab_target => Self::Observe,
            "screenshot" if tab_target => Self::Screenshot,
            "click" if tab_target => Self::Click,
            "right_click" if tab_target => Self::RightClick,
            "hover" if tab_target => Self::Hover,
            "type_text" if tab_target => Self::TypeText,
            "tab_paste" => Self::Paste,
            "press_key" if tab_target => Self::PressKey,
            "scroll" if tab_target => Self::Scroll,
            "set_value" if tab_target => Self::SetValue,
            "drag" if tab_target => Self::Drag,
            "select_text" if tab_target => Self::SelectText,
            "verify_state" if tab_target => Self::VerifyState,
            "wait_for" if tab_target => Self::WaitFor,
            _ => return None,
        })
    }

    /// Whether the call can change the tab; only these can have landed.
    pub(in crate::screen) fn effecting(self) -> bool {
        match self {
            Self::Observe
            | Self::Logs
            | Self::Screenshot
            | Self::VerifyState
            | Self::ListTabs
            | Self::SelectTab
            | Self::Status
            | Self::ReadPage
            | Self::Fetch
            | Self::WaitFor
            | Self::Network
            | Self::WsFrames
            | Self::Analyze
            | Self::WaitForFunction
            | Self::WaitForDownload
            | Self::DomSettle
            | Self::Pdf
            | Self::ExportHar
            | Self::ReadSiteNote => false,
            Self::Open
            | Self::Close
            | Self::Navigate
            | Self::Back
            | Self::Forward
            | Self::Reload
            | Self::Claim
            | Self::ClaimExternalTab
            | Self::Keep
            | Self::Click
            | Self::RightClick
            | Self::Hover
            | Self::TypeText
            | Self::Paste
            | Self::PressKey
            | Self::Scroll
            | Self::SetValue
            | Self::Drag
            | Self::SelectText
            | Self::Select
            | Self::Dialog
            | Self::Upload
            | Self::Evaluate
            | Self::FillSecret
            | Self::FillLogin
            | Self::FillCard
            | Self::FillOneTimeCode
            | Self::Emulate
            | Self::Route
            | Self::Unroute
            | Self::ClearStorage
            | Self::WriteSiteNote
            | Self::Batch => true,
        }
    }

    /// Whether this tab call is a read-only or wait operation that blocks up to 25s while a human
    /// is actively using the tab (`observe`, `read`, `screenshot`, `waitFor`, `collect`, etc.).
    pub(in crate::screen) fn is_cobrowsing_read_wait(self, args: &serde_json::Value) -> bool {
        if !self.effecting() {
            return true;
        }
        // `tab.collect()` / `tab.extract()` dispatch a read-only extraction via `tab_evaluate`.
        if self == Self::Evaluate && args.get("readOnly") == Some(&serde_json::Value::Bool(true)) {
            return true;
        }
        false
    }
}
