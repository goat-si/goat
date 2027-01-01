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
    /// Decides whom this machine trusts.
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
    /// An agent may write it with `environment.settings_update`.
    Agent,
    /// A person's choice. An agent reads it, and changes it in full access or with a person's approval.
    Person,
    /// The host reports it; nobody writes it.
    ReadOnly,
}

/// How a change reaches the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlWrite {
    /// A field of `ClientFrame::UpdateSettings` with the same name.
    UpdateSettings,
    /// Frames of its own, which the host sends for it.
    Dedicated,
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
    /// A step for it never names another machine.
    pub here_only: bool,
    /// What an action does. None for settings, whose text is in the host's settings schema.
    pub summary: Option<&'static str>,
    /// The arguments of an action. "?" marks one that can be left out.
    pub args: Option<&'static str>,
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

    /// Whether a person approves every change, in full access too.
    pub fn always_asks(&self) -> bool {
        ALWAYS_ASK.contains(&self.id)
    }

    const fn dedicated(mut self) -> Self {
        self.write = ControlWrite::Dedicated;
        self
    }

    const fn here(mut self) -> Self {
        self.here_only = true;
        self
    }

    const fn agent_action(mut self) -> Self {
        self.access = ControlAccess::Agent;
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
        here_only: false,
        summary: None,
        args: None,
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
    args: &'static str,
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
        here_only: false,
        summary: Some(summary),
        args: Some(args),
    }
}

/// The changes a person approves one by one in every runtime mode. No lease covers them.
pub const ALWAYS_ASK: &[&str] = &["vaultFenceEnabled", "machine.decommission", "identity_set"];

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
    // Outside full access a person approves turning computer use on (#4146).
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
    off_widens("vaultFenceEnabled").here(),
    off_widens("enforceWorkspaceTransferInFullAccess").here(),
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
    sensitive("mcpServers")
        .dedicated()
        .irreversible(),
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
    on_widens("tailscaleProxyRouting").dedicated(),
    on_widens("cliProxyEnabled").dedicated(),
    sensitive("cliProxyEndpoint").dedicated(),
    person("providerOrder"),
    person("modelFavorites").dedicated(),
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
        "instanceId, driver, enabled, acpAgentId?, displayName?, config? {name: text or null}, environment? [{name, value, sensitive?}], createOnly?",
    ),
    action(
        "delete_provider_instance",
        ControlScope::Provider,
        R3Destructive,
        "Remove a provider account and its credentials.",
        "instanceId",
    ),
    action(
        "patch_provider_accounts",
        ControlScope::Provider,
        R1Person,
        "Choose, order, name or pause a provider's accounts.",
        "driver, edit {kind: set_default (instanceId), set_paused (instanceId, paused), set_order (instanceIds), set_display_name (instanceId, displayName) or move_threads (instanceId, threadIds?)}",
    )
    .reversible(),
    action(
        "provider_install_start",
        ControlScope::Provider,
        R1Person,
        "Install a provider's command-line tool.",
        "instanceId",
    ),
    action(
        "provider_install_remove",
        ControlScope::Provider,
        R3Destructive,
        "Remove a provider's command-line tool.",
        "instanceId",
    ),
    action(
        "update_provider",
        ControlScope::Provider,
        R1Person,
        "Update a provider's command-line tool.",
        "instanceId",
    ),
    action(
        "provider_auth_start",
        ControlScope::Provider,
        R2Sensitive,
        "Sign in to a provider account.",
        "instanceId, methodId?",
    ),
    action(
        "provider_auth_logout",
        ControlScope::Provider,
        R3Destructive,
        "Sign out of a provider account.",
        "instanceId",
    ),
    // MCP servers.
    action(
        "upsert_mcp_server",
        ControlScope::Mcp,
        R2Sensitive,
        "Add or change an MCP server.",
        "name, server {transport: stdio (command, args, env) or http (url, headers), enabled}; an env or headers entry is {kind: keep}, {kind: value, value} or {kind: secret_ref, secretRef}",
    ),
    action(
        "patch_mcp_server",
        ControlScope::Mcp,
        R2Sensitive,
        "Change part of an MCP server.",
        "name, enabled?, removeKeys?",
    ),
    action(
        "remove_mcp_server",
        ControlScope::Mcp,
        R3Destructive,
        "Remove an MCP server and its stored secrets.",
        "name",
    ),
    // Machines and trust.
    action(
        "set_machine_enabled",
        ControlScope::Machine,
        R1Person,
        "Turn a linked machine on or off in GOAT.",
        "nodeId, enabled",
    )
    .here()
    .reversible(),
    action(
        "forget_machine",
        ControlScope::Machine,
        R3Destructive,
        "Unlink a machine.",
        "nodeId",
    )
    .here(),
    action(
        "fleet_routing",
        ControlScope::Machine,
        R2Sensitive,
        "Change how model requests are routed between machines.",
        "request {kind: routingSettings (tailscaleProxyRouting?, cliProxyEnabled?, cliProxyEndpoint?), remoteMcpSettings (enabled?, defaultScope?), remoteMcpGrant (label, scope, ttlDays, confirmAutonomous?), remoteMcpRevoke (grantId), remoteMcpRevokeAll, remoteMcpStatus or runtimeStatus}",
    ),
    action(
        "fleet_update_apply",
        ControlScope::Machine,
        R2Sensitive,
        "Update GOAT on linked machines.",
        "serverIds?, runtimeIds?, force?",
    )
    .here(),
    action(
        "device_settings",
        ControlScope::Machine,
        R2Sensitive,
        "Change a machine's device settings.",
        "request {kind: configure (enableDeviceSupport?, enableAgentDeviceAccess?, ...), state or list}",
    ),
    action(
        "computer_use_install_driver",
        ControlScope::Machine,
        R2Sensitive,
        "Install the computer use driver.",
        "",
    ),
    action(
        "remove_phones",
        ControlScope::Machine,
        R3Destructive,
        "Unpair phones.",
        "phoneIds",
    )
    .here(),
    action(
        "ssh_connect",
        ControlScope::Machine,
        R4TrustRoot,
        "Link a machine over SSH. The key of a new host is trusted on first use.",
        "target, user?, port?, trustToken?",
    )
    .here(),
    action(
        "trust_machine",
        ControlScope::Machine,
        R4TrustRoot,
        "Trust a machine's identity.",
        "penNodeId, deviceId",
    )
    .here(),
    action(
        "create_phone_invite",
        ControlScope::Machine,
        R4TrustRoot,
        "Create a phone pairing invitation.",
        "",
    )
    .here(),
    action(
        "answer_phone_pairing",
        ControlScope::Machine,
        R4TrustRoot,
        "Accept or refuse a phone that wants to pair.",
        "pairingId, accept",
    )
    .here(),
    action(
        "machine_invite_create",
        ControlScope::Machine,
        R4TrustRoot,
        "Create an invitation that links a machine.",
        "",
    )
    .here(),
    action(
        "machine_join_invite",
        ControlScope::Machine,
        R4TrustRoot,
        "Join another machine's mesh.",
        "token, name?",
    )
    .here(),
    action(
        "code_join_answer",
        ControlScope::Machine,
        R4TrustRoot,
        "Accept or refuse a machine that joins with a code.",
        "id, accept",
    )
    .here(),
    action(
        "account_join_answer",
        ControlScope::Machine,
        R4TrustRoot,
        "Accept or refuse a machine that joins with an account.",
        "id, accept",
    )
    .here(),
    action(
        "identity_set",
        ControlScope::Machine,
        R4TrustRoot,
        "Change the identity this machine trusts.",
        "ownerName?, machineName?",
    )
    .here(),
    // Secrets.
    action(
        "create_secret",
        ControlScope::Secret,
        R0Routine,
        "Save a secret in the Vault.",
        "name, scope (global, project, provider, mcp or webhook), domain?, description?, value",
    )
    .agent_action()
    .here(),
    action(
        "rotate_secret",
        ControlScope::Secret,
        R0Routine,
        "Replace a saved secret.",
        "id, value",
    )
    .agent_action()
    .here(),
    action(
        "revoke_secret",
        ControlScope::Secret,
        R3Destructive,
        "Delete a saved secret.",
        "id",
    )
    .here(),
    // Bots, threads and storage.
    action(
        "delete_bot",
        ControlScope::Bot,
        R3Destructive,
        "Delete a bot.",
        "botId",
    ),
    action(
        "reset_bot_memory",
        ControlScope::Bot,
        R3Destructive,
        "Erase a bot's memory.",
        "botId, expectedPoolOwner?",
    ),
    action(
        "delete_thread",
        ControlScope::Thread,
        R3Destructive,
        "Delete a thread.",
        "threadId",
    )
    .here(),
    action(
        "purge_delete_receipt",
        ControlScope::Thread,
        R3Destructive,
        "Erase a deleted thread for good.",
        "receiptId",
    )
    .here(),
    action(
        "remove_worktree",
        ControlScope::Storage,
        R3Destructive,
        "Remove a worktree.",
        "path?, threadId?, force?, deleteBranch?, deleteUnsavedBranch?",
    )
    .here(),
    action(
        "run_storage_cleanup",
        ControlScope::Storage,
        R3Destructive,
        "Delete files GOAT no longer needs.",
        "background?",
    ),
];

/// The control with this id.
pub fn control(id: &str) -> Option<&'static ControlDescriptor> {
    CONTROL_REGISTRY.iter().find(|control| control.id == id)
}

/// The settings somebody may write, in listing order.
pub fn setting_controls() -> impl Iterator<Item = &'static ControlDescriptor> {
    CONTROL_REGISTRY
        .iter()
        .filter(|control| control.is_setting() && control.access != ControlAccess::ReadOnly)
}
