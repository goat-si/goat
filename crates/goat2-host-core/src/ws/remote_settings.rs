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
    ClientFrame, CommandError, GoatBotAlerts, HostSettings, McpSecretSlot, McpServerConfig,
    ProviderAuthInteraction, ProviderCodeMode, ProviderInstanceId, ProviderOptionDescriptor,
    ProviderOptionSelectionValue, ServerProviderEntry, ServerProviderSkill,
    ServerProviderSlashCommand, SnoozePreset, SnoozePresetDay, WorktreeCleanup, WorktreeKeepWhen,
};
use serde_json::{Value, json};

use crate::api::{Reason, WsHost, command_error};
use crate::core::Host;
use crate::secrets::redact::redact_text_with_sorted;

pub(crate) use goat2_host_peer::remote_settings::{
    clear_settings_machine, is_mutating_settings_frame, settings_machine,
};

/// Target-host redaction filter applied before settings, provider snapshots, or command
/// replies cross the `/mesh/rpc` peer boundary. Redacts with the target host's OWN stored
/// provider secrets, live approval values, and shared redaction ruleset so remote-only
/// secrets cannot escape to an originating host that does not know them.
struct PeerSecretFilter<'a> {
    host: &'a Host,
    long_secrets: Vec<String>,
    short_secrets: Vec<String>,
}

impl<'a> PeerSecretFilter<'a> {
    fn new(host: &'a Host) -> Self {
        let (mut long_secrets, short_secrets): (Vec<_>, Vec<_>) = host
            .inner
            .providers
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

    fn redact_str(&self, value: &str) -> String {
        if self.is_short_exact(value) {
            return "[REDACTED]".to_owned();
        }
        let refs: Vec<&str> = self.long_secrets.iter().map(String::as_str).collect();
        redact_text_with_sorted(
            value,
            Some(self.host.inner.approval_values.as_ref()),
            &refs,
        )
    }

    fn redact_opt(&self, slot: &mut Option<String>) {
        if let Some(value) = slot.as_mut() {
            *value = self.redact_str(value);
        }
    }

    fn is_identifier_safe(&self, value: &str) -> bool {
        !self.is_short_exact(value) && self.redact_str(value) == value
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
        let sel = &mut settings.text_generation_model_selection;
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
        let mut sanitized_mcp = std::collections::BTreeMap::new();
        for (key, mut cfg) in std::mem::take(&mut settings.mcp_servers) {
            if !self.is_identifier_safe(&key) {
                continue;
            }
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
            sanitized_mcp.insert(key, cfg);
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
        }
    }

    fn sanitize_providers(&self, providers: &mut Vec<ServerProviderEntry>) {
        providers.retain_mut(|entry| {
            if !self.is_identifier_safe(entry.instance_id.as_str())
                || !self.is_identifier_safe(&entry.driver)
            {
                return false;
            }
            if let Some(display_name) = entry.display_name.as_ref() {
                if self.is_short_exact(display_name) {
                    entry.display_name = None;
                } else {
                    entry.display_name = Some(self.redact_str(display_name));
                }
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
            if let Some(auth_flow) = entry.auth_flow.as_mut() {
                self.redact_opt(&mut auth_flow.flow_id);
                self.redact_opt(&mut auth_flow.message);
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
                self.redact_opt(&mut install.operation_id);
                self.redact_opt(&mut install.version);
                self.redact_opt(&mut install.installed_version);
                if let Some(Some(path)) = install.executable_path.as_mut() {
                    *path = self.redact_str(path);
                }
                self.redact_opt(&mut install.message);
            }

            let probe = &mut entry.probe;
            self.redact_opt(&mut probe.version);
            if let Some(Some(v)) = probe.installed_version.as_mut() {
                *v = self.redact_str(v);
            }
            self.redact_opt(&mut probe.binary_path);
            self.redact_opt(&mut probe.message);

            self.redact_opt(&mut probe.auth.auth_type);
            self.redact_opt(&mut probe.auth.label);
            self.redact_opt(&mut probe.auth.email);
            self.redact_opt(&mut probe.auth.profile_id);
            self.redact_opt(&mut probe.auth.workspace_id);
            self.redact_opt(&mut probe.auth.endpoint);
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
        }
        error
    }
}

/// Executes one authenticated peer `UiSettings` frame locally on this host.
pub(crate) async fn execute_peer_settings_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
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

    let filter = PeerSecretFilter::new(host);
    let result: Result<Value, CommandError> = async {
        match *frame {
            ClientFrame::SubscribeSettings { .. } => {
                let mut settings = host.inner.settings.get();
                filter.sanitize_settings(&mut settings);
                Ok(json!({
                    "settings": settings,
                    "externalMcpInjectionEnabled": true,
                }))
            }
            ClientFrame::SubscribeProviders { .. } => {
                let Some(mut providers) = host
                    .providers_ready(crate::providers::FIRST_LIST_WAIT)
                    .await
                else {
                    return Err(goat2_contracts::CommandError {
                        code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                        reason: "providers_unavailable".into(),
                        message: "Provider checks are still running; call again in a minute."
                            .into(),
                        retryable: true,
                        details: None,
                    });
                };
                filter.sanitize_providers(&mut providers);
                let addable_drivers: Vec<String> = host
                    .inner
                    .providers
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
                let value = WsHost::command(host, *frame).await?;
                let mut providers = host.inner.providers.current().unwrap_or_default();
                filter.sanitize_providers(&mut providers);
                let addable_drivers: Vec<String> = host
                    .inner
                    .providers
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
            ClientFrame::UpdateSettings { .. }
            | ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. } => {
                let value = WsHost::command(host, *frame).await?;
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                Ok(value_json)
            }
            _ => Err(command_error(
                Reason::InvalidRequest,
                "unsupported remote settings frame",
            )),
        }
    }
    .await;
    result.map_err(|err| filter.redact_error(err))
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
            crate::core::commands::patch_existing_provider_instance_idempotent(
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    use goat2_contracts::{
        McpSecretInput, McpServerInput, ProviderConfigPatch, ProviderEnvironmentPatch,
        ProviderProbeResult,
    };
    use serde_json::json;

    use crate::core::HostOptions;
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    async fn open_test_host() -> (Host, FakeEngine, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = LaneAStore::open(&path).unwrap();
        let stall = StallRecorder::open(&path).unwrap();
        let codex = FakeEngine::new(FakeScript::default());
        let probe: ProviderProbeResult = serde_json::from_value(json!({
            "installed": true,
            "version": "1.0.0",
            "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": [{ "slug": "gpt-test", "name": "gpt-test", "isCustom": false, "isDefault": true, "capabilities": null }],
            "checkedAt": "2026-12-04T00:00:00Z"
        }))
        .unwrap();
        codex.set_probe(Ok(probe));
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> =
            BTreeMap::from([("codex".to_owned(), Arc::new(codex.clone()) as Arc<dyn EngineFactory>)]);
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.start(&[]).await.unwrap();
        (host, codex, dir)
    }

    #[tokio::test]
    async fn raw_peer_settings_redacts_mcp_servers_long_short_and_approval_secrets() {
        let (host, _codex, dir) = open_test_host().await;
        const LONG_SECRET: &str = "targetOnlyLongSecret887766";
        const SHORT_SECRET: &str = "q9z2";
        const APPROVAL_SECRET: &str = "liveApprovalCanary554433";

        WsHost::command(
            &host,
            ClientFrame::SetProviderInstance {
                req_id: "s1".into(),
                client_request_id: "s1".into(),
                machine: None,
                instance_id: ProviderInstanceId::new("codex-sec"),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: Some("Sec".into()),
                config: Default::default(),
                environment: vec![ProviderEnvironmentPatch {
                    name: "LONG_KEY".into(),
                    value: Some(LONG_SECRET.into()),
                    sensitive: Some(true),
                }],
            },
        )
        .await
        .unwrap();
        // Inject a legacy short secret directly into provider-secrets.json and reload.
        host.shutdown().await;
        drop(host);
        let secrets_path = dir.path().join("provider-secrets.json");
        let mut on_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(&secrets_path).unwrap()).unwrap();
        on_disk["codex-sec"]["LEGACY_SHORT"] = json!(SHORT_SECRET);
        std::fs::write(&secrets_path, serde_json::to_string(&on_disk).unwrap()).unwrap();

        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = LaneAStore::open(&path).unwrap();
        let stall = StallRecorder::open(&path).unwrap();
        let codex2 = FakeEngine::new(FakeScript::default());
        let factories: BTreeMap<String, Arc<dyn EngineFactory>> =
            BTreeMap::from([("codex".to_owned(), Arc::new(codex2) as Arc<dyn EngineFactory>)]);
        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.start(&[]).await.unwrap();

        let _approval_guard = host.register_approval_value(APPROVAL_SECRET).unwrap();

        WsHost::command(
            &host,
            ClientFrame::UpsertMcpServer {
                req_id: "m1".into(),
                client_request_id: "m1".into(),
                name: "stdio-srv".into(),
                server: McpServerInput::Stdio {
                    enabled: true,
                    command: format!("/opt/{LONG_SECRET}/bin"),
                    args: vec![
                        SHORT_SECRET.into(),
                        format!("--token={APPROVAL_SECRET}"),
                        format!("--key={LONG_SECRET}"),
                    ],
                    env: BTreeMap::from([(
                        "API_TOKEN".into(),
                        McpSecretInput::Value {
                            value: "env-val-123456".into(),
                        },
                    )]),
                },
            },
        )
        .await
        .unwrap();
        WsHost::command(
            &host,
            ClientFrame::UpsertMcpServer {
                req_id: "m2".into(),
                client_request_id: "m2".into(),
                name: "http-srv".into(),
                server: McpServerInput::Http {
                    enabled: true,
                    url: format!("https://mcp.example.com/{LONG_SECRET}/{APPROVAL_SECRET}"),
                    headers: BTreeMap::new(),
                },
            },
        )
        .await
        .unwrap();
        WsHost::command(
            &host,
            ClientFrame::UpsertMcpServer {
                req_id: "m3".into(),
                client_request_id: "m3".into(),
                name: SHORT_SECRET.into(),
                server: McpServerInput::Stdio {
                    enabled: true,
                    command: SHORT_SECRET.into(),
                    args: vec![],
                    env: BTreeMap::new(),
                },
            },
        )
        .await
        .unwrap();

        let raw = execute_peer_settings_frame(
            &host,
            Box::new(ClientFrame::SubscribeSettings {
                sub_id: "raw-peer".into(),
                machine: None,
            }),
        )
        .await
        .unwrap();
        let text = raw.to_string();
        assert!(
            !text.contains(LONG_SECRET),
            "raw peer settings leaked long secret: {text}"
        );
        assert!(
            !text.contains(APPROVAL_SECRET),
            "raw peer settings leaked approval secret: {text}"
        );
        assert!(
            !text.contains(SHORT_SECRET),
            "raw peer settings leaked short secret: {text}"
        );
        let decoded: HostSettings = serde_json::from_value(raw["settings"].clone()).unwrap();
        assert!(!decoded.mcp_servers.contains_key(SHORT_SECRET));
    }

    #[tokio::test]
    async fn peer_patch_provider_atomic_interleaving_preserves_concurrent_rename_enable_and_never_recreates_deleted() {
        let (host, _codex, _dir) = open_test_host().await;

        WsHost::command(
            &host,
            ClientFrame::SetProviderInstance {
                req_id: "seed-1".into(),
                client_request_id: "seed-1".into(),
                machine: None,
                instance_id: ProviderInstanceId::new("codex-race"),
                driver: "codex".into(),
                acp_agent_id: None,
                enabled: false,
                display_name: Some("Original".into()),
                config: Default::default(),
                environment: Vec::new(),
            },
        )
        .await
        .unwrap();

        // 1. Concurrent rename + enable while command_lock is held.
        let lock = host.inner.command_lock.lock("test-interleave").await;
        let host_bg = host.clone();
        let patch_task = tokio::spawn(async move {
            execute_peer_patch_provider_instance(
                &host_bg,
                "race-patch-1".into(),
                ProviderInstanceId::new("codex-race"),
                None,
                Some(ProviderCodeMode::Off),
            )
            .await
        });
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        host.inner
            .providers
            .set_instance(
                &host,
                crate::providers::ProviderInstance {
                    instance_id: "codex-race".into(),
                    driver: "codex".into(),
                    acp_agent_id: None,
                    enabled: true,
                    display_name: Some("Renamed By Person".into()),
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
        drop(lock);
        let patch_res = patch_task.await.unwrap().expect("patch must succeed");
        assert_eq!(patch_res["enabled"], true, "must preserve concurrent enable");
        assert_eq!(patch_res["codeMode"], "off");
        let after = host.inner.providers.instance("codex-race").unwrap();
        assert_eq!(
            after.display_name.as_deref(),
            Some("Renamed By Person"),
            "concurrent rename must not be overwritten by stale snapshot"
        );
        assert!(after.enabled, "concurrent enable must not be undone");
        assert_eq!(
            crate::providers::settings::code_mode_of(&after.config),
            ProviderCodeMode::Off
        );

        // 2. Idempotent replay does NOT overwrite a person's subsequent edit, and mismatched
        // args with the same client_request_id fail with idempotency_conflict.
        let first_disable = execute_peer_patch_provider_instance(
            &host,
            "patch-idem-1".into(),
            ProviderInstanceId::new("codex-race"),
            Some(false),
            None,
        )
        .await
        .unwrap();
        assert_eq!(first_disable["enabled"], false);
        // Person turns it back on.
        host.inner
            .providers
            .set_instance(
                &host,
                crate::providers::ProviderInstance {
                    instance_id: "codex-race".into(),
                    driver: "codex".into(),
                    acp_agent_id: None,
                    enabled: true,
                    display_name: Some("Renamed By Person".into()),
                    ..Default::default()
                },
                &ProviderConfigPatch::default(),
                &[],
            )
            .unwrap();
        // Replay with identical client_request_id and args must NOT re-disable it.
        let replay = execute_peer_patch_provider_instance(
            &host,
            "patch-idem-1".into(),
            ProviderInstanceId::new("codex-race"),
            Some(false),
            None,
        )
        .await
        .unwrap();
        assert_eq!(replay["enabled"], false);
        assert!(
            host.inner.providers.instance("codex-race").unwrap().enabled,
            "replayed client_request_id must not re-apply old disable over person's later enable"
        );
        // Reusing patch-idem-1 with different args fails with idempotency_conflict.
        let conflict = execute_peer_patch_provider_instance(
            &host,
            "patch-idem-1".into(),
            ProviderInstanceId::new("codex-race"),
            Some(true),
            None,
        )
        .await
        .expect_err("reusing clientRequestId with different args must fail");
        assert_eq!(conflict.reason, "idempotency_conflict", "{conflict:?}");

        // 3. Concurrent delete while command_lock is held -> MUST return provider_not_found and
        // NEVER recreate the deleted instance.
        let lock = host.inner.command_lock.lock("test-interleave-del").await;
        let host_bg = host.clone();
        let del_patch_task = tokio::spawn(async move {
            execute_peer_patch_provider_instance(
                &host_bg,
                "race-patch-del".into(),
                ProviderInstanceId::new("codex-race"),
                Some(true),
                None,
            )
            .await
        });
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        host.inner
            .providers
            .delete_instance(&host, "codex-race")
            .unwrap();
        drop(lock);
        let del_err = del_patch_task
            .await
            .unwrap()
            .expect_err("patch against concurrently deleted provider must fail");
        assert_eq!(del_err.reason, "provider_not_found", "{del_err:?}");
        assert!(
            host.inner.providers.instance("codex-race").is_none(),
            "deleted provider must NEVER be recreated by concurrent patch"
        );
    }
}
