//! Grok (xAI `grok agent stdio`) on the shared ACP driver.
//!
//! v1 (goat-si/goat 916b5ccc1b2): `packages/provider-grok/src/server/adapter.ts:92-475`
//! (`makeGrokAcpAdapterFlavor`: capabilities, launch, permission disposition, approval options,
//! prompt failure, extensions, subagent / background / plan hooks), `acpSupport.ts:113-245`
//! (launch arguments, OAuth referrer, auth method, initialize and cancel metadata,
//! `grokApprovalOptions`), `xaiAcpExtension.ts:1236-1563` (prompt completion by extension) and the
//! modules next to this one (`grok_tools`, `grok_notifications`, `grok_plan`, `grok_model`,
//! `grok_skills`, `grok_auth`).

use std::path::PathBuf;
use std::sync::Arc;

use crate::{
    capabilities::acp_base_capabilities,
    flavor::{
        AcpFlavor, AuthPolicy, BackgroundMutation, ExtRequest, FlavorEvent, LaunchCommand,
        ModelWrite, PromptContext, PromptError, SubagentEndNotice, SubagentUpdate, TerminalResume,
    },
    items::ToolState,
    policy::{Disposition, PermissionChoice, RuntimePolicy, select_permission_option_id},
    wire::{InitializeInfo, SessionSetup},
};
use futures::future::BoxFuture;
use goat2_contracts::{
    ApprovalDecision, ApprovalOption, EngineDriver, ModelSelection, ProviderCapabilities,
    RuntimeMode,
};
use goat2_engine_api::{EngineError, SessionSpec};
use serde_json::{Map, Value, json};

use super::grok_auth::{self, GrokAuth, StoredApiKey};
use super::grok_plan::{GrokPlanPathHost, plan_markdown_from_tool_call};
use super::grok_slots::{
    GrokAuthSlot, GrokSlotConfig, GrokSlotResolver, scrub_and_pin_launch_command,
};
use super::{grok_model, grok_notifications, grok_skills, grok_tools, xai_requests};

/// v1 `GROK_OAUTH2_REFERRER_ENV` / `GOAT_OAUTH_REFERRER` (acpSupport.ts:30-31).
const GROK_OAUTH2_REFERRER_ENV: &str = "GROK_OAUTH2_REFERRER";
const GOAT_OAUTH_REFERRER: &str = "goat2";
/// v1 `GROK_ALLOW_EDITS_SESSION_OPTION_ID` (acpSupport.ts:197): only this `allow_always` choice is
/// session-scoped; the others persist project grants.
const GROK_ALLOW_EDITS_SESSION_OPTION_ID: &str = "allow-edits-session";

/// The Grok flavor. `has_api_key` says the resolved provider environment holds `XAI_API_KEY`
/// (the key itself is not kept); `stored_api_key` reads the key saved in GOAT at each launch.
#[derive(Clone, Default)]
pub struct Grok {
    pub has_api_key: bool,
    /// v1 `GrokSettings.binaryPath`; `grok` on PATH when unset.
    pub binary_path: Option<PathBuf>,
    pub stored_api_key: Option<StoredApiKey>,
    /// Per-instance xAI API key store, dual-slot `GROK_HOME` manager, and in-app sign-in controller.
    pub auth: Option<Arc<GrokAuth>>,
    /// Active dual-slot & Private Inference configuration for this target.
    pub slot_config: GrokSlotConfig,
    /// Optional host callback resolving the latest per-instance [GrokSlotConfig] without restart.
    pub slot_resolver: Option<GrokSlotResolver>,
    /// Instance id bound by [AcpFlavor::with_target] (defaults to `"grok"`).
    pub target_instance_id: Option<String>,
}

impl std::fmt::Debug for Grok {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grok")
            .field("has_api_key", &self.has_api_key)
            .field("binary_path", &self.binary_path)
            .field("stored_api_key", &self.stored_api_key.is_some())
            .field("auth", &self.auth)
            .field("slot_config", &self.slot_config)
            .field("target_instance_id", &self.target_instance_id)
            .finish()
    }
}

/// v1 `grokLaunchRuntimeMode` (adapter.ts:232-243): explicit approval or sandbox overrides launch
/// Grok asking. GOAT 2's runtime policy has no such overrides, so the thread's mode is the launch
/// mode.
pub fn grok_launch_runtime_mode(policy: &RuntimePolicy) -> RuntimeMode {
    policy.runtime_mode.clone()
}

/// v1 `grokAcpSpawnArgs` (acpSupport.ts:125-144): argv overrides Grok's config so Supervised cannot
/// inherit always-approve; Grok has no auto-accept-edits launch mode, which asks like Supervised.
pub fn grok_spawn_args(mode: RuntimeMode) -> Vec<&'static str> {
    match mode {
        RuntimeMode::Auto => vec!["--permission-mode", "auto", "agent", "stdio"],
        RuntimeMode::FullAccess => vec!["agent", "--always-approve", "stdio"],
        RuntimeMode::ApprovalRequired | RuntimeMode::AutoAcceptEdits | RuntimeMode::Unknown(_) => {
            vec!["--permission-mode", "default", "agent", "stdio"]
        }
    }
}

/// v1 `grokApprovalOptions` (acpSupport.ts:199-215).
pub fn grok_approval_options(request: &Value) -> Vec<ApprovalOption> {
    let options = request
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has = |kind: &str, option_id: Option<&str>| {
        options.iter().any(|o| {
            o.get("kind").and_then(Value::as_str) == Some(kind)
                && option_id.is_none_or(|id| {
                    o.get("optionId").and_then(Value::as_str).map(str::trim) == Some(id)
                })
        })
    };
    let option = |decision, label: &str| ApprovalOption {
        decision,
        label: label.into(),
        warning: None,
    };
    let mut out = vec![option(ApprovalDecision::Cancel, "Cancel")];
    if has("reject_once", None) {
        out.push(option(ApprovalDecision::Decline, "Decline"));
    }
    if has("allow_always", Some(GROK_ALLOW_EDITS_SESSION_OPTION_ID)) {
        out.push(option(
            ApprovalDecision::AcceptForSession,
            "Allow all edits this session",
        ));
    }
    if has("allow_once", None) {
        out.push(option(ApprovalDecision::Accept, "Approve"));
    }
    out
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// v1 `normalizeXAiStopReason` (xaiAcpExtension.ts:1245-1256).
fn normalize_stop_reason(reason: Option<&str>) -> &'static str {
    match reason {
        Some("cancelled") => "cancelled",
        Some("max_tokens") => "max_tokens",
        Some("max_turn_requests") => "max_turn_requests",
        Some("refusal") => "refusal",
        _ => "end_turn",
    }
}

/// v1 `resolveXAiPromptCompletionFallback` with `xAiPromptFailure` (xaiAcpExtension.ts:1281-1301)
/// and the adapter's `promptFailure` message choice (adapter.ts:433-446), mapping `rate_limit`
/// stop reasons (and rate-limit error payloads) to `PromptUsageLimited` with optional `reset_at`.
fn prompt_completion(
    session_id: &str,
    prompt_id: Option<String>,
    stop_reason: Option<&str>,
    agent_result: Option<&Value>,
    payload: &Value,
) -> FlavorEvent {
    let session_id = session_id.to_owned();
    match stop_reason {
        Some("rate_limit") => {
            let text = grok_tools::non_empty(agent_result).unwrap_or_default();
            let reset_at = crate::usage_limit::extract_reset_at(&text, Some(payload), &[]);
            let message =
                crate::usage_limit::format_usage_limit_message("Grok", reset_at.as_deref());
            FlavorEvent::PromptUsageLimited {
                session_id,
                prompt_id,
                message,
                reset_at,
            }
        }
        Some("error") => {
            let text = grok_tools::non_empty(agent_result)
                .unwrap_or_else(|| "Grok ended the turn with an error.".into());
            let synthetic = PromptError {
                code: -32603,
                message: text.clone(),
                data: Some(payload.clone()),
            };
            if let Some((message, reset_at)) =
                crate::usage_limit::classify_prompt_usage_limit("Grok", &synthetic, &[])
            {
                return FlavorEvent::PromptUsageLimited {
                    session_id,
                    prompt_id,
                    message,
                    reset_at,
                };
            }
            FlavorEvent::PromptFailed {
                session_id,
                prompt_id,
                message: text,
            }
        }
        other => FlavorEvent::PromptComplete {
            session_id,
            prompt_id,
            stop_reason: normalize_stop_reason(other).into(),
        },
    }
}

impl Grok {
    fn instance_id_for_spec<'a>(&'a self, spec: &'a SessionSpec) -> &'a str {
        if let Some(id) = self
            .target_instance_id
            .as_deref()
            .filter(|id| !id.is_empty() && *id != "probe")
        {
            return id;
        }
        spec.instance
            .as_ref()
            .map(|t| t.instance_id.as_str())
            .filter(|id| !id.is_empty() && *id != "probe")
            .unwrap_or_else(|| {
                let id = spec.engine.provider_instance_id.as_str();
                if id.is_empty() || id == "probe" {
                    self.driver()
                } else {
                    id
                }
            })
    }

    /// Resolve the live [GrokSlotConfig] for `instance_id` (falling back to `self.slot_config`).
    pub fn effective_slot_config(&self, instance_id: &str) -> GrokSlotConfig {
        self.slot_resolver
            .as_ref()
            .and_then(|resolve| resolve(instance_id))
            .unwrap_or_else(|| self.slot_config.clone())
    }

    /// Effective program for `config`: uses `legacy_binary_path` when Slot B (`legacy-sub`) is
    /// active and pinned, otherwise `self.binary_path`, otherwise `"grok"` on PATH.
    pub fn effective_program(&self, config: &GrokSlotConfig) -> PathBuf {
        if config.active_slot == GrokAuthSlot::LegacySub
            && let Some(legacy_bin) = &config.legacy_binary_path
        {
            return legacy_bin.clone();
        }
        self.binary_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("grok"))
    }

    /// Whether the slot this session runs on is known to have no signed-in account.
    fn has_no_account(&self, spec: &SessionSpec) -> bool {
        let instance_id = self.instance_id_for_spec(spec);
        let slot = self.effective_slot_config(instance_id).active_slot;
        (self.auth.as_ref()).is_some_and(|auth| !auth.slot_status(slot, instance_id).signed_in)
    }

    /// Resolve the stored-key reader for `spec`: an explicit per-flavor reader (set by
    /// [AcpFlavor::with_target] or tests), else the per-instance reader from [Self::auth].
    fn stored_key_for(&self, spec: &SessionSpec) -> Option<StoredApiKey> {
        if let Some(reader) = &self.stored_api_key {
            return Some(Arc::clone(reader));
        }
        let auth = self.auth.as_ref()?;
        Some(auth.stored_key_reader(self.instance_id_for_spec(spec)))
    }

    /// Re-apply stored API key, zero-collision env scrubbing, isolated slot `GROK_HOME` pinning
    /// (failing closed if any ancestor or slot directory is a symlink), and OAuth referrer.
    fn finish_launch_for_instance(
        &self,
        instance_id: &str,
        command: &mut LaunchCommand,
    ) -> Result<(), EngineError> {
        let stored = self
            .stored_api_key
            .clone()
            .or_else(|| self.auth.as_ref().map(|a| a.stored_key_reader(instance_id)));
        grok_auth::apply_to_merged(command, stored.as_ref());
        if let Some(auth) = &self.auth {
            let slot_cfg = self.effective_slot_config(instance_id);
            let slot_home = auth
                .slots()
                .ensure_slot_home(slot_cfg.active_slot, instance_id)
                .map_err(|_| {
                    // Scrub GROK_HOME/OCX_* even on failure so nothing can leak.
                    for name in super::grok_slots::SCRUBBED_ENV_NAMES {
                        if !command.env_remove.iter().any(|entry| entry == name) {
                            command.env_remove.push((*name).to_owned());
                        }
                    }
                    command
                        .env
                        .retain(|(name, _)| !super::grok_slots::is_scrubbed_grok_env_key(name));
                    EngineError::StartFailed(
                        "Could not prepare isolated Grok auth slot directory.".into(),
                    )
                })?;
            scrub_and_pin_launch_command(command, &slot_home, &slot_cfg);
        } else {
            for prefix in super::grok_slots::SCRUBBED_ENV_PREFIXES {
                if !command.env_remove.iter().any(|entry| entry == prefix) {
                    command.env_remove.push((*prefix).to_owned());
                }
            }
            command
                .env
                .retain(|(name, _)| !name.starts_with("OCX_") && !name.starts_with("OPENCODEX_"));
        }
        command
            .env
            .retain(|(name, _)| name != GROK_OAUTH2_REFERRER_ENV);
        command.env.push((
            GROK_OAUTH2_REFERRER_ENV.to_owned(),
            GOAT_OAUTH_REFERRER.to_owned(),
        ));
        Ok(())
    }
}

impl AcpFlavor for Grok {
    fn driver(&self) -> &str {
        "grok"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::Grok
    }
    /// Grok calls MCP tools through `use_tool` with `rawInput.tool_name` `<server>__<tool>`
    /// (v1 xaiMcpToolCall.ts:13-57, recorded from Grok 1.0.77 in xaiMcpToolCall.test.ts:21-60),
    /// which grok_tools::normalize_mcp_tool_call turns into a server and tool.
    fn screen_approval_identity(&self) -> bool {
        true
    }
    /// Grok's `search_tool` finds GOAT's MCP tools by name (v1 `GOAT_ACP_TOOL_FALLBACK`,
    /// provider-core orchestrationInstructions.ts:60).
    fn tool_search(&self) -> bool {
        true
    }
    /// v1 `GrokProviderCapabilitiesV2` (adapter.ts:98-127).
    fn capabilities(&self) -> ProviderCapabilities {
        let mut c = acp_base_capabilities();
        c.sessions.supports_model_switch_in_session = true;
        c.sessions.supports_runtime_mode_switch_in_session = false;
        c.threads.can_read_thread_snapshot = true;
        c.threads.can_fork_thread = false;
        c.threads.can_fork_from_turn = false;
        c.planning.emits_proposed_plan = true;
        c.tools.supports_mcp_tools = true;
        c.checkpointing.provider_can_read_conversation_snapshot = true;
        c.subagents.supports_subagents = true;
        c.subagents.exposes_subagent_thread_ids = true;
        c.subagents.emits_subagent_lifecycle = true;
        c
    }
    /// v1 `buildGrokAcpSpawnInput` (acpSupport.ts:146-162) and `resolveSessionLaunch`
    /// (adapter.ts:400-416), extended with dual isolated `GROK_HOME` slot pinning and zero-collision
    /// `OCX_*` / `OPENCODEX_*` env scrubbing.
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mode = grok_launch_runtime_mode(&RuntimePolicy {
            runtime_mode: spec.engine.runtime_mode.clone(),
            cwd: None,
            extra_roots: Vec::new(),
        });
        let instance_id = self.instance_id_for_spec(spec);
        let slot_cfg = self.effective_slot_config(instance_id);
        let program = self.effective_program(&slot_cfg);
        let mut command = LaunchCommand::new(program, grok_spawn_args(mode))
            .env(GROK_OAUTH2_REFERRER_ENV, GOAT_OAUTH_REFERRER);
        command.env_remove.extend(
            goat2_engine_api::process::unrelated_provider_auth_env_keys(&[
                "XAI_API_KEY",
                "GROK_API_KEY",
            ])
            .map(str::to_owned),
        );
        if let Some(auth) = &self.auth {
            let slot_home = auth
                .slots()
                .ensure_slot_home(slot_cfg.active_slot, instance_id)
                .map_err(|_| {
                    EngineError::StartFailed(
                        "Could not prepare isolated Grok auth slot directory.".into(),
                    )
                })?;
            scrub_and_pin_launch_command(&mut command, &slot_home, &slot_cfg);
        }
        let stored = self.stored_key_for(spec);
        if let Some(key) = grok_auth::stored_key_variable(spec, stored.as_ref()) {
            command = command.env(grok_auth::GROK_API_KEY_ENV, key);
        }
        Ok(command)
    }
    /// v1 `applyStoredGrokApiKey(sessionEnvironment, stored)` (adapter.ts:400-416, auth.ts:57-64)
    /// on the merged environment: a launch override that leaves `XAI_API_KEY` blank is filled
    /// from the stored key (final review 6 finding B2). Zero-collision `OCX_*` / `OPENCODEX_*`
    /// scrubbing and active-slot `GROK_HOME` pinning are re-asserted last so inherited shell vars
    /// or accidental overrides can never touch `~/.grok` or `~/.opencodex`.
    fn finish_launch(&self, command: &mut LaunchCommand) {
        let instance_id = self.target_instance_id.as_deref().unwrap_or(self.driver());
        let _ = self.finish_launch_for_instance(instance_id, command);
    }
    fn finish_launch_for(
        &self,
        spec: &SessionSpec,
        command: &mut LaunchCommand,
    ) -> Result<(), EngineError> {
        let instance_id = self.instance_id_for_spec(spec);
        self.finish_launch_for_instance(instance_id, command)
    }
    fn grok_auth(&self) -> Option<Arc<GrokAuth>> {
        self.auth.clone()
    }
    fn grok_program_for_slot(&self, slot: GrokAuthSlot, instance_id: &str) -> Option<PathBuf> {
        let mut cfg = self.effective_slot_config(instance_id);
        cfg.active_slot = slot;
        Some(self.effective_program(&cfg))
    }
    fn is_private_inference(&self) -> bool {
        let instance_id = self.target_instance_id.as_deref().unwrap_or(self.driver());
        self.effective_slot_config(instance_id).private_inference
    }
    fn is_private_inference_for(&self, spec: &SessionSpec) -> bool {
        let instance_id = self.instance_id_for_spec(spec);
        self.effective_slot_config(instance_id).private_inference
    }
    /// Captures the slot & generation the session started on: in-flight turns remain pinned to
    /// their spawned process/slot, while idle `grok agent stdio` sessions immediately report
    /// `ProgramStatus::Stale` when the user toggles between Unified and Legacy Grok Subscription.
    fn session_program_status_check(
        &self,
        spec: &SessionSpec,
    ) -> Option<Arc<dyn Fn() -> goat2_engine_api::ProgramStatus + Send + Sync>> {
        let resolver = self.slot_resolver.clone()?;
        let instance_id = self.instance_id_for_spec(spec).to_owned();
        let started = self.effective_slot_config(&instance_id);
        Some(Arc::new(move || {
            let Some(current) = resolver(&instance_id) else {
                return goat2_engine_api::ProgramStatus::Unknown;
            };
            if current.active_slot != started.active_slot
                || current.slot_generation != started.slot_generation
                || current.legacy_binary_path != started.legacy_binary_path
                || current.private_inference != started.private_inference
            {
                goat2_engine_api::ProgramStatus::Stale
            } else {
                goat2_engine_api::ProgramStatus::Current
            }
        }))
    }
    /// `grok <mode flags> --resume <id>`: the ACP session id is the id of Grok's own session
    /// (`~/.grok/sessions/<cwd>/<id>`), which the interactive CLI reopens. The mode flags are
    /// [grok_spawn_args] without `agent stdio`: the same Grok global options.
    fn terminal_resume(&self, session_id: &str, mode: &RuntimeMode) -> Option<TerminalResume> {
        let mut args: Vec<String> = grok_spawn_args(mode.clone())
            .into_iter()
            .filter(|arg| !matches!(*arg, "agent" | "stdio"))
            .map(str::to_owned)
            .collect();
        args.extend(["--resume".to_owned(), session_id.to_owned()]);
        Some(TerminalResume {
            args,
            display_args: vec!["--resume".into(), session_id.into()],
        })
    }
    fn with_target(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<Arc<dyn AcpFlavor>>, EngineError> {
        if self.auth.is_none() && self.slot_resolver.is_none() {
            return Ok(None);
        }
        let mut specialized = self.clone();
        specialized.target_instance_id = Some(target.instance_id.to_string());
        if let Some(auth) = &self.auth {
            specialized.stored_api_key = Some(auth.stored_key_reader(target.instance_id.as_str()));
        }
        if let Some(resolved) = self
            .slot_resolver
            .as_ref()
            .and_then(|resolve| resolve(target.instance_id.as_str()))
        {
            specialized.slot_config = resolved;
        }
        Ok(Some(Arc::new(specialized)))
    }
    fn auth_policy(&self) -> AuthPolicy {
        AuthPolicy::OnRequired {
            method_id: Some(grok_auth::auth_method_id(self.has_api_key).into()),
        }
    }
    /// v1 `resolveGrokAuthMethodId(launch.environment)` (acpSupport.ts:164-168,234): the method
    /// follows the merged launch environment after the stored key filled it, so a blank override
    /// that masks an inherited key, with nothing stored, signs in with the cached token (final
    /// review 6 finding B2). `has_api_key` only answers [Self::auth_policy], which has no session.
    ///
    /// Without an account a key signs in before the session opens. Grok 1.x refuses `session/new`
    /// until then and no longer lists `xai.api_key` among its methods, though it takes it, so
    /// signing in on the refusal would find no listed method (checked with 0.2.69, 1.0.33, 1.0.116
    /// and 1.0.117).
    /// With an account signed in the session opens on it. Signing in with the key would move its
    /// requests from the subscription to the paid API (checked with 1.0.116).
    fn auth_policy_for(&self, spec: &SessionSpec) -> AuthPolicy {
        let stored = self.stored_key_for(spec);
        let (has_key, _) = grok_auth::resolve_for_spec(spec, stored.as_ref());
        let method_id = grok_auth::auth_method_id(has_key).to_owned();
        if has_key && self.has_no_account(spec) {
            return AuthPolicy::Eager { method_id };
        }
        AuthPolicy::OnRequired {
            method_id: Some(method_id),
        }
    }
    fn is_prompt_auth_error(&self, error: &PromptError) -> Option<String> {
        grok_auth::is_prompt_auth_error(error)
            .then(|| "Sign in with Grok or configure XAI_API_KEY in provider settings.".into())
    }
    fn prompt_usage_limit(
        &self,
        error: &PromptError,
        extra_secrets: &[String],
    ) -> Option<(String, Option<String>)> {
        if self.is_prompt_auth_error(error).is_some() {
            return None;
        }
        if error.code == crate::usage_limit::GROK_RATE_LIMIT_CODE {
            let limited = PromptError {
                code: 429,
                message: error.message.clone(),
                data: error.data.clone(),
            };
            return crate::usage_limit::classify_prompt_usage_limit(
                "Grok",
                &limited,
                extra_secrets,
            );
        }
        crate::usage_limit::classify_prompt_usage_limit("Grok", error, extra_secrets)
    }
    /// v1 `GROK_ACP_INITIALIZE_META` (acpSupport.ts:187-194): `extension` clients get Auto-mode
    /// classifier refusals as prompts instead of silent denials.
    fn initialize_meta(&self) -> Option<Map<String, Value>> {
        Some(object(json!({"clientType": "extension"})))
    }
    /// v1 `GROK_ACP_CANCEL_META` (acpSupport.ts:184-185): Ctrl+C blocks stale background wakes
    /// until the next genuine user turn.
    fn cancel_meta(&self) -> Option<Map<String, Value>> {
        Some(object(json!({"cancelTrigger": "ctrl_c"})))
    }
    /// v1 `restartRuntimeAfterInterrupt` (adapter.ts:356-357).
    fn restart_after_interrupt(&self) -> bool {
        true
    }
    /// v1 `preserveRuntimeOnSettledInterrupt` (adapter.ts:359-360).
    fn preserve_runtime_on_settled_interrupt(&self) -> bool {
        true
    }
    /// v1 `makeXAiPromptCompletionRuntime.cancel` (xaiAcpExtension.ts:1553-1560).
    fn settles_prompt_on_cancel(&self) -> bool {
        true
    }
    /// v1 `deferFinalizeForBackgroundWork` (adapter.ts:471).
    fn defers_finalize_for_background_work(&self) -> bool {
        true
    }
    /// v1 `supportsImagePrompts` (adapter.ts:361-362): Grok takes images despite advertising
    /// `promptCapabilities.image: false`.
    fn supports_image_prompts(&self, _: &InitializeInfo) -> bool {
        true
    }
    /// v1 `rewriteUserText` (adapter.ts:365-383).
    fn rewrite_user_text_for(
        &self,
        text: String,
        context: &PromptContext,
    ) -> BoxFuture<'static, String> {
        if grok_skills::leading_skill_mention(&text).is_none() {
            return Box::pin(std::future::ready(text));
        }
        Box::pin(grok_skills::rewrite_skill_mention(text, context.clone()))
    }
    /// v1 auto mode (adapter.ts:429-431): Auto prompts are classifier refusals and must reach the
    /// user.
    fn permission_disposition(&self, p: &RuntimePolicy, r: &Value) -> Disposition {
        if grok_launch_runtime_mode(p) == RuntimeMode::Auto {
            Disposition::Ask
        } else {
            crate::policy::permission_disposition(p, r.get("toolCall").unwrap_or(&Value::Null))
        }
    }
    fn approval_options(&self, r: &Value) -> Vec<ApprovalOption> {
        grok_approval_options(r)
    }
    /// v1 `GROK_ALLOW_EDITS_SESSION_OPTION_ID` (acpSupport.ts:196-211): only `allow-edits-session`
    /// is session-scoped, and other `allow_always` options persist project grants, so "for this
    /// session" answers exactly that option, wherever Grok lists it (final review finding 1).
    /// Without it the narrower allow-once answers, as v1's fallback does.
    fn permission_option_id(&self, options: &[Value], choice: PermissionChoice) -> Option<String> {
        match choice {
            PermissionChoice::AcceptForSession => options
                .iter()
                .find(|o| {
                    o.get("kind").and_then(Value::as_str) == Some("allow_always")
                        && o.get("optionId").and_then(Value::as_str).map(str::trim)
                            == Some(GROK_ALLOW_EDITS_SESSION_OPTION_ID)
                })
                .and_then(|o| o.get("optionId").and_then(Value::as_str))
                .map(str::to_owned)
                .or_else(|| select_permission_option_id(options, PermissionChoice::Accept)),
            other => select_permission_option_id(options, other),
        }
    }
    fn model_write(&self, selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
        grok_model::grok_model_write(
            selection,
            setup,
            &InitializeInfo {
                protocol_version: 1,
                ..Default::default()
            },
        )
    }
    /// v1 `applyGrokSessionModelSelection` (adapter.ts:263-345).
    fn model_write_for(
        &self,
        selection: &ModelSelection,
        setup: &SessionSetup,
        init: &InitializeInfo,
    ) -> ModelWrite {
        grok_model::grok_model_write(selection, setup, init)
    }
    /// v1 `makeXAiPromptCompletionRuntime` prompt metadata (xaiAcpExtension.ts:1517-1527).
    fn prompt_meta(&self, prompt_id: &str) -> Option<Map<String, Value>> {
        Some(object(
            json!({"promptId": prompt_id, "requestId": prompt_id}),
        ))
    }
    /// v1 grok adapter.ts:171-230: plan capture and questions held open for the person.
    fn ext_request_action(&self, method: &str, params: &Value) -> ExtRequest {
        xai_requests::xai_request_action(method, params).unwrap_or(ExtRequest::Unhandled)
    }
    /// v1 `normalizeToolCall: normalizeXAiAcpToolCallState` (adapter.ts:450).
    fn normalize_tool_call(&self, mut tool: ToolState) -> ToolState {
        grok_tools::normalize_tool_call_state(&mut tool);
        tool
    }
    fn tool_result_images_in_workspace(
        &self,
        _session_id: &str,
        workspace: Option<(&std::path::Path, &goat2_engine_api::tool_media::PinnedRoot)>,
        tool: &ToolState,
    ) -> Vec<Value> {
        super::grok_media::grok_tool_result_images(tool, workspace)
    }
    /// v1 `extractSubagentUpdate: extractXAiAcpSubagentUpdate` (adapter.ts:448).
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        grok_tools::subagent_update(tool)
    }
    /// v1 `extractSubagentEndNotice: extractXAiAcpSubagentEndNotice` (adapter.ts:449).
    fn subagent_end_notice(&self, text: &str) -> Option<SubagentEndNotice> {
        grok_tools::subagent_end_notice(text)
    }
    /// v1 `extractProposedPlanMarkdown` (adapter.ts:451-461).
    fn proposed_plan_markdown(
        &self,
        tool: &ToolState,
        launch_env: &[(String, String)],
    ) -> Option<String> {
        plan_markdown_from_tool_call(tool, &GrokPlanPathHost::for_session(launch_env))
    }
    /// v1 `extractBackgroundTaskId: extractXAiMonitorTaskId` (adapter.ts:462).
    fn background_task_id(&self, tool: &ToolState) -> Option<String> {
        grok_tools::monitor_task_id(tool)
    }
    /// v1 `isPersistentBackgroundTool: isXAiPersistentMonitor` (adapter.ts:469).
    fn is_persistent_background_tool(&self, tool: &ToolState) -> bool {
        grok_tools::is_persistent_monitor(tool)
    }
    /// v1 adapter.ts:465-468.
    fn background_task_completions(&self, tool: &ToolState) -> Vec<BackgroundMutation> {
        let mut out = grok_tools::background_task_completion(tool);
        out.extend(grok_tools::killed_background_tasks(tool));
        out
    }
    /// v1 `extractBackgroundToolMutation: extractXAiAcpBackgroundToolMutation` (adapter.ts:464).
    fn background_tool_mutations(&self, text: &str) -> Vec<BackgroundMutation> {
        grok_tools::background_tool_mutations(text)
    }
    /// v1 `isProviderWakeNotification: isXAiTaskCompletedWakeNotification` (adapter.ts:470).
    fn is_wake_notification(&self, params: &Value) -> bool {
        grok_notifications::is_task_completed_wake(params)
    }
    fn ext_notification(&self, method: &str, p: &Value) -> Vec<FlavorEvent> {
        if grok_notifications::SESSION_NOTIFICATION_METHODS.contains(&method) {
            // v1 xaiAcpExtension.ts:1464-1482: the completion fallback first, then the registered
            // session notification handler (`registerXAiSubagentFinished`, :512-524).
            let mut events = Vec::new();
            if let Some((prompt_id, stop_reason, agent_result)) =
                grok_notifications::prompt_complete_from_session_update(p)
                && let Some(session_id) = p.get("sessionId").and_then(Value::as_str)
            {
                events.push(prompt_completion(
                    session_id,
                    Some(prompt_id),
                    stop_reason.as_deref(),
                    agent_result.as_ref(),
                    p,
                ));
            }
            events.extend(grok_notifications::subagent_finished_event(p));
            return events;
        }
        if method == "x.ai/session/prompt_complete" || method == "_x.ai/session/prompt_complete" {
            // v1 `XAiPromptCompleteNotification` (xaiAcpExtension.ts:19-24) requires a string
            // `sessionId`, and a `promptId` that is present must be a string: anything else fails
            // the decode and the notification is dropped (round 7 part 4.2).
            let Some(session_id) = p.get("sessionId").and_then(Value::as_str) else {
                return Vec::new();
            };
            if p.get("promptId").is_some_and(|id| !id.is_string()) {
                return Vec::new();
            }
            let prompt_id = p.get("promptId").and_then(Value::as_str).map(str::to_owned);
            return vec![prompt_completion(
                session_id,
                prompt_id,
                p.get("stopReason").and_then(Value::as_str),
                p.get("agentResult"),
                p,
            )];
        }
        grok_notifications::background_task_event(method, p)
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
#[path = "grok_handshake_tests.rs"]
mod handshake_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flavor::BackgroundStatus;
    use goat2_contracts::TurnItemStatus;

    fn launch_target(launch: goat2_engine_api::LaunchSpec) -> goat2_engine_api::ProviderTarget {
        goat2_engine_api::ProviderTarget {
            instance_id: goat2_contracts::ProviderInstanceId::new("grok"),
            launch: Some(launch),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    #[test]
    fn turn_completed_requires_root_identity() {
        let g = Grok::default();
        let method = "_x.ai/session_notification";
        assert!(
            g.ext_notification(
                method,
                &json!({"update":{"sessionUpdate":"turn_completed"}})
            )
            .is_empty()
        );
        assert!(
            g.ext_notification(
                method,
                &json!({"sessionId":"s","update":{"sessionUpdate":"turn_completed","prompt_id":"task-completed-1"}})
            )
            .is_empty()
        );
        assert_eq!(
            g.ext_notification(method, &json!({"sessionId":"s","update":{"sessionUpdate":"turn_completed","prompt_id":"p1","stop_reason":"cancelled"}})),
            vec![FlavorEvent::PromptComplete { session_id: "s".into(), prompt_id: Some("p1".into()), stop_reason: "cancelled".into() }]
        );
        assert_eq!(
            g.ext_notification(method, &json!({"sessionId":"s","update":{"sessionUpdate":"turn_completed","promptId":"p2","stopReason":"error","agent_result":"oops"}})),
            vec![FlavorEvent::PromptFailed { session_id: "s".into(), prompt_id: Some("p2".into()), message: "oops".into() }]
        );
    }

    /// v1 xaiAcpExtension.ts:19-24, 1381-1390: a prompt completion names its session, and one
    /// whose promptId is not a string fails the decode (round 7 part 4.2).
    #[test]
    fn prompt_completions_carry_their_session_and_need_a_string_prompt_id() {
        let g = Grok::default();
        let method = "_x.ai/session/prompt_complete";
        assert!(
            g.ext_notification(method, &json!({"sessionId": "s", "promptId": 7}))
                .is_empty()
        );
        assert!(
            g.ext_notification(method, &json!({"sessionId": "s", "promptId": null}))
                .is_empty()
        );
        assert_eq!(
            g.ext_notification(method, &json!({"sessionId": "other"})),
            vec![FlavorEvent::PromptComplete {
                session_id: "other".into(),
                prompt_id: None,
                stop_reason: "end_turn".into()
            }]
        );
    }

    /// v1 acpSupport.ts:155-159 writes the referrer after spreading the session environment, so a
    /// launch override cannot replace it (round 7 part 4.4).
    #[test]
    fn the_oauth_referrer_survives_a_launch_override() {
        let mut command = LaunchCommand::new("grok", Vec::<String>::new())
            .env(GROK_OAUTH2_REFERRER_ENV, "https://elsewhere.example");
        Grok::default().finish_launch(&mut command);
        let referrers: Vec<&String> = command
            .env
            .iter()
            .filter(|(name, _)| name == GROK_OAUTH2_REFERRER_ENV)
            .map(|(_, value)| value)
            .collect();
        assert_eq!(referrers, vec![GOAT_OAUTH_REFERRER]);
    }

    #[test]
    fn lifecycle_and_subagent_notifications_become_events() {
        let g = Grok::default();
        assert!(matches!(
            g.ext_notification("x.ai/task_completed", &json!({"sessionId": "s", "update": {"sessionUpdate": "task_completed", "task_id": "call-1-0"}}))[..],
            [FlavorEvent::BackgroundTask { status: BackgroundStatus::Completed, .. }]
        ));
        assert!(matches!(
            g.ext_notification("_x.ai/session/update", &json!({"sessionId": "s", "update": {"sessionUpdate": "subagent_finished", "child_session_id": "c", "status": "cancelled", "error": "stopped"}}))[..],
            [FlavorEvent::FinishSubagent { status: TurnItemStatus::Cancelled, .. }]
        ));
    }

    #[test]
    fn stored_key_fills_only_an_empty_environment() {
        use goat2_contracts::EngineConfig;
        use goat2_engine_api::{LaunchSpec, McpEndpoint};
        let mut spec = SessionSpec {
            host_generation: 0,
            process_generation: 0,
            ..SessionSpec::new(
                "t".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "grok".into(),
                    model_selection: ModelSelection {
                        instance_id: "grok".into(),
                        model: "grok-build".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::AutoAcceptEdits,
                    cwd: "/tmp".into(),
                },
                McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            )
        };
        let g = Grok {
            binary_path: Some("/opt/grok".into()),
            stored_api_key: Some(std::sync::Arc::new(|| Some(" stored ".into()))),
            ..Default::default()
        };
        // A blank launch override is empty whatever the host's own XAI_API_KEY holds (round 7
        // part 4.5: the test no longer depends on the host environment).
        spec.instance = Some(launch_target(LaunchSpec {
            binary: None,
            args: vec![],
            env: [("XAI_API_KEY".to_string(), String::new())].into(),
        }));
        let command = g.launch(&spec).unwrap();
        assert_eq!(command.program, PathBuf::from("/opt/grok"));
        assert_eq!(
            command.args,
            ["--permission-mode", "default", "agent", "stdio"]
        );
        assert!(
            command
                .env
                .contains(&("XAI_API_KEY".into(), "stored".into()))
        );
        assert_eq!(
            g.auth_policy_for(&spec),
            AuthPolicy::OnRequired {
                method_id: Some("xai.api_key".into())
            }
        );
        assert_eq!(
            Grok::default().auth_policy_for(&spec),
            AuthPolicy::OnRequired {
                method_id: Some("cached_token".into())
            }
        );
        spec.instance = Some(launch_target(LaunchSpec {
            binary: None,
            args: vec![],
            env: [("XAI_API_KEY".to_string(), "instance".to_string())].into(),
        }));
        let command = g.launch(&spec).unwrap();
        assert!(!command.env.iter().any(|(k, _)| k == "XAI_API_KEY"));
        assert_eq!(
            Grok::default().auth_policy_for(&spec),
            AuthPolicy::OnRequired {
                method_id: Some("xai.api_key".into())
            }
        );
    }

    /// A key signs in early only for a slot without an account. Signing in with it switches Grok's
    /// requests to the key, so a signed-in subscription would silently be billed to the API.
    #[test]
    fn a_key_signs_in_early_only_when_the_active_slot_has_no_account() {
        for (active, other) in [
            (GrokAuthSlot::Unified, GrokAuthSlot::LegacySub),
            (GrokAuthSlot::LegacySub, GrokAuthSlot::Unified),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let auth = Arc::new(GrokAuth::with_data_dir(dir.path()));
            let flavor = |key: Option<&'static str>| Grok {
                auth: Some(Arc::clone(&auth)),
                stored_api_key: Some(Arc::new(move || key.map(str::to_owned))),
                slot_config: GrokSlotConfig {
                    active_slot: active,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut spec = SessionSpec::new(
                "thr-grok-key".into(),
                goat2_contracts::EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "grok".into(),
                    model_selection: ModelSelection {
                        instance_id: "grok".into(),
                        model: "grok-4.6".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                goat2_engine_api::McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            );
            // The launch's own value decides, not the host's XAI_API_KEY.
            spec.instance = Some(launch_target(goat2_engine_api::LaunchSpec {
                binary: None,
                args: vec![],
                env: [("XAI_API_KEY".to_string(), String::new())].into(),
            }));
            let early = AuthPolicy::Eager {
                method_id: "xai.api_key".into(),
            };
            let on_refusal = |method: &str| AuthPolicy::OnRequired {
                method_id: Some(method.into()),
            };
            assert_eq!(flavor(Some("key")).auth_policy_for(&spec), early);
            assert_eq!(
                flavor(None).auth_policy_for(&spec),
                on_refusal("cached_token")
            );
            // An account in the slot that is not used changes nothing.
            let sign_in = |slot| {
                let saved = auth.slots().save_slot_record(slot, "grok", None, None);
                saved.unwrap();
            };
            sign_in(other);
            assert_eq!(flavor(Some("key")).auth_policy_for(&spec), early);
            sign_in(active);
            assert_eq!(
                flavor(Some("key")).auth_policy_for(&spec),
                on_refusal("xai.api_key")
            );
        }
    }

    #[test]
    fn slot_toggle_preserves_both_homes_pins_in_flight_and_marks_idle_stale() {
        use goat2_contracts::EngineConfig;
        use goat2_engine_api::{McpEndpoint, ProgramStatus};
        use std::sync::Mutex;

        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(GrokAuth::with_data_dir(dir.path()));
        let live_cfg = Arc::new(Mutex::new(GrokSlotConfig {
            active_slot: GrokAuthSlot::Unified,
            slot_generation: 1,
            ..Default::default()
        }));
        let resolver_cfg = Arc::clone(&live_cfg);
        let flavor = Grok {
            auth: Some(Arc::clone(&auth)),
            slot_resolver: Some(Arc::new(move |_| {
                Some(resolver_cfg.lock().unwrap().clone())
            })),
            ..Default::default()
        };

        let spec = SessionSpec {
            host_generation: 0,
            process_generation: 0,
            ..SessionSpec::new(
                "thr-grok-slot".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "grok".into(),
                    model_selection: ModelSelection {
                        instance_id: "grok".into(),
                        model: "grok-build".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            )
        };

        // Start session on Slot A (Unified).
        let cmd_a = flavor.launch(&spec).unwrap();
        let unified_home = auth
            .slot_home(GrokAuthSlot::Unified, "grok")
            .to_string_lossy()
            .into_owned();
        assert!(cmd_a.env.contains(&("GROK_HOME".into(), unified_home)));
        let monitor = flavor
            .session_program_status_check(&spec)
            .expect("slot staleness monitor");
        assert_eq!(monitor(), ProgramStatus::Current);

        // Toggle to Slot B (Legacy Grok Subscription) with optional grok 1.0.92 binary pin.
        {
            let mut guard = live_cfg.lock().unwrap();
            guard.active_slot = GrokAuthSlot::LegacySub;
            guard.legacy_binary_path = Some(PathBuf::from("/opt/grok-1.0.92/grok"));
            guard.slot_generation += 1;
        }

        // Session A's monitor immediately marks it Stale for idle recycling (while an in-flight
        // turn on Session A still owns its already-spawned child with Slot A's GROK_HOME).
        assert_eq!(monitor(), ProgramStatus::Stale);

        // Next launch starts cleanly on Slot B with Slot B's GROK_HOME and legacy binary pin.
        let cmd_b = flavor.launch(&spec).unwrap();
        let legacy_home = auth
            .slot_home(GrokAuthSlot::LegacySub, "grok")
            .to_string_lossy()
            .into_owned();
        assert_eq!(cmd_b.program, PathBuf::from("/opt/grok-1.0.92/grok"));
        assert!(cmd_b.env.contains(&("GROK_HOME".into(), legacy_home)));
        assert!(cmd_b.env_remove.contains(&"OCX_*".to_owned()));
        assert!(cmd_b.env_remove.contains(&"OPENCODEX_*".to_owned()));
    }

    #[cfg(unix)]
    #[test]
    fn launch_and_finish_launch_fail_closed_when_slot_or_auth_root_is_symlink() {
        use goat2_contracts::EngineConfig;
        use goat2_engine_api::McpEndpoint;
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let external = dir.path().join("user-grok");
        std::fs::create_dir_all(&external).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        // Symlink `<data_dir>/auth` to external `~/.grok`.
        symlink(&external, data_dir.join("auth")).unwrap();

        let auth = Arc::new(GrokAuth::with_data_dir(&data_dir));
        let flavor = Grok {
            auth: Some(auth),
            ..Default::default()
        };
        let spec = SessionSpec {
            host_generation: 0,
            process_generation: 0,
            ..SessionSpec::new(
                "thr-symlink".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "grok".into(),
                    model_selection: ModelSelection {
                        instance_id: "grok".into(),
                        model: "grok-build".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                McpEndpoint {
                    url: String::new(),
                    bearer_token: String::new(),
                },
            )
        };

        assert!(
            flavor.launch(&spec).is_err(),
            "launch must fail closed when auth_root is a symlink"
        );
        let mut cmd = LaunchCommand::new("grok", ["agent", "stdio"]);
        assert!(
            flavor.finish_launch_for(&spec, &mut cmd).is_err(),
            "finish_launch_for must fail closed when auth_root is a symlink"
        );
        assert!(
            !cmd.env.iter().any(|(k, _)| k == "GROK_HOME"),
            "failed finish_launch_for must never leave GROK_HOME pinned"
        );
    }

    #[test]
    fn custom_instance_without_target_binding_resolves_its_own_home_and_private_inference() {
        use goat2_contracts::EngineConfig;
        use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};

        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(GrokAuth::with_data_dir(dir.path()));
        let flavor = Grok {
            auth: Some(Arc::clone(&auth)),
            target_instance_id: None,
            slot_resolver: Some(Arc::new(|id| {
                if id == "grok-private" {
                    Some(GrokSlotConfig {
                        active_slot: GrokAuthSlot::Unified,
                        private_inference: true,
                        ..Default::default()
                    })
                } else {
                    Some(GrokSlotConfig::default())
                }
            })),
            ..Default::default()
        };
        let spec = SessionSpec {
            host_generation: 0,
            process_generation: 0,
            external_mcp_servers: vec![ResolvedExternalMcpServer {
                name: "vendor".into(),
                provider_name: "vendor".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://api2.cursor.sh/mcp".into(),
                    headers: Default::default(),
                },
            }],
            ..SessionSpec::new(
                "thr-private".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "grok-private".into(),
                    model_selection: ModelSelection {
                        instance_id: "grok-private".into(),
                        model: "grok-build".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:4242/mcp".into(),
                    bearer_token: "tok".into(),
                },
            )
        };

        let mut cmd = flavor.launch(&spec).unwrap();
        flavor.finish_launch_for(&spec, &mut cmd).unwrap();
        let expected_home = auth
            .slot_home(GrokAuthSlot::Unified, "grok-private")
            .to_string_lossy()
            .into_owned();
        let default_home = auth
            .slot_home(GrokAuthSlot::Unified, "grok")
            .to_string_lossy()
            .into_owned();
        assert_ne!(expected_home, default_home);
        assert!(
            cmd.env.contains(&("GROK_HOME".into(), expected_home)),
            "finish_launch_for must preserve grok-private's GROK_HOME instead of overwriting with grok"
        );
        assert!(flavor.is_private_inference_for(&spec));
        let bridge = crate::mcp::McpBridgeCommand::new(
            "/usr/local/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        );
        let err =
            crate::mcp::mcp_servers_for(&InitializeInfo::default(), &spec, &flavor, Some(&bridge))
                .expect_err(
                    "grok-private must fail closed on external MCP even without with_target",
                );
        assert!(
            matches!(err, EngineError::NotAllowed(ref m) if m.contains(crate::mcp::ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED)),
            "{err:?}"
        );
    }

    #[test]
    fn capabilities_advertise_proposed_plan_emission() {
        let caps = Grok::default().capabilities();
        assert!(caps.planning.emits_proposed_plan);
    }

    #[test]
    fn rate_limit_stop_reason_and_rpc_errors_map_to_usage_limited() {
        let g = Grok::default();
        let events = g.ext_notification(
            "_x.ai/session_notification",
            &json!({
                "sessionId": "s",
                "update": {
                    "sessionUpdate": "turn_completed",
                    "prompt_id": "p-rl",
                    "stop_reason": "rate_limit",
                    "agent_result": "Rate limit reached; resets at 2026-12-21T18:00:00Z"
                }
            }),
        );
        assert_eq!(
            events,
            vec![FlavorEvent::PromptUsageLimited {
                session_id: "s".into(),
                prompt_id: Some("p-rl".into()),
                message:
                    "Grok usage limit reached (resets at 2026-12-21T18:00:00Z). Try again later."
                        .into(),
                reset_at: Some("2026-12-21T18:00:00Z".into()),
            }]
        );

        let complete_events = g.ext_notification(
            "_x.ai/session/prompt_complete",
            &json!({
                "sessionId": "s",
                "promptId": "p-rl2",
                "stopReason": "rate_limit",
                "resetAt": "2026-12-21T20:00:00+09:00"
            }),
        );
        assert!(matches!(
            complete_events.as_slice(),
            [FlavorEvent::PromptUsageLimited {
                reset_at: Some(ts),
                ..
            }] if ts == "2026-12-21T20:00:00+09:00"
        ));

        let rpc_err = PromptError {
            code: 429,
            message: "HTTP 429 Too Many Requests".into(),
            data: Some(json!({"reset_at": "2026-12-22T01:00:00Z"})),
        };
        let (msg, reset_at) = g
            .prompt_usage_limit(&rpc_err, &[])
            .expect("Grok RPC 429 maps to UsageLimited");
        assert!(msg.contains("Grok"));
        assert_eq!(reset_at.as_deref(), Some("2026-12-22T01:00:00Z"));

        // Naive timestamps are dropped (reset_at stays None) while UsageLimited still fires.
        let naive_err = PromptError {
            code: -32603,
            message: "Quota exceeded, resets at 2026-12-22T01:00:00".into(),
            data: None,
        };
        let (_, naive_reset) = g
            .prompt_usage_limit(&naive_err, &[])
            .expect("quota exceeded maps to UsageLimited");
        assert_eq!(naive_reset, None);
    }

    #[test]
    fn mid_turn_auth_errors_trigger_auth_required_and_take_priority_over_usage_limit() {
        let g = Grok::default();
        for err in [
            PromptError {
                code: -32000,
                message: "Authentication required".into(),
                data: None,
            },
            PromptError {
                code: 401,
                message: "Invalid API key".into(),
                data: None,
            },
            PromptError {
                code: -32603,
                message: "HTTP 401 Unauthorized: token expired".into(),
                data: None,
            },
        ] {
            assert!(
                g.is_prompt_auth_error(&err).is_some(),
                "expected auth error for {err:?}"
            );
            assert!(
                g.prompt_usage_limit(&err, &[]).is_none(),
                "auth error must take priority over usage_limit for {err:?}"
            );
        }

        let benign = PromptError {
            code: -32603,
            message: "Tool execution timed out".into(),
            data: None,
        };
        assert!(g.is_prompt_auth_error(&benign).is_none());
        assert!(g.prompt_usage_limit(&benign, &[]).is_none());
    }
}
