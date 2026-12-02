//! MCP code-mode exposure, telemetry, redaction, and cell item recording helpers.

use goat2_contracts::{ItemId, LogEvent};

use crate::api::{Caller, McpGrant};
use crate::core::Host;

impl Host {
    pub(super) async fn op_resolve_code_mode_exposed(&self, grant: &McpGrant) -> bool {
        let gate_reason = self.inner.sandbox_probe.gate_reason();
        self.inner
            .code_mode_probes
            .resolve_exposed_with_sandbox(
                grant,
                crate::mcp::code_mode::DEFAULT_PROBE_WAIT,
                gate_reason.as_deref(),
            )
            .await
    }

    pub(super) fn op_sandbox_gate_reason(&self) -> Option<String> {
        self.inner.sandbox_probe.gate_reason()
    }

    pub(super) fn op_is_code_mode_disabled_live(&self, grant: &McpGrant) -> bool {
        if grant.code_mode_setting == goat2_contracts::ProviderCodeMode::Off {
            return true;
        }
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.inner.providers.instance(id))
            .is_some_and(|inst| {
                crate::providers::settings::code_mode_of(&inst.config)
                    == goat2_contracts::ProviderCodeMode::Off
            })
    }

    pub(super) fn op_provider_version(&self, grant: &McpGrant) -> Option<String> {
        grant
            .provider_instance_id
            .as_deref()
            .and_then(|id| self.inner.providers.probe_version(id))
    }

    pub(super) fn op_record_mcp_initialize(
        &self,
        grant: &McpGrant,
        client_name: Option<&str>,
        has_native_code_mode: bool,
    ) {
        self.inner.code_mode_probes.record_mcp_initialize(
            &grant.thread_id,
            grant.process_generation,
            client_name,
            has_native_code_mode,
        );
    }

    pub(super) fn op_turn_code_task_count(
        &self,
        caller: &Caller,
    ) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
        self.inner
            .turn_code_task_counts
            .lock()
            .expect("turn_code_task_counts")
            .entry(caller.thread_id.clone())
            .or_insert_with(|| std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)))
            .clone()
    }

    pub(super) fn op_redact_text(&self, text: &str) -> String {
        let without_live = self.inner.approval_values.redact(text);
        crate::secrets::redact::redact_text(&without_live)
    }

    pub(super) async fn op_record_code_cell_item(
        &self,
        caller: &Caller,
        cell_id: &str,
        status: goat2_contracts::ScreenRunStatus,
        action: goat2_contracts::ScreenCellActionKind,
        started_at: String,
        duration_ms: u64,
    ) {
        let Ok(_guard) = self.fence(caller).await else {
            return;
        };
        let screen_turn_id = self
            .runtime_of(&caller.thread_id)
            .and_then(|rt| rt.screen_turn_id);
        let completed_at = crate::util::now_rfc3339();
        let item = goat2_contracts::TurnItem {
            id: ItemId::from(cell_id),
            thread_id: caller.thread_id.clone(),
            run_id: Some(caller.run_id.clone()),
            provider_thread_id: None,
            provider_turn_id: screen_turn_id,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: Some(started_at),
            completed_at: Some(completed_at.clone()),
            updated_at: completed_at,
            body: goat2_contracts::TurnItemBody::ScreenCell {
                cell_status: status,
                action,
                engine: None,
                duration_ms,
                images: Vec::new(),
            },
        };
        let _ = self.append(
            &caller.thread_id,
            vec![LogEvent::ItemCompleted(Box::new(
                goat2_contracts::ItemCompleted {
                    run_id: caller.run_id.clone(),
                    item,
                    engine_locator: None,
                    blob: None,
                },
            ))],
        );
    }
}
