//! Host-side execution of authenticated peer `PeerRpcBody::UiSettings` frames
//! (`MESH_CAP_UI_REMOTE_SETTINGS`, `PeerCapability::ManageSettings`).
//!
//! Unary settings/provider reads (`subscribe_settings`, `subscribe_providers`), refreshes
//! (`refresh_providers`), and mutations (`update_settings`, `set_provider_instance`,
//! `delete_provider_instance`) travel over `/mesh/rpc` (`PeerRpcBody::UiSettings`).
//! Live subscriptions travel over `/mesh/panel_stream`. Never bounces two hops; never logs
//! or echoes provider `environment` or secret config values.

use std::cmp::Reverse;

use goat2_contracts::{
    ClientFrame, CommandError, CommandValue, GoatBotAlerts, HostSettings, McpSecretInput,
    McpSecretSlot, McpServerConfig, McpServerInput, ProviderAccountEdit, ProviderAuthInteraction,
    ProviderCodeMode, ProviderInstanceId, ProviderOptionDescriptor, ProviderOptionSelectionValue,
    ServerProviderEntry, ServerProviderSkill, ServerProviderSlashCommand, SnoozePreset,
    SnoozePresetDay, WorktreeCleanup, WorktreeKeepWhen,
};
use serde_json::{Value, json};

use crate::api::{Reason, WsHost, command_error};
use goat2_host_core::core::Host;
use goat2_host_secrets::redact::redact_text_with_sorted;

pub(crate) use goat2_host_peer::remote_settings::{clear_settings_machine, settings_machine};

/// Target-host redaction filter applied before settings, provider snapshots, or command
/// replies cross the `/mesh/rpc` peer boundary. Redacts with the target host's OWN stored
/// provider secrets, live approval values, and shared redaction ruleset so remote-only
/// secrets cannot escape to an originating host that does not know them.
pub(super) struct PeerSecretFilter<'a> {
    host: &'a Host,
    long_secrets: Vec<String>,
    short_secrets: Vec<String>,
}

impl<'a> PeerSecretFilter<'a> {
    pub(super) fn new(host: &'a Host) -> Self {
        let (mut long_secrets, short_secrets): (Vec<_>, Vec<_>) = host
            .provider_registry()
            .redaction_values()
            .into_iter()
            .partition(|v| v.chars().count() >= crate::providers::MIN_SECRET_CHARS);
        long_secrets.sort_unstable_by_key(|v| Reverse(v.len()));
        Self {
            host,
            long_secrets,
            short_secrets,
        }
    }

    fn is_short_exact(&self, value: &str) -> bool {
        let trimmed = value.trim();
        self.short_secrets
            .iter()
            .any(|s| s == value || (!trimmed.is_empty() && s == trimmed))
    }

    pub(super) fn redact_str(&self, value: &str) -> String {
        if self.is_short_exact(value) {
            return "[REDACTED]".to_owned();
        }
        let refs: Vec<&str> = self.long_secrets.iter().map(String::as_str).collect();
        redact_text_with_sorted(
            value,
            Some(self.host.secrets_state().approval_values().as_ref()),
            &refs,
        )
    }

    fn redact_opt(&self, slot: &mut Option<String>) {
        if let Some(value) = slot.as_mut() {
            *value = self.redact_str(value);
        }
    }

    /// Every string in a command reply, including short secrets that the host-wide reply
    /// redaction leaves alone (provider install and sign-in messages, operation ids).
    fn redact_value_strings(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.redact_str(s),
            Value::Array(items) => items.iter_mut().for_each(|v| self.redact_value_strings(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.redact_value_strings(v)),
            _ => {}
        }
    }

    fn is_identifier_safe(&self, value: &str) -> bool {
        !self.is_short_exact(value) && self.redact_str(value) == value
    }

    /// One MCP server as another machine sees it: keys named like a secret dropped, every string
    /// redacted. Used for the settings feed and every MCP reply that crosses Pen 2.
    fn sanitize_mcp_config(&self, mut cfg: McpServerConfig) -> McpServerConfig {
        let sanitize_slots = |slots: &mut std::collections::BTreeMap<String, McpSecretSlot>| {
            let mut next = std::collections::BTreeMap::new();
            for (slot_key, mut slot) in std::mem::take(slots) {
                if !self.is_identifier_safe(&slot_key) {
                    continue;
                }
                self.redact_opt(&mut slot.reference_provider);
                next.insert(slot_key, slot);
            }
            *slots = next;
        };
        match &mut cfg {
            McpServerConfig::Stdio {
                command, args, env, ..
            } => {
                *command = self.redact_str(command);
                for arg in args {
                    *arg = self.redact_str(arg);
                }
                sanitize_slots(env);
            }
            McpServerConfig::Http { url, headers, .. } => {
                *url = self.redact_str(url);
                sanitize_slots(headers);
            }
        }
        cfg
    }

    fn sanitize_settings(&self, settings: &mut HostSettings) {
        if let GoatBotAlerts::Unknown(raw) = &mut settings.goat_bot_alerts {
            *raw = self.redact_str(raw);
        }
        settings.thread_title_instructions = self.redact_str(&settings.thread_title_instructions);
        for skill in &mut settings.disabled_global_skills {
            *skill = self.redact_str(skill);
        }
        for skill in &mut settings.disabled_built_in_skills {
            *skill = self.redact_str(skill);
        }
        for instance_id in &mut settings.provider_order {
            *instance_id = self.redact_str(instance_id);
        }
        for provider in &mut settings.allowed_model_providers {
            *provider = self.redact_str(provider);
        }
        let sanitize_sel = |sel: &mut goat2_contracts::ModelSelection| {
            let redacted_id = self.redact_str(sel.instance_id.as_str());
            if redacted_id != sel.instance_id.as_str() {
                sel.instance_id = ProviderInstanceId::new(redacted_id);
            }
            sel.model = self.redact_str(&sel.model);
            if let Some(options) = sel.options.as_mut() {
                options.retain_mut(|opt| {
                    if !self.is_identifier_safe(&opt.id) {
                        return false;
                    }
                    if let ProviderOptionSelectionValue::Text(v) = &mut opt.value {
                        *v = self.redact_str(v);
                    }
                    true
                });
            }
        };
        sanitize_sel(&mut settings.text_generation_model_selection);
        if let Some(dream_sel) = settings.memory_dream_model.selection.as_mut() {
            sanitize_sel(dream_sel);
        }
        let mut sanitized_mcp = std::collections::BTreeMap::new();
        for (key, cfg) in std::mem::take(&mut settings.mcp_servers) {
            if self.is_identifier_safe(&key) {
                sanitized_mcp.insert(key, self.sanitize_mcp_config(cfg));
            }
        }
        settings.mcp_servers = sanitized_mcp;
        if let WorktreeKeepWhen::Unknown(raw) = &mut settings.storage_cleanup.worktree_keep_when {
            *raw = self.redact_str(raw);
        }
        if let Some(WorktreeCleanup::Custom { rules }) = &mut settings.worktree_cleanup
            && let WorktreeKeepWhen::Unknown(raw) = &mut rules.worktree_keep_when
        {
            *raw = self.redact_str(raw);
        }
        for preset in &mut settings.snooze_presets {
            if let SnoozePreset::At {
                day: SnoozePresetDay::Unknown(raw),
                ..
            } = preset
            {
                *raw = self.redact_str(raw);
            }
        }
    }

    fn sanitize_slash_commands(&self, commands: &mut Vec<ServerProviderSlashCommand>) {
        commands.retain_mut(|cmd| {
            if !self.is_identifier_safe(&cmd.name) {
                return false;
            }
            self.redact_opt(&mut cmd.description);
            if let Some(input) = cmd.input.as_mut() {
                input.hint = self.redact_str(&input.hint);
            }
            true
        });
    }

    fn sanitize_skills(&self, skills: &mut [ServerProviderSkill]) {
        for skill in skills {
            skill.name = self.redact_str(&skill.name);
            self.redact_opt(&mut skill.description);
            skill.path = self.redact_str(&skill.path);
            self.redact_opt(&mut skill.scope);
            self.redact_opt(&mut skill.display_name);
            self.redact_opt(&mut skill.short_description);
            self.redact_opt(&mut skill.plugin_name);
            // Identifiers are matched and typed, so one that holds a secret is left out whole.
            skill.harness_id = (skill.harness_id.take()).filter(|id| self.is_identifier_safe(id));
            for ids in [&mut skill.also_in_harnesses, &mut skill.aliases] {
                *ids = ids.take().and_then(|mut ids| {
                    ids.retain(|id| self.is_identifier_safe(id));
                    (!ids.is_empty()).then_some(ids)
                });
            }
        }
    }

    /// A sign-in state as the person on another machine sees it: what the provider shows a person
    /// (its link, a device code, its terminal output) stays; this host's own secrets are redacted.
    fn sanitize_auth_state(&self, auth_flow: &mut goat2_contracts::ProviderAuthState) {
        self.redact_opt(&mut auth_flow.flow_id);
        self.redact_opt(&mut auth_flow.message);
        if let Some(failure) = auth_flow.failure.as_mut() {
            self.redact_opt(&mut failure.alias);
        }
        if let Some(url) = auth_flow.authorization_url.as_deref()
            && !self.is_identifier_safe(url)
        {
            auth_flow.authorization_url = None;
        }
        if let Some(methods) = auth_flow.methods.as_mut() {
            methods.retain_mut(|m| {
                if !self.is_identifier_safe(&m.id) {
                    return false;
                }
                self.redact_opt(&mut m.account_email);
                m.name = self.redact_str(&m.name);
                self.redact_opt(&mut m.description);
                true
            });
        }
        if let Some(Some(interaction)) = auth_flow.interaction.as_mut() {
            let drop_interaction = match interaction {
                ProviderAuthInteraction::Browser { id, url, .. } => {
                    *id = self.redact_str(id);
                    !self.is_identifier_safe(url)
                }
                ProviderAuthInteraction::DeviceCode {
                    id, url, user_code, ..
                } => {
                    *id = self.redact_str(id);
                    *user_code = self.redact_str(user_code);
                    !self.is_identifier_safe(url)
                }
                ProviderAuthInteraction::Terminal { id, output, .. } => {
                    *id = self.redact_str(id);
                    *output = self.redact_str(output);
                    false
                }
                ProviderAuthInteraction::Credentials { id, fields } => {
                    *id = self.redact_str(id);
                    for field in fields {
                        field.name = self.redact_str(&field.name);
                        field.label = self.redact_str(&field.label);
                    }
                    false
                }
            };
            if drop_interaction {
                auth_flow.interaction = None;
            }
        }
    }

    fn sanitize_install_state(&self, install: &mut goat2_contracts::ProviderInstallState) {
        self.redact_opt(&mut install.operation_id);
        self.redact_opt(&mut install.version);
        self.redact_opt(&mut install.installed_version);
        if let Some(Some(path)) = install.executable_path.as_mut() {
            *path = self.redact_str(path);
        }
        self.redact_opt(&mut install.message);
    }

    fn sanitize_providers(&self, providers: &mut Vec<ServerProviderEntry>) {
        providers.retain_mut(|entry| {
            if !self.is_identifier_safe(entry.instance_id.as_str())
                || !self.is_identifier_safe(&entry.driver)
            {
                return false;
            }
            for name in [&mut entry.display_name, &mut entry.account_name] {
                if name.as_deref().is_some_and(|n| self.is_short_exact(n)) {
                    *name = None;
                }
                self.redact_opt(name);
            }
            self.redact_opt(&mut entry.acp_agent_id);
            self.redact_opt(&mut entry.catalog_digest);
            self.redact_opt(&mut entry.code_mode_note);
            entry.config.retain(|name| self.is_identifier_safe(name));
            entry
                .environment
                .retain(|name| self.is_identifier_safe(name));

            if let Some(setup) = entry.setup.as_mut() {
                self.redact_opt(&mut setup.documentation_url);
            }
            self.redact_opt(&mut entry.capabilities.sessions.follow_up.reason);
            // Holds the probe's own message when the probe failed (`plan_mode_support`).
            self.redact_opt(&mut entry.plan_mode.reason);
            if let Some(auth_flow) = entry.auth_flow.as_mut() {
                self.sanitize_auth_state(auth_flow);
            }
            if let Some(usage) = entry.usage.as_mut() {
                self.redact_opt(&mut usage.status_detail);
                for window in &mut usage.windows {
                    window.id = self.redact_str(&window.id);
                    window.label = self.redact_str(&window.label);
                    if let Some(model_ids) = window.model_ids.as_mut() {
                        model_ids.retain(|id| self.is_identifier_safe(id));
                    }
                }
            }
            if let Some(install) = entry.install.as_mut() {
                self.sanitize_install_state(install);
            }
            if let Some(manifest) = entry.capability_manifest.as_mut() {
                // Falls back to the auth label, so it carries the same account text.
                self.redact_opt(&mut manifest.plan_tier);
            }

            let probe = &mut entry.probe;
            self.redact_opt(&mut probe.version);
            if let Some(Some(v)) = probe.installed_version.as_mut() {
                *v = self.redact_str(v);
            }
            self.redact_opt(&mut probe.binary_path);
            self.redact_opt(&mut probe.message);
            self.redact_opt(&mut probe.catalog_fetched_at);

            self.redact_opt(&mut probe.auth.auth_type);
            self.redact_opt(&mut probe.auth.label);
            self.redact_opt(&mut probe.auth.email);
            self.redact_opt(&mut probe.auth.profile_id);
            self.redact_opt(&mut probe.auth.workspace_id);
            self.redact_opt(&mut probe.auth.endpoint);
            self.redact_opt(&mut probe.auth.plan_tier);
            if let Some(action) = probe.auth.action.as_mut() {
                if !self.is_identifier_safe(&action.url) {
                    probe.auth.action = None;
                } else {
                    action.elicitation_id = self.redact_str(&action.elicitation_id);
                    action.message = self.redact_str(&action.message);
                }
            }

            probe.models.retain_mut(|model| {
                if !self.is_identifier_safe(&model.slug) || self.is_short_exact(&model.name) {
                    return false;
                }
                model.name = self.redact_str(&model.name);
                self.redact_opt(&mut model.short_name);
                if let Some(sp) = model.sub_provider.as_ref() {
                    if self.is_short_exact(sp) {
                        model.sub_provider = None;
                    } else {
                        model.sub_provider = Some(self.redact_str(sp));
                    }
                }
                if let Some(aliases) = model.aliases.as_mut() {
                    aliases.retain_mut(|alias| {
                        if !self.is_identifier_safe(alias) {
                            return false;
                        }
                        *alias = self.redact_str(alias);
                        true
                    });
                }
                if let Some(caps) = model.capabilities.as_mut() {
                    self.redact_opt(&mut caps.retirement_at);
                    if caps
                        .upgrade_target_slug
                        .as_deref()
                        .is_some_and(|slug| !self.is_identifier_safe(slug))
                    {
                        caps.upgrade_target_slug = None;
                    }
                }
                if let Some(caps) = model.capabilities.as_mut()
                    && let Some(descriptors) = caps.option_descriptors.as_mut()
                {
                    descriptors.retain_mut(|desc| match desc {
                        ProviderOptionDescriptor::Select {
                            id,
                            label,
                            description,
                            options,
                            current_value,
                            prompt_injected_values,
                            ..
                        } => {
                            if !self.is_identifier_safe(id) || self.is_short_exact(label) {
                                return false;
                            }
                            *label = self.redact_str(label);
                            self.redact_opt(description);
                            if let Some(cv) = current_value.as_deref()
                                && !self.is_identifier_safe(cv)
                            {
                                *current_value = None;
                            }
                            if let Some(vals) = prompt_injected_values.as_mut() {
                                vals.retain(|v| self.is_identifier_safe(v));
                            }
                            options.retain_mut(|choice| {
                                if !self.is_identifier_safe(&choice.id)
                                    || self.is_short_exact(&choice.label)
                                {
                                    return false;
                                }
                                choice.label = self.redact_str(&choice.label);
                                self.redact_opt(&mut choice.description);
                                true
                            });
                            true
                        }
                        ProviderOptionDescriptor::Boolean {
                            id,
                            label,
                            description,
                            ..
                        } => {
                            if !self.is_identifier_safe(id) || self.is_short_exact(label) {
                                return false;
                            }
                            *label = self.redact_str(label);
                            self.redact_opt(description);
                            true
                        }
                    });
                }
                true
            });

            if let Some(cmds) = probe.slash_commands.as_mut() {
                self.sanitize_slash_commands(cmds);
            }
            if let Some(skills) = probe.skills.as_mut() {
                self.sanitize_skills(skills);
            }
            if let Some(snaps) = entry.workspace_snapshots.as_mut() {
                for snap in snaps {
                    snap.cwd = self.redact_str(&snap.cwd);
                    self.sanitize_slash_commands(&mut snap.slash_commands);
                    self.sanitize_skills(&mut snap.skills);
                }
            }
            true
        });
    }

    fn redact_error(&self, mut error: CommandError) -> CommandError {
        error.message = self.redact_str(&error.message);
        if let Some(ref mut details) = error.details {
            crate::control::redact_host_value(self.host, details);
            self.redact_value_strings(details);
        }
        error
    }

    fn redact_codex_hooks_result(&self, res: &mut goat2_contracts::CodexHooksResult) {
        self.redact_opt(&mut res.message);
        for entry in &mut res.entries {
            entry.cwd = self.redact_str(&entry.cwd);
            for w in &mut entry.warnings {
                *w = self.redact_str(w);
            }
            for err in &mut entry.errors {
                err.path = self.redact_str(&err.path);
                err.message = self.redact_str(&err.message);
            }
            for hook in &mut entry.hooks {
                // Keep opaque hook_id and current_hash intact; redact all display strings.
                hook.source_path = self.redact_str(&hook.source_path);
                self.redact_opt(&mut hook.matcher);
                self.redact_opt(&mut hook.status_message);
                self.redact_opt(&mut hook.plugin_id);
                self.redact_opt(&mut hook.environment_id);
                match &mut hook.handler {
                    goat2_contracts::CodexHookHandler::Command { command, .. } => {
                        *command = self.redact_str(command);
                    }
                    goat2_contracts::CodexHookHandler::McpTool { server, tool } => {
                        *server = self.redact_str(server);
                        *tool = self.redact_str(tool);
                    }
                    goat2_contracts::CodexHookHandler::Prompt {}
                    | goat2_contracts::CodexHookHandler::Agent {} => {}
                }
            }
        }
    }
}

/// Executes a peer-authenticated `codex_hooks` request against `host` and redacts all display
/// fields through [`PeerSecretFilter`] (used by both `UiSettings` and `UiThreadPanel`).
pub(super) async fn run_filtered_codex_hooks(
    host: &Host,
    request: goat2_contracts::CodexHooksRequest,
) -> Result<Value, CommandError> {
    let filter = PeerSecretFilter::new(host);
    let mut result = match host.codex_hooks(request).await {
        Some(Ok(result)) => result,
        Some(Err(err)) => return Err(filter.redact_error(err)),
        None => {
            return Err(command_error(
                Reason::NotAvailable,
                "Codex hooks are not available on this host.",
            ));
        }
    };
    filter.redact_codex_hooks_result(&mut result);
    let cmd_value = goat2_contracts::CommandValue {
        codex_hooks: Some(Box::new(result)),
        ..goat2_contracts::CommandValue::default()
    };
    serde_json::to_value(cmd_value).map_err(|e| command_error(Reason::Internal, e.to_string()))
}

/// Executes one authenticated peer `UiSettings` frame locally on this host.
/// `peer_node_id` is the Pen-proved sender; it scopes the request keys of the MCP and skills writes.
pub(crate) async fn execute_peer_settings_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    peer_node_id: &str,
) -> Result<Value, CommandError> {
    if settings_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer settings frame must not carry machine",
        ));
    }
    if !clear_settings_machine(&mut frame) {
        return Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote settings frame",
        ));
    }
    // MCP server and global skill writes keep their request key per sending machine (as provider
    // steps do): another machine, or this machine's own window, never replays or collides with them.
    if let ClientFrame::UpsertMcpServer {
        client_request_id, ..
    }
    | ClientFrame::PatchMcpServer {
        client_request_id, ..
    }
    | ClientFrame::RemoveMcpServer {
        client_request_id, ..
    }
    | ClientFrame::RemoveGlobalSkill {
        client_request_id, ..
    }
    | ClientFrame::ForgeGithubApp {
        client_request_id, ..
    }
    | ClientFrame::ListComputerUseApps {
        client_request_id, ..
    }
    | ClientFrame::RevokeComputerUseApp {
        client_request_id, ..
    }
    | ClientFrame::ComputerUseInstallDriver {
        client_request_id, ..
    }
    | ClientFrame::DeviceSettings {
        client_request_id, ..
    }
    | ClientFrame::CloudAgent {
        client_request_id, ..
    }
    | ClientFrame::MemoryListFiles {
        client_request_id, ..
    }
    | ClientFrame::MemoryReadFile {
        client_request_id, ..
    }
    | ClientFrame::MemoryWriteFile {
        client_request_id, ..
    }
    | ClientFrame::MemorySearch {
        client_request_id, ..
    }
    | ClientFrame::MemoryForget {
        client_request_id, ..
    }
    | ClientFrame::MemorySyncNow {
        client_request_id, ..
    }
    | ClientFrame::MemoryCompact {
        client_request_id, ..
    }
    | ClientFrame::MemoryRebuildIndex {
        client_request_id, ..
    }
    | ClientFrame::MemoryExternalSources {
        client_request_id, ..
    }
    | ClientFrame::MemoryExternalSourceAdd {
        client_request_id, ..
    }
    | ClientFrame::MemoryExternalSourceRefresh {
        client_request_id, ..
    }
    | ClientFrame::MemoryExternalSourceRemove {
        client_request_id, ..
    }
    | ClientFrame::MemoryDreamNow {
        client_request_id, ..
    }
    | ClientFrame::MemoryCancelDream {
        client_request_id, ..
    }
    | ClientFrame::MemoryDreamPending {
        client_request_id, ..
    }
    | ClientFrame::MemoryDreamResolve {
        client_request_id, ..
    }
    | ClientFrame::MemoryListHistoryRuns {
        client_request_id, ..
    }
    | ClientFrame::MemoryRevertRun {
        client_request_id, ..
    }
    | ClientFrame::MemoryRemoveFile {
        client_request_id, ..
    }
    | ClientFrame::MemorySemanticAction {
        client_request_id, ..
    }
    | ClientFrame::MemoryEffectivePrompt {
        client_request_id, ..
    }
    | ClientFrame::ListBots {
        client_request_id, ..
    }
    | ClientFrame::CreateBot {
        client_request_id, ..
    }
    | ClientFrame::BotChatTab {
        client_request_id, ..
    }
    | ClientFrame::UpdateBot {
        client_request_id, ..
    }
    | ClientFrame::ArchiveBot {
        client_request_id, ..
    }
    | ClientFrame::RestoreBot {
        client_request_id, ..
    }
    | ClientFrame::DeleteBot {
        client_request_id, ..
    }
    | ClientFrame::ResetBotMemory {
        client_request_id, ..
    }
    | ClientFrame::SlackChannel {
        client_request_id, ..
    }
    | ClientFrame::BotChannel {
        client_request_id, ..
    }
    | ClientFrame::ListSecrets {
        client_request_id, ..
    }
    | ClientFrame::CreateSecret {
        client_request_id, ..
    }
    | ClientFrame::RotateSecret {
        client_request_id, ..
    }
    | ClientFrame::SetProviderInstance {
        client_request_id, ..
    }
    | ClientFrame::DeleteProviderInstance {
        client_request_id, ..
    }
    | ClientFrame::ProviderInstallStart {
        client_request_id, ..
    }
    | ClientFrame::ProviderInstallCancel {
        client_request_id, ..
    }
    | ClientFrame::ProviderAuthLogout {
        client_request_id, ..
    }
    | ClientFrame::CodexHooks {
        client_request_id, ..
    }
    | ClientFrame::ListCodexThreads {
        client_request_id, ..
    }
    | ClientFrame::ImportCodexThreads {
        client_request_id, ..
    }
    | ClientFrame::ListScheduledTasks {
        client_request_id, ..
    }
    | ClientFrame::CreateScheduledTask {
        client_request_id, ..
    }
    | ClientFrame::UpdateScheduledTask {
        client_request_id, ..
    }
    | ClientFrame::DeleteScheduledTask {
        client_request_id, ..
    }
    | ClientFrame::RunScheduledTask {
        client_request_id, ..
    }
    | ClientFrame::ListWebhookDeliveries {
        client_request_id, ..
    }
    | ClientFrame::TestWebhookTask {
        client_request_id, ..
    }
    | ClientFrame::TestGateScript {
        client_request_id, ..
    }
    | ClientFrame::ReplayWebhookDelivery {
        client_request_id, ..
    }
    | ClientFrame::SecretProviders {
        client_request_id, ..
    }
    | ClientFrame::RevokeSecret {
        client_request_id, ..
    } = &mut *frame
    {
        if client_request_id.trim().is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is required",
            ));
        }
        let salt = peer_key_salt(&host.options().data_dir).map_err(|e| *e)?;
        *client_request_id =
            peer_scoped_provider_request_id(&salt, peer_node_id, client_request_id);
    }

    let filter = PeerSecretFilter::new(host);
    if let ClientFrame::UpsertMcpServer { name, server, .. } = &mut *frame {
        let stored = host
            .settings_store()
            .get()
            .mcp_servers
            .get(name.as_str())
            .cloned();
        restore_peer_hidden_mcp_values(&filter, stored.as_ref(), server)
            .map_err(|message| command_error(Reason::InvalidRequest, message))?;
    }
    // On the heap: each settings field would otherwise grow every future that awaits this one.
    let result: Result<Value, CommandError> = Box::pin(async {
        match *frame {
            ClientFrame::SubscribeSettings { .. } => {
                let mut settings = host.settings_store().get();
                filter.sanitize_settings(&mut settings);
                Ok(json!({
                    "settings": settings,
                    "externalMcpInjectionEnabled": true,
                }))
            }
            ClientFrame::SubscribeProviders { .. } => {
                // Answers inside the caller's 30 s peer RPC bound (#5517); the first list is out in 10 s.
                let Some(mut providers) = host
                    .providers_ready(crate::providers::REFRESH_ANSWER_WITHIN * 2)
                    .await
                else {
                    return Err(goat2_contracts::CommandError {
                        code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                        reason: "providers_unavailable".into(),
                        message: goat2_host_ports::mcp::remote_dispatch::format_providers_loading_message(
                            "Provider checks are still running; call again in a minute.",
                            &host.provider_registry().pending_instances(),
                        ),
                        retryable: true,
                        details: None,
                    });
                };
                filter.sanitize_providers(&mut providers);
                let addable_drivers: Vec<String> = host
                    .provider_registry()
                    .addable_drivers()
                    .into_iter()
                    .filter(|d| filter.is_identifier_safe(d))
                    .collect();
                Ok(json!({
                    "providers": providers,
                    "providerHandoff": WsHost::provider_handoff(host),
                    "addableDrivers": addable_drivers,
                }))
            }
            ClientFrame::RefreshProviders { .. } => {
                let value = boxed_command(host, *frame).await?;
                let mut providers = host.provider_registry().current().unwrap_or_default();
                filter.sanitize_providers(&mut providers);
                let addable_drivers: Vec<String> = host
                    .provider_registry()
                    .addable_drivers()
                    .into_iter()
                    .filter(|d| filter.is_identifier_safe(d))
                    .collect();
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                Ok(json!({
                    "providers": providers,
                    "providerHandoff": WsHost::provider_handoff(host),
                    "addableDrivers": addable_drivers,
                    "value": value_json,
                }))
            }
            // A linked machine proves which machine it is, and nothing about who sends from there. An agent that runs
            // without a fence on it could turn this machine's fence off, so the person does it here or on a phone.
            ClientFrame::UpdateSettings {
                vault_fence_enabled: Some(_),
                ..
            } => Err(command_error(
                Reason::NotAllowed,
                "the Vault fence can only be turned on or off in GOAT on that computer or on a phone paired with it",
            )),
            // The same for the check that keeps Google Workspace data from AI accounts in full access.
            ClientFrame::UpdateSettings {
                enforce_workspace_transfer_in_full_access: Some(_),
                ..
            } => Err(command_error(
                Reason::NotAllowed,
                "whether full access checks Google Workspace data can only be changed in GOAT on that computer",
            )),
            ClientFrame::UpdateSettings { .. }
            | ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. } => {
                let value = boxed_command(host, *frame).await?;
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                Ok(value_json)
            }
            // Provider setup runs on this machine as the person's own command (same request-id
            // dedupe as a local one); its progress reaches them through the providers feed
            // (`install`, `authFlow`), which is sanitized like every provider snapshot.
            ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. } => {
                let value = boxed_command(host, *frame).await?;
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                filter.redact_value_strings(&mut value_json);
                Ok(value_json)
            }
            // A cleanup run on this machine, as the person's own command: the same request-key
            // dedupe and one-run-at-a-time join as a local Delete now. Its run and report cross
            // only with their protocol fields unchanged by the filter.
            ClientFrame::RunStorageCleanup { .. } => {
                Box::pin(super::remote_storage::peer_run_storage_cleanup(host, &filter, *frame))
                    .await
            }
            ClientFrame::SubscribeStorageCleanup { .. } => match storage_cleanup_snapshot(host, &filter) {
                Some(Some(snapshot)) => Ok(snapshot),
                Some(None) => Err(command_error(
                    Reason::Internal,
                    "this machine's cleanup feed could not be sent without changing it; check Settings > Storage on this machine",
                )),
                None => Err(command_error(
                    Reason::NotAvailable,
                    "storage cleanup is not available on this host yet",
                )),
            },
            // Settings > Skills & MCP (MESH_CAP_UI_REMOTE_SKILLS_MCP) as the person's own commands on
            // this machine: its own global skills only (no thread or folder of the sender).
            ClientFrame::RescanGlobalSkills {
                req_id,
                client_request_id,
                include_built_in,
                ..
            } => {
                let own = ClientFrame::RescanGlobalSkills {
                    req_id,
                    client_request_id,
                    thread_id: None,
                    machine: None,
                    cwd: None,
                    include_built_in,
                };
                run_filtered(host, &filter, own).await
            }
            // Settings > Providers > Codex hooks (MESH_CAP_UI_REMOTE_CODEX_HOOKS): this machine's
            // global/provider-level hooks only (cwd and threadId are unconditionally stripped).
            ClientFrame::CodexHooks { request, .. } => {
                let own_request = match request {
                    goat2_contracts::CodexHooksRequest::List {
                        instance_id,
                        force_refresh,
                        ..
                    } => goat2_contracts::CodexHooksRequest::List {
                        instance_id,
                        cwd: None,
                        thread_id: None,
                        force_refresh,
                    },
                    goat2_contracts::CodexHooksRequest::Update {
                        instance_id,
                        updates,
                        ..
                    } => goat2_contracts::CodexHooksRequest::Update {
                        instance_id,
                        cwd: None,
                        thread_id: None,
                        updates,
                    },
                };
                run_filtered_codex_hooks(host, own_request).await
            }
            // Import from Codex (MESH_CAP_UI_REMOTE_CODEX_IMPORT): this machine reads its own Codex home.
            own @ (ClientFrame::ListCodexThreads { .. }
            | ClientFrame::ImportCodexThreads { .. }) => run_filtered(host, &filter, own).await,
            // Routines (MESH_CAP_UI_REMOTE_ROUTINES): this computer's scheduled tasks as the person's own commands.
            own if goat2_host_peer::remote_settings::is_routines_frame(&own) => {
                if let Some(refusal) = goat2_host_peer::remote_settings::routine_trigger_refusal(&own)
                {
                    return Err(command_error(Reason::InvalidRequest, refusal));
                }
                refuse_hidden_routine_overwrite(host, &filter, &own).map_err(|e| *e)?;
                let mut value = boxed_command(host, own).await?;
                goat2_host_ports::scheduled_tasks::edit::strip_webhook_addresses(&mut value);
                filtered_value(host, &filter, &value).map_err(|e| *e)
            }
            // On/off, dropped keys and removal of an MCP server: no command, argument, URL or secret
            // text in either direction (the answer is empty; the settings feed shows the result,
            // sanitized). Deduped by request key like any command here.
            own @ (ClientFrame::RemoveGlobalSkill { .. }
            | ClientFrame::PatchMcpServer { .. }
            | ClientFrame::RemoveMcpServer { .. }) => run_filtered(host, &filter, own).await,
            // Add or change an MCP server (MESH_CAP_UI_REMOTE_MCP_EDIT): the person's command,
            // arguments, URL and secret values go into this machine's own store; the answer shows the
            // saved server as another machine sees it (secrets only as set or not set, strings redacted).
            // Settings > Source Control (MESH_CAP_UI_REMOTE_SOURCE_CONTROL): this machine's own git and
            // forge CLIs (no thread or folder of the sender), and its GitHub App device sign-in. The
            // token stays here; the answer carries only states, accounts and the user code and
            // verification URL GitHub shows a person, every string through the filter.
            ClientFrame::ForgeProviders {
                req_id,
                client_request_id,
                ..
            } => {
                let own = ClientFrame::ForgeProviders {
                    req_id,
                    client_request_id,
                    cwd: None,
                    thread_id: None,
                    machine: None,
                };
                run_filtered(host, &filter, own).await
            }
            own @ ClientFrame::ForgeGithubApp { .. } => run_filtered(host, &filter, own).await,
            // Settings > Computer use (MESH_CAP_UI_REMOTE_COMPUTER_USE): this machine's own permissions,
            // helper and readiness, every string through the filter. Granting them stays at its screen.
            own @ (ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::RevokeComputerUseApp { .. }
            // Install driver there: the target installs its own pinned, verified driver.
            | ClientFrame::ComputerUseInstallDriver { .. }) => run_filtered(host, &filter, own).await,
            // Cloud agents (MESH_CAP_CLOUD_AGENTS): this machine's accounts and sessions.
            own @ ClientFrame::CloudAgent { .. } => run_filtered(host, &filter, own).await,
            // Settings > Devices and the phone relay: every string passes the filter except a phone
            // picture, which is pixels the device service decoded and re-encoded as a bare JPEG
            // (`phone_relay::reencode_frame`), not text.
            own @ ClientFrame::DeviceSettings { .. } => {
                // Remote live access (devices): a picture needs view, an input control. The ticket
                // rides the command's task so the device service checks it again right before it acts.
                let need = match &own {
                    ClientFrame::DeviceSettings { request, .. } => match request {
                        goat2_contracts::DeviceSettingsRequest::PhoneFrame { .. } => {
                            Some(goat2_contracts::LiveAccessMode::View)
                        }
                        goat2_contracts::DeviceSettingsRequest::PhoneInput { .. } => {
                            Some(goat2_contracts::LiveAccessMode::Control)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let Some(need) = need else {
                    return run_filtered(host, &filter, own).await;
                };
                let ticket = host
                    .settings_store()
                    .live_access()
                    .admit(goat2_contracts::LiveAccessSurface::Devices, need)
                    .map_err(goat2_host_core::core::commands::live_access_error)?;
                goat2_host_kit::live_access::REMOTE_LIVE_TICKET
                    .scope(ticket, peer_device_relay(host, &filter, own))
                    .await
            }
            // Fleet > Routing's Remote MCP Connect (MESH_CAP_UI_REMOTE_FLEET_ROUTING): every string of the
            // answer passes the filter except a new client token, which goes to the person once.
            ClientFrame::FleetRouting { request, .. } => {
                let mut value = peer_fleet_routing(host, request).await?;
                let token = value.get_mut("token").map(Value::take);
                crate::control::redact_host_value(host, &mut value);
                filter.redact_value_strings(&mut value);
                if let (Some(token), Some(fields)) = (token, value.as_object_mut()) {
                    fields.insert("token".into(), token);
                }
                Ok(json!({ "fleetRouting": value }))
            }
            // Settings > Memory (MESH_CAP_UI_REMOTE_MEMORY): this machine's memory status as one
            // filtered snapshot (the asking host reads it again), and its memory commands.
            ClientFrame::SubscribeMemory { .. } => {
                let status = host.secrets_state().memory().watch_status().borrow().clone();
                let mut value = serde_json::to_value(status)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value);
                filter.redact_value_strings(&mut value);
                Ok(json!({ "status": value }))
            }
            own @ ClientFrame::MemoryWriteFile { .. } => {
                refuse_hidden_memory_overwrite(host, &filter, &own).await?;
                run_filtered(host, &filter, own).await
            }
            own @ (ClientFrame::MemoryListFiles { .. } | ClientFrame::MemoryReadFile { .. } | ClientFrame::MemorySearch { .. } | ClientFrame::MemoryForget { .. } | ClientFrame::MemorySyncNow { .. } | ClientFrame::MemoryCompact { .. } | ClientFrame::MemoryRebuildIndex { .. } | ClientFrame::MemoryExternalSources { .. } | ClientFrame::MemoryExternalSourceAdd { .. } | ClientFrame::MemoryExternalSourceRefresh { .. } | ClientFrame::MemoryExternalSourceRemove { .. } | ClientFrame::MemoryDreamNow { .. } | ClientFrame::MemoryCancelDream { .. } | ClientFrame::MemoryDreamPending { .. } | ClientFrame::MemoryDreamResolve { .. } | ClientFrame::MemoryListHistoryRuns { .. } | ClientFrame::MemoryRevertRun { .. } | ClientFrame::MemoryRemoveFile { .. } | ClientFrame::MemorySemanticAction { .. } | ClientFrame::MemoryEffectivePrompt { .. }) => run_filtered(host, &filter, own).await,
            // Settings > Security & System > Secrets (MESH_CAP_UI_REMOTE_SECRETS): this machine's vault as
            // the person's own commands. A value typed at home is stored here only; every reply is metadata
            // (never the value), and every string of it passes the filter.
            own @ (ClientFrame::ListSecrets { .. }
            | ClientFrame::CreateSecret { .. }
            | ClientFrame::RotateSecret { .. }
            | ClientFrame::RevokeSecret { .. }
            | ClientFrame::SecretProviders { .. }) => run_filtered(host, &filter, own).await,
            // Settings > Bots & Channels (MESH_CAP_UI_REMOTE_BOTS): this machine's bots and its Slack
            // channel as the person's own commands. Slack tokens typed at home are stored here only
            // (write-only: the settings reply carries no token); every string of a reply is filtered.
            own @ (ClientFrame::BotChatTab { .. } | ClientFrame::ResetBotMemory { .. }) => {
                crate::ws::remote_settings::hub_bot::serve(host, peer_node_id, own, |frame| {
                    run_filtered(host, &filter, frame)
                }).await
            }
            own @ ClientFrame::UpdateBot { .. } => {
                use crate::ws::phone::roster;
                let relayed = match &own {
                    ClientFrame::UpdateBot { req_id, .. } => req_id
                        .strip_prefix(goat2_host_peer::peer::PHONE_BOT_MODEL_REQUEST_PREFIX)
                        .map(str::to_owned),
                    _ => None,
                };
                if let Some(proof) = relayed {
                    roster::serve_model(host, peer_node_id, &proof, own, |frame| {
                        run_filtered(host, &filter, frame)
                    })
                    .await
                } else if let Some(error) = roster::stray_expected_owner(&own) {
                    Err(error)
                } else {
                    refuse_hidden_bot_overwrite(host, &filter, &own).map_err(|e| *e)?;
                    run_filtered(host, &filter, own).await
                }
            }
            own @ ClientFrame::ListBots { .. } => {
                use crate::ws::phone::roster;
                if let ClientFrame::ListBots { req_id, .. } = &own
                    && let Some(proof) = req_id.strip_prefix(roster::REQUEST_PREFIX).map(str::to_owned)
                {
                    roster::serve(host, peer_node_id, &proof, run_filtered(host, &filter, own)).await
                } else {
                    run_filtered(host, &filter, own).await
                }
            }
            own @ (ClientFrame::CreateBot { .. }
            | ClientFrame::ArchiveBot { .. }
            | ClientFrame::RestoreBot { .. }
            | ClientFrame::DeleteBot { .. }
            | ClientFrame::SlackChannel { .. }) => run_filtered(host, &filter, own).await,
            own @ ClientFrame::BotChannel { .. } => {
                if !host.bot_channels_enabled() {
                    return Err(goat2_host_core::core::commands::bot_channels_disabled_error());
                }
                // A relayed sidecar bearer token is refused even if the sender did not check.
                if let Some(refusal) = goat2_host_peer::remote_settings::credential_refusal(&own) {
                    return Err(command_error(Reason::InvalidRequest, refusal));
                }
                run_filtered(host, &filter, own).await
            }
            own @ ClientFrame::UpsertMcpServer { .. } => {
                let mut value = boxed_command(host, own).await?;
                value.mcp_server = value
                    .mcp_server
                    .take()
                    .map(|cfg| Box::new(filter.sanitize_mcp_config(*cfg)));
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                filter.redact_value_strings(&mut value_json);
                Ok(value_json)
            }
            _ => Err(command_error(
                Reason::InvalidRequest,
                "unsupported remote settings frame",
            )),
        }
    })
    .await;
    result.map_err(|err| filter.redact_error(err))
}

/// The method a sign-in started from another machine uses when no method was explicitly chosen,
/// or None to keep the requested method. Codex: default (`None`) prefers "chatgpt-device-code"
/// so remote/headless machines work without a browser callback, while an explicit "chatgpt"
/// request stays on browser OAuth (supported via automatic loopback relay and manual callback
/// URL paste).
pub(crate) fn remote_sign_in_method(driver: &str, method: Option<&str>) -> Option<&'static str> {
    match (driver, method) {
        ("codex", None) => Some("chatgpt-device-code"),
        _ => None,
    }
}

/// The owner's key for a peer's provider step: stable for one (sending machine, id) pair across
/// restarts, distinct across machines, and not derivable by a local client: the digest is keyed
/// with this host's private salt ([peer_key_salt]), so no id a local window picks can collide with
/// it (review R1 P2). Hex digest, under the 256-character frame limit.
fn peer_scoped_provider_request_id(
    salt: &[u8],
    peer_node_id: &str,
    client_request_id: &str,
) -> String {
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    digest.update(b"goat2-peer-provider-flow\0");
    digest.update(salt);
    digest.update(b"\0");
    digest.update(peer_node_id.as_bytes());
    digest.update(b"\0");
    digest.update(client_request_id.as_bytes());
    format!("peer-provider-{:x}", digest.finalize())
}

/// File in the data dir holding this host's salt for peer request keys (32 random bytes, 0600).
const PEER_KEY_SALT_FILE: &str = "peer-request-key-salt";

/// This host's private salt for peer request keys, made once and kept in the data dir so a retry
/// after a restart maps to the same key.
fn peer_key_salt(data_dir: &std::path::Path) -> Result<Vec<u8>, Box<CommandError>> {
    let path = data_dir.join(PEER_KEY_SALT_FILE);
    if let Ok(bytes) = std::fs::read(&path)
        && bytes.len() == 32
    {
        return Ok(bytes);
    }
    let mut salt = Vec::with_capacity(32);
    salt.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    salt.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    let unavailable = |_| {
        Box::new(command_error(
            Reason::Internal,
            "this host could not keep its peer key salt",
        ))
    };
    let tmp = data_dir.join(format!("{PEER_KEY_SALT_FILE}.{}", uuid::Uuid::new_v4()));
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(unavailable)?;
        file.write_all(&salt)
            .and_then(|()| file.sync_all())
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                unavailable(e)
            })?;
    }
    // A salt another step wrote first wins: hard_link fails when the file exists.
    let linked = std::fs::hard_link(&tmp, &path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(salt),
        Err(_) => match std::fs::read(&path) {
            Ok(bytes) if bytes.len() == 32 => Ok(bytes),
            _ => Err(Box::new(command_error(
                Reason::Internal,
                "this host could not keep its peer key salt",
            ))),
        },
    }
}

/// Executes one authenticated peer `UiProviderFlow` frame (install, sign-in, sign-out, ACP
/// registry) on this host, the machine that owns the provider: its own CLI, credential store and
/// install folder. `peer_node_id` is the Pen-proved sender; it scopes the step's request key. The
/// reply carries only the step's state (a sign-in link and device code are what the provider shows
/// a person); this host's own secrets are redacted from it and from any error.
pub(crate) async fn execute_peer_provider_flow_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    peer_node_id: &str,
) -> Result<Value, CommandError> {
    use goat2_host_peer::remote_settings::{
        is_provider_flow_frame, provider_flow_machine, provider_flow_request_id_mut,
    };
    if provider_flow_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer provider step frame must not carry machine",
        ));
    }
    if !is_provider_flow_frame(&frame) {
        return Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote provider step",
        ));
    }
    if let Some(client_request_id) = provider_flow_request_id_mut(&mut frame) {
        if client_request_id.trim().is_empty() {
            return Err(command_error(
                Reason::InvalidRequest,
                "clientRequestId is required",
            ));
        }
        let salt = peer_key_salt(&host.options().data_dir).map_err(|e| *e)?;
        *client_request_id =
            peer_scoped_provider_request_id(&salt, peer_node_id, client_request_id);
    }
    // A sign-in whose provider finishes it on this machine's own loopback (Codex's ChatGPT browser
    // login: Codex's local login server) cannot finish in a browser on the person's machine; the
    // same account signs in with that provider's device code instead (owner 2026-12-07).
    if let ClientFrame::ProviderAuthStart {
        instance_id,
        method_id,
        ..
    } = &mut *frame
    {
        let driver = host
            .provider_registry()
            .current()
            .unwrap_or_default()
            .into_iter()
            .find(|e| e.instance_id == *instance_id)
            .map(|e| e.driver);
        if let Some(device) = driver.and_then(|d| remote_sign_in_method(&d, method_id.as_deref())) {
            *method_id = Some(device.to_owned());
        }
    }
    let filter = PeerSecretFilter::new(host);
    let result: Result<Value, CommandError> = async {
        let mut value = boxed_command(host, *frame).await?;
        if let Some(state) = value.auth_state.as_mut() {
            filter.sanitize_auth_state(state);
        }
        if let Some(state) = value.install_state.as_mut() {
            filter.sanitize_install_state(state);
        }
        let mut value_json = serde_json::to_value(value)
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
        crate::control::redact_host_value(host, &mut value_json);
        Ok(value_json)
    }
    .await;
    result.map_err(|err| filter.redact_error(err))
}

/// One filtered read of this machine's cleanup feed for a peer's Settings > Storage: the latest
/// report and every run state the feed keeps (the runs that ended last, then the latest run), so
/// the asking host never misses a run's end between two reads. Every string passes this
/// machine's secret filter. `None` when this host has no cleanup feed; `Some(None)` when the filter
/// would change a protocol field of any report or run: the whole read is refused (fail closed),
/// so the asking host never shows a feed with a run silently missing.
pub(super) fn storage_cleanup_snapshot(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
) -> Option<Option<Value>> {
    let report = WsHost::watch_storage_cleanup(host)?.borrow().clone();
    let runs = WsHost::watch_storage_cleanup_run(host)
        .map(|feed| feed.borrow().since(0))
        .unwrap_or_default();
    let snapshot = (|| {
        let report = match report {
            Some(report) => Some(filtered(
                filter,
                serde_json::to_value(report.as_ref()).ok()?,
                REPORT_TEXT,
            )?),
            None => None,
        };
        let runs = runs
            .iter()
            .map(|(_, run)| filtered(filter, serde_json::to_value(run.as_ref()).ok()?, RUN_TEXT))
            .collect::<Option<Vec<Value>>>()?;
        Some(json!({ "report": report, "runs": runs }))
    })();
    Some(snapshot)
}

/// Free-text fields the secret filter may change: a run's error; a report entry's reason, paths,
/// thread title and snapshot ref. Everything else (ids, numbers, states, outcomes, times) is
/// protocol and must cross unchanged or not at all.
pub(super) const RUN_TEXT: &[&str] = &["error"];
const REPORT_TEXT: &[&str] = &["entries"];
const REPORT_ENTRY_TEXT: &[&str] = &[
    "reason",
    "path",
    "projectPath",
    "threadTitle",
    "snapshotRef",
];

/// `item` with every string filtered, or `None` when the filter changed anything but its
/// free-text fields (`text`; report entries keep only [REPORT_ENTRY_TEXT] free).
pub(super) fn filtered(
    filter: &PeerSecretFilter<'_>,
    original: Value,
    text: &[&str],
) -> Option<Value> {
    let mut value = original.clone();
    crate::control::redact_host_value(filter.host, &mut value);
    filter.redact_value_strings(&mut value);
    let (Value::Object(before), Value::Object(after)) = (&original, &value) else {
        return None;
    };
    if before.len() != after.len() {
        return None;
    }
    for (key, old) in before {
        let new = after.get(key)?;
        if key == "entries" {
            let (Value::Array(old), Value::Array(new)) = (old, new) else {
                return None;
            };
            if old.len() != new.len() {
                return None;
            }
            for (old, new) in old.iter().zip(new) {
                filtered_entry_unchanged(old, new)?;
            }
        } else if !text.contains(&key.as_str()) && old != new {
            return None;
        }
    }
    Some(value)
}

fn filtered_entry_unchanged(old: &Value, new: &Value) -> Option<()> {
    let (Value::Object(old), Value::Object(new)) = (old, new) else {
        return None;
    };
    (old.len() == new.len()
        && old
            .iter()
            .all(|(k, v)| REPORT_ENTRY_TEXT.contains(&k.as_str()) || new.get(k) == Some(v)))
    .then_some(())
}

/// The answer to a peer's `run_storage_cleanup`: its run and report filtered as in a snapshot, or
/// `None` when either could not be sent unchanged in its protocol fields.
pub(super) fn filtered_cleanup_answer(
    filter: &PeerSecretFilter<'_>,
    value: Value,
) -> Option<Value> {
    let Value::Object(map) = value else {
        return None;
    };
    let mut out = serde_json::Map::new();
    for (key, item) in map {
        let item = match key.as_str() {
            "storageCleanupRun" => filtered(filter, item, RUN_TEXT)?,
            "storageCleanupReport" => filtered(filter, item, REPORT_TEXT)?,
            _ => {
                let mut item = item;
                crate::control::redact_host_value(filter.host, &mut item);
                filter.redact_value_strings(&mut item);
                item
            }
        };
        out.insert(key, item);
    }
    Some(Value::Object(out))
}

/// Another machine saw this server through [PeerSecretFilter]: a command, argument or URL that held
/// a secret arrives as its redacted form, and a key named like a secret was never shown. Saving
/// what that machine saw would overwrite the real values, so an unchanged redacted field takes this
/// machine's stored value back, a hidden key is kept, and a field that still carries a redaction
/// mark after an edit is refused (the person retypes it whole).
fn restore_peer_hidden_mcp_values(
    filter: &PeerSecretFilter<'_>,
    stored: Option<&McpServerConfig>,
    server: &mut McpServerInput,
) -> Result<(), &'static str> {
    let restore = |incoming: &mut String, stored: Option<&String>| {
        if let Some(stored) = stored {
            let shown = filter.redact_str(stored);
            if shown != *stored && *incoming == shown {
                incoming.clone_from(stored);
            }
        }
    };
    let keep_hidden =
        |slots: &mut std::collections::BTreeMap<String, McpSecretInput>,
         stored: &std::collections::BTreeMap<String, McpSecretSlot>| {
            for key in stored.keys() {
                if !filter.is_identifier_safe(key) && !slots.contains_key(key) {
                    slots.insert(key.clone(), McpSecretInput::Keep);
                }
            }
        };
    match (server, stored) {
        (
            McpServerInput::Stdio {
                command, args, env, ..
            },
            Some(McpServerConfig::Stdio {
                command: stored_command,
                args: stored_args,
                env: stored_env,
                ..
            }),
        ) => {
            restore(command, Some(stored_command));
            for (i, arg) in args.iter_mut().enumerate() {
                restore(arg, stored_args.get(i));
            }
            keep_hidden(env, stored_env);
            refuse_redaction_marks(std::iter::once(&*command).chain(args.iter()))
        }
        (
            McpServerInput::Http { url, headers, .. },
            Some(McpServerConfig::Http {
                url: stored_url,
                headers: stored_headers,
                ..
            }),
        ) => {
            restore(url, Some(stored_url));
            keep_hidden(headers, stored_headers);
            refuse_redaction_marks(std::iter::once(&*url))
        }
        (McpServerInput::Stdio { command, args, .. }, _) => {
            refuse_redaction_marks(std::iter::once(&*command).chain(args.iter()))
        }
        (McpServerInput::Http { url, .. }, _) => refuse_redaction_marks(std::iter::once(&*url)),
    }
}

fn refuse_redaction_marks<'s>(
    mut fields: impl Iterator<Item = &'s String>,
) -> Result<(), &'static str> {
    let mark = crate::secrets::redact::replacement();
    if fields.any(|f| f.contains(mark) || f.contains("[REDACTED]")) {
        return Err(
            "Part of this command, argument or URL is hidden from other machines; type it again in full",
        );
    }
    Ok(())
}

/// Another machine saw this memory page through the filter, so a value kept from it shows there as
/// `[REDACTED]`; saving the page from there would write that mark over the value (review P1). A
/// write from another machine to a page that holds such a value is refused unless it writes the
/// page's current text unchanged (a retry of a save that already landed replays). A page that does
/// not exist yet, or cannot be read, goes to the write's own checks.
async fn refuse_hidden_memory_overwrite(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: &ClientFrame,
) -> Result<(), CommandError> {
    let ClientFrame::MemoryWriteFile { path, content, .. } = frame else {
        return Ok(());
    };
    let Ok(current) = host
        .secrets_state()
        .memory()
        .read_file(path.clone(), false)
        .await
    else {
        return Ok(());
    };
    if current.content == *content {
        return Ok(());
    }
    let mut seen = Value::String(current.content.clone());
    crate::control::redact_host_value(host, &mut seen);
    filter.redact_value_strings(&mut seen);
    if seen.as_str() == Some(current.content.as_str()) {
        return Ok(());
    }
    Err(command_error(
        Reason::NotAllowed,
        "This memory page holds a value that is kept hidden from other machines; edit it on the machine it is on",
    ))
}

/// True when another machine sees `now` with something taken out.
fn hidden_from_peer(host: &Host, filter: &PeerSecretFilter<'_>, now: &str) -> bool {
    let mut seen = Value::String(now.to_owned());
    crate::control::redact_host_value(host, &mut seen);
    filter.redact_value_strings(&mut seen);
    seen.as_str() != Some(now)
}

/// Refuses a routine edit from another computer whose stored text holds a secret that computer only saw redacted:
/// saving it would replace the secret with the placeholder. Its other fields stay editable.
fn refuse_hidden_routine_overwrite(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: &ClientFrame,
) -> Result<(), Box<CommandError>> {
    let ClientFrame::UpdateScheduledTask {
        scheduled_task_id,
        title,
        prompt,
        gate_script,
        ..
    } = frame
    else {
        return Ok(());
    };
    let Ok(Some(current)) = host.scheduled_tasks().get_task(scheduled_task_id) else {
        return Ok(());
    };
    let fields = [
        (title.as_deref(), Some(current.title.as_str())),
        (prompt.as_deref(), Some(current.prompt.as_str())),
        (
            gate_script.as_ref().and_then(|script| script.as_deref()),
            current.gate_script.as_deref(),
        ),
    ];
    for (next, now) in fields {
        if let (Some(next), Some(now)) = (next, now)
            && next != now
            && hidden_from_peer(host, filter, now)
        {
            return Err(Box::new(command_error(
                Reason::NotAllowed,
                "this text holds a secret that stays on its computer: edit it there",
            )));
        }
    }
    Ok(())
}

/// Another machine sees this machine's bots through the filter, so a value kept from it shows
/// there as `[REDACTED]` in a bot's name, purpose or instructions; saving that field from there
/// would write the mark over the value. A remote edit of such a field is refused unless it repeats
/// the field's current text (a retry of a save that already landed replays).
fn refuse_hidden_bot_overwrite(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: &ClientFrame,
) -> Result<(), Box<CommandError>> {
    let ClientFrame::UpdateBot {
        bot_id,
        name,
        purpose,
        instructions,
        ..
    } = frame
    else {
        return Ok(());
    };
    let Some(current) = host
        .bot_state()
        .lock_bots()
        .expect("bots")
        .iter()
        .find(|b| &b.bot_id == bot_id)
        .cloned()
    else {
        return Ok(());
    };
    let fields = [
        (name.as_deref(), Some(current.name.as_str())),
        (purpose.as_deref(), Some(current.purpose.as_str())),
        (instructions.as_deref(), current.instructions.as_deref()),
    ];
    for (next, now) in fields {
        if let (Some(next), Some(now)) = (next, now)
            && next != now
            && hidden_from_peer(host, filter, now)
        {
            return Err(Box::new(command_error(
                Reason::NotAllowed,
                "This bot's text holds a value that is kept hidden from other machines; edit it on the machine it is on",
            )));
        }
    }
    Ok(())
}

/// Fleet > Routing's Remote MCP Connect on this machine for a person on another one: the same calls as
/// the local `/api/fleet/remote-mcp/*` routes. Runs outside the request-key store, so a new client
/// token is never kept here (a retried mint makes a second token, which the person can revoke).
async fn peer_fleet_routing(
    host: &Host,
    request: goat2_contracts::FleetRoutingRequest,
) -> Result<Value, CommandError> {
    use goat2_contracts::FleetRoutingRequest as R;
    use goat2_host_kit::fleet_routing::{
        OpenCodexInputs, UpdateRoutingSettingsBody, apply_routing_update, build_runtime_status,
    };
    // This machine's routing: the same checks as its own routes, with its own Tailscale read.
    if matches!(request, R::RuntimeStatus | R::RoutingSettings { .. }) {
        let tailscale = tokio::task::spawn_blocking(goat2_fleet::naming::read_tailscale)
            .await
            .unwrap_or_else(|_| goat2_fleet::naming::TailscaleRead::missing());
        let providers = WsHost::current_providers(host);
        let codex = OpenCodexInputs {
            providers_known: providers.is_some(),
            has_enabled_codex: providers
                .as_ref()
                .is_some_and(|list| list.iter().any(|p| p.driver == "codex" && p.enabled)),
            follows_home: WsHost::auto_update_state(host).map(|auto| auto.follows_home.is_some()),
        };
        let settings = match request {
            R::RoutingSettings {
                tailscale_proxy_routing,
                cli_proxy_enabled,
                cli_proxy_endpoint,
            } => {
                let patch = UpdateRoutingSettingsBody {
                    tailscale_proxy_routing,
                    cli_proxy_enabled,
                    cli_proxy_endpoint: cli_proxy_endpoint.map(Some),
                };
                apply_routing_update(host.settings_store(), patch, &tailscale).map_err(|err| {
                    let reason = if err.status == 409 {
                        Reason::NotAvailable
                    } else {
                        Reason::InvalidRequest
                    };
                    command_error(reason, err.message)
                })?
            }
            _ => host.settings_store().get(),
        };
        return serde_json::to_value(build_runtime_status(&codex, &settings, &tailscale))
            .map_err(|e| command_error(Reason::Internal, e.to_string()));
    }
    let out = match request {
        R::RemoteMcpStatus => WsHost::remote_mcp_status(host).await,
        R::RemoteMcpSettings {
            enabled,
            default_scope,
        } => {
            let mut body = serde_json::Map::new();
            if let Some(enabled) = enabled {
                body.insert("enabled".into(), json!(enabled));
            }
            if let Some(scope) = default_scope {
                body.insert("defaultScope".into(), json!(scope));
            }
            WsHost::remote_mcp_update_settings(host, Value::Object(body)).await
        }
        R::RemoteMcpGrant {
            label,
            scope,
            ttl_days,
            confirm_autonomous,
        } => {
            let mut body = json!({ "label": label, "scope": scope, "ttlDays": ttl_days });
            if let Some(confirm) = confirm_autonomous {
                body["confirmAutonomous"] = json!(confirm);
            }
            WsHost::remote_mcp_create_grant(host, body).await
        }
        R::RemoteMcpRevoke { grant_id } => WsHost::remote_mcp_revoke_grant(host, &grant_id).await,
        R::RemoteMcpRevokeAll => WsHost::remote_mcp_revoke_all(host).await,
        R::RuntimeStatus | R::RoutingSettings { .. } => Err(crate::api::RemoteMcpHttpError::new(
            500,
            "internal",
            "routing is answered above",
        )),
    };
    out.map_err(|err| {
        let reason = match err.status {
            400 | 422 => Reason::InvalidRequest,
            401 | 403 => Reason::NotAllowed,
            404 | 409 | 503 => Reason::NotAvailable,
            _ => Reason::Internal,
        };
        command_error(reason, err.message)
    })
}

/// Runs a frame as this host's own command and passes every string of the reply through the
/// host-wide redaction and the peer short-secret filter.
/// [WsHost::command] built and polled in its own boxed frame, its answer boxed. A debug build keeps
/// every temporary of an async fn in its stack frame: a 7.3 KB \`CommandValue\` held inline at each
/// call in the settings match made that frame (and every command run below it) about 300 KiB.
#[inline(never)]
/// A peer's phone picture or input (the relay kinds of `device_settings`): every string passes the
/// filter except a phone picture, which is pixels the device service decoded and re-encoded as a bare
/// JPEG (`phone_relay::reencode_frame`), not text.
async fn peer_device_relay(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    own: ClientFrame,
) -> Result<Value, CommandError> {
    let picture = matches!(
        &own,
        ClientFrame::DeviceSettings {
            request: goat2_contracts::DeviceSettingsRequest::PhoneFrame { .. },
            ..
        }
    );
    if !picture {
        return run_filtered(host, filter, own).await;
    }
    let value = boxed_command(host, own).await?;
    let mut value_json =
        serde_json::to_value(value).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    let pixels = value_json
        .pointer_mut("/deviceSettings/frame/dataBase64")
        .map(Value::take);
    crate::control::redact_host_value(host, &mut value_json);
    filter.redact_value_strings(&mut value_json);
    if let (Some(pixels), Some(slot)) = (
        pixels,
        value_json.pointer_mut("/deviceSettings/frame/dataBase64"),
    ) {
        *slot = pixels;
    }
    Ok(value_json)
}

pub(crate) fn boxed_command(
    host: &Host,
    frame: ClientFrame,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Box<CommandValue>, CommandError>> + Send + '_>,
> {
    Box::pin(async move { WsHost::command(host, frame).await.map(Box::new) })
}

async fn run_filtered(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    frame: ClientFrame,
) -> Result<Value, CommandError> {
    let value = boxed_command(host, frame).await?;
    filtered_value(host, filter, &value).map_err(|e| *e)
}

/// A command's answer as another machine may see it.
fn filtered_value(
    host: &Host,
    filter: &PeerSecretFilter<'_>,
    value: &goat2_contracts::CommandValue,
) -> Result<Value, Box<CommandError>> {
    let mut value_json = serde_json::to_value(value)
        .map_err(|e| Box::new(command_error(Reason::Internal, e.to_string())))?;
    crate::control::redact_host_value(host, &mut value_json);
    filter.redact_value_strings(&mut value_json);
    Ok(value_json)
}

/// Target-side atomic partial patch of an existing provider instance (`enabled` and/or
/// `code_mode`), serialized under `command_lock`, deduplicated by `client_request_id`, and
/// applied under the providers writer lock so concurrent renames, enables, or deletes are never
/// clobbered or undone.
pub(crate) async fn execute_peer_patch_provider_instance(
    host: &Host,
    client_request_id: String,
    instance_id: ProviderInstanceId,
    enabled: Option<bool>,
    code_mode: Option<ProviderCodeMode>,
) -> Result<Value, CommandError> {
    let filter = PeerSecretFilter::new(host);
    let id = instance_id.as_str().to_owned();
    let result: Result<Value, CommandError> = async {
        let (next_enabled, effective_code_mode) =
            goat2_host_core::core::commands::patch_existing_provider_instance_idempotent(
                host,
                client_request_id,
                id.clone(),
                enabled,
                code_mode,
            )
            .await?;
        let mut out = json!({
            "instanceId": id,
            "enabled": next_enabled,
            "codeMode": effective_code_mode,
        });
        crate::control::redact_host_value(host, &mut out);
        Ok(out)
    }
    .await;
    result.map_err(|err| filter.redact_error(err))
}

/// One account edit from another machine, applied here under this host's command lock. The answer is the
/// CommandValue the same edit gets on this machine, with this host's secrets taken out.
pub(crate) async fn execute_peer_patch_provider_accounts(
    host: &Host,
    client_request_id: String,
    driver: String,
    edit: ProviderAccountEdit,
) -> Result<Value, CommandError> {
    let filter = PeerSecretFilter::new(host);
    let edited = Box::pin(
        goat2_host_core::core::commands::patch_provider_accounts_for_peer(
            host,
            client_request_id,
            driver,
            edit,
        ),
    )
    .await
    .map_err(|err| filter.redact_error(err))?;
    let mut value =
        serde_json::to_value(edited).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    crate::control::redact_host_value(host, &mut value);
    filter.redact_value_strings(&mut value);
    Ok(value)
}

#[cfg(test)]
#[path = "remote_settings_tests.rs"]
mod tests;

#[cfg(test)]
mod skill_redaction_tests {
    use super::*;

    /// What a folder, plugin or manifest is called can hold a secret of this host as well as its text.
    #[tokio::test]
    async fn a_skill_reaches_another_machine_without_a_secret_in_its_harness_or_plugin_names() {
        const LONG: &str = "skillOwnerSecret-998877665544";
        const SHORT: &str = "q9z2";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = goat2_host_core::core::HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.to_string_lossy().into_owned(),
        );
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let store = std::sync::Arc::new(store);
        let host = Host::open_with_factories(opts, store, Default::default(), stall).unwrap();
        let filter = PeerSecretFilter {
            host: &host,
            long_secrets: vec![LONG.into()],
            short_secrets: vec![SHORT.into()],
        };
        let skill = |harness: &str, others: [&str; 2], plugin: &str, aliases: [&str; 2]| {
            serde_json::from_value::<ServerProviderSkill>(json!({
                "name": "lint", "path": "/skills/lint", "enabled": true, "source": "agents",
                "harnessId": harness, "alsoIn": ["codex"], "alsoInHarnesses": others,
                "pluginName": plugin, "aliases": aliases,
            }))
            .unwrap()
        };
        let tainted = format!("tools-{LONG}");
        let clean = skill("grok", ["pi", "codex"], "tools", ["tools:lint", "lint2"]);
        let mut skills = vec![
            clean.clone(),
            skill(
                LONG,
                ["pi", SHORT],
                &tainted,
                [&format!("{tainted}:lint"), "lint2"],
            ),
            skill(SHORT, [LONG, SHORT], SHORT, [LONG, SHORT]),
        ];
        filter.sanitize_skills(&mut skills);
        let sent = serde_json::to_string(&skills).unwrap();
        assert!(!sent.contains(LONG) && !sent.contains(SHORT), "{sent}");
        assert_eq!(skills[0], clean, "nothing else changes");
        // An identifier with a hole in it names nothing, so it is left out.
        assert_eq!(skills[1].harness_id, None);
        assert_eq!(skills[1].also_in_harnesses, Some(vec!["pi".to_owned()]));
        assert_eq!(skills[1].aliases, Some(vec!["lint2".to_owned()]));
        assert_eq!(skills[2].also_in_harnesses, None);
        assert_eq!(skills[2].aliases, None);
        host.shutdown().await;
    }
}
