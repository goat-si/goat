//! Aside (`aside-acp`) first-class ACP flavor.
//!
//! Connects GOAT 2 to the bundled `aside-acp` bridge binary (located beside `goat2-host`, via
//! `GOAT2_ASIDE_ACP_BIN`, instance `binaryPath`, or `PATH`). `aside-acp` in turn communicates with
//! the user's Aside environment via the official Remote Control API (when `ASIDE_API_TOKEN` is
//! configured) or the official `aside` CLI fallback.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{EngineDriver, ModelSelection, ProviderCapabilities, RuntimeMode};
use goat2_engine_api::{EngineError, ProviderTarget, SessionSpec};
use serde_json::Value;

use super::antigravity::selection_option_writes;
use crate::{
    capabilities::acp_base_capabilities,
    flavor::{
        AcpFlavor, ConfigWrite, LaunchCommand, ModeContext, ModeWrite, ModelWrite, PromptError,
        ResumeMethod, runtime_set_mode,
    },
    policy::{self, Disposition, RuntimePolicy},
    wire::{InitializeInfo, ModeState, SessionSetup, config_option_id},
};

pub const ASIDE_ACP_BIN_ENV: &str = "GOAT2_ASIDE_ACP_BIN";
pub const ASIDE_ACP_BINARY: &str = if cfg!(windows) {
    "aside-acp.exe"
} else {
    "aside-acp"
};
const ASIDE_MODEL_CONFIG_ID: &str = "model";
const ASIDE_MODE_CONFIG_ID: &str = "mode";
const ASIDE_DEFAULT_MODEL_SLUG: &str = "default";

/// Locate `aside-acp`: explicit override -> `$GOAT2_ASIDE_ACP_BIN` -> sibling of `current_exe()`
/// -> bare `"aside-acp"` resolved through `PATH`.
pub fn locate_aside_acp_binary(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit
        .map(|p| p.to_string_lossy())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        return expand_home(&path);
    }
    if let Some(env_path) = std::env::var_os(ASIDE_ACP_BIN_ENV).filter(|p| !p.is_empty()) {
        return PathBuf::from(env_path);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(sibling) = exe.parent().map(|dir| dir.join(ASIDE_ACP_BINARY))
        && sibling.is_file()
    {
        return sibling;
    }
    PathBuf::from(ASIDE_ACP_BINARY)
}

fn expand_home(path: &str) -> PathBuf {
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok());
    match (path, home) {
        ("~", Some(home)) => PathBuf::from(home),
        (p, Some(home)) if p.starts_with("~/") || p.starts_with("~\\") => {
            PathBuf::from(format!("{home}{}", &p[1..]))
        }
        (p, _) => PathBuf::from(p),
    }
}

pub fn aside_session_mode_for_policy(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::FullAccess => "full-access",
        _ => "guard",
    }
}

#[derive(Clone, Default)]
pub struct Aside {
    pub binary_path: Option<PathBuf>,
    pub api_token: Option<String>,
    pub api_url: Option<String>,
    pub account: Option<String>,
    pub profile: Option<String>,
    pub host: Option<String>,
}

impl fmt::Debug for Aside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Aside")
            .field("binary_path", &self.binary_path)
            .field("api_token_set", &self.api_token.is_some())
            .field("api_url", &self.api_url)
            .field("account", &self.account)
            .field("profile", &self.profile)
            .field("host", &self.host)
            .finish()
    }
}

impl AcpFlavor for Aside {
    fn driver(&self) -> &str {
        "aside"
    }

    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::Aside
    }

    fn resume_method(&self) -> Option<ResumeMethod> {
        Some(ResumeMethod::Resume)
    }

    /// An `aside-acp` that takes a prompt into the running turn says so. An older one refuses it.
    fn steers_with_prompt(&self, init: &InitializeInfo) -> bool {
        init.capabilities_meta
            .as_ref()
            .and_then(|meta| meta.get("steerWithPrompt"))
            .and_then(Value::as_bool)
            == Some(true)
    }

    fn screen_approval_identity(&self) -> bool {
        true
    }

    fn is_prompt_auth_error(&self, error: &PromptError) -> Option<String> {
        crate::usage_limit::classify_aside_prompt_auth_error(error)
    }

    fn prompt_usage_limit(
        &self,
        error: &PromptError,
        extra_secrets: &[String],
    ) -> Option<(String, Option<String>)> {
        crate::usage_limit::classify_aside_prompt_usage_limit(error, extra_secrets)
    }

    fn reads_account_failures(&self) -> bool {
        true
    }

    /// `aside-acp` executes `/proactive` in `session/prompt` text blocks to toggle Ultrabrowse
    /// mode. Defuse matching slash commands outside `EngineInput::verified_authored_range()` so
    /// untrusted host-composed wrappers cannot trigger `/proactive` while preserving user-authored
    /// commands verbatim.
    fn defuses_untrusted_slash_commands(&self) -> bool {
        true
    }

    fn untrusted_slash_command_fallbacks(&self) -> &'static [&'static str] {
        &["proactive"]
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut c = acp_base_capabilities();
        c.sessions.supports_model_switch_in_session = true;
        c.sessions.supports_runtime_mode_switch_in_session = true;
        c.turns.supports_native_resume = Some(true);
        c
    }

    fn with_target(
        &self,
        target: &ProviderTarget,
    ) -> Result<Option<Arc<dyn AcpFlavor>>, EngineError> {
        let mut next = self.clone();
        let mut changed = false;
        if let Some(token) = target
            .server_password
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            next.api_token = Some(token.to_owned());
            changed = true;
        }
        if let Some(url) = target
            .server_url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            next.api_url = Some(url.to_owned());
            changed = true;
        }
        if let Some(launch) = &target.launch {
            if let Some(binary) = &launch.binary {
                next.binary_path = Some(binary.clone());
                changed = true;
            }
            for (env_key, dest) in [
                ("ASIDE_ACCOUNT", &mut next.account),
                ("ASIDE_PROFILE", &mut next.profile),
                ("ASIDE_HOST", &mut next.host),
            ] {
                if let Some(val) = launch
                    .env
                    .get(env_key)
                    .map(|v| v.trim())
                    .filter(|v| !v.is_empty())
                {
                    *dest = Some(val.to_owned());
                    changed = true;
                }
            }
        }
        Ok(changed.then(|| Arc::new(next) as Arc<dyn AcpFlavor>))
    }

    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let mut cmd = LaunchCommand::new(
            locate_aside_acp_binary(self.binary_path.as_deref()),
            Vec::<String>::new(),
        );
        if let Some(token) = self
            .api_token
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            cmd = cmd.env("ASIDE_API_TOKEN", token);
        }
        if let Some(url) = self
            .api_url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            cmd = cmd.env("ASIDE_API_URL", url);
        }
        if let Some(account) = self
            .account
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            cmd = cmd.env("ASIDE_ACCOUNT", account);
        }
        if let Some(profile) = self
            .profile
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            cmd = cmd.env("ASIDE_PROFILE", profile);
        }
        if let Some(host) = self
            .host
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            cmd = cmd.env("ASIDE_HOST", host);
        }
        Ok(cmd)
    }

    fn session_mode_for(&self, mode: RuntimeMode, _modes: Option<&ModeState>) -> Option<String> {
        Some(aside_session_mode_for_policy(mode).to_owned())
    }

    fn mode_write(&self, mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
        let target = aside_session_mode_for_policy(mode);
        runtime_set_mode(target, context)
    }

    fn permission_disposition(&self, p: &RuntimePolicy, r: &Value) -> Disposition {
        let tool_call = r.get("toolCall").unwrap_or(&Value::Null);
        match aside_session_mode_for_policy(p.runtime_mode.clone()) {
            "full-access" => policy::permission_disposition(p, tool_call),
            _ => {
                let mut ask = p.clone();
                ask.runtime_mode = RuntimeMode::ApprovalRequired;
                policy::permission_disposition(&ask, tool_call)
            }
        }
    }

    fn model_write(&self, selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
        let options = &setup.config_options;
        let model_opt = options.iter().find(|o| {
            config_option_id(o) == Some(ASIDE_MODEL_CONFIG_ID)
                && o.get("type").and_then(Value::as_str) == Some("select")
        });
        let current = model_opt
            .and_then(|o| o.get("currentValue"))
            .and_then(Value::as_str);
        let requested = selection.model.trim();
        let mut writes = Vec::new();
        if !requested.is_empty()
            && requested != ASIDE_DEFAULT_MODEL_SLUG
            && Some(requested) != current
        {
            writes.push(ConfigWrite::new(ASIDE_MODEL_CONFIG_ID, requested).allow_unlisted());
        }
        writes.extend(selection_option_writes(
            selection,
            options,
            &[ASIDE_MODEL_CONFIG_ID, ASIDE_MODE_CONFIG_ID],
        ));
        ModelWrite::ConfigOptions(writes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        ProviderInstanceId, ProviderOptionSelection, ProviderOptionSelectionValue,
    };
    use serde_json::json;

    #[test]
    fn aside_debug_never_leaks_api_token() {
        let flavor = Aside {
            api_token: Some("aside_secret_token_123456".into()),
            ..Aside::default()
        };
        let rendered = format!("{flavor:?}");
        assert!(!rendered.contains("aside_secret_token_123456"));
        assert!(rendered.contains("api_token_set: true"));
    }

    #[test]
    fn aside_model_write_emits_model_effort_and_service_tier() {
        let flavor = Aside::default();
        let setup = SessionSetup {
            config_options: vec![
                json!({
                    "id": "model",
                    "type": "select",
                    "category": "model",
                    "currentValue": "aside/instant",
                    "options": [{"value": "aside/instant", "name": "Aside Instant"}]
                }),
                json!({
                    "id": "thought_level",
                    "type": "select",
                    "category": "thought_level",
                    "currentValue": "medium",
                    "options": [
                        {"value": "medium", "name": "Medium"},
                        {"value": "ultrabrowse", "name": "Ultrabrowse"}
                    ]
                }),
                json!({
                    "id": "serviceTier",
                    "type": "select",
                    "currentValue": "standard",
                    "options": [
                        {"value": "standard", "name": "Standard"},
                        {"value": "ultrafast", "name": "Ultrafast"}
                    ]
                }),
            ],
            ..SessionSetup::default()
        };
        let selection = ModelSelection {
            instance_id: ProviderInstanceId::new("aside"),
            model: "opencodex/gpt-5.4".into(),
            options: Some(vec![
                ProviderOptionSelection {
                    id: "thought_level".into(),
                    value: ProviderOptionSelectionValue::Text("ultrabrowse".into()),
                },
                ProviderOptionSelection {
                    id: "serviceTier".into(),
                    value: ProviderOptionSelectionValue::Text("ultrafast".into()),
                },
            ]),
        };
        match flavor.model_write(&selection, &setup) {
            ModelWrite::ConfigOptions(writes) => {
                let pairs: Vec<(String, Value)> =
                    writes.into_iter().map(|w| (w.config_id, w.value)).collect();
                assert_eq!(
                    pairs,
                    vec![
                        ("model".into(), json!("opencodex/gpt-5.4")),
                        ("thought_level".into(), json!("ultrabrowse")),
                        ("serviceTier".into(), json!("ultrafast")),
                    ]
                );
            }
            other => panic!("expected ConfigOptions, got {other:?}"),
        }
    }

    #[test]
    fn aside_with_target_wires_secret_token_and_overrides() {
        let base = Aside::default();
        let target = ProviderTarget {
            instance_id: ProviderInstanceId::new("aside"),
            launch: Some(goat2_engine_api::LaunchSpec {
                binary: Some(PathBuf::from("/opt/aside/aside-acp")),
                args: Vec::new(),
                env: std::collections::BTreeMap::from([
                    ("ASIDE_ACCOUNT".into(), "u0".into()),
                    ("ASIDE_PROFILE".into(), "work".into()),
                    ("ASIDE_HOST".into(), "local".into()),
                ]),
            }),
            home: None,
            shared_home: None,
            server_url: Some("https://api.aside.example".into()),
            server_password: Some("aside_tok_secret_123456".into()),
        };
        let bound = base.with_target(&target).unwrap().expect("bound flavor");
        let spec = crate::probe::probe_spec(Path::new("."), None);
        let cmd = bound.launch(&spec).unwrap();
        assert_eq!(cmd.program, PathBuf::from("/opt/aside/aside-acp"));
        assert!(
            cmd.env
                .contains(&("ASIDE_API_TOKEN".into(), "aside_tok_secret_123456".into()))
        );
        assert!(
            cmd.env
                .contains(&("ASIDE_API_URL".into(), "https://api.aside.example".into()))
        );
        assert!(cmd.env.contains(&("ASIDE_ACCOUNT".into(), "u0".into())));
        assert!(cmd.env.contains(&("ASIDE_PROFILE".into(), "work".into())));
        assert!(cmd.env.contains(&("ASIDE_HOST".into(), "local".into())));
    }

    #[test]
    fn aside_flavor_wires_prompt_auth_and_usage_limit_classifiers() {
        use crate::flavor::PromptError;
        use crate::usage_limit::{
            ASIDE_AUTH_REQUIRED_CODE, ASIDE_RATE_LIMITED_CODE, resolve_rate_limit_stop,
        };

        let flavor = Aside::default();

        let signed_out = PromptError {
            code: ASIDE_AUTH_REQUIRED_CODE,
            message: "Sign in first".into(),
            data: Some(json!({"kind": "signed_out"})),
        };
        let auth_msg = flavor
            .is_prompt_auth_error(&signed_out)
            .expect("Aside must classify signed_out as AuthRequired");
        assert!(auth_msg.contains("signed out"), "{auth_msg}");
        assert_eq!(flavor.prompt_usage_limit(&signed_out, &[]), None);

        let secret = "aside_secret_tok_987654321";
        let quota = PromptError {
            code: ASIDE_RATE_LIMITED_CODE,
            message: format!("Weekly credits exhausted for {secret}"),
            data: Some(json!({
                "kind": "rate_limited",
                "resetsAt": "2026-12-30T00:00:00Z"
            })),
        };
        assert_eq!(flavor.is_prompt_auth_error(&quota), None);
        let (usage_msg, reset_at) = flavor
            .prompt_usage_limit(&quota, &[secret.into()])
            .expect("Aside must classify rate_limited quota errors");
        assert!(
            usage_msg.contains("Aside usage limit reached"),
            "{usage_msg}"
        );
        assert!(!usage_msg.contains(secret), "secret leaked: {usage_msg}");
        assert_eq!(reset_at.as_deref(), Some("2026-12-30T00:00:00Z"));

        let billing = PromptError {
            code: -32603,
            message: "PAYMENT_REQUIRED: Pro plan required".into(),
            data: Some(json!({"kind": "remote_unavailable"})),
        };
        let (billing_msg, billing_reset) = flavor
            .prompt_usage_limit(&billing, &[])
            .expect("Aside must classify billing errors");
        assert!(billing_msg.contains("billing"), "{billing_msg}");
        assert_eq!(billing_reset, None);

        let closed = PromptError {
            code: -32603,
            message: "Aside isn\u{2019}t running. Open Aside and sign in first.".into(),
            data: Some(json!({"kind": "browser_closed"})),
        };
        assert_eq!(flavor.is_prompt_auth_error(&closed), None);
        assert_eq!(flavor.prompt_usage_limit(&closed, &[]), None);

        let (stop_msg, stop_reset) = resolve_rate_limit_stop(
            &flavor,
            &json!({"stopReason": "rate_limit", "resetsAt": "2026-12-30T01:00:00Z"}),
            &[],
        );
        assert!(stop_msg.contains("Aside usage limit reached"), "{stop_msg}");
        assert_eq!(stop_reset.as_deref(), Some("2026-12-30T01:00:00Z"));
    }

    #[test]
    fn aside_flavor_enables_untrusted_slash_defusal_with_proactive_fallback() {
        let flavor = Aside::default();
        assert!(flavor.defuses_untrusted_slash_commands());
        assert_eq!(flavor.untrusted_slash_command_fallbacks(), &["proactive"]);
    }

    #[test]
    fn registry_model_write_appends_effort_and_service_tier_options() {
        let flavor = crate::registry::RegistryAgentFlavor::new(
            "generic-acp",
            LaunchCommand::new("generic-acp", Vec::<String>::new()),
            true,
        );
        let setup = SessionSetup {
            config_options: vec![
                json!({
                    "id": "model",
                    "type": "select",
                    "category": "model",
                    "currentValue": "m1",
                    "options": [{"value": "m1", "name": "M1"}, {"value": "m2", "name": "M2"}]
                }),
                json!({
                    "id": "thought_level",
                    "type": "select",
                    "category": "thought_level",
                    "currentValue": "low",
                    "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]
                }),
                json!({
                    "id": "serviceTier",
                    "type": "select",
                    "currentValue": "standard",
                    "options": [{"value": "standard", "name": "Standard"}, {"value": "fast", "name": "Fast"}]
                }),
            ],
            ..SessionSetup::default()
        };
        let selection = ModelSelection {
            instance_id: ProviderInstanceId::new("generic"),
            model: "m2".into(),
            options: Some(vec![
                ProviderOptionSelection {
                    id: "thought_level".into(),
                    value: ProviderOptionSelectionValue::Text("high".into()),
                },
                ProviderOptionSelection {
                    id: "serviceTier".into(),
                    value: ProviderOptionSelectionValue::Text("fast".into()),
                },
            ]),
        };
        match flavor.model_write(&selection, &setup) {
            ModelWrite::Sequence(steps) => {
                assert_eq!(steps.len(), 2);
                match &steps[1] {
                    ModelWrite::ConfigOptions(writes) => {
                        let pairs: Vec<(&str, &Value)> = writes
                            .iter()
                            .map(|w| (w.config_id.as_str(), &w.value))
                            .collect();
                        assert_eq!(
                            pairs,
                            vec![
                                ("thought_level", &json!("high")),
                                ("serviceTier", &json!("fast")),
                            ]
                        );
                    }
                    other => panic!("expected option writes, got {other:?}"),
                }
            }
            other => panic!("expected Sequence, got {other:?}"),
        }
    }
}
