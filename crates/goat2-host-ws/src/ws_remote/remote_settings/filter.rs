//! Target-host secret redaction and sanitization filter for remote settings/provider payloads
//! crossing `/mesh/rpc` and `/mesh/panel_stream`.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use goat2_contracts::{
    CodexHookHandler, CodexHooksResult, CommandError, GoatBotAlerts, HostSettings, McpSecretSlot,
    McpServerConfig, ModelSelection, ProviderAuthInteraction, ProviderAuthState,
    ProviderInstallState, ProviderInstanceId, ProviderOptionDescriptor,
    ProviderOptionSelectionValue, ServerProviderEntry, ServerProviderSkill,
    ServerProviderSlashCommand, SnoozePreset, SnoozePresetDay, WorktreeCleanup, WorktreeKeepWhen,
};
use goat2_host_core::core::Host;
use goat2_host_secrets::redact::redact_text_with_sorted;
use serde_json::Value;

/// Target-host redaction filter applied before settings, provider snapshots, or command
/// replies cross the `/mesh/rpc` peer boundary. Redacts with the target host's OWN stored
/// provider secrets, live approval values, and shared redaction ruleset so remote-only
/// secrets cannot escape to an originating host that does not know them.
pub(in crate::ws_remote) struct PeerSecretFilter<'a> {
    pub(super) host: &'a Host,
    pub(super) long_secrets: Vec<String>,
    pub(super) short_secrets: Vec<String>,
}

impl<'a> PeerSecretFilter<'a> {
    pub(in crate::ws_remote) fn new(host: &'a Host) -> Self {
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

    pub(super) fn is_short_exact(&self, value: &str) -> bool {
        let trimmed = value.trim();
        self.short_secrets
            .iter()
            .any(|s| s == value || (!trimmed.is_empty() && s == trimmed))
    }

    pub(in crate::ws_remote) fn redact_str(&self, value: &str) -> String {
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
    pub(super) fn redact_value_strings(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.redact_str(s),
            Value::Array(items) => items.iter_mut().for_each(|v| self.redact_value_strings(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.redact_value_strings(v)),
            _ => {}
        }
    }

    /// Applies both host-wide JSON redaction and this peer filter's string redaction (including
    /// short-secret exact matches) to `value`.
    pub(super) fn redact_host_and_value(&self, value: &mut Value) {
        crate::control::redact_host_value(self.host, value);
        self.redact_value_strings(value);
    }

    pub(super) fn is_identifier_safe(&self, value: &str) -> bool {
        !self.is_short_exact(value) && self.redact_str(value) == value
    }

    /// Filtered list of addable provider drivers safe to expose across the peer boundary.
    pub(super) fn addable_drivers(&self) -> Vec<String> {
        self.host
            .provider_registry()
            .addable_drivers()
            .into_iter()
            .filter(|d| self.is_identifier_safe(d))
            .collect()
    }

    /// One MCP server as another machine sees it: keys named like a secret dropped, every string
    /// redacted. Used for the settings feed and every MCP reply that crosses Pen 2.
    pub(super) fn sanitize_mcp_config(&self, mut cfg: McpServerConfig) -> McpServerConfig {
        let sanitize_slots = |slots: &mut BTreeMap<String, McpSecretSlot>| {
            let mut next = BTreeMap::new();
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

    pub(super) fn sanitize_settings(&self, settings: &mut HostSettings) {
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
        let sanitize_sel = |sel: &mut ModelSelection| {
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
        let mut sanitized_mcp = BTreeMap::new();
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

    pub(super) fn sanitize_skills(&self, skills: &mut [ServerProviderSkill]) {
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
    pub(super) fn sanitize_auth_state(&self, auth_flow: &mut ProviderAuthState) {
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

    pub(super) fn sanitize_install_state(&self, install: &mut ProviderInstallState) {
        self.redact_opt(&mut install.operation_id);
        self.redact_opt(&mut install.version);
        self.redact_opt(&mut install.installed_version);
        if let Some(Some(path)) = install.executable_path.as_mut() {
            *path = self.redact_str(path);
        }
        self.redact_opt(&mut install.message);
    }

    fn sanitize_option_header(
        &self,
        id: &str,
        label: &mut String,
        description: &mut Option<String>,
    ) -> bool {
        if !self.is_identifier_safe(id) || self.is_short_exact(label) {
            return false;
        }
        *label = self.redact_str(label);
        self.redact_opt(description);
        true
    }

    pub(super) fn sanitize_providers(&self, providers: &mut Vec<ServerProviderEntry>) {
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
                            if !self.sanitize_option_header(id, label, description) {
                                return false;
                            }
                            if let Some(cv) = current_value.as_deref()
                                && !self.is_identifier_safe(cv)
                            {
                                *current_value = None;
                            }
                            if let Some(vals) = prompt_injected_values.as_mut() {
                                vals.retain(|v| self.is_identifier_safe(v));
                            }
                            options.retain_mut(|choice| {
                                self.sanitize_option_header(
                                    &choice.id,
                                    &mut choice.label,
                                    &mut choice.description,
                                )
                            });
                            true
                        }
                        ProviderOptionDescriptor::Boolean {
                            id,
                            label,
                            description,
                            ..
                        } => self.sanitize_option_header(id, label, description),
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

    pub(super) fn redact_error(&self, mut error: CommandError) -> CommandError {
        error.message = self.redact_str(&error.message);
        if let Some(ref mut details) = error.details {
            self.redact_host_and_value(details);
        }
        error
    }

    pub(super) fn redact_codex_hooks_result(&self, res: &mut CodexHooksResult) {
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
                    CodexHookHandler::Command { command, .. } => {
                        *command = self.redact_str(command);
                    }
                    CodexHookHandler::McpTool { server, tool } => {
                        *server = self.redact_str(server);
                        *tool = self.redact_str(tool);
                    }
                    CodexHookHandler::Prompt {} | CodexHookHandler::Agent {} => {}
                }
            }
        }
    }
}
