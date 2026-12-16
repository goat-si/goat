//! Antigravity: Google's `agy` CLI (`agy acp`) or the managed `agy_acp_server` with its harness.
//!
//! v1 at 916b5ccc1b2:
//! - `apps/server/src/orchestration-v2/Adapters/AntigravityAdapterV2.ts:67-84` (capabilities),
//!   `:227-359` (the flavor: resume, prompt steering, model selection, session mode, permission
//!   disposition, client file reads, approval options, permission questions, elicitation forms,
//!   image prompts, sign-in errors), `:156-217` (read repair and `update_steps` plans per runtime).
//! - `apps/server/src/provider/acp/AntigravityAcpSupport.ts:66-145` (versions, `run_workflow`,
//!   `systemPrompt.append`), `:147-187` (runtime options: eager auth with the configured method,
//!   resume, client capabilities, stdout/stderr sign-in handling, update normalization),
//!   `:189-263` (permission and session modes), `:265-354` (model selection).
//! - `apps/server/src/provider/Drivers/AntigravityDriver.ts:397-461` (the `agy` CLI maps
//!   permission modes onto its session modes; the harness takes them as they are).
//! - `apps/server/src/provider/antigravityAuthSupport.ts` (see [super::antigravity_auth]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use goat2_contracts::{
    EngineDriver, ModelSelection, ProviderCapabilities, ProviderOptionSelectionValue, RuntimeMode,
};
use goat2_engine_api::{EngineError, SessionSpec};
use regex::Regex;
use serde_json::{Map, Value, json};

use super::antigravity_account::AntigravityAccounts;
use super::antigravity_auth::{
    self, ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE, AntigravityAuthConfig, AntigravityProfile,
    REMOVED_ENVIRONMENT_KEYS,
};
use super::{antigravity_files, antigravity_prompt, antigravity_protocol, antigravity_subagent};
use crate::{
    capabilities::acp_base_capabilities,
    flavor::{
        AcpFlavor, AuthFailure, AuthPolicy, BackgroundMutation, BackgroundStatus, ClientCaps,
        ClientRead, ConfigWrite, ExtRequest, FlavorEvent, IdleTurnSettlement, LaunchCommand,
        ModeContext, ModeWrite, ModelWrite, NativeElicitationForm, ObservedAccount,
        PromptAttachment, ResumeMethod, StderrLine, StdoutLine, SubagentUpdate,
        TranscriptSettlementPolicy, runtime_set_mode,
    },
    items::ToolState,
    policy::{Disposition, RuntimePolicy},
    wire::{InitializeInfo, ModeState, SessionSetup, config_option_id, select_values},
};

/// v1 `ANTIGRAVITY_DEFAULT_MODEL` (contracts model.ts:136): the account default.
pub const ANTIGRAVITY_DEFAULT_MODEL: &str = "antigravity-default";
/// The ACP runtime started when no installation is resolved (v1 `names.executable`,
/// AntigravityInstallationRecords.ts:63-66, as this crate names it).
pub const RUNTIME_PROGRAM: &str = if cfg!(windows) {
    "agy_acp_server.exe"
} else {
    "agy_acp_server"
};
/// v1 `names.harness` (AntigravityInstallationRecords.ts:65-66): the harness beside the runtime.
pub const HARNESS_FILE: &str = if cfg!(windows) {
    "localharness_external.exe"
} else {
    "localharness_external"
};
/// v1 `ACP_SESSION_MODE_OPTION_ID`: a picked session mode, written apart from config options.
const ACP_SESSION_MODE_OPTION_ID: &str = "_t3/session-mode";
/// v1 `PROMPT_STEERING_RELEASE` (AntigravityAcpSupport.ts:102-103): 1.5.0 steers with the next
/// prompt; the 1.4 harness queues it.
const PROMPT_STEERING_RELEASE: (u64, u64, u64) = (1, 5, 0);
/// v1 `OPEN_MODEL_ACCESS_RELEASE` (:100-101): 1.5.1 offers every model to every ACP client.
pub const OPEN_MODEL_ACCESS_RELEASE: (u64, u64, u64) = (1, 5, 1);
/// The release whose ACP server tags message and thought chunks with a step `messageId` and
/// forks a session at one (`session/fork` with `_meta.jetbrains.air.fork.messageId`; an
/// unknown or malformed id answers -32602).
pub const MESSAGE_FORK_RELEASE: (u64, u64, u64) = (1, 5, 28);
/// Quiet window when a turn invoked Antigravity's native `schedule` tool (if the runtime ignored
/// `disabledTools: ["schedule"]`), matching GOAT 1 `ACP_OPEN_REPLY_QUIET_LIMIT` (2 minutes,
/// `deferredBackground.ts:48`) so slow post-schedule Gemini responses are never cut off while
/// schedule-held prompts still unblock cleanly instead of wedging indefinitely.
pub const IDLE_SETTLE_AFTER_SCHEDULE: Duration = Duration::from_secs(2 * 60);
/// Silence window (matching GOAT 1 `AntigravityAdapterV2.ts:319`) when no native `schedule` tool
/// was seen and no foreground tools, subagents, deferred work, or pending requests are open.
pub const IDLE_SETTLE_AFTER_SILENCE: Duration = Duration::from_secs(15 * 60);

static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:v|agy_acp_server_)?(\d+)\.(\d+)\.(\d+)").expect("version pattern")
});

/// v1 `parseAntigravityVersion` (AntigravityAcpSupport.ts:66-69).
pub fn parse_version(version: Option<&str>) -> Option<(u64, u64, u64)> {
    let captures = VERSION.captures(version?.trim())?;
    Some((
        captures[1].parse().ok()?,
        captures[2].parse().ok()?,
        captures[3].parse().ok()?,
    ))
}

/// v1 `antigravityServesGoat` (:112-116): a runtime that reported its version serves GOAT.
pub fn serves_goat(version: &str) -> bool {
    parse_version(Some(version)).is_none_or(|v| v >= OPEN_MODEL_ACCESS_RELEASE)
}

/// v1 `antigravityWritesRunWorkflowSkill` (:79-90): 1.4.2 through 1.4.5 overwrite
/// `skills/system/run-workflow/SKILL.md` unless `run_workflow` is disabled.
fn writes_run_workflow_skill(version: Option<&str>) -> bool {
    parse_version(version).is_some_and(|v| ((1, 4, 2)..=(1, 4, 5)).contains(&v))
}

/// v1 `antigravityAppendsSystemPrompt` (:118-130).
fn appends_system_prompt(init: &InitializeInfo) -> bool {
    antigravity_prompt::is_qualified_release(init.agent_version.as_deref())
        || init
            .capabilities_meta
            .as_ref()
            .and_then(|m| m.pointer("/antigravity/systemPrompt/append"))
            .and_then(Value::as_bool)
            == Some(true)
}

/// v1 `antigravityClientFileRoots` (AntigravityAdapterV2.ts:164-168, #48738):
/// the thread's folder, added workspace folders (`extra_roots`), optional attachments directory,
/// and per-session readable attachment files / read-only skill roots.
pub fn client_file_roots(
    cwd: Option<&str>,
    extra_roots: &[PathBuf],
    attachments_dir: Option<&std::path::Path>,
    attachments: &[PathBuf],
) -> Vec<PathBuf> {
    cwd.map(PathBuf::from)
        .into_iter()
        .chain(extra_roots.iter().cloned())
        .chain(attachments_dir.map(PathBuf::from))
        .chain(attachments.iter().cloned())
        .collect()
}

/// v1 `antigravityPermissionMode` (:189-200).
pub fn permission_mode(mode: RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::FullAccess => "yolo",
        RuntimeMode::AutoAcceptEdits => "auto_edit",
        RuntimeMode::Auto => "auto",
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => "default",
    }
}

/// v1 `antigravitySessionMode` (:202-211): the `agy` CLI has `default` and maybe `auto`.
pub fn cli_session_mode(mode_id: &str, modes: Option<&ModeState>) -> String {
    match mode_id {
        "auto" if modes.is_some_and(|m| m.has("auto")) => "auto".into(),
        "auto" | "yolo" | "auto_edit" => "default".into(),
        other => other.into(),
    }
}

/// v1 `antigravityRuntimeModeForSessionMode` (:250-263).
pub fn runtime_mode_for_session_mode(mode_id: &str) -> Option<RuntimeMode> {
    match mode_id {
        "yolo" => Some(RuntimeMode::FullAccess),
        "auto_edit" => Some(RuntimeMode::AutoAcceptEdits),
        "auto" => Some(RuntimeMode::Auto),
        "default" => Some(RuntimeMode::ApprovalRequired),
        _ => None,
    }
}

/// The installed runtime (v1 `AntigravityInstallation` `executablePath`, `harnessPath`, `version`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityInstallation {
    pub executable_path: PathBuf,
    /// The managed harness beside `agy_acp_server`; None for the `agy` CLI.
    pub harness_path: Option<PathBuf>,
    /// Known before `initialize`; it picks the file reader.
    pub version: Option<String>,
    /// Installed and updated by GOAT (v1 `source: "managed"`), or the person's own executable.
    pub managed: bool,
}

impl AntigravityInstallation {
    /// A runtime the person installed (v1 `fromExternal`, AntigravityInstallation.ts:229-270,
    /// without managed releases): the `agy` or `antigravity` CLI runs on its own
    /// (`isAntigravityCli`, AntigravityInstallationRecords.ts:70-74); any other executable runs
    /// with the harness beside it. The version is learned at `initialize`.
    pub fn external(executable: PathBuf) -> Self {
        let name = executable
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let stem = [".exe", ".cmd", ".bat"]
            .iter()
            .find_map(|ext| name.strip_suffix(ext))
            .unwrap_or(&name);
        let harness_path = (!matches!(stem, "agy" | "antigravity")).then(|| {
            executable
                .parent()
                .map_or_else(|| PathBuf::from(HARNESS_FILE), |d| d.join(HARNESS_FILE))
        });
        Self {
            executable_path: executable,
            harness_path,
            version: None,
            managed: false,
        }
    }
}

/// How GOAT starts the runtime for one instance.
#[derive(Clone, PartialEq, Eq)]
pub struct AntigravityLaunch {
    pub installation: AntigravityInstallation,
    pub profile: AntigravityProfile,
    /// v1 `runtimeTempDirectory`: GOAT-owned temp beside the profile.
    pub runtime_temp_directory: Option<PathBuf>,
    /// The inherited environment; None reads the host's.
    pub base_env: Option<HashMap<String, String>>,
}

/// `base_env` is the whole inherited environment, credentials included: Debug names its
/// variables and leaves their values out (round 7 part 5a.6).
impl std::fmt::Debug for AntigravityLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = self.base_env.as_ref().map(|env| {
            let mut names: Vec<&String> = env.keys().collect();
            names.sort();
            names
        });
        f.debug_struct("AntigravityLaunch")
            .field("installation", &self.installation)
            .field("profile", &self.profile)
            .field("runtime_temp_directory", &self.runtime_temp_directory)
            .field("base_env_names", &names)
            .finish()
    }
}

/// Per-session state v1 keeps per runtime (AntigravityAdapterV2.ts:168-172).
#[derive(Debug, Default)]
struct SessionRepairs {
    reads: antigravity_protocol::ReadRepair,
    plans: antigravity_protocol::UpdateStepsPlans,
}

/// The read repair and `update_steps` plans of each open session.
#[derive(Debug, Default)]
pub struct AntigravitySessions(Mutex<HashMap<String, SessionRepairs>>);

/// Resolves per-instance Antigravity auth settings dynamically from the host (so changing
/// `authMethod`, `apiKey`, `gcpProject`, or `gcpLocation` takes effect without restarting).
pub type AntigravityAuthResolver =
    std::sync::Arc<dyn Fn(&str) -> Option<AntigravityAuthConfig> + Send + Sync>;

#[derive(Default)]
pub struct Antigravity {
    pub auth: AntigravityAuthConfig,
    /// None starts `agy_acp_server` from PATH with no profile (the host normally resolves one).
    pub launch: Option<AntigravityLaunch>,
    /// v1 `defaultModel`: what "default" selects when the session offers it.
    pub default_model: Option<String>,
    /// An attachments folder readable through `fs/read_text_file` with the thread's folder, beside
    /// the session's own attachment files.
    pub attachments_dir: Option<PathBuf>,
    pub sessions: AntigravitySessions,
    /// What sessions showed about each profile's account, for the probe (shared with the
    /// flavors `with_home` builds).
    pub accounts: AntigravityAccounts,
    /// Optional per-instance auth config resolver provided by the host.
    pub auth_resolver: Option<AntigravityAuthResolver>,
    /// Explicitly configured binary path (`GOAT2_ANTIGRAVITY_BIN`): never silently fall back to
    /// `PATH` or `~/.local/bin/agy` if this explicit path is missing.
    pub custom_binary: bool,
    /// True for added (non-default) Antigravity instances, which always use isolated profile
    /// credentials instead of sharing the system `agy` CLI login.
    pub extra_instance: bool,
    /// Shared across `with_home` / `with_target` clones: session ids retired after an
    /// unrecoverable thinking-signature corruption so the next turn opens `session/new`.
    pub retired_sessions: super::antigravity_recovery::RetiredSessions,
}

impl std::fmt::Debug for Antigravity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Antigravity")
            .field("auth", &self.auth)
            .field("launch", &self.launch)
            .field("default_model", &self.default_model)
            .field("attachments_dir", &self.attachments_dir)
            .field("sessions", &self.sessions)
            .field("accounts", &self.accounts)
            .field("auth_resolver", &self.auth_resolver.is_some())
            .finish()
    }
}

impl Antigravity {
    /// The profile whose account the sessions of this flavor use (none without a launch).
    fn profile_key(&self) -> PathBuf {
        self.launch
            .as_ref()
            .map(|l| l.profile.gemini_home.clone())
            .unwrap_or_default()
    }

    fn is_cli(&self) -> bool {
        self.launch
            .as_ref()
            .is_some_and(|l| l.installation.harness_path.is_none())
    }

    fn effective_auth(&self) -> AntigravityAuthConfig {
        let mut auth = self.auth.clone();
        auth.credential_storage = auth.effective_storage(!self.extra_instance, self.is_cli());
        auth
    }

    fn runtime_version(&self) -> Option<&str> {
        self.launch
            .as_ref()
            .and_then(|l| l.installation.version.as_deref())
    }

    fn with_session<T>(&self, session_id: &str, f: impl FnOnce(&mut SessionRepairs) -> T) -> T {
        let mut sessions = self.sessions.0.lock().expect("antigravity sessions");
        // Bounded: session ids come from the agent. Past the bound a new session's repairs last
        // only for this call (round 7 part 5a.2).
        if !sessions.contains_key(session_id) && sessions.len() >= MAX_TRACKED_SESSIONS {
            return f(&mut SessionRepairs::default());
        }
        f(sessions.entry(session_id.to_owned()).or_default())
    }
}

/// Sessions whose read repair and plans one flavor keeps at once (GOAT 2 bound; v1 keeps them per
/// runtime, AntigravityAdapterV2.ts:168-172, and drops them with it).
const MAX_TRACKED_SESSIONS: usize = 64;

fn model_option(config_options: &[Value]) -> Option<&Value> {
    config_options
        .iter()
        .find(|option| {
            config_option_id(option) == Some("model")
                && option.get("type").and_then(Value::as_str) == Some("select")
        })
        .or_else(|| {
            config_options.iter().find(|option| {
                option.get("category").and_then(Value::as_str) == Some("model")
                    && option.get("type").and_then(Value::as_str) == Some("select")
            })
        })
}

/// v1 `legacyAntigravityFamily` (:281-293): runtime 1.4 lists `gemini-3.8-flash` where 1.3 listed
/// `gemini-3.8-flash-high`, and still takes the old id.
fn legacy_family(config_options: &[Value], model: &str) -> Option<String> {
    let option = model_option(config_options)?;
    select_values(option)
        .into_iter()
        .map(|(value, _)| value)
        .filter(|family| model.starts_with(&format!("{family}-")))
        .max_by_key(String::len)
}

/// v1 the `configureSession` option loop (adapter.ts:6037-6113) for options the selection carries:
/// written when the live session offers the option and lists the value. Mode options and picked
/// session modes stay with the runtime mode.
pub(crate) fn selection_option_writes(
    selection: &ModelSelection,
    config_options: &[Value],
    owned: &[&str],
) -> Vec<ConfigWrite> {
    selection
        .options
        .iter()
        .flatten()
        .filter(|option| {
            option.id != ACP_SESSION_MODE_OPTION_ID && !owned.contains(&option.id.as_str())
        })
        .filter(|option| {
            !config_options.iter().any(|live| {
                config_option_id(live) == Some(option.id.as_str())
                    && live.get("category").and_then(Value::as_str) == Some("mode")
            })
        })
        .map(|option| ConfigWrite {
            config_id: option.id.clone(),
            value: match &option.value {
                ProviderOptionSelectionValue::Text(text) => Value::String(text.clone()),
                ProviderOptionSelectionValue::Flag(flag) => Value::Bool(*flag),
            },
            allow_unlisted: false,
            resend_current: false,
            optional: true,
        })
        .collect()
}

impl AcpFlavor for Antigravity {
    fn driver(&self) -> &str {
        "antigravity"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::Antigravity
    }
    fn text_generation_prompt(&self, prompt: String) -> String {
        format!(
            "Use only the input below. Do not use tools, read or write files, run commands, or ask questions.\nReturn only the requested JSON object.\n\n{prompt}"
        )
    }
    /// Antigravity names GOAT tools in its approvals as `Run mcp_goat_<tool>?` or `MCP Tool <tool>`
    /// with `rawInput.ServerName/ToolName` (v1 AntigravityAcpSupport.ts:213-233, here
    /// antigravity_protocol::is_goat_mcp_request), both read by crate::mcp_tool::mcp_call.
    fn screen_approval_identity(&self) -> bool {
        true
    }
    fn capabilities(&self) -> ProviderCapabilities {
        let mut c = acp_base_capabilities();
        c.sessions.supports_model_switch_in_session = true;
        c.sessions.supports_runtime_mode_switch_in_session = true;
        c.tools.supports_mcp_tools = true;
        c.subagents.supports_subagents = true;
        c
    }
    /// v1 `buildAntigravityAcpSpawnInput` (antigravityAuthSupport.ts:513-554) with the credential
    /// source of the configured method; a configuration the method cannot use refuses to start
    /// (v1 `antigravityAuthConfigIssue`, AntigravityDriver.ts:666-672).
    fn launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        if let Some(issue) = self.auth.issue() {
            return Err(EngineError::Unavailable(issue.to_owned()));
        }
        let Some(launch) = &self.launch else {
            let mut command = LaunchCommand::new(RUNTIME_PROGRAM, Vec::<String>::new());
            command.env_remove = REMOVED_ENVIRONMENT_KEYS.map(str::to_owned).to_vec();
            command.env_remove.extend(
                goat2_engine_api::process::unrelated_provider_auth_env_keys(&[
                    "GEMINI_API_KEY",
                    "GOOGLE_API_KEY",
                ])
                .map(str::to_owned),
            );
            match self.auth.auth_method {
                antigravity_auth::AntigravityAuthMethod::GeminiApiKey => {
                    command = command.env("GEMINI_API_KEY", self.auth.api_key.clone());
                }
                antigravity_auth::AntigravityAuthMethod::AgentPlatform
                    if !self.auth.api_key.is_empty() =>
                {
                    command = command.env("GOOGLE_API_KEY", self.auth.api_key.clone());
                }
                _ => {}
            }
            return Ok(command);
        };
        let base_env = launch
            .base_env
            .clone()
            .unwrap_or_else(|| std::env::vars().collect());
        let profile = launch.profile.clone().with_linux_ca_bundle(&base_env);
        let effective_auth = self.effective_auth();
        if effective_auth.auth_method.uses_browser() {
            antigravity_auth::clear_stale_override_auth_state(&profile.acp_directory);
            if effective_auth.credential_storage
                == antigravity_auth::AntigravityCredentialStorage::SystemCli
                && let Some(home) = profile.user_home.as_deref()
            {
                antigravity_auth::sync_system_login_file_into_profile(&profile.acp_directory, home)
                    .map_err(|err| EngineError::Unavailable(err.to_string()))?;
            }
        }
        let environment = antigravity_auth::antigravity_environment(
            &profile,
            &base_env,
            &effective_auth,
            launch.runtime_temp_directory.as_deref(),
        );
        let mut executable = launch.installation.executable_path.clone();
        // Host startup records the first agy it finds. Leave an automatic PATH
        // lookup open for the instance environment and the ACP handshake. A
        // managed release, explicit installation or off-PATH CLI stays pinned.
        if !self.custom_binary
            && !launch.installation.managed
            && launch.installation.harness_path.is_none()
        {
            let agy = std::path::Path::new("agy");
            let mut env: std::collections::BTreeMap<_, _> = base_env.into_iter().collect();
            if executable == agy
                || !executable.is_file()
                || crate::probe::support::cli_candidates(agy, &env)
                    .next()
                    .as_ref()
                    == Some(&executable)
            {
                if let Some(over) = spec.launch() {
                    for (name, value) in &over.env {
                        crate::probe::support::set_env(&mut env, name.clone(), value.clone());
                    }
                }
                executable = if crate::probe::support::cli_candidates(agy, &env)
                    .next()
                    .is_some_and(|candidate| candidate.is_absolute())
                {
                    agy.to_owned()
                } else {
                    crate::probe::antigravity::resolve_antigravity_runtime(None, agy, &env, None)
                        .map_or_else(|_| agy.to_owned(), |resolved| resolved.executable)
                };
            }
        }
        let mut command = LaunchCommand::new(
            executable,
            antigravity_auth::spawn_args(
                launch.installation.harness_path.as_deref(),
                &launch.profile,
            ),
        );
        command.env = environment.set;
        if let Some(harness) = &launch.installation.harness_path {
            command = command.env("ANTIGRAVITY_HARNESS_PATH", harness.display().to_string());
        }
        command.env_remove = environment.remove;
        Ok(command)
    }
    /// v1 `clientCapabilities` (AntigravityAcpSupport.ts:164-172): reads unless the runtime is the
    /// qualified release; never writes (advertising writes swaps diff edits for whole files).
    fn client_capabilities(&self) -> ClientCaps {
        ClientCaps {
            read_text_file: !antigravity_prompt::is_qualified_release(self.runtime_version()),
            write_text_file: false,
            terminal: false,
        }
    }
    /// v1 drops a runtime's session state with the runtime (AntigravityAdapterV2.ts:168-172): the
    /// factory-shared flavor forgets the session's repairs when its process ends (round 7 part 5a.2).
    fn release_runtime(&self, session_id: &str) {
        self.sessions
            .0
            .lock()
            .expect("antigravity sessions")
            .remove(session_id);
    }
    /// A second account's profile lives in the instance's private home (v1 keeps one profile per
    /// instance, `instance_directories`; GOAT 2's host owns the folder): the same runtime, the
    /// profile prepared there (0700 folders, `settings.json` naming the sign-in method) and its
    /// temp inside it. Without a resolved launch there is no profile to move.
    fn with_home(
        &self,
        home: &std::path::Path,
    ) -> Result<Option<std::sync::Arc<dyn AcpFlavor>>, EngineError> {
        let Some(launch) = &self.launch else {
            return Ok(None);
        };
        let profile = AntigravityProfile {
            user_home: launch.profile.user_home.clone(),
            goat1_homes: launch.profile.goat1_homes.clone(),
            ..AntigravityProfile::new(home, launch.profile.browser_command.clone())
        };
        let mut isolated_auth = self.auth.clone();
        isolated_auth.credential_storage =
            antigravity_auth::AntigravityCredentialStorage::IsolatedProfile;
        profile
            .prepare(&isolated_auth)
            .map_err(|message| EngineError::Unavailable(message.to_owned()))?;
        // Best effort as in v1 (antigravityAuthSupport.ts:299-307); this crate has no log, and
        // the instance's default profile reports its failures through the host.
        let _not_linked = profile.link_user_files();
        Ok(Some(std::sync::Arc::new(Antigravity {
            auth: isolated_auth,
            launch: Some(AntigravityLaunch {
                profile,
                runtime_temp_directory: None,
                ..launch.clone()
            }),
            default_model: self.default_model.clone(),
            attachments_dir: self.attachments_dir.clone(),
            sessions: AntigravitySessions::default(),
            accounts: self.accounts.clone(),
            auth_resolver: self.auth_resolver.clone(),
            custom_binary: self.custom_binary,
            extra_instance: true,
            retired_sessions: self.retired_sessions.clone(),
        })))
    }
    fn with_target(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<std::sync::Arc<dyn AcpFlavor>>, EngineError> {
        let is_extra = target.home.is_some() || target.instance_id.as_str() != "antigravity";
        let resolved_auth = self
            .auth_resolver
            .as_ref()
            .and_then(|resolve| resolve(target.instance_id.as_str()));
        let mut auth = resolved_auth.clone().unwrap_or_else(|| self.auth.clone());
        let Some(launch) = &self.launch else {
            if resolved_auth.is_none() || (auth == self.auth && is_extra == self.extra_instance) {
                return Ok(None);
            }
            return Ok(Some(std::sync::Arc::new(Antigravity {
                auth,
                launch: None,
                default_model: self.default_model.clone(),
                attachments_dir: self.attachments_dir.clone(),
                sessions: AntigravitySessions::default(),
                accounts: self.accounts.clone(),
                auth_resolver: self.auth_resolver.clone(),
                custom_binary: self.custom_binary,
                extra_instance: is_extra,
                retired_sessions: self.retired_sessions.clone(),
            })));
        };
        let is_cli = launch.installation.harness_path.is_none();
        auth.credential_storage = auth.effective_storage(!is_extra, is_cli);
        let (profile, runtime_temp_directory) = match target.home.as_deref() {
            Some(home) => (
                AntigravityProfile {
                    user_home: launch.profile.user_home.clone(),
                    goat1_homes: launch.profile.goat1_homes.clone(),
                    ..AntigravityProfile::new(home, launch.profile.browser_command.clone())
                },
                None,
            ),
            None => (
                launch.profile.clone(),
                launch.runtime_temp_directory.clone(),
            ),
        };
        if target.home.is_none()
            && resolved_auth.is_none()
            && is_extra == self.extra_instance
            && auth == self.auth
        {
            return Ok(None);
        }
        profile
            .prepare(&auth)
            .map_err(|message| EngineError::Unavailable(message.to_owned()))?;
        let _not_linked = profile.link_user_files();
        if auth.credential_storage == antigravity_auth::AntigravityCredentialStorage::SystemCli
            && let Some(home) = profile.user_home.as_deref()
        {
            antigravity_auth::sync_system_login_file_into_profile(&profile.acp_directory, home)
                .map_err(|err| EngineError::Unavailable(err.to_string()))?;
        }
        if target.home.is_some()
            && let Some(Ok(crate::agents::antigravity_goat1_sign_in::Adoption::Adopted)) =
                profile.adopt_goat1_sign_in(target.instance_id.as_str())
        {
            // An instance's own profile took its GOAT 1 sign-in: what an earlier check saw of
            // this profile (a "Sign in") no longer holds. A failed adoption leaves no marker and
            // is tried again at the instance's next session; this crate has no log, and the
            // default profile's outcome is logged by the host when the factory is built.
            self.accounts.credentials_changed(&profile.gemini_home);
        }
        self.accounts.sync_auth_config(&profile.gemini_home, &auth);
        Ok(Some(std::sync::Arc::new(Antigravity {
            auth,
            launch: Some(AntigravityLaunch {
                profile,
                runtime_temp_directory,
                ..launch.clone()
            }),
            default_model: self.default_model.clone(),
            attachments_dir: self.attachments_dir.clone(),
            sessions: AntigravitySessions::default(),
            accounts: self.accounts.clone(),
            auth_resolver: self.auth_resolver.clone(),
            custom_binary: self.custom_binary,
            extra_instance: is_extra,
            retired_sessions: self.retired_sessions.clone(),
        })))
    }
    fn session_started(&self, setup: &SessionSetup, resumed: bool, agent_version: Option<&str>) {
        self.accounts
            .session_started(&self.profile_key(), setup, resumed, agent_version);
    }
    fn session_started_with_logout(
        &self,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
    ) {
        self.accounts.session_started_with_logout(
            &self.profile_key(),
            setup,
            resumed,
            agent_version,
            can_logout,
        );
    }
    fn session_started_for_instance(
        &self,
        instance_id: &str,
        setup: &SessionSetup,
        resumed: bool,
        agent_version: Option<&str>,
        can_logout: bool,
    ) {
        let before = self.observed_account();
        self.session_started_with_logout(setup, resumed, agent_version, can_logout);
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn session_started_with_init(
        &self,
        setup: &SessionSetup,
        resumed: bool,
        init: &InitializeInfo,
    ) {
        self.accounts.session_started_with_capabilities(
            &self.profile_key(),
            setup,
            resumed,
            init.agent_version.as_deref(),
            init.auth_logout,
            init.prompt_embedded_context,
        );
    }
    fn session_started_for_instance_with_init(
        &self,
        instance_id: &str,
        setup: &SessionSetup,
        resumed: bool,
        init: &InitializeInfo,
    ) {
        let before = self.observed_account();
        self.session_started_with_init(setup, resumed, init);
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn config_options_updated(&self, options: &[Value]) {
        self.accounts
            .config_options_updated(&self.profile_key(), options);
    }
    fn config_options_updated_for_instance(&self, instance_id: &str, options: &[Value]) {
        let before = self.observed_account();
        self.config_options_updated(options);
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn available_commands_updated(&self, instance_id: &str, commands: &[Value]) {
        self.accounts
            .set_commands(&self.profile_key(), instance_id, commands);
    }
    fn sign_in_required(&self) {
        self.accounts.sign_in_required(&self.profile_key());
    }
    fn sign_in_required_for_instance(&self, instance_id: &str) {
        let before = self.observed_account();
        self.sign_in_required();
        if !instance_id.is_empty() && self.observed_account() != before {
            self.accounts.notify(instance_id);
        }
    }
    fn observed_account(&self) -> Option<ObservedAccount> {
        self.accounts.observed(&self.profile_key())
    }
    fn antigravity_accounts(&self) -> Option<AntigravityAccounts> {
        Some(self.accounts.clone())
    }
    fn antigravity_auth_config(&self) -> Option<AntigravityAuthConfig> {
        Some(self.effective_auth())
    }
    fn antigravity_credential_storage(&self) -> antigravity_auth::AntigravityCredentialStorage {
        self.effective_auth().credential_storage
    }
    fn antigravity_user_home(&self) -> Option<PathBuf> {
        self.launch
            .as_ref()
            .and_then(|l| l.profile.user_home.clone())
    }
    fn session_program_status_check(
        &self,
        _spec: &SessionSpec,
    ) -> Option<std::sync::Arc<dyn Fn() -> goat2_engine_api::ProgramStatus + Send + Sync>> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return None;
        }
        let accounts = self.accounts.clone();
        let started_generation = accounts.account_generation(&profile);
        Some(std::sync::Arc::new(move || {
            if accounts.account_generation(&profile) != started_generation {
                goat2_engine_api::ProgramStatus::Stale
            } else {
                goat2_engine_api::ProgramStatus::Current
            }
        }))
    }
    fn account_profile(&self) -> PathBuf {
        self.profile_key()
    }
    /// agy offloads a tool's image to its brain folder and leaves the path in the result
    /// (antigravity_media). For verified `image-generator` subagent calls, also inspect the
    /// host-observed child session folder recorded under `.system_generated/subagents/`.
    fn tool_result_images(&self, session_id: &str, tool: &ToolState) -> Vec<Value> {
        let profile = self.profile_key();
        let child_session =
            super::antigravity_media::image_generator_subagent_role(tool).and_then(|role| {
                super::antigravity_transcript::find_child_session_by_role(
                    &profile, session_id, &role,
                )
            });
        let mut sessions = vec![session_id];
        if let Some(child) = child_session.as_deref()
            && !child.eq_ignore_ascii_case(session_id)
        {
            sessions.push(child);
        }
        super::antigravity_media::tool_result_images_for_sessions(
            &profile,
            &sessions,
            &[tool.raw_output.as_ref(), tool.content.as_ref()],
        )
    }
    fn find_subagent_session(&self, parent_session: &str, role: &str) -> Option<String> {
        super::antigravity_transcript::find_child_session_by_role(
            &self.profile_key(),
            parent_session,
            role,
        )
    }
    /// G25 2C: the child's `transcript.jsonl` in this instance's own profile.
    fn subagent_transcript(
        &self,
        child: &str,
        scrub: super::antigravity_transcript::Scrub<'_>,
    ) -> Option<super::antigravity_transcript::SubagentTranscript> {
        let path = super::antigravity_transcript::transcript_path(&self.profile_key(), child)?;
        super::antigravity_transcript::read_transcript_with(&path, scrub).ok()
    }
    /// v1 `runtimeIncompatibility` (AntigravityDriver.ts:346-371, 408-427): a resolved runtime
    /// older than 1.5.1 only serves allowlisted editors. The compatibility advisory of the
    /// installer is not carried.
    fn initialize_refusal(&self, init: &InitializeInfo) -> Option<String> {
        let launch = self.launch.as_ref()?;
        let installation = &launch.installation;
        let version = init.agent_version.as_deref()?;
        if serves_goat(version) {
            return None;
        }
        let action = if installation.managed {
            "Update it in Antigravity setup".to_owned()
        } else {
            // The refusal becomes the run's failure reason in the thread log: a home path is
            // written as ~ (round 7 part 5a.1; v1 AntigravityDriver.ts:408-427 prints it whole).
            let mut homes = crate::stderr::home_directories();
            if let Some(env) = &launch.base_env {
                homes.extend(
                    ["HOME", "USERPROFILE"]
                        .iter()
                        .filter_map(|name| env.get(*name).cloned()),
                );
            }
            format!(
                "Update the Antigravity executable at {}",
                crate::probe::support::redact_home(
                    &installation.executable_path.display().to_string(),
                    &homes
                )
            )
        };
        let (major, minor, patch) = OPEN_MODEL_ACCESS_RELEASE;
        Some(format!(
            "Antigravity {version} only serves allowlisted editors, not GOAT. {action} to {major}.{minor}.{patch} or newer, then retry."
        ))
    }
    fn auth_policy(&self) -> AuthPolicy {
        AuthPolicy::Eager {
            method_id: self.auth.auth_method.id().to_owned(),
        }
    }
    fn auth_failure(&self, code: i32, message: &str) -> AuthFailure {
        if antigravity_auth::is_sign_in_required(code, message) {
            AuthFailure::SignIn(ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE.to_owned())
        } else {
            AuthFailure::Plain
        }
    }
    /// v1 `preferResumeSession`: loading history replays tool calls.
    fn resume_method(&self) -> Option<ResumeMethod> {
        Some(ResumeMethod::Resume)
    }
    /// v1 `antigravitySessionMeta` (:132-145), plus disabling Antigravity's native `schedule` tool
    /// so in-process timers/crons cannot hold `session/prompt` open past assistant reply end and
    /// starve GOAT's async message queue.
    fn session_meta(
        &self,
        init: &InitializeInfo,
        instructions: Option<&str>,
    ) -> Option<Map<String, Value>> {
        let mut antigravity = Map::new();
        let mut disabled_tools = Vec::new();
        if writes_run_workflow_skill(init.agent_version.as_deref()) {
            disabled_tools.push("run_workflow");
        }
        disabled_tools.push("schedule");
        antigravity.insert("disabledTools".into(), json!(disabled_tools));
        // Newer agy loads client MCP servers lazily through `call_mcp_tool`, without their tool
        // schemas, and models then send goat_call without its `path`. GOAT's server is small:
        // ask for its schemas up front. `_meta` is ACP's extension point, so an agent that does not
        // know the key is expected to ignore it.
        antigravity.insert("eagerMcpServers".into(), json!([crate::mcp::SERVER_NAME]));
        if let Some(append) = instructions
            && appends_system_prompt(init)
        {
            antigravity.insert("systemPrompt".into(), json!({ "append": append }));
        }
        let mut meta = Map::new();
        meta.insert("antigravity".into(), Value::Object(antigravity));
        Some(meta)
    }
    fn instructions_in_session_meta(&self, init: &InitializeInfo) -> bool {
        appends_system_prompt(init)
    }
    fn supports_strict_mcp_session(&self) -> bool {
        true
    }
    fn strict_mcp_disabled_tools(&self) -> &'static [&'static str] {
        &[
            "read_file",
            "write_file",
            "edit_file",
            "run_command",
            "manage_task",
            "search_web",
            "run_workflow",
            "schedule",
            "define_subagent",
            "invoke_subagent",
            "manage_subagents",
            "send_message",
            "ask_question",
            "update_steps",
            "swarm",
            "list_resources",
            "read_resource",
        ]
    }
    /// v1 `antigravitySteersWithPrompt` (:105-110).
    fn steers_with_prompt(&self, init: &InitializeInfo) -> bool {
        parse_version(init.agent_version.as_deref()).is_some_and(|v| v >= PROMPT_STEERING_RELEASE)
    }
    /// `agy` reports `usage_update` when a model step completes.
    fn reply_ends_with_usage_update(&self) -> bool {
        true
    }
    /// Tear down the `agy` process immediately after an interrupt so wedged in-flight turns cannot
    /// poison subsequent prompts; the next turn resumes cleanly via `session/resume`.
    fn restart_after_interrupt(&self) -> bool {
        true
    }
    /// Tight cancel grace for Antigravity: allow responsive `agy` soft-cancel within 1.5 s,
    /// then abort the local prompt and hard-teardown the wedged process group immediately.
    fn cancel_grace(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_millis(1_500))
    }
    /// Bounded 1-retry budget against transient startup/stale-process lockouts when opening `agy`.
    fn transient_open_retries(&self) -> usize {
        1
    }
    /// Retire poisoned Antigravity processes after internal `-32603` prompt errors so the next
    /// turn respawns a clean session instead of staying trapped. Sign-in errors keep the session
    /// alive long enough for the raised `AuthRequired` notice to stay open instead of being
    /// immediately closed by `drop_session`.
    fn restart_after_prompt_error(&self, error: &crate::flavor::PromptError) -> bool {
        if let Some(plan) = super::antigravity_recovery::classify_prompt_error(error) {
            return plan.restart_process;
        }
        error.code == -32603 && !antigravity_auth::is_sign_in_required(error.code, &error.message)
    }
    fn format_prompt_error_override(
        &self,
        error: &crate::flavor::PromptError,
        extra_secrets: &[String],
    ) -> Option<String> {
        super::antigravity_recovery::classify_prompt_error_with_secrets(error, extra_secrets)
            .and_then(|plan| plan.user_message)
    }
    fn retire_session_after_prompt_error(&self, error: &crate::flavor::PromptError) -> bool {
        super::antigravity_recovery::classify_prompt_error(error)
            .is_some_and(|plan| plan.retire_session)
    }
    fn prompt_usage_limit(
        &self,
        error: &crate::flavor::PromptError,
        extra_secrets: &[String],
    ) -> Option<(String, Option<String>)> {
        let plan =
            super::antigravity_recovery::classify_prompt_error_with_secrets(error, extra_secrets)?;
        match plan.failure {
            super::antigravity_recovery::AntigravityMidTurnFailure::QuotaExhausted {
                message,
                ..
            } => Some((
                plan.user_message.unwrap_or(message),
                plan.usage_limit_reset_at,
            )),
            _ => None,
        }
    }
    fn retire_session(&self, session_id: &str) {
        self.retired_sessions.retire(session_id);
    }
    fn is_session_retired(&self, session_id: &str) -> bool {
        self.retired_sessions.is_retired(session_id)
    }
    fn is_prompt_auth_error(&self, error: &crate::flavor::PromptError) -> Option<String> {
        antigravity_auth::is_sign_in_required(error.code, &error.message)
            .then(|| ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE.to_owned())
    }
    /// v1 `transformSessionUpdate` then the adapter's read repair and `update_steps` plans
    /// (AntigravityAdapterV2.ts:199-205), then the native command fields.
    fn normalize_update(&self, params: Value) -> Value {
        let params = antigravity_protocol::normalize_session_update(params);
        let session = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let is_child_tool = params
            .get("update")
            .and_then(antigravity_subagent::subagent_tool_session)
            .is_some_and(|child| !child.eq_ignore_ascii_case(&session));
        let repaired = self.with_session(&session, |s| {
            let params = s.reads.repair(params);
            if is_child_tool {
                Some(params)
            } else {
                s.plans.apply(params)
            }
        });
        match repaired {
            Some(params) => antigravity_protocol::normalize_tool_command(params),
            // Dropped: an update_steps call without steps.
            None => json!({}),
        }
    }
    fn stdout_line(&self, line: &str) -> StdoutLine {
        antigravity_auth::stdout_line(line)
    }
    /// v1 `extractSubagentUpdate` (AntigravityAdapterV2.ts:117-141, 314).
    fn extract_subagent(&self, tool: &ToolState) -> Option<SubagentUpdate> {
        antigravity_subagent::subagent_update(tool)
    }
    fn is_provisional_subagent_tool(&self, tool: &ToolState) -> bool {
        antigravity_subagent::provisional_swarm_add(tool)
    }
    fn subagent_batch(
        &self,
        tool: &ToolState,
        update: &SubagentUpdate,
    ) -> Option<(crate::flavor::SubagentBatch, Vec<SubagentUpdate>)> {
        antigravity_subagent::subagent_batch(tool, update)
    }
    /// v1 `subagentsIdleOnTurnCompletion: true` (AntigravityAdapterV2.ts:257), mapped to
    /// `TurnItemStatus::Completed` in GOAT 2 so host/store/UI treat settled subagents as terminal.
    fn subagents_complete_on_turn_completion(&self) -> bool {
        true
    }
    fn subagent_tool_session(&self, update: &Value) -> Option<String> {
        antigravity_subagent::subagent_tool_session(update)
    }
    /// agy 1.5 subagents never report an end on the wire: a child reports with `send_message`
    /// and goes idle (`SubagentState` is only `ALIVE`/`KILLED` in the 1.5.28 binary). Without
    /// this watch a child stayed "Working" until the parent's whole turn ended (owner report
    /// 2026-12-11: 49 minutes after the child had answered).
    fn subagent_idle_watch(&self) -> Option<crate::flavor::SubagentIdleWatch> {
        Some(crate::flavor::SubagentIdleWatch {
            poll_interval: super::antigravity_transcript::CHILD_IDLE_POLL_INTERVAL,
            quiet: super::antigravity_transcript::CHILD_IDLE_QUIET,
        })
    }
    fn subagent_child_idle(
        &self,
        parent_session: &str,
        child_session: &str,
        scrub: &dyn Fn(&str) -> String,
    ) -> Option<crate::flavor::ChildIdle> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return None;
        }
        // A child its parent stopped (`manage_subagents` kill) only has its record marked: its
        // own transcript may end anywhere, even in a line cut off mid-write.
        use super::antigravity_transcript::{SwarmState, swarm_state};
        let state = swarm_state(&profile, parent_session, child_session);
        if matches!(state, Some(SwarmState::Killed))
            || super::antigravity_transcript::child_killed(&profile, parent_session, child_session)
        {
            return Some(crate::flavor::ChildIdle {
                final_response: None,
                model: None,
                step_offset: u64::MAX,
                stopped: true,
                permanent_stop: true,
            });
        }
        let idle = super::antigravity_transcript::child_idle_for_parent(
            &profile,
            parent_session,
            child_session,
            scrub,
        )?;
        (idle.stopped || !matches!(state, Some(SwarmState::Working))).then_some(idle)
    }
    fn known_subagent_sessions(&self, parent_session: &str) -> std::collections::HashSet<String> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return std::collections::HashSet::new();
        }
        super::antigravity_transcript::list_subagent_sessions(&profile, parent_session)
    }
    fn resolve_subagent_children(
        &self,
        parent_session: &str,
        unbound: &[crate::flavor::UnboundSubagent],
        excluded: &std::collections::HashSet<String>,
    ) -> Vec<(String, String)> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty() {
            return Vec::new();
        }
        super::antigravity_transcript::resolve_subagent_children(
            &profile,
            parent_session,
            unbound,
            excluded,
        )
    }
    fn forks_at_message(&self, init: &InitializeInfo) -> bool {
        parse_version(init.agent_version.as_deref()).is_some_and(|v| v >= MESSAGE_FORK_RELEASE)
    }
    fn fork_at_message_meta(&self, message_id: &str) -> Option<Value> {
        let message_id = message_id.trim();
        (!message_id.is_empty())
            .then(|| json!({"jetbrains": {"air": {"fork": {"messageId": message_id}}}}))
    }
    fn subagent_report(&self, tool: &ToolState, caller_session: &str) -> Option<String> {
        antigravity_subagent::subagent_report(tool, caller_session)
    }
    fn subagent_message_recipients(&self, tool: &ToolState) -> Vec<String> {
        antigravity_subagent::message_recipients(tool)
    }
    fn subagent_child_record_len(&self, child_session: &str) -> Option<u64> {
        super::antigravity_transcript::child_record_len(&self.profile_key(), child_session)
    }
    fn idle_turn_settlement(&self) -> Option<IdleTurnSettlement> {
        Some(IdleTurnSettlement {
            after_schedule: IDLE_SETTLE_AFTER_SCHEDULE,
            after_silence: IDLE_SETTLE_AFTER_SILENCE,
        })
    }
    fn transcript_settlement(&self) -> Option<TranscriptSettlementPolicy> {
        Some(super::antigravity_transcript::default_settlement_policy())
    }
    fn session_transcript_baseline(
        &self,
        session_id: &str,
    ) -> Option<super::antigravity_transcript::TranscriptBaseline> {
        let profile = self.profile_key();
        if profile.as_os_str().is_empty()
            || !super::antigravity_transcript::is_valid_session_id(session_id)
        {
            return None;
        }
        Some(super::antigravity_transcript::read_session_baseline(
            &profile, session_id,
        ))
    }
    fn inspect_session_transcript(
        &self,
        session_id: &str,
        baseline: super::antigravity_transcript::TranscriptBaseline,
    ) -> Option<super::antigravity_transcript::TranscriptTurnState> {
        super::antigravity_transcript::inspect_session_turn(
            &self.profile_key(),
            session_id,
            baseline,
        )
    }
    fn is_turn_holding_schedule_tool(&self, tool: &ToolState) -> bool {
        antigravity_protocol::is_native_schedule_tool(tool)
    }
    fn background_command_task_id(&self, tool: &ToolState) -> Option<String> {
        antigravity_protocol::background_command_task_id(tool)
    }
    fn cleared_background_command_task_id(&self, tool: &ToolState) -> Option<String> {
        antigravity_protocol::cleared_background_command_task_id(tool)
    }
    fn ended_background_command_tasks(&self, text: &str) -> Vec<(String, BackgroundStatus)> {
        antigravity_protocol::ended_background_command_tasks(text)
    }
    /// v1 #3823 (GOAT 1 #3822): a `run_command` handed to a native background task keeps the
    /// run open after `end_turn` until the task reports (the driver holds it for background
    /// work on every flavor; subagents keep their own end, so finalize is not deferred for them).
    fn background_task_id(&self, tool: &ToolState) -> Option<String> {
        antigravity_protocol::background_task_id(tool)
    }
    fn background_task_completions(&self, tool: &ToolState) -> Vec<BackgroundMutation> {
        antigravity_protocol::background_task_completions(tool)
    }
    /// v1 #3823: a task report after the run ended asks for a continuation.
    fn is_wake_notification(&self, params: &Value) -> bool {
        antigravity_protocol::is_background_task_wake_notification(params)
    }
    fn stderr_line(&self, line: &str) -> StderrLine {
        self.stderr_line_with_secrets(line, &[])
    }
    fn stderr_line_with_secrets(&self, line: &str, extra_secrets: &[String]) -> StderrLine {
        match antigravity_auth::stderr_line(line) {
            StderrLine::Ignore => {
                super::antigravity_recovery::classify_stderr_line_with_secrets(line, extra_secrets)
            }
            StderrLine::Fail(msg) => {
                if super::antigravity_recovery::is_corrupted_thinking_signature_text(line) {
                    StderrLine::FailAndRetire(
                        "Antigravity hit a corrupted thinking signature in this session. The poisoned session was retired; send your message again to continue in a fresh session."
                            .to_owned(),
                    )
                } else {
                    StderrLine::Fail(crate::stderr::sanitize_error_text(&msg, extra_secrets))
                }
            }
            other => other,
        }
    }
    fn permission_disposition(&self, policy: &RuntimePolicy, request: &Value) -> Disposition {
        antigravity_protocol::permission_disposition(policy, request)
    }
    fn permission_request_action(&self, request: &Value) -> Option<ExtRequest> {
        antigravity_protocol::permission_question(request)
    }
    fn approval_options(&self, request: &Value) -> Vec<goat2_contracts::ApprovalOption> {
        antigravity_protocol::approval_options(request)
    }
    /// v1 `extractElicitationForm` (AntigravityAdapterV2.ts:312).
    fn extract_elicitation_form(&self, params: &Value) -> Option<NativeElicitationForm> {
        antigravity_protocol::elicitation_form(params)
    }
    /// v1 `sessionModeForPolicy` = `antigravityPermissionMode`; the `agy` CLI maps it onto its own
    /// modes (AntigravityDriver.ts:441-450).
    fn session_mode_for(&self, mode: RuntimeMode, modes: Option<&ModeState>) -> Option<String> {
        let permission = permission_mode(mode);
        Some(if self.is_cli() {
            cli_session_mode(permission, modes)
        } else {
            permission.to_owned()
        })
    }
    /// v1 `runtime.setMode(policyMode)` (adapter.ts:6114-6116).
    fn mode_write(&self, mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
        match self.session_mode_for(mode, context.modes) {
            Some(mode_id) => runtime_set_mode(&mode_id, context),
            None => ModeWrite::Keep,
        }
    }
    /// v1 `applyAntigravityAcpModelSelection` (:311-354) and the option loop: an explicit model is
    /// written even over a cold resume's default; "default" picks the configured default when the
    /// session offers it; an old family id is passed through unlisted; then the options that
    /// depend on the model (thinking level), against the options the model write returned.
    fn model_write(&self, selection: &ModelSelection, setup: &SessionSetup) -> ModelWrite {
        let options = &setup.config_options;
        let model = selection.model.trim();
        let explicit =
            !model.is_empty() && model != ANTIGRAVITY_DEFAULT_MODEL && model != "default";
        let option = model_option(options);
        if let Some(option) = option {
            let config_id = config_option_id(option).unwrap_or("model");
            let current = option
                .get("currentValue")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let listed = |value: &str| select_values(option).iter().any(|(v, _)| v == value);
            let resolved = if explicit {
                Some(model.to_owned())
            } else {
                match &self.default_model {
                    Some(default)
                        if listed(default) || legacy_family(options, default).is_some() =>
                    {
                        Some(default.clone())
                    }
                    _ => current.clone(),
                }
            };
            let mut writes = Vec::new();
            if let Some(resolved) = resolved
                && (explicit || Some(&resolved) != current.as_ref())
            {
                if !listed(&resolved) && legacy_family(options, &resolved).is_some() {
                    writes.push(ConfigWrite::new(config_id, resolved).allow_unlisted());
                } else if !listed(&resolved) {
                    return ModelWrite::Unavailable {
                        message: format!(
                            "Antigravity model '{resolved}' is unavailable for this Google account. Select an available model."
                        ),
                    };
                } else {
                    writes.push(ConfigWrite::new(config_id, resolved));
                }
            }
            writes.extend(selection_option_writes(selection, options, &[]));
            return if writes.is_empty() {
                ModelWrite::Keep
            } else {
                ModelWrite::ConfigOptions(writes)
            };
        }
        let dependent_writes = selection_option_writes(selection, options, &[]);
        if let Some(models) = &setup.models {
            let listed = |value: &str| models.available.iter().any(|(id, _, _)| id == value);
            let resolved = if explicit {
                Some(model.to_owned())
            } else {
                match &self.default_model {
                    Some(default) if listed(default) => Some(default.clone()),
                    _ => None,
                }
            };
            if let Some(resolved) = resolved {
                if !models.available.is_empty() && !listed(&resolved) {
                    return ModelWrite::Unavailable {
                        message: format!(
                            "Antigravity model '{resolved}' is unavailable for this Google account. Select an available model."
                        ),
                    };
                }
                if explicit || resolved != models.current_model_id {
                    let set_model = ModelWrite::SetModel {
                        model_id: resolved,
                        meta: None,
                    };
                    return if dependent_writes.is_empty() {
                        set_model
                    } else {
                        ModelWrite::Sequence(vec![
                            set_model,
                            ModelWrite::ConfigOptions(dependent_writes),
                        ])
                    };
                }
            }
        }
        if dependent_writes.is_empty() {
            ModelWrite::Keep
        } else {
            ModelWrite::ConfigOptions(dependent_writes)
        }
    }
    fn supports_image_prompts(&self, _init: &InitializeInfo) -> bool {
        true
    }
    /// v1 `clientFileSystem.readTextFile` (AntigravityAdapterV2.ts:154-155, 176-196, 294-302,
    /// #48738): the thread's folder, added workspace folders (`extra_roots`), and the attachments
    /// (each attached file, not its folder: GOAT 2's `blobs/` also holds message bodies and tool
    /// output); a served read completes its tool call.
    fn read_text_file(
        &self,
        request: &Value,
        cwd: Option<&str>,
        extra_roots: &[PathBuf],
        attachments: &[PathBuf],
    ) -> Option<ClientRead> {
        let roots = client_file_roots(
            cwd,
            extra_roots,
            self.attachments_dir.as_deref(),
            attachments,
        );
        let response = antigravity_files::read_client_text_file(&roots, request);
        let session = request
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let path = request
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let served = self.with_session(&session, |s| s.reads.attempted(path, response.is_ok()));
        let events = served
            .map(|tool_call_id| {
                FlavorEvent::SessionUpdate(json!({
                    "sessionId": session,
                    "update": {"sessionUpdate": "tool_call_update", "toolCallId": tool_call_id, "status": "completed"}
                }))
            })
            .into_iter()
            .collect();
        Some(ClientRead { response, events })
    }
    fn prompt_sent(&self, session_id: &str) {
        self.with_session(session_id, |s| s.reads.reset());
    }
    fn builtin_mcp_meta(&self) -> Option<serde_json::Map<String, Value>> {
        let mut antigravity = serde_json::Map::new();
        antigravity.insert("forceAllToolsEager".into(), Value::Bool(true));
        let mut meta = serde_json::Map::new();
        meta.insert("antigravity".into(), Value::Object(antigravity));
        Some(meta)
    }
    fn prompt_attachment_blocks(
        &self,
        init: &InitializeInfo,
        config_options: &[Value],
        models: Option<&crate::wire::ModelState>,
        attachments: &[PromptAttachment<'_>],
    ) -> Option<Result<Vec<Value>, String>> {
        let current = model_option(config_options)
            .and_then(|option| {
                let id = option.get("currentValue")?.as_str()?;
                let name = select_values(option)
                    .into_iter()
                    .find(|(value, _)| value == id)
                    .map(|(_, name)| name);
                Some((id.to_owned(), name))
            })
            .or_else(|| {
                let models = models?;
                let id = models.current_model_id.trim();
                if id.is_empty() {
                    return None;
                }
                let name = models
                    .available
                    .iter()
                    .find(|(value, _, _)| value == id)
                    .map(|(_, name, _)| name.clone());
                Some((id.to_owned(), name))
            });
        Some(antigravity_prompt::attachment_blocks(
            init,
            current
                .as_ref()
                .map(|(id, name)| (id.as_str(), name.as_deref())),
            attachments,
            cfg!(windows),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ProviderOptionSelection;

    fn setup() -> SessionSetup {
        SessionSetup {
            config_options: vec![
                json!({"id":"model", "type":"select", "category":"model", "currentValue":"gemini-3.8-flash", "options":[{"value":"gemini-3.8-flash", "name":"Flash"}, {"value":"gemini-3.8-pro", "name":"Pro"}]}),
                json!({"id":"thought_level", "type":"select", "category":"thought_level", "currentValue":"high", "options":[{"value":"low"}, {"value":"high"}]}),
            ],
            ..Default::default()
        }
    }

    fn selection(model: &str) -> ModelSelection {
        ModelSelection {
            instance_id: "agy".into(),
            model: model.into(),
            options: None,
        }
    }

    #[test]
    fn model_selection_writes_listed_legacy_and_dependent_options() {
        let a = Antigravity::default();
        assert_eq!(
            a.model_write(&selection("gemini-3.8-pro"), &setup()),
            ModelWrite::ConfigOptions(vec![ConfigWrite::new("model", "gemini-3.8-pro")])
        );
        assert_eq!(
            a.model_write(&selection("gemini-3.8-flash-high"), &setup()),
            ModelWrite::ConfigOptions(vec![
                ConfigWrite::new("model", "gemini-3.8-flash-high").allow_unlisted()
            ])
        );
        assert!(matches!(
            a.model_write(&selection("claude-x"), &setup()),
            ModelWrite::Unavailable { message } if message == "Antigravity model 'claude-x' is unavailable for this Google account. Select an available model."
        ));
        assert_eq!(
            a.model_write(&selection(ANTIGRAVITY_DEFAULT_MODEL), &setup()),
            ModelWrite::Keep
        );
        let with_default = Antigravity {
            default_model: Some("gemini-3.8-pro".into()),
            ..Default::default()
        };
        assert_eq!(
            with_default.model_write(&selection("default"), &setup()),
            ModelWrite::ConfigOptions(vec![ConfigWrite::new("model", "gemini-3.8-pro")])
        );
        let mut thinking = selection("gemini-3.8-pro");
        thinking.options = Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("low".into()),
        }]);
        assert_eq!(
            a.model_write(&thinking, &setup()),
            ModelWrite::ConfigOptions(vec![
                ConfigWrite::new("model", "gemini-3.8-pro"),
                ConfigWrite::new("thought_level", "low").optional()
            ])
        );
    }

    #[test]
    fn harness_takes_permission_modes_and_the_cli_its_own() {
        let modes = ModeState {
            current_mode_id: "default".into(),
            available: vec![("default".into(), "Default".into())],
        };
        let harness = Antigravity::default();
        assert_eq!(
            harness
                .session_mode_for(RuntimeMode::FullAccess, Some(&modes))
                .as_deref(),
            Some("yolo")
        );
        let cli = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation {
                    executable_path: "agy".into(),
                    harness_path: None,
                    version: Some("1.5.1".into()),
                    managed: false,
                },
                profile: AntigravityProfile::new(std::path::Path::new("/p"), String::new()),
                runtime_temp_directory: None,
                base_env: Some(HashMap::new()),
            }),
            ..Default::default()
        };
        for mode in [
            RuntimeMode::FullAccess,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
        ] {
            assert_eq!(
                cli.session_mode_for(mode, Some(&modes)).as_deref(),
                Some("default")
            );
        }
        assert_eq!(
            runtime_mode_for_session_mode("auto_edit"),
            Some(RuntimeMode::AutoAcceptEdits)
        );
        let config = [
            json!({"id":"mode", "category":"mode", "type":"select", "currentValue":"default", "options":[{"value":"default"},{"value":"yolo"}]}),
        ];
        let context = ModeContext {
            modes: Some(&modes),
            config_options: &config,
            first_write: true,
            before_full_access: None,
        };
        assert_eq!(
            harness.mode_write(RuntimeMode::FullAccess, &context),
            ModeWrite::Config(ConfigWrite::new("mode", "yolo"))
        );
        assert_eq!(
            harness.mode_write(RuntimeMode::ApprovalRequired, &context),
            ModeWrite::Keep
        );
    }

    /// The refusal reaches the thread log as the run's failure reason: a home path in it is written
    /// as ~ (round 7 part 5a.1; v1 AntigravityDriver.ts:408-427 prints the whole path).
    #[test]
    fn the_runtime_refusal_hides_the_home_directory() {
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation {
                    executable_path: "/Users/alice/.local/bin/agy".into(),
                    harness_path: None,
                    version: None,
                    managed: false,
                },
                profile: AntigravityProfile::new(std::path::Path::new("/p"), String::new()),
                runtime_temp_directory: None,
                base_env: Some([("HOME".to_owned(), "/Users/alice".to_owned())].into()),
            }),
            ..Default::default()
        };
        let init = InitializeInfo {
            agent_version: Some("1.4.3".into()),
            ..Default::default()
        };
        let refusal = flavor.initialize_refusal(&init).unwrap();
        assert!(refusal.contains("~/.local/bin/agy"), "{refusal}");
        assert!(!refusal.contains("/Users/alice"), "{refusal}");
    }

    /// Round 7 part 5a.2: a released session's repairs are forgotten, and the agent cannot grow
    /// the map past its bound.
    #[test]
    fn session_repairs_are_released_and_bounded() {
        let flavor = Antigravity::default();
        flavor.with_session("s1", |_| ());
        flavor.release_runtime("s1");
        assert!(flavor.sessions.0.lock().unwrap().is_empty());
        for i in 0..200 {
            flavor.with_session(&format!("s{i}"), |_| ());
        }
        assert_eq!(
            flavor.sessions.0.lock().unwrap().len(),
            MAX_TRACKED_SESSIONS
        );
    }

    /// Round 7 part 5a.6: Debug of the flavor leaves the inherited environment's values out.
    #[test]
    fn debug_leaves_the_base_environment_values_out() {
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation {
                    executable_path: "agy".into(),
                    harness_path: None,
                    version: None,
                    managed: false,
                },
                profile: AntigravityProfile::new(std::path::Path::new("/p"), String::new()),
                runtime_temp_directory: None,
                base_env: Some(
                    [(
                        "OPENAI_API_KEY".to_owned(),
                        "sk-distinctive-value".to_owned(),
                    )]
                    .into(),
                ),
            }),
            ..Default::default()
        };
        let debug = format!("{flavor:?}");
        assert!(debug.contains("OPENAI_API_KEY"), "{debug}");
        assert!(!debug.contains("sk-distinctive-value"), "{debug}");
    }

    #[test]
    fn versions_and_metadata() {
        assert_eq!(parse_version(Some("agy_acp_server_1.4.3")), Some((1, 4, 3)));
        assert_eq!(parse_version(Some("v1.5.0-rc1")), Some((1, 5, 0)));
        assert_eq!(parse_version(Some("dev")), None);
        assert!(serves_goat("dev") && serves_goat("1.5.1") && !serves_goat("1.5.0"));
        let old = InitializeInfo {
            agent_version: Some("1.4.3".into()),
            ..Default::default()
        };
        assert_eq!(
            Antigravity::default()
                .session_meta(&old, Some("x"))
                .unwrap()["antigravity"],
            json!({"disabledTools":["run_workflow","schedule"],"eagerMcpServers":["goat"]})
        );
        let advertised = InitializeInfo {
            agent_version: Some("1.6.0".into()),
            capabilities_meta: Some(json!({"antigravity": {"systemPrompt": {"append": true}}})),
            ..Default::default()
        };
        assert_eq!(
            Antigravity::default()
                .session_meta(&advertised, Some("x"))
                .unwrap()["antigravity"],
            json!({"disabledTools":["schedule"],"eagerMcpServers":["goat"],"systemPrompt":{"append":"x"}})
        );
        assert!(Antigravity::default().instructions_in_session_meta(&advertised));
        assert!(Antigravity::default().steers_with_prompt(&advertised));
        assert!(!Antigravity::default().client_capabilities().write_text_file);
        assert_eq!(
            Antigravity::default().idle_turn_settlement(),
            Some(IdleTurnSettlement {
                after_schedule: Duration::from_secs(2 * 60),
                after_silence: Duration::from_secs(15 * 60),
            })
        );
        assert!(Antigravity::default().restart_after_interrupt());
        assert_eq!(
            Antigravity::default().resume_method(),
            Some(ResumeMethod::Resume)
        );
        assert_eq!(
            Antigravity::default().transcript_settlement(),
            Some(TranscriptSettlementPolicy {
                settle_delay: Duration::from_secs(3),
                poll_interval: Duration::from_secs(10),
                ceiling: Duration::from_secs(30),
            })
        );
        assert_eq!(
            Antigravity::default().builtin_mcp_meta().map(Value::Object),
            Some(json!({"antigravity": {"forceAllToolsEager": true}}))
        );
    }

    #[test]
    fn model_write_supports_category_model_and_setup_models_fallback() {
        let a = Antigravity::default();
        let by_category = SessionSetup {
            config_options: vec![json!({
                "id": "primary_model",
                "type": "select",
                "category": "model",
                "currentValue": "gemini-4-neon",
                "options": [
                    {"value": "gemini-4-neon", "name": "Gemini 4 Neon"},
                    {"value": "gemini-4-carbon", "name": "Gemini 4 Carbon"}
                ]
            })],
            ..Default::default()
        };
        assert_eq!(
            a.model_write(&selection("gemini-4-carbon"), &by_category),
            ModelWrite::ConfigOptions(vec![ConfigWrite::new("primary_model", "gemini-4-carbon")])
        );
        assert_eq!(
            a.model_write(&selection("gemini-4-neon"), &by_category),
            ModelWrite::ConfigOptions(vec![ConfigWrite::new("primary_model", "gemini-4-neon")])
        );

        let models_only = SessionSetup {
            config_options: vec![json!({
                "id": "thought_level",
                "type": "select",
                "category": "thought_level",
                "currentValue": "xhigh",
                "options": [{"value": "high"}, {"value": "xhigh"}]
            })],
            models: Some(crate::wire::ModelState {
                current_model_id: "gemini-4-neon".into(),
                available: vec![
                    ("gemini-4-neon".into(), "Gemini 4 Neon".into(), None),
                    ("gemini-4-carbon".into(), "Gemini 4 Carbon".into(), None),
                ],
            }),
            ..Default::default()
        };
        let mut sel = selection("gemini-4-carbon");
        sel.options = Some(vec![ProviderOptionSelection {
            id: "thought_level".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }]);
        assert_eq!(
            a.model_write(&sel, &models_only),
            ModelWrite::Sequence(vec![
                ModelWrite::SetModel {
                    model_id: "gemini-4-carbon".into(),
                    meta: None,
                },
                ModelWrite::ConfigOptions(vec![
                    ConfigWrite::new("thought_level", "high").optional()
                ]),
            ])
        );
    }
}
