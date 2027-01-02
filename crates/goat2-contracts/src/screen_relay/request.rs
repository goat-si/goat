//! Browser tab request wire variants.

use super::*;

/// What the host asks the desktop to do with a thread's tabs, tagged by op.
// discipline-allow: suppression-reason preserve the existing public request variant fields.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScreenTabRequest {
    /// Open an agent tab for the thread (port openAgentTab).
    Open { url: ScreenRelayUrl },
    /// Close an agent tab (closeAgentTab). The desktop refuses an agent's close of a tab the person opened
    /// (`user_owned_tab`).
    Close {
        tab_ref: ScreenTabRef,
        /// The person closes the tab from a live view. Set by the host only, never from an agent's call.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        by_person: Option<bool>,
    },
    /// Navigate a tab (navigate).
    Navigate {
        tab_ref: ScreenTabRef,
        url: ScreenRelayUrl,
    },
    /// Go back or forward (history).
    History {
        tab_ref: ScreenTabRef,
        direction: ScreenTabHistoryDirection,
    },
    /// Read the page (observe).
    Observe {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabObserveLimits")]
        limits: Option<ScreenTabObserveLimits>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        interactive_only: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        full_page: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelaySelector")]
        scope: Option<ScreenRelaySelector>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabObserveQuery")]
        query: Option<ScreenTabObserveQuery>,
        /// Answer with a shorter form of the page.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        compact: Option<bool>,
        /// Host validation reads do not satisfy the agent's obligation to observe after hand-back.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        internal: Option<bool>,
    },
    /// Read console and network logs after a sequence number or timestamp (logs).
    Logs {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::serde_util::safe_u64_opt::serialize",
            deserialize_with = "present_safe_u64"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        since: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::serde_util::safe_u64_opt::serialize",
            deserialize_with = "present_safe_u64"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        since_timestamp_ms: Option<u64>,
    },
    /// Ask again for an earlier request's receipt after a lost reply (receipt).
    Receipt { request_id: ScreenRelayRequestId },
    /// Click an element, selector, or viewport point.
    Click {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabMouseButton")]
        button: Option<ScreenTabMouseButton>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u8")]
        count: Option<u8>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabModifier>")]
        modifiers: Option<Vec<ScreenTabModifier>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        checked: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
        /// Keep the button down this long. Not with a count or checked.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 10000))]
        hold_ms: Option<u32>,
    },
    /// Hover the pointer over an element, selector, or viewport point.
    Hover {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
    },
    /// Type text into the focused element or an optional target.
    TypeText {
        tab_ref: ScreenTabRef,
        text: ScreenRelayText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        /// Replace what the field holds.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        replace: Option<bool>,
    },
    /// Press a key with optional modifiers.
    PressKey {
        tab_ref: ScreenTabRef,
        key: ScreenRelayKey,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabModifier>")]
        modifiers: Option<Vec<ScreenTabModifier>>,
        /// Clicked first. For an element the key goes out only when the focus landed there.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        /// Keep the key down this long. The page sees one press and one release.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 10000))]
        hold_ms: Option<u32>,
    },
    /// Scroll the viewport or an optional target.
    Scroll {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "i32")]
        delta_x: Option<i32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "i32")]
        delta_y: Option<i32>,
    },
    /// Replace an input field's value directly.
    SetValue {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        text: ScreenRelayText,
    },
    /// Drag from one target to another, optionally through a path of points and in a given
    /// number of intermediate pointer moves.
    Drag {
        tab_ref: ScreenTabRef,
        from: ScreenTabTarget,
        to: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDragSteps")]
        steps: Option<ScreenTabDragSteps>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDragPath")]
        path: Option<ScreenTabDragPath>,
    },
    /// Select text or place a caret inside a target.
    SelectText {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        text: ScreenRelayText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        occurrence: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        prefix: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        suffix: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTextSelection")]
        selection: Option<ScreenTabTextSelection>,
    },
    /// Check a tab condition immediately without waiting.
    VerifyState {
        tab_ref: ScreenTabRef,
        condition: Box<ScreenTabCondition>,
    },
    /// Capture a PNG or JPEG screenshot of the tab.
    Screenshot {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        full_page: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        native_pixels: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabScreenshotRegion")]
        region: Option<ScreenTabScreenshotRegion>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabImageFormat")]
        format: Option<ScreenTabImageFormat>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u8")]
        quality: Option<u8>,
        /// Capture only this element.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        /// Restore a minimized window for the capture.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        restore: Option<bool>,
    },
    /// List open tabs for this thread.
    ListTabs {},
    /// Select an existing tab by id, url, mentionId, or identity.
    SelectTab {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        tab_id: Option<ScreenRelayTabId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayUrl")]
        url: Option<ScreenRelayUrl>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        mention_id: Option<ScreenRelayTabId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        identity: Option<ScreenRelayTabId>,
    },
    /// Claim agent control over a tab.
    Claim { tab_ref: ScreenTabRef },
    /// Mark a tab to keep open after the turn ends.
    Keep {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        reason: Option<ScreenRelayShortText>,
    },
    /// Reload the tab.
    Reload {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        ignore_cache: Option<bool>,
    },
    /// Read current tab status (url, title, nav phase, controller).
    Status { tab_ref: ScreenTabRef },
    /// Extract readable page text.
    ReadPage {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_chars: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabReadFormat")]
        format: Option<ScreenTabReadFormat>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        offset: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        revision: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_bytes: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        settle_ms: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelaySelector")]
        scope: Option<ScreenRelaySelector>,
    },
    /// Choose an option in a select control.
    Select {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        value: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        label: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenRelayText>")]
        values: Option<Vec<ScreenRelayText>>,
        /// The option at this position, from 0.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        index: Option<u32>,
    },
    /// Wait for a tab condition to be met.
    WaitFor {
        tab_ref: ScreenTabRef,
        condition: Box<ScreenTabCondition>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
    },
    /// Evaluate a JavaScript expression in the tab.
    Evaluate {
        tab_ref: ScreenTabRef,
        expression: ScreenRelayText,
    },
    /// Accept or dismiss an open JavaScript dialog.
    Dialog {
        tab_ref: ScreenTabRef,
        accept: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        prompt_text: Option<ScreenRelayText>,
    },
    /// Attach local files to a file input element.
    Upload {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        files: Vec<ScreenRelayFilePath>,
    },
    /// Fetch a URL inside the tab's page context.
    Fetch {
        tab_ref: ScreenTabRef,
        url: ScreenRelayUrl,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabReadFormat")]
        format: Option<ScreenTabReadFormat>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_chars: Option<u32>,
    },
    /// Fill a single secret or one-time code directly into the page without exposing it to JS.
    FillSecret {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        origin: ScreenRelayUrl,
        kind: ScreenTabSecretFillKind,
        value: ScreenRelaySecretValue,
    },
    /// Fill a saved login credential directly into the page without exposing it to JS.
    FillLogin {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        origin: ScreenRelayUrl,
        username: ScreenRelaySecretValue,
        password: ScreenRelaySecretValue,
    },
    /// Fill a saved payment card directly into the page without exposing it to JS.
    FillCard {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        origin: ScreenRelayUrl,
        number: ScreenRelaySecretValue,
        expiry_month: ScreenRelaySecretValue,
        expiry_year: ScreenRelaySecretValue,
        cvc: ScreenRelaySecretValue,
        name: ScreenRelaySecretValue,
    },
    /// Host-only: capture a live-preview JPEG frame of a browser tab for the paired person's own
    /// live view (desktop, web, phone, peer panel). The frame shows the page as the person would
    /// see it on their screen: it is not run through the agent `Screenshot` redaction and does not
    /// pause the page. Never exposed to MCP or `screen_run`. Never returns page title or URL.
    LiveFrame {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 16, max = 960))]
        max_width: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u8", range(min = 1, max = 100))]
        quality: Option<u8>,
        /// When true, permits capturing a redacted frame while `controller == "human"` because a
        /// paired operator holds an active live-view takeover lease on this tab.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        allow_human_owner: Option<bool>,
        /// Lets the frame be wider than 960 px, up to its own `maxWidth`. The host then leaves out a `maxWidth`
        /// above 960, which a desktop before this field refuses.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::PreviewFrameCap")]
        frame_cap: Option<crate::PreviewFrameCap>,
    },
    /// Host-only paired-person live-view takeover: transitions tab controller to `"human"`, ends
    /// active agent leases (`user_in_control`), and returns CSS viewport dimensions. Never exposed
    /// to MCP or `screen_run`.
    HumanTakeControl { tab_ref: ScreenTabRef },
    /// Host-only paired-person live-view release: releases all held keys/mouse buttons and clears
    /// the remote human takeover lease so the agent can resume. Never exposed to MCP or `screen_run`.
    HumanReleaseControl { tab_ref: ScreenTabRef },
    /// Host-only paired-person interactive browser input dispatched while a live-view takeover
    /// lease is held. Never exposed to MCP or `screen_run`.
    HumanInput {
        tab_ref: ScreenTabRef,
        event: crate::LiveViewInputEvent,
    },
    /// Host-only paired-person browser navigation dispatched from an interactive live view
    /// without releasing human takeover to the agent or tripping agent collab guards. Never
    /// exposed to MCP or `screen_run`.
    HumanNavigate {
        tab_ref: ScreenTabRef,
        url: ScreenRelayUrl,
    },
    /// Emulate a viewport, color scheme, reduced motion or network conditions on the tab, or
    /// clear them (reset). The desktop also clears them when the agent's hold on the tab ends.
    Emulate {
        tab_ref: ScreenTabRef,
        emulation: ScreenTabEmulation,
    },
    /// Read the tab's recorded HTTP requests (redacted, bounded).
    Network {
        tab_ref: ScreenTabRef,
        query: ScreenTabNetworkQuery,
    },
    /// Read the tab's recorded WebSocket frames (redacted, bounded).
    WsFrames {
        tab_ref: ScreenTabRef,
        query: ScreenTabWsQuery,
    },
    /// One-call site analysis: timing, endpoints, failures, DOM counts, storage key names.
    Analyze { tab_ref: ScreenTabRef },
    /// Open an agent tab in a named or in-memory browser profile. A separate op so an older
    /// desktop answers unsupported_op instead of opening the page in the default profile.
    OpenWithProfile {
        url: ScreenRelayUrl,
        profile: ScreenTabProfile,
    },
    /// Poll a read-only expression (V8 refuses side effects) until it is truthy.
    WaitForFunction {
        tab_ref: ScreenTabRef,
        expression: ScreenRelayText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabFunctionWaitMs")]
        timeout_ms: Option<ScreenTabFunctionWaitMs>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabPollingMs")]
        polling_ms: Option<ScreenTabPollingMs>,
    },
    /// Wait until the page's DOM stops changing (read only, counts only). quietMs without a change settles it; a
    /// parsed page still changing after noisyCeilingMs answers noisy, and timeoutMs ends the wait.
    DomSettle {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDomQuietMs")]
        quiet_ms: Option<ScreenTabDomQuietMs>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDomCeilingMs")]
        noisy_ceiling_ms: Option<ScreenTabDomCeilingMs>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDomSettleMs")]
        timeout_ms: Option<ScreenTabDomSettleMs>,
    },
    /// Wait for a download the tab started (each download answers one wait).
    WaitForDownload {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        filename: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        url_includes: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDownloadWaitMs")]
        timeout_ms: Option<ScreenTabDownloadWaitMs>,
    },
    /// Print the tab to a bounded PDF (fenced like a screenshot; refused on a page secret).
    Pdf {
        tab_ref: ScreenTabRef,
        pdf: ScreenTabPdfOptions,
    },
    /// The tab's recorded HTTP requests as HAR 1.2, built from the redacted network record.
    ExportHar {
        tab_ref: ScreenTabRef,
        query: ScreenTabHarQuery,
    },
    /// Intercept matching requests on the tab's own debugger session (fail-open; cleared when
    /// the cell ends or the agent's hold ends).
    Route {
        tab_ref: ScreenTabRef,
        route: ScreenTabRouteSpec,
    },
    /// Remove one route (by pattern) or every route of the tab, letting held requests go on.
    Unroute {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabRoutePattern")]
        pattern: Option<ScreenTabRoutePattern>,
    },
    /// Clear site storage of the tab's current origin only (absent storages means every kind).
    /// Refused while a person controls the tab or when the origin is blocked.
    ClearStorage {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabStorageKinds")]
        storages: Option<ScreenTabStorageKinds>,
    },
    /// Open an agent tab explicitly pinned to a named browser engine (e.g. `chrome` or `builtin`)
    /// and optional Chrome profile label.
    OpenInEngine {
        url: ScreenRelayUrl,
        engine: crate::BrowserEngine,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        profile: Option<ScreenRelayShortText>,
    },
    /// List open tabs in an explicitly named browser engine (e.g. `chrome` non-incognito user tabs).
    ListEngineTabs {
        engine: crate::BrowserEngine,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        profile: Option<ScreenRelayShortText>,
    },
    /// Claim an existing user tab in-place, in an external browser engine (e.g. `chrome`) or in the
    /// Desktop browser (`builtin`), with optional origin/URL staleness guards (`stale_tab_mention`).
    ClaimExternalTab {
        engine: crate::BrowserEngine,
        tab_id: ScreenRelayTabId,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        profile: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayUrl")]
        expected_origin: Option<ScreenRelayUrl>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayUrl")]
        expected_url: Option<ScreenRelayUrl>,
        /// The person's @tab mention this claim answers. The host sets it only after it matched the mention
        /// to one of the turn's own binding hints; an agent cannot.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        mention_id: Option<ScreenRelayTabId>,
    },
    /// Paste text into the page.
    Paste(ScreenTabPaste),
    /// Read rows from a list on the page.
    Extract(ScreenTabExtract),
    /// Read rows from a list that loads more as it scrolls.
    Collect(ScreenTabCollect),
    /// Read the Send to GOAT inbox of the browser profile.
    ReadInbox(ScreenInboxRead),
    /// Remove items from the Send to GOAT inbox.
    ClearInbox(ScreenInboxClear),
    /// Host-only: a run finished. The desktop gives back every tab of the thread it claimed for a request up
    /// to and including `through` (the last one numbered when the run finished), and closes none of them.
    /// Ignored when `through` belongs to another attachment.
    ReleaseClaimedTabs { through: ScreenRelayRequestId },
    /// An op from a newer host, preserved unchanged. The desktop answers refused
    /// unsupported_op without doing anything.
    #[serde(untagged)]
    Unknown(ScreenTabRequestUnknown),
}
