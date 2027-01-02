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

#[path = "grok/session_state.rs"]
mod session_state;
pub use session_state::{
    GrokSessionState, INTERJECT_METHOD, SessionContextLimits, hook_denied_failure,
};
pub(crate) use session_state::{NESTED_SUBAGENT_META_KEY, SPAWNING_SESSION_META_KEY};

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
    /// Which workspaces may offer skills of their own.
    pub workspace_trust: super::skill_access::WorkspaceTrust,
    /// Strictly per-session runtime state (context limits, root session ids, interject support,
    /// and spawning-session-scoped subagent links).
    pub sessions: Arc<GrokSessionState>,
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
/// inherit always-approve. Auto-accept-edits asks like Supervised, and GOAT's own policy answers for edits
/// in the workspace: Grok 1.0.116 has `--permission-mode acceptEdits` but exits when `agent stdio` gets it
/// ("only supported when the session runs on the daemon").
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
        Some(reason) if goat2_engine_api::is_policy_refusal(reason) => "refusal",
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
    if let Some(message) = session_state::hook_denied_failure(payload) {
        return FlavorEvent::PromptFailed {
            session_id,
            prompt_id,
            message,
        };
    }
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
        c.approvals.approvals_can_originate_from_subagents = true;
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
    fn workspace_skills(
        &self,
        target: &goat2_engine_api::ProviderTarget,
        cwd: &std::path::Path,
    ) -> Option<Vec<goat2_contracts::ServerProviderSkill>> {
        self.list_skills(target, cwd)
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
        let trust = self.workspace_trust.clone();
        Box::pin(grok_skills::rewrite_skill_mention(
            text,
            context.clone(),
            trust,
        ))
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
    fn steers_with_interject(&self, session_id: &str, init: &InitializeInfo) -> bool {
        session_state::supports_interject(init)
            && (session_id.is_empty() || !self.sessions.is_interject_unsupported(session_id))
    }
    fn session_update_events(&self, params: &Value) -> Vec<FlavorEvent> {
        grok_notifications::retry_state_event("session/update", params)
            .into_iter()
            .collect()
    }
    fn interject_request(
        &self,
        session_id: &str,
        prompt_id: &str,
        blocks: &[Value],
    ) -> Option<(&'static str, Value)> {
        if self.sessions.is_interject_unsupported(session_id) {
            return None;
        }
        Some((
            INTERJECT_METHOD,
            session_state::build_interject_params(session_id, prompt_id, blocks),
        ))
    }
    fn interject_rejected(&self, response: &Value) -> Option<String> {
        session_state::interject_rejection_reason(response)
    }
    fn interject_unsupported(&self, session_id: &str) {
        self.sessions.mark_interject_unsupported(session_id);
    }
    fn prompt_response_failure(&self, response: &Value) -> Option<String> {
        session_state::hook_denied_failure(response)
    }
    fn session_model_context_limit(&self, session_id: &str, model_id: Option<&str>) -> Option<u64> {
        self.sessions.context_limit(session_id, model_id)
    }
    fn resets_absent_cached_input_tokens(&self) -> bool {
        true
    }
    fn session_started_for_instance_with_init(
        &self,
        _instance_id: &str,
        setup: &SessionSetup,
        _resumed: bool,
        init: &InitializeInfo,
    ) {
        self.sessions.open_session(setup, init);
    }
    fn session_started_with_init(
        &self,
        setup: &SessionSetup,
        _resumed: bool,
        init: &InitializeInfo,
    ) {
        self.sessions.open_session(setup, init);
    }
    fn release_runtime(&self, session_id: &str) {
        self.sessions.release_session(session_id);
    }
    fn session_config_options_updated(&self, session_id: &str, options: &[Value]) {
        self.sessions
            .update_session_config_options(session_id, options);
    }
    fn normalize_update(&self, mut params: Value) -> Value {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(session_id) = session_id else {
            return params;
        };
        let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
            return params;
        };
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        match kind.as_str() {
            "config_option_update" => {
                if let Some(options) = update.get("configOptions").and_then(Value::as_array) {
                    self.sessions
                        .update_session_config_options(&session_id, options);
                }
            }
            "tool_call" | "tool_call_update" => {
                let is_child = self.sessions.is_child_session(&session_id);
                let tool_call_id = update
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                // Only stamp nested child sessions (and skip `_meta`-less follow-up updates once
                // stamped) so `ToolState::merge` never wipes earlier `_meta` keys like `x.ai/tool`.
                // Any explicit `_meta` key (including `_meta: null`) MUST be re-stamped so
                // `ToolState::merge` cannot clear the spawning-session stamp.
                let should_stamp_child = is_child
                    && (kind == "tool_call"
                        || update.contains_key("_meta")
                        || tool_call_id.as_deref().is_none_or(|id| {
                            self.sessions.mark_child_tool_stamped(&session_id, id)
                        }));
                if should_stamp_child {
                    if let Some(id) = tool_call_id.as_deref() {
                        self.sessions.mark_child_tool_stamped(&session_id, id);
                    }
                    let meta = update
                        .entry("_meta")
                        .or_insert_with(|| Value::Object(Map::new()));
                    if !meta.is_object() {
                        *meta = Value::Object(Map::new());
                    }
                    if let Some(meta_obj) = meta.as_object_mut() {
                        meta_obj.insert(SPAWNING_SESSION_META_KEY.into(), json!(session_id));
                        meta_obj.insert(NESTED_SUBAGENT_META_KEY.into(), json!(true));
                    }
                }
                if let Some(call_id) = tool_call_id {
                    let mut preview = ToolState {
                        tool_call_id: call_id.clone(),
                        ..Default::default()
                    };
                    preview.merge(&Value::Object(update.clone()));
                    if preview.title.as_deref().is_none_or(str::is_empty)
                        && self.sessions.has_spawn_call(&session_id, &call_id)
                    {
                        preview.title = Some("Task".into());
                    }
                    if let Some(sub) = grok_tools::subagent_update(&preview) {
                        self.sessions.record_spawn_call(
                            &session_id,
                            &call_id,
                            sub.child_session_id,
                        );
                    }
                }
            }
            _ => {}
        }
        params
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
            events.extend(grok_notifications::retry_state_event(method, p));
            events.extend(grok_notifications::workflow_stop_or_exit_drain_events(
                method, p,
            ));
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
        if let Some(retry) = grok_notifications::retry_state_event(method, p) {
            return vec![retry];
        }
        let lifecycle = grok_notifications::workflow_stop_or_exit_drain_events(method, p);
        if !lifecycle.is_empty() {
            return lifecycle;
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
mod tests;
