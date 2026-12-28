//! The control registry: every host setting and every control action, with who may change it and how risky the change
//! is, and the typed plan ([ActionPlan]) agents send to `control.plan` and `control.run`.
//!
//! This is the only list of who may write a setting. The host allowlists read it, and
//! `packages/contracts/src/agentSurface/settingsAccess.ts` is checked against it through
//! `goat2SettingsAccess.json`. A new [crate::HostSettings] field fails `tests/control_registry.rs` until it has an
//! entry here.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{ClientFrame, HostSettings, MachineRef};

/// The only plan schema this build reads.
pub const ACTION_PLAN_SCHEMA: u16 = 1;
/// The most steps one plan may hold.
pub const MAX_PLAN_STEPS: usize = 64;
/// The most steps that may run at the same time.
pub const MAX_PLAN_PARALLEL: u8 = 4;
/// The most bytes a plan may take as JSON.
pub const MAX_PLAN_BYTES: usize = 64 * 1024;
const MAX_STEP_ID_BYTES: usize = 64;
const MAX_NAME_UTF16: usize = 256;
const PLAN_HASH_DOMAIN: &[u8] = b"goat2.control.plan/1\0";

/// How much a change can hurt, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ControlRiskClass {
    /// Runs directly, behind the usual `settings.write` authorization.
    R0Routine,
    /// A person's own choice.
    R1Person,
    /// Widens access, spends money, or moves data or secrets.
    R2Sensitive,
    /// Deletes something that cannot be brought back.
    R3Destructive,
    /// Decides whom this machine trusts. No plan can carry it.
    R4TrustRoot,
}

/// Whether the risk depends on the new value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlDirectionSensitivity {
    /// Every value has the same risk.
    Fixed,
    /// Turning it on widens access and has this risk. Turning it off has the control's own risk.
    OnExpands(ControlRiskClass),
    /// Turning it off widens access and has this risk. Turning it on has the control's own risk.
    OffExpands(ControlRiskClass),
}

/// What a control acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlScope {
    Setting,
    Provider,
    Mcp,
    Machine,
    Bot,
    Thread,
    Storage,
    Secret,
}

/// Who changes a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAccess {
    /// An agent may write it with `environment.settings_update` and read its value.
    Agent,
    /// A person decides. Its value is never shown to an agent.
    Person,
    /// The host reports it; nobody writes it.
    ReadOnly,
}

/// How a change reaches the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlWrite {
    /// A field of `ClientFrame::UpdateSettings` with the same name.
    UpdateSettings,
    /// Another way, named here. A plan cannot carry it.
    Dedicated(&'static str),
    /// Its own `ClientFrame`, whose `type` is the control's id.
    Frame,
    /// Nothing writes it.
    Never,
}

/// One control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlDescriptor {
    /// The `HostSettings` key, or the `type` of the `ClientFrame`.
    pub id: &'static str,
    pub scope: ControlScope,
    pub access: ControlAccess,
    /// The risk of a change that does not widen access.
    pub risk: ControlRiskClass,
    pub direction: ControlDirectionSensitivity,
    pub write: ControlWrite,
    /// A dry run can show what would change.
    pub previewable: bool,
    /// The result can be read back.
    pub verifiable: bool,
    /// The change can be reversed.
    pub undoable: bool,
    /// Why only this machine can change it, when that is so.
    pub local_only_reason: Option<&'static str>,
    /// What an action does. None for settings, whose text is in the host's settings schema.
    pub summary: Option<&'static str>,
}

impl ControlDescriptor {
    /// The risk of setting `value`, and whether that widens access. A value that is not a boolean on a control that
    /// depends on one counts as widening.
    pub fn risk_for(&self, value: &Value) -> (ControlRiskClass, bool) {
        let (widening, widened) = match self.direction {
            ControlDirectionSensitivity::Fixed => return (self.risk, false),
            ControlDirectionSensitivity::OnExpands(risk) => (risk, value != &Value::Bool(false)),
            ControlDirectionSensitivity::OffExpands(risk) => (risk, value != &Value::Bool(true)),
        };
        if widened {
            (widening.max(self.risk), true)
        } else {
            (self.risk, false)
        }
    }

    pub fn is_setting(&self) -> bool {
        self.scope == ControlScope::Setting
    }

    const fn dedicated(mut self, how: &'static str) -> Self {
        self.write = ControlWrite::Dedicated(how);
        self.undoable = false;
        self
    }

    const fn local_only(mut self, reason: &'static str) -> Self {
        self.local_only_reason = Some(reason);
        self
    }

    const fn irreversible(mut self) -> Self {
        self.undoable = false;
        self
    }
}

use ControlDirectionSensitivity::{Fixed, OffExpands, OnExpands};
use ControlRiskClass::{R0Routine, R1Person, R2Sensitive, R3Destructive, R4TrustRoot};

const fn setting(
    id: &'static str,
    access: ControlAccess,
    risk: ControlRiskClass,
    direction: ControlDirectionSensitivity,
) -> ControlDescriptor {
    ControlDescriptor {
        id,
        scope: ControlScope::Setting,
        access,
        risk,
        direction,
        write: ControlWrite::UpdateSettings,
        previewable: true,
        verifiable: true,
        undoable: true,
        local_only_reason: None,
        summary: None,
    }
}

const fn agent(id: &'static str) -> ControlDescriptor {
    setting(id, ControlAccess::Agent, R0Routine, Fixed)
}

const fn person(id: &'static str) -> ControlDescriptor {
    setting(id, ControlAccess::Person, R1Person, Fixed)
}

const fn sensitive(id: &'static str) -> ControlDescriptor {
    setting(id, ControlAccess::Person, R2Sensitive, Fixed)
}

/// A person's switch whose "on" widens access.
const fn on_widens(id: &'static str) -> ControlDescriptor {
    setting(id, ControlAccess::Person, R1Person, OnExpands(R2Sensitive))
}

/// A person's switch whose "off" widens access.
const fn off_widens(id: &'static str) -> ControlDescriptor {
    setting(id, ControlAccess::Person, R1Person, OffExpands(R2Sensitive))
}

const fn action(
    id: &'static str,
    scope: ControlScope,
    risk: ControlRiskClass,
    summary: &'static str,
) -> ControlDescriptor {
    ControlDescriptor {
        id,
        scope,
        access: ControlAccess::Person,
        risk,
        direction: Fixed,
        write: ControlWrite::Frame,
        previewable: false,
        verifiable: false,
        undoable: false,
        local_only_reason: None,
        summary: Some(summary),
    }
}

const ROUTING_ENDPOINT: &str = "Settings > Fleet on that machine";
const ROUTING_LOCAL: &str = "Only the routing endpoint of the machine itself changes it.";

/// Every control: settings in the order `environment.settings_read` lists them, then actions.
pub const CONTROL_REGISTRY: &[ControlDescriptor] = &[
    person("driverDefaultAccounts"),
    person("providerAccountOrder"),
    person("pausedAccounts"),
    person("automaticAccountSwitching"),
    off_widens("excludeApiKeysFromAutoSwitch"),
    on_widens("codexAllowExtraCredits"),
    person("runningSessionSwitchPolicy"),
    on_widens("claudeOAuthUsageChecks"),
    person("defaultExecutionMachine"),
    person("pullRequestWatchPolicy"),
    person("githubAccountChoices"),
    // An agent may turn computer use off; only a person turns it on (#4146).
    setting(
        "computerUseEnabled",
        ControlAccess::Agent,
        R0Routine,
        OnExpands(R2Sensitive),
    ),
    off_widens("cuaStrictInputGuards"),
    on_widens("enableComputerScreenCapture"),
    // Asking the person before outside actions is always safe to turn on.
    setting(
        "finalConfirm",
        ControlAccess::Person,
        R0Routine,
        OffExpands(R2Sensitive),
    ),
    off_widens("vaultFenceEnabled"),
    agent("promptSuggestions"),
    on_widens("enableAgentBrowserAccess"),
    sensitive("blockedBrowserHosts"),
    sensitive("browserCaptureRedaction"),
    agent("newWorktreesStartFromOrigin"),
    agent("textGenerationModelSelection"),
    agent("sourceControlWritingStyle"),
    agent("sourceControlCustomInstructions"),
    agent("followChangeRequestTemplates"),
    agent("threadTitleInstructions"),
    agent("disabledGlobalSkills"),
    agent("disabledBuiltInSkills"),
    agent("agentToolListing"),
    agent("mcpLazyStartServers"),
    agent("mcpEagerServers"),
    agent("storageCleanup"),
    agent("worktreeCleanup"),
    agent("snoozePresets"),
    agent("snoozeLimitedThreads"),
    agent("autoResumeLimitedThreads"),
    agent("automaticGitFetchInterval"),
    agent("sidebarAutoSettleOnMerge"),
    agent("sidebarAutoSettleKeepPullRequests"),
    sensitive("mcpServers").dedicated("Settings > Skills & MCP"),
    person("goatBotAlerts"),
    person("keepAwakeWhileAgentsWork"),
    person("artifactStorageLimitGiB"),
    person("projectServerIdleMinutes"),
    person("projectServerMaxPerProject"),
    person("projectServerMaxGlobal"),
    person("projectServerMemoryCapMiB"),
    person("keepAwakeDisplay"),
    on_widens("hubStandbyReplication"),
    sensitive("hubStandbyMachines"),
    on_widens("lanConnections"),
    sensitive("directMode"),
    sensitive("publicWebhookBaseUrl"),
    person("automaticRuntimeUpdates"),
    person("automaticServerUpdates"),
    person("automaticUpdateWindow"),
    on_widens("enableAgentThemeWrites"),
    person("showAgentCursor"),
    person("cursorNameLabel"),
    person("cursorWindowBorder"),
    on_widens("memoryEnabled"),
    on_widens("memorySyncEnabled"),
    // A shorter retention deletes daily memory for good.
    setting(
        "memoryEpisodicRetention",
        ControlAccess::Person,
        R3Destructive,
        Fixed,
    )
    .irreversible(),
    on_widens("memoryDreamEnabled"),
    off_widens("memoryDreamRequireL1Approval"),
    sensitive("memoryDreamModel"),
    sensitive("memoryDreamAuthorizedProviders"),
    person("memorySemanticEnabled"),
    on_widens("tailscaleProxyRouting")
        .dedicated(ROUTING_ENDPOINT)
        .local_only(ROUTING_LOCAL),
    on_widens("cliProxyEnabled")
        .dedicated(ROUTING_ENDPOINT)
        .local_only(ROUTING_LOCAL),
    sensitive("cliProxyEndpoint")
        .dedicated(ROUTING_ENDPOINT)
        .local_only(ROUTING_LOCAL),
    person("providerOrder"),
    person("modelFavorites").dedicated("the star in the model picker"),
    sensitive("remoteLiveAccess"),
    sensitive("notifications"),
    sensitive("proactiveBot"),
    sensitive("allowedModelProviders"),
    ControlDescriptor {
        write: ControlWrite::Never,
        undoable: false,
        ..setting(
            "pullRequestWatchPolicySupported",
            ControlAccess::ReadOnly,
            R0Routine,
            Fixed,
        )
    },
    // Providers and accounts.
    action(
        "set_provider_instance",
        ControlScope::Provider,
        R2Sensitive,
        "Add or change a provider account.",
    ),
    action(
        "delete_provider_instance",
        ControlScope::Provider,
        R3Destructive,
        "Remove a provider account and its credentials.",
    ),
    action(
        "patch_provider_accounts",
        ControlScope::Provider,
        R1Person,
        "Choose, order, name or pause a provider's accounts.",
    ),
    action(
        "provider_install_start",
        ControlScope::Provider,
        R1Person,
        "Install a provider's command-line tool.",
    ),
    action(
        "provider_install_remove",
        ControlScope::Provider,
        R3Destructive,
        "Remove a provider's command-line tool.",
    ),
    action(
        "update_provider",
        ControlScope::Provider,
        R1Person,
        "Update a provider's command-line tool.",
    ),
    action(
        "provider_auth_start",
        ControlScope::Provider,
        R2Sensitive,
        "Sign in to a provider account.",
    ),
    action(
        "provider_auth_logout",
        ControlScope::Provider,
        R3Destructive,
        "Sign out of a provider account.",
    ),
    // MCP servers.
    action(
        "upsert_mcp_server",
        ControlScope::Mcp,
        R2Sensitive,
        "Add or change an MCP server.",
    ),
    action(
        "patch_mcp_server",
        ControlScope::Mcp,
        R2Sensitive,
        "Change part of an MCP server.",
    ),
    action(
        "remove_mcp_server",
        ControlScope::Mcp,
        R3Destructive,
        "Remove an MCP server and its stored secrets.",
    ),
    // Machines and trust.
    action(
        "set_machine_enabled",
        ControlScope::Machine,
        R1Person,
        "Turn a linked machine on or off in GOAT.",
    ),
    action(
        "forget_machine",
        ControlScope::Machine,
        R3Destructive,
        "Unlink a machine.",
    ),
    action(
        "fleet_routing",
        ControlScope::Machine,
        R2Sensitive,
        "Change how model requests are routed between machines.",
    ),
    action(
        "fleet_update_apply",
        ControlScope::Machine,
        R2Sensitive,
        "Update GOAT on linked machines.",
    ),
    action(
        "device_settings",
        ControlScope::Machine,
        R2Sensitive,
        "Change a machine's device settings.",
    ),
    action(
        "computer_use_install_driver",
        ControlScope::Machine,
        R2Sensitive,
        "Install the computer use driver.",
    ),
    action(
        "remove_phones",
        ControlScope::Machine,
        R3Destructive,
        "Unpair phones.",
    ),
    action(
        "ssh_connect",
        ControlScope::Machine,
        R4TrustRoot,
        "Link a machine over SSH.",
    ),
    action(
        "trust_machine",
        ControlScope::Machine,
        R4TrustRoot,
        "Trust a machine's identity.",
    ),
    action(
        "create_phone_invite",
        ControlScope::Machine,
        R4TrustRoot,
        "Create a phone pairing invitation.",
    ),
    action(
        "answer_phone_pairing",
        ControlScope::Machine,
        R4TrustRoot,
        "Accept or refuse a phone that wants to pair.",
    ),
    action(
        "machine_invite_create",
        ControlScope::Machine,
        R4TrustRoot,
        "Create an invitation that links a machine.",
    ),
    action(
        "machine_join_invite",
        ControlScope::Machine,
        R4TrustRoot,
        "Join another machine's mesh.",
    ),
    action(
        "code_join_answer",
        ControlScope::Machine,
        R4TrustRoot,
        "Accept or refuse a machine that joins with a code.",
    ),
    action(
        "account_join_answer",
        ControlScope::Machine,
        R4TrustRoot,
        "Accept or refuse a machine that joins with an account.",
    ),
    action(
        "identity_set",
        ControlScope::Machine,
        R4TrustRoot,
        "Change the identity this machine trusts.",
    ),
    // Secrets.
    action(
        "create_secret",
        ControlScope::Secret,
        R4TrustRoot,
        "Save a secret in the Vault.",
    ),
    action(
        "rotate_secret",
        ControlScope::Secret,
        R4TrustRoot,
        "Replace a saved secret.",
    ),
    action(
        "revoke_secret",
        ControlScope::Secret,
        R3Destructive,
        "Delete a saved secret.",
    ),
    // Bots, threads and storage.
    action(
        "delete_bot",
        ControlScope::Bot,
        R3Destructive,
        "Delete a bot.",
    ),
    action(
        "reset_bot_memory",
        ControlScope::Bot,
        R3Destructive,
        "Erase a bot's memory.",
    ),
    action(
        "delete_thread",
        ControlScope::Thread,
        R3Destructive,
        "Delete a thread.",
    ),
    action(
        "purge_delete_receipt",
        ControlScope::Thread,
        R3Destructive,
        "Erase a deleted thread for good.",
    ),
    action(
        "remove_worktree",
        ControlScope::Storage,
        R3Destructive,
        "Remove a worktree.",
    ),
    action(
        "run_storage_cleanup",
        ControlScope::Storage,
        R3Destructive,
        "Delete files GOAT no longer needs.",
    ),
];

/// The control with this id.
pub fn control(id: &str) -> Option<&'static ControlDescriptor> {
    CONTROL_REGISTRY.iter().find(|control| control.id == id)
}

/// The actions a [ControlAction] can stand for, besides settings.
pub const PLANNABLE_ACTIONS: &[&str] = &[
    "set_provider_instance",
    "patch_provider_accounts",
    "set_machine_enabled",
    "forget_machine",
    "remove_mcp_server",
    "delete_provider_instance",
    "delete_bot",
    "delete_thread",
];

/// The settings somebody may write, in listing order.
pub fn setting_controls() -> impl Iterator<Item = &'static ControlDescriptor> {
    CONTROL_REGISTRY
        .iter()
        .filter(|control| control.is_setting() && control.access != ControlAccess::ReadOnly)
}

/// Why a plan is refused. The message never repeats a value from the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Schema,
    StepCount,
    MaxParallel,
    TooLarge,
    StepId,
    Host(String),
    Name(&'static str),
    UnknownSetting,
    NotWritable { id: &'static str, how: &'static str },
    Value(&'static str),
    DuplicateTarget(&'static str),
    TrustRoot(&'static str),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema => write!(f, "schema must be {ACTION_PLAN_SCHEMA}"),
            Self::StepCount => write!(f, "steps must hold 1 to {MAX_PLAN_STEPS} steps"),
            Self::MaxParallel => write!(f, "maxParallel must be 1 to {MAX_PLAN_PARALLEL}"),
            Self::TooLarge => write!(f, "the plan is larger than {MAX_PLAN_BYTES} bytes"),
            Self::StepId => write!(
                f,
                "every step needs its own id of 1 to {MAX_STEP_ID_BYTES} letters, digits, '.', '_' or '-'"
            ),
            Self::Host(step) => write!(f, "step '{step}' names no valid host"),
            Self::Name(field) => write!(
                f,
                "{field} must be 1 to {MAX_NAME_UTF16} characters without control characters"
            ),
            Self::UnknownSetting => write!(f, "no such setting; find its key with control.find"),
            Self::NotWritable { id, how } => {
                write!(
                    f,
                    "'{id}' cannot be part of a plan; it is changed with {how}"
                )
            }
            Self::Value(id) => write!(f, "the value for '{id}' does not fit that setting"),
            Self::DuplicateTarget(id) => write!(
                f,
                "two steps change '{id}' on the same machine; keep one of them"
            ),
            Self::TrustRoot(id) => write!(
                f,
                "'{id}' decides whom this machine trusts; only a person does it, in GOAT itself"
            ),
        }
    }
}

impl std::error::Error for PlanError {}

/// A setting and a value that setting accepts. It can only be made by decoding the value as the field of
/// `ClientFrame::UpdateSettings` with that name, so no other JSON gets through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingUpdate {
    key: &'static str,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSettingUpdate {
    key: String,
    value: Value,
}

impl<'de> Deserialize<'de> for SettingUpdate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawSettingUpdate::deserialize(deserializer)?;
        Self::new(&raw.key, raw.value).map_err(serde::de::Error::custom)
    }
}

impl SettingUpdate {
    pub fn new(key: &str, value: Value) -> Result<Self, PlanError> {
        let control = control(key)
            .filter(|control| control.is_setting())
            .ok_or(PlanError::UnknownSetting)?;
        let id = control.id;
        match control.write {
            ControlWrite::UpdateSettings => {}
            ControlWrite::Dedicated(how) => return Err(PlanError::NotWritable { id, how }),
            ControlWrite::Frame | ControlWrite::Never => {
                let how = "nothing: the host reports it";
                return Err(PlanError::NotWritable { id, how });
            }
        }
        let frame: ClientFrame = serde_json::from_value(json!({
            "type": "update_settings", "reqId": "plan", "clientRequestId": "plan", id: value.clone(),
        }))
        .map_err(|_| PlanError::Value(id))?;
        // Unlike the file, the frame may pass over a field it does not know inside a value. A plan must not.
        let mut unknown = false;
        let as_setting: Result<HostSettings, _> =
            serde_ignored::deserialize(json!({ id: value }), |_| unknown = true);
        if as_setting.is_ok() && unknown {
            return Err(PlanError::Value(id));
        }
        let value = serde_json::to_value(frame)
            .ok()
            .and_then(|mut frame| frame.as_object_mut()?.remove(id))
            .ok_or(PlanError::Value(id))?;
        Ok(Self { key: id, value })
    }

    pub fn key(&self) -> &'static str {
        self.key
    }

    pub fn value(&self) -> &Value {
        &self.value
    }
}

/// A control action with its own typed arguments. Each `type` is the `ClientFrame` it stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlFrame {
    SetMachineEnabled { node_id: String, enabled: bool },
    ForgetMachine { node_id: String },
    RemoveMcpServer { name: String },
    DeleteProviderInstance { instance_id: String },
    DeleteBot { bot_id: String },
    DeleteThread { thread_id: String },
}

impl ControlFrame {
    fn parts(&self) -> (&'static str, &'static str, &str) {
        match self {
            Self::SetMachineEnabled { node_id, .. } => ("set_machine_enabled", "nodeId", node_id),
            Self::ForgetMachine { node_id } => ("forget_machine", "nodeId", node_id),
            Self::RemoveMcpServer { name } => ("remove_mcp_server", "name", name),
            Self::DeleteProviderInstance { instance_id } => {
                ("delete_provider_instance", "instanceId", instance_id)
            }
            Self::DeleteBot { bot_id } => ("delete_bot", "botId", bot_id),
            Self::DeleteThread { thread_id } => ("delete_thread", "threadId", thread_id),
        }
    }
}

/// What one step does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlAction {
    /// Make sure an account of a provider exists. Signing in stays with the person.
    EnsureProviderAccount { driver: String, instance_id: String },
    /// Choose the account new work of a provider uses.
    SetDefaultAccount { driver: String, instance_id: String },
    /// Change one host setting.
    UpdateSetting(SettingUpdate),
    /// Run one of the listed control actions.
    InvokeControlFrame { frame: ControlFrame },
}

/// How the registry classes one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionRisk {
    pub control: &'static ControlDescriptor,
    pub risk: ControlRiskClass,
    pub expands_access: bool,
}

impl ControlAction {
    fn control_id(&self) -> &'static str {
        match self {
            Self::EnsureProviderAccount { .. } => "set_provider_instance",
            Self::SetDefaultAccount { .. } => "patch_provider_accounts",
            Self::UpdateSetting(update) => update.key(),
            Self::InvokeControlFrame { frame } => frame.parts().0,
        }
    }

    /// The new value a dry run shows.
    pub fn after(&self) -> Value {
        match self {
            Self::UpdateSetting(update) => update.value().clone(),
            Self::EnsureProviderAccount {
                driver,
                instance_id,
            }
            | Self::SetDefaultAccount {
                driver,
                instance_id,
            } => json!({ "driver": driver, "instanceId": instance_id }),
            Self::InvokeControlFrame { frame } => json!(frame),
        }
    }

    pub fn classify(&self) -> Result<ActionRisk, PlanError> {
        let control = control(self.control_id()).ok_or(PlanError::UnknownSetting)?;
        let (risk, expands_access) = control.risk_for(&self.after());
        if risk >= R4TrustRoot {
            return Err(PlanError::TrustRoot(control.id));
        }
        Ok(ActionRisk {
            control,
            risk,
            expands_access,
        })
    }

    /// What the step changes, so two steps never race for it.
    fn target(&self) -> (&'static str, &str) {
        match self {
            Self::EnsureProviderAccount { instance_id, .. } => (self.control_id(), instance_id),
            Self::SetDefaultAccount { driver, .. } => (self.control_id(), driver),
            Self::UpdateSetting(update) => (update.key(), ""),
            Self::InvokeControlFrame { frame } => (self.control_id(), frame.parts().2),
        }
    }

    fn check(&self) -> Result<(), PlanError> {
        match self {
            Self::EnsureProviderAccount {
                driver,
                instance_id,
            }
            | Self::SetDefaultAccount {
                driver,
                instance_id,
            } => {
                check_name("driver", driver)?;
                check_name("instanceId", instance_id)
            }
            Self::UpdateSetting(_) => Ok(()),
            Self::InvokeControlFrame { frame } => {
                let (_, field, name) = frame.parts();
                check_name(field, name)
            }
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.encode_utf16().count() <= MAX_NAME_UTF16
        && !name.chars().any(char::is_control)
}

fn check_name(field: &'static str, name: &str) -> Result<(), PlanError> {
    valid_name(name).then_some(()).ok_or(PlanError::Name(field))
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionStep {
    /// Names the step in results. Unique in the plan.
    pub id: String,
    /// The machine it runs on. Absent means this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub action: ControlAction,
}

/// A checked plan. It cannot be made or decoded with a wrong schema, step count or parallelism.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "RawActionPlan")]
pub struct ActionPlan {
    schema: u16,
    steps: Vec<ActionStep>,
    max_parallel: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawActionPlan {
    schema: u16,
    steps: Vec<ActionStep>,
    max_parallel: u8,
}

impl TryFrom<RawActionPlan> for ActionPlan {
    type Error = PlanError;

    fn try_from(raw: RawActionPlan) -> Result<Self, PlanError> {
        if raw.schema != ACTION_PLAN_SCHEMA {
            return Err(PlanError::Schema);
        }
        Self::new(raw.steps, raw.max_parallel)
    }
}

impl ActionPlan {
    pub fn new(mut steps: Vec<ActionStep>, max_parallel: u8) -> Result<Self, PlanError> {
        if steps.is_empty() || steps.len() > MAX_PLAN_STEPS {
            return Err(PlanError::StepCount);
        }
        if !(1..=MAX_PLAN_PARALLEL).contains(&max_parallel) {
            return Err(PlanError::MaxParallel);
        }
        let mut ids = HashSet::new();
        for step in &mut steps {
            let id_ok = !step.id.is_empty()
                && step.id.len() <= MAX_STEP_ID_BYTES
                && step
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
            if !id_ok || !ids.insert(step.id.clone()) {
                return Err(PlanError::StepId);
            }
            if let Some(host) = &step.host {
                if !valid_name(host) {
                    return Err(PlanError::Host(step.id.clone()));
                }
                let host = host.trim();
                step.host = (!host.eq_ignore_ascii_case("local")).then(|| host.to_owned());
            }
            step.action.check()?;
            step.action.classify()?;
        }
        let mut targets = HashSet::new();
        for step in &steps {
            let target = step.action.target();
            if !targets.insert((step.host.as_deref(), target)) {
                return Err(PlanError::DuplicateTarget(target.0));
            }
        }
        let plan = Self {
            schema: ACTION_PLAN_SCHEMA,
            steps,
            max_parallel,
        };
        if canonical_json(&json!(plan)).len() > MAX_PLAN_BYTES {
            return Err(PlanError::TooLarge);
        }
        Ok(plan)
    }

    pub fn schema(&self) -> u16 {
        self.schema
    }

    pub fn steps(&self) -> &[ActionStep] {
        &self.steps
    }

    pub fn max_parallel(&self) -> u8 {
        self.max_parallel
    }

    /// The same plan with each step's host replaced by what `resolve` returns. Two names of one machine then count
    /// as one, so this can refuse a plan that looked fine.
    pub fn with_hosts<E: From<PlanError>>(
        &self,
        mut resolve: impl FnMut(Option<&str>) -> Result<Option<String>, E>,
    ) -> Result<Self, E> {
        let mut steps = self.steps.clone();
        for step in &mut steps {
            step.host = resolve(step.host.as_deref())?;
        }
        Ok(Self::new(steps, self.max_parallel)?)
    }

    /// The highest risk in the plan.
    pub fn highest_risk(&self) -> ControlRiskClass {
        self.risks().max().unwrap_or(R3Destructive)
    }

    fn risks(&self) -> impl Iterator<Item = ControlRiskClass> + '_ {
        self.steps.iter().map(|step| {
            step.action
                .classify()
                .map_or(R4TrustRoot, |class| class.risk)
        })
    }

    /// Which steps run together, by index and in order: at most `maxParallel` at once, and the first sensitive or
    /// destructive step alone, so a bad change shows on one machine before it reaches the next.
    pub fn batches(&self) -> Vec<Vec<usize>> {
        let mut batches: Vec<Vec<usize>> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut canary_ran = false;
        for (index, risk) in self.risks().enumerate() {
            if risk >= R2Sensitive && !canary_ran {
                canary_ran = true;
                if !open.is_empty() {
                    batches.push(std::mem::take(&mut open));
                }
                batches.push(vec![index]);
                continue;
            }
            open.push(index);
            if open.len() == usize::from(self.max_parallel) {
                batches.push(std::mem::take(&mut open));
            }
        }
        if !open.is_empty() {
            batches.push(open);
        }
        batches
    }

    /// SHA-256 of the plan with sorted keys, so the same plan always has the same hash and any change gives another.
    pub fn plan_hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(PLAN_HASH_DOMAIN);
        hasher.update(canonical_json(&json!(self)).as_bytes());
        hasher.finalize().into()
    }

    /// [Self::plan_hash] in lowercase hex.
    pub fn plan_hash_hex(&self) -> String {
        self.plan_hash()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// JSON without spaces and with the keys of every object sorted.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(fields) => {
            let sorted: BTreeMap<&String, String> = fields
                .iter()
                .map(|(key, value)| (key, canonical_json(value)))
                .collect();
            let fields: Vec<String> = sorted
                .into_iter()
                .map(|(key, value)| format!("{}:{value}", json!(key)))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

/// What a step would change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlDiff {
    /// The value now. Absent when it is hidden or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    /// The value now belongs to the person and is not shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before_hidden: bool,
    pub after: Value,
    /// Whether the step changes anything. Absent when the value now is not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<bool>,
}

/// One step as a person or an agent reviews it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStepReview {
    pub id: String,
    pub control: String,
    /// The other machine it runs on. Absent means this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineRef>,
    pub risk: ControlRiskClass,
    pub expands_access: bool,
    pub undoable: bool,
    pub diff: ControlDiff,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

/// A step an undo leaves out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlSkippedStep {
    pub id: String,
    pub reason: String,
}

/// A whole plan as a person or an agent reviews it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPlanReview {
    pub plan_hash: String,
    pub highest_risk: ControlRiskClass,
    pub needs_human: bool,
    /// The plan the hash belongs to, with every host replaced by its machine id.
    pub plan: ActionPlan,
    /// The ids of the steps that run together, in order.
    pub batches: Vec<Vec<String>>,
    pub steps: Vec<ControlStepReview>,
    /// What an undo left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<ControlSkippedStep>,
}
