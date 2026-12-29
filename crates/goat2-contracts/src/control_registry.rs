//! The control registry: every host setting and every control action, with who may change it and how risky the change
//! is, and the typed plan ([ActionPlan]) agents send to `control.plan` and `control.run`.
//!
//! This is the only list of who may write a setting. The host allowlists read it, and
//! `packages/contracts/src/agentSurface/settingsAccess.ts` is checked against it through
//! `goat2SettingsAccess.json`. A new [crate::HostSettings] field fails `tests/control_registry.rs` until it has an
//! entry here.

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod plan;
pub use plan::*;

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

    const fn reversible(mut self) -> Self {
        self.undoable = true;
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
    off_widens("enforceWorkspaceTransferInFullAccess"),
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
    )
    .reversible(),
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
    )
    .reversible(),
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
