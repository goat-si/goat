//! MCP tokens, client tokens, approvals and bots on [Host]; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

impl Host {
    /// Issue a new MCP token for a thread's next engine process and revoke the old ones.
    pub fn issue_token(
        &self,
        id: &ThreadId,
        process_generation: u64,
        screen_capable: bool,
    ) -> String {
        let (provider_instance_id, driver_kind, code_mode_setting) = self
            .inner
            .store
            .card(id)
            .map(|card| {
                let instance_id = card.engine.provider_instance_id.as_str();
                let inst = self.inner.providers.instance(instance_id);
                let driver = inst.as_ref().map(|i| i.driver.clone()).or_else(|| {
                    matches!(
                        instance_id,
                        "codex"
                            | "claudeAgent"
                            | "opencode"
                            | "opencode2"
                            | "pi"
                            | "omo"
                            | "mhc"
                            | "muse"
                            | "antigravity"
                            | "acpRegistry"
                            | "grok"
                            | "cursor"
                            | "fx"
                    )
                    .then(|| instance_id.to_owned())
                });
                let code_mode = inst
                    .as_ref()
                    .map(|i| crate::providers::settings::code_mode_of(&i.config))
                    .unwrap_or(goat2_contracts::ProviderCodeMode::Auto);
                (Some(instance_id.to_owned()), driver, code_mode)
            })
            .unwrap_or((None, None, goat2_contracts::ProviderCodeMode::Auto));
        let model_id = self
            .inner
            .store
            .card(id)
            .map(|card| card.engine.model_selection.model);
        // What MCP tools/list shows this process (GOAT 1 toolListing.ts:42-49: agents GOAT runs get
        // the listing the settings name). Fixed for the process, like its Code Mode exposure; a
        // changed setting reaches the next process.
        let agent_tool_listing = self.inner.settings.get().agent_tool_listing;
        let token = crate::util::new_token();
        self.inner.mcp.register_grant(
            id,
            token.clone(),
            McpGrant {
                thread_id: id.clone(),
                process_generation,
                host_generation: self.inner.opts.host_generation,
                model_id,
                screen_capable,
                driver_kind,
                provider_instance_id,
                code_mode_setting,
                agent_tool_listing,
                client: None,
            },
        );
        token
    }

    pub(crate) fn revoke_tokens(&self, id: &ThreadId) {
        self.inner.mcp.revoke_grants(id);
        self.inner.mcp.code_mode_probes().clear_thread(id);
        self.inner
            .screen
            .ephemeral_scripts()
            .purge_thread(id.as_str());
    }

    /// Persistent external MCP client token store (`<data_dir>/client-tokens.json`).
    pub fn client_tokens(&self) -> &crate::auth::ClientTokenStore {
        self.inner.secrets.client_tokens()
    }

    /// Machine-level fail-closed OS sandbox probe state (`goat2-screen-cell`).
    pub fn sandbox_probe(&self) -> &Arc<crate::screen::win_sandbox::SandboxProbeState> {
        self.inner.screen.sandbox_probe()
    }

    /// Build `CodeCellApprovalMeta` and bind the ephemeral redacted script + journal pin when an
    /// approval request is opened from inside an active `goat_run` code cell (`ACTIVE_CODE_CELL_CALL`).
    pub fn code_cell_approval_for_request(
        &self,
        thread: &ThreadId,
        request_id: &RequestId,
        active: &crate::api::ActiveCodeCellCall,
    ) -> goat2_contracts::CodeCellApprovalMeta {
        self.inner.screen.cell_journals().pin_for_request(
            thread.as_str(),
            &active.lineage_id,
            request_id.as_str(),
            None,
        );
        let script_blob_id = self
            .inner
            .screen
            .ephemeral_scripts()
            .blob_id_for_request(request_id.as_str())
            .unwrap_or_else(|| {
                self.inner.screen.ephemeral_scripts().insert(
                    thread.as_str(),
                    request_id.as_str(),
                    active.redacted_script.as_ref().clone(),
                )
            });
        goat2_contracts::CodeCellApprovalMeta {
            cell_id: active.cell_id.clone(),
            lineage_id: active.lineage_id.clone(),
            blocked_step: active.step_index,
            blocked_path: active.path.clone(),
            blocked_line: active.call_line,
            blocked_args_summary: active.approval_args.clone(),
            completed_steps: active.completed_steps.clone(),
            script_blob_id: Some(script_blob_id),
        }
    }

    /// An agent's words for an approval card without their secrets. They are removed before the card shortens the words.
    pub fn redact_card_words(&self, words: &str) -> String {
        let without_live = self.approval_values().redact(words);
        crate::auth::redact_client_tokens(&crate::secrets::redact::redact_text(&without_live))
    }

    /// The text of an approval card: `detail` says what the call does, and `choices` what Approve covers. When both do
    /// not fit, only `detail` is shortened, after its secrets are removed.
    pub fn approval_card_text(&self, detail: &str, choices: &str) -> String {
        const MAX: usize = goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS;
        let mut detail = self.approval_values().redact(detail);
        let choices = format!(" {choices}");
        if detail.chars().count() + choices.chars().count() >= MAX {
            detail = self.redact_card_words(&detail);
        }
        goat2_contracts::text::words_before_tail(&detail, &choices, MAX)
    }

    /// Register a live value for exact-match removal from approval text. The issuer retains the
    /// returned guard until that value is no longer live; empty values are refused.
    pub fn register_approval_value(
        &self,
        value: &str,
    ) -> Option<crate::secrets::approval_values::ApprovalValueRegistration> {
        self.inner.secrets.approval_values().register(value)
    }

    /// The future screen token issuer must expose only this registered wrapper.
    pub fn register_screen_invocation_token(
        &self,
        value: String,
    ) -> Option<crate::secrets::approval_values::RegisteredScreenToken> {
        self.inner
            .secrets
            .approval_values()
            .register_screen_token(value)
    }

    /// The bot profiles now.
    pub fn bots_snapshot(&self) -> Vec<BotProfile> {
        self.inner.bot.lock_bots().expect("bots").clone()
    }

    pub fn bot(&self, id: &BotId) -> Option<BotProfile> {
        self.inner
            .bot
            .lock_bots()
            .expect("bots")
            .iter()
            .find(|b| &b.bot_id == id)
            .cloned()
    }
}
