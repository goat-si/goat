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
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_contracts::{
    EngineDriver, ModelSelection, ProviderCapabilities, ProviderOptionSelectionValue, RuntimeMode,
};
use goat2_engine_api::{EngineError, SessionSpec};
use regex::Regex;
use serde_json::{Map, Value, json};

use super::antigravity_account::{AntigravityAccounts, PromptMedia};
use super::antigravity_auth::{
    self, ANTIGRAVITY_SIGN_IN_REQUIRED_MESSAGE, AntigravityAuthConfig, AntigravityProfile,
    REMOVED_ENVIRONMENT_KEYS,
};
use super::{
    antigravity_disposable, antigravity_files, antigravity_fork_source, antigravity_prompt,
    antigravity_protocol, antigravity_recovery, antigravity_subagent,
};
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
/// v1 `ACP_SESSION_MODE_OPTION_ID`: a picked session mode, written apart from config options. Saved
/// selections can hold the id of an earlier build.
fn is_session_mode_option(id: &str) -> bool {
    id == crate::probe::models::ACP_SESSION_MODE_OPTION_ID
        || id == crate::probe::models::LEGACY_ACP_SESSION_MODE_OPTION_ID
}
/// v1 `PROMPT_STEERING_RELEASE` (AntigravityAcpSupport.ts:102-103): 1.5.0 steers with the next
/// prompt; the 1.4 harness queues it.
const PROMPT_STEERING_RELEASE: (u64, u64, u64) = (1, 5, 0);
/// v1 `OPEN_MODEL_ACCESS_RELEASE` (:100-101): 1.5.1 offers every model to every ACP client.
pub const OPEN_MODEL_ACCESS_RELEASE: (u64, u64, u64) = (1, 5, 1);
/// The release whose ACP server tags message and thought chunks with a step `messageId` and
/// forks a session at one (`session/fork` with `_meta.jetbrains.air.fork.messageId`; an
/// unknown or malformed id answers -32602).
pub const MESSAGE_FORK_RELEASE: (u64, u64, u64) = (1, 5, 28);
/// The oldest `agy` whose `acp --help` was seen to list `--disable-telemetry`. An older or unknown
/// version may refuse to start with it. Turning telemetry off is not proof that Google does not
/// train on the data, so the AI-transfer policy does not look at it.
const DISABLE_TELEMETRY_RELEASE: (u64, u64, u64) = (1, 6, 3);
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

/// v1 `antigravitySessionMode` (:202-211): the `agy` CLI has `default` and maybe `auto`. Newer ones
/// also offer their own auto-accept edits mode, `accept-edits`.
pub fn cli_session_mode(mode_id: &str, modes: Option<&ModeState>) -> String {
    let offers = |id: &str| modes.is_some_and(|m| m.has(id));
    match mode_id {
        "auto" if offers("auto") => "auto".into(),
        "auto_edit" if offers("accept-edits") => "accept-edits".into(),
        "auto_edit" if offers("auto_edit") => "auto_edit".into(),
        "auto" | "yolo" | "auto_edit" => "default".into(),
        other => other.into(),
    }
}

/// v1 `antigravityRuntimeModeForSessionMode` (:250-263).
pub fn runtime_mode_for_session_mode(mode_id: &str) -> Option<RuntimeMode> {
    match mode_id {
        "yolo" => Some(RuntimeMode::FullAccess),
        "auto_edit" | "accept-edits" => Some(RuntimeMode::AutoAcceptEdits),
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

    /// This instance's temp folders in GOAT's data, when its program no longer uses them: older
    /// versions made them the native program's `TMPDIR`.
    fn unused_temp_folders(&self) -> Vec<PathBuf> {
        let Some(launch) = self.launch.as_ref().filter(|_| self.is_cli()) else {
            return Vec::new();
        };
        let shared = launch.runtime_temp_directory.clone().filter(|folder| {
            let name = |path: &std::path::Path| {
                path.file_name().and_then(|n| n.to_str().map(str::to_owned))
            };
            folder.parent().and_then(name).as_deref() == Some("antigravity-tmp")
                && name(folder).is_some_and(|key| {
                    key.len() == 12 && key.bytes().all(|b| b.is_ascii_hexdigit())
                })
        });
        std::iter::once(launch.profile.temp_directory.clone())
            .chain(shared)
            .collect()
    }

    fn runtime_version(&self) -> Option<&str> {
        self.launch
            .as_ref()
            .and_then(|l| l.installation.version.as_deref())
    }

    /// The open sessions' repairs. They only correct how reads and plans are shown, so a panic
    /// while they were locked does not stop the next update.
    fn locked_sessions(&self) -> MutexGuard<'_, HashMap<String, SessionRepairs>> {
        self.sessions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn with_session<T>(&self, session_id: &str, f: impl FnOnce(&mut SessionRepairs) -> T) -> T {
        let mut sessions = self.locked_sessions();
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
            !is_session_mode_option(&option.id) && !owned.contains(&option.id.as_str())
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

#[path = "antigravity_flavor.rs"]
mod flavor_impl;
#[path = "antigravity_launch.rs"]
mod launch;

#[cfg(test)]
#[path = "antigravity_tests.rs"]
mod tests;
