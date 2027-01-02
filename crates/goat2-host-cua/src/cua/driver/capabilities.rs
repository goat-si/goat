//! Capability-negotiated `v0.79.2-goat.1` operations on [CuaDriver]:
//! - `probe_capabilities` / `tool_supported`
//! - `clipboard_write_rich` (`cua_driver_contract::rich_paste`)
//! - `list_notifications`, `wait_notification`, `notification_action`, `dismiss_notification`
//!   (`cua_driver_contract::notifications`)

use cua_driver_contract::notifications::{
    DismissNotificationInput, DismissNotificationOutput, ListNotificationsInput,
    ListNotificationsOutput, NotificationActionInput, NotificationActionOutput,
    WaitNotificationInput, WaitNotificationOutput,
};
use cua_driver_contract::rich_paste::{
    ClipboardWriteRichInput, RichPasteOutcome, RichPasteRequest,
};

use super::*;
use crate::cua::capabilities::{
    DriverCapabilities, filter_and_redact_notifications, filter_wait_notification_output,
    validate_and_build_rich_paste, validate_dismiss_notification_input,
    validate_notification_action_input, validate_notification_filter_app,
};

/// What a tree read of the running driver does about OCR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeReadOcr {
    /// It reads pixels on its own unless `"include_ocr": false` says not to.
    TurnOff,
    /// It has no OCR.
    HasNone,
    /// Nobody knows, so with screen capture off the read must not be made.
    Unproven,
}

impl CuaDriver {
    /// Checks whether the running driver's advertised `tools/list` schema includes `tool`.
    /// Reuses the non-poisoning `advertised_tool_params` cache so transient probe failures return
    /// [ToolParamSupport::Unverifiable] and retry on later calls.
    pub async fn tool_supported(&self, tool: &str) -> ToolParamSupport {
        let Ok(map) = self
            .advertised_tool_params
            .get_or_try_init(|| self.fetch_advertised_tool_params())
            .await
        else {
            return ToolParamSupport::Unverifiable;
        };
        if map.contains_key(tool) {
            ToolParamSupport::Supported
        } else {
            ToolParamSupport::Unsupported
        }
    }

    /// Whether this driver's set_value takes delivery_mode. One that does not list it refuses the whole call for it.
    pub(crate) async fn set_value_takes_delivery_mode(&self) -> bool {
        self.tool_param_support("set_value", "delivery_mode").await == ToolParamSupport::Supported
    }

    /// How a tree read is kept from reading the screen's pixels as well (OCR).
    pub(crate) async fn tree_read_without_ocr(&self) -> TreeReadOcr {
        let supports = async |param: &str| self.tool_param_support("get_window_state", param).await;
        match supports("include_ocr").await {
            ToolParamSupport::Supported => TreeReadOcr::TurnOff,
            // Omitting `include_ocr` is safe only on Linux with the audited pinned `cua-driver` release (zero OCR
            // in `platform-linux`) whose verified schema declares `include_screenshot` (always `false` on tree
            // reads). macOS/Windows require `include_ocr` in the schema so `"include_ocr": false` is sent.
            ToolParamSupport::Unsupported
                if driver_version_confirms_no_implicit_ocr(&self.version)
                    && supports("include_screenshot").await == ToolParamSupport::Supported =>
            {
                TreeReadOcr::HasNone
            }
            ToolParamSupport::Unsupported | ToolParamSupport::Unverifiable => TreeReadOcr::Unproven,
        }
    }

    /// Probes the running driver's advertised `tools/list` schemas and resolves its wire
    /// [manifest::ToolSet] dynamically (falling back to [manifest::ToolSet::of_version] without
    /// poisoning the cache if the probe fails).
    pub async fn probe_tool_set(&self) -> manifest::ToolSet {
        let _ = self
            .advertised_tool_params
            .get_or_try_init(|| self.fetch_advertised_tool_params())
            .await;
        self.tool_set()
    }

    /// Negotiates `v0.79.2-goat.1` additive capabilities against the live driver's semver and
    /// advertised `tools/list` schemas. Fails closed (`DriverCapabilities::default()`) on older
    /// versions or failed schema probes without poisoning the cache.
    pub async fn probe_capabilities(&self) -> DriverCapabilities {
        if !crate::cua::desktop::input_plan::driver_version_at_least(
            &self.version,
            crate::cua::capabilities::V0792_CAPABILITIES_MIN_DRIVER_VERSION,
        ) {
            return DriverCapabilities::default();
        }
        let Ok(map) = self
            .advertised_tool_params
            .get_or_try_init(|| self.fetch_advertised_tool_params())
            .await
        else {
            return DriverCapabilities::default();
        };
        let mut caps = DriverCapabilities::negotiate(&self.version, map);
        // The daemon names these two in its handshake.
        let reads = match &self.backend {
            DriverBackend::EmbeddedDaemon(daemon) => Some(&daemon.reads),
            DriverBackend::McpStdio(_) => None,
        };
        caps.two_lane_daemon = reads.is_some_and(|r| r.two_lane);
        caps.shm_frame_ring_8mib = reads.is_some_and(|r| r.shm());
        caps.ax_dsl_diff &= tree_diff::switched_on();
        caps
    }

    /// Lets this driver's manifest use the settle tool it advertises, so its own event listeners can
    /// answer. The manifest GOAT writes at start names only tools every pinned driver has. True
    /// when the manifest in force allows the tool.
    pub(crate) fn allow_advertised_settle(&self, caps: &DriverCapabilities) -> bool {
        let tool = crate::cua::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL;
        if !caps.native_wait_for_window_settle {
            return false;
        }
        if self.manifest_allows_tool(tool) {
            return true;
        }
        if !self.supports_manifest_hot_reload() {
            return false;
        }
        let current = self
            .manifest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .text
            .clone();
        // The tool list ends the manifest (manifest.rs capability_manifest).
        self.reload_capability_manifest(&format!("{current}    - \"{tool}\"\n"))
            .is_ok()
    }

    /// Capability-negotiated rich clipboard write (`clipboard_write_rich`, HTML/Markdown <= 1 MiB).
    ///
    /// Fails closed before any RPC when `--read-only` is active, payload validation fails,
    /// `restore_clipboard` is requested, the driver predates `v0.79.2-goat.1` or does not advertise
    /// `clipboard_write_rich`, or the capability manifest does not allow `clipboard_write_rich`.
    pub async fn clipboard_write_rich(
        &self,
        req: &RichPasteRequest,
        session: Option<&str>,
    ) -> Result<RichPasteOutcome, CuaError> {
        let tool = ClipboardWriteRichInput::TOOL_NAME;
        if self.mcp_flags().read_only {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        let input = validate_and_build_rich_paste(req, session)?;
        let caps = self.probe_capabilities().await;
        if !caps.rich_paste || !self.manifest_allows_tool(tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        self.call::<ClipboardWriteRichInput, RichPasteOutcome>(&input)
            .await
    }

    /// Capability-negotiated desktop notification listing (`list_notifications`).
    ///
    /// Refuses excluded `app_id` filters before dispatch and strips any excluded or unattributed
    /// notifications from the response before returning.
    pub async fn list_notifications(
        &self,
        input: &ListNotificationsInput,
    ) -> Result<ListNotificationsOutput, CuaError> {
        let tool = ListNotificationsInput::TOOL_NAME;
        validate_notification_filter_app(tool, input.app_id.as_deref())?;
        let caps = self.probe_capabilities().await;
        if !caps.notifications_read || !self.manifest_allows_tool(tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        let raw = self
            .call::<ListNotificationsInput, ListNotificationsOutput>(input)
            .await?;
        Ok(filter_and_redact_notifications(raw))
    }

    /// Capability-negotiated desktop notification wait (`wait_notification`).
    ///
    /// Refuses excluded `app_id` filters before dispatch and clears both `matched` and
    /// `notification` if an excluded or unattributed notification matched.
    pub async fn wait_notification(
        &self,
        input: &WaitNotificationInput,
    ) -> Result<WaitNotificationOutput, CuaError> {
        let tool = WaitNotificationInput::TOOL_NAME;
        validate_notification_filter_app(tool, input.app_id.as_deref())?;
        let caps = self.probe_capabilities().await;
        if !caps.notifications_wait || !self.manifest_allows_tool(tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        let raw = self
            .call::<WaitNotificationInput, WaitNotificationOutput>(input)
            .await?;
        Ok(filter_wait_notification_output(raw))
    }

    /// Capability-negotiated desktop notification action (`notification_action`) with TOCTOU
    /// identity completeness and hard excluded-app denylist enforcement.
    pub async fn notification_action(
        &self,
        input: &NotificationActionInput,
    ) -> Result<NotificationActionOutput, CuaError> {
        let tool = NotificationActionInput::TOOL_NAME;
        if self.mcp_flags().read_only {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        validate_notification_action_input(input)?;
        let caps = self.probe_capabilities().await;
        if !caps.notifications_action || !self.manifest_allows_tool(tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        self.call::<NotificationActionInput, NotificationActionOutput>(input)
            .await
    }

    /// Capability-negotiated desktop notification dismissal (`dismiss_notification`) with TOCTOU
    /// identity completeness and hard excluded-app denylist enforcement.
    pub async fn dismiss_notification(
        &self,
        input: &DismissNotificationInput,
    ) -> Result<DismissNotificationOutput, CuaError> {
        let tool = DismissNotificationInput::TOOL_NAME;
        if self.mcp_flags().read_only {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        validate_dismiss_notification_input(input)?;
        let caps = self.probe_capabilities().await;
        if !caps.notifications_dismiss || !self.manifest_allows_tool(tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        self.call::<DismissNotificationInput, DismissNotificationOutput>(input)
            .await
    }
}
