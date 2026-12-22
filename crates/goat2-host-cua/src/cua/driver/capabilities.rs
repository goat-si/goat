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
        // These also need the daemon's own word in its handshake.
        let reads = match &self.backend {
            DriverBackend::EmbeddedDaemon(daemon) => Some(&daemon.reads),
            DriverBackend::McpStdio(_) => None,
        };
        caps.two_lane_daemon = reads.is_some_and(|r| r.two_lane);
        caps.shm_frame_ring_8mib = reads.is_some_and(|r| r.shm());
        caps.ax_dsl_diff &= reads.is_some_and(|r| r.dsl_diff);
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
