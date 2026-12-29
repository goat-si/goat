//! What a window reaches on another machine, by the capability that machine has to advertise, and what is cut for an older one
//! (moved from goat2-host-core).

use serde_json::Value;

use crate::client::PeerRpcClient;

pub fn accepted_rerun_count(details: Option<&Value>) -> Option<u64> {
    let object = details?.as_object()?;
    if object.len() != 1 {
        return None;
    }
    object
        .get("acceptedRuns")?
        .as_u64()
        .filter(|count| *count <= 50)
}

// Old peers deserialize review comments with deny_unknown_fields. Only send the additive
// hunk fields when the requesting peer explicitly opted in after capability negotiation.
pub fn strip_peer_review_hunks(value: &mut Value) {
    let Some(timeline) = value.get_mut("pullRequestTimeline") else {
        return;
    };
    for key in ["reviewThreads", "overviewThreads"] {
        let Some(threads) = timeline.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for thread in threads {
            let Some(comments) = thread.get_mut("comments").and_then(Value::as_array_mut) else {
                continue;
            };
            for comment in comments {
                if let Some(object) = comment.as_object_mut() {
                    for field in ["diffHunk", "originalStartLine", "originalLine"] {
                        object.remove(field);
                    }
                }
            }
        }
    }
}

/// Which machine-scoped surface a call to another machine serves: decides the owner capability
/// it needs and the sentence an older owner gets.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RemoteMachineSurface {
    Settings,
    /// Install, cancel and sign-out (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP]).
    ProviderSetup,
    /// Settings > Skills & MCP (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_SKILLS_MCP]).
    SkillsMcp,
    /// Add or change an MCP server (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_MCP_EDIT]).
    McpEdit,
    /// Settings > Providers > Codex hooks (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_CODEX_HOOKS]).
    CodexHooks,
    /// Import from Codex (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_CODEX_IMPORT]).
    CodexImport,
    /// Routines (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_ROUTINES]).
    Routines,
    WatchPolicy,
    /// Remote live access in Settings (`update_settings.remoteLiveAccess`, [goat2_contracts::LIVE_ACCESS_CAPABILITY]).
    LiveAccess,
    /// Settings > Source Control (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_SOURCE_CONTROL]).
    SourceControl,
    /// Settings > Computer use (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_COMPUTER_USE]).
    ComputerUse,
    /// Settings > Devices (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_DEVICES]).
    Devices,
    /// A device's picture and input for the remote Device tab (`UiSettings`,
    /// [crate::peer::MESH_CAP_UI_REMOTE_PHONE_RELAY]).
    PhoneRelay,
    /// Fleet > Routing's Remote MCP Connect (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_FLEET_ROUTING]).
    FleetRouting,
    /// Settings > Memory (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_MEMORY]).
    Memory,
    /// Settings > Bots & Channels (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_BOTS]).
    BotsChannels,
    /// A Hub bot write requiring its own capability in addition to remote bots.
    HubBot(&'static str),
    /// Settings > Security & System > Secrets (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_SECRETS]).
    Secrets,
    /// The 1Password accounts there ([crate::peer::MESH_CAP_UI_SECRET_PROVIDERS]).
    SecretProviders,
    ProviderFlows,
    CloudAgents,
    /// Settings > Storage (`UiSettings`, [crate::peer::MESH_CAP_UI_REMOTE_STORAGE]).
    Storage,
    /// One account edit ([crate::peer::MESH_CAP_MULTI_ACCOUNT_SETTINGS]).
    ProviderAccounts,
}

impl RemoteMachineSurface {
    pub fn outdated_message(self, label: &str) -> String {
        match self {
            Self::Settings
            | Self::ProviderSetup
            | Self::SkillsMcp
            | Self::Storage
            | Self::WatchPolicy => {
                format!("{label} runs an older GOAT 2; update it to change its settings")
            }
            Self::LiveAccess => format!(
                "{label} runs an older GOAT 2; update it to choose what other devices may watch and control there"
            ),
            Self::SourceControl => format!(
                "{label} runs an older GOAT 2; update it to check its git tools or sign in to GitHub there from this machine"
            ),
            Self::Devices => format!(
                "{label} runs an older GOAT 2; update it to set up its devices from this machine"
            ),
            Self::PhoneRelay => format!(
                "{label} runs an older GOAT 2; update it to see and control its phones from this machine"
            ),
            Self::FleetRouting => format!(
                "{label} runs an older GOAT 2; update it to set up its Remote MCP Connect from this machine"
            ),
            Self::Memory => format!(
                "{label} runs an older GOAT 2; update it to open its memory from this machine"
            ),
            Self::BotsChannels | Self::HubBot(_) => format!(
                "{label} runs an older GOAT 2; update it to set up its bots and channels from this machine"
            ),
            Self::Secrets | Self::SecretProviders => format!(
                "{label} runs an older GOAT 2; update it to manage its secrets from this machine"
            ),
            Self::ComputerUse => format!(
                "{label} runs an older GOAT 2; update it to see its computer use permissions from this machine"
            ),
            Self::McpEdit => format!(
                "{label} runs an older GOAT 2; update it to add or change its MCP servers from this machine"
            ),
            Self::CodexHooks => format!(
                "{label} runs an older GOAT 2; update it to manage its Codex hooks from this machine"
            ),
            Self::CodexImport => {
                format!("{label} runs an older GOAT 2; update it to import its Codex conversations")
            }
            Self::Routines => format!(
                "{label} runs an older GOAT 2; update it to manage its routines from this machine"
            ),
            Self::ProviderAccounts => format!(
                "{label} runs an older GOAT 2; update it to change its provider accounts from this machine"
            ),
            Self::CloudAgents => {
                format!("{label} runs an older GOAT 2; update it to use its cloud agents")
            }
            Self::ProviderFlows => format!(
                "{label} runs an older GOAT 2; update it to install or sign in to providers there from this machine"
            ),
        }
    }

    pub fn supported(self, client: &PeerRpcClient) -> bool {
        if !client.supports_ui_remote_settings && self != Self::ProviderFlows {
            return false;
        }
        match self {
            Self::Settings => true,
            Self::ProviderSetup => client.supports_ui_remote_provider_setup,
            Self::SkillsMcp => client.supports_ui_remote_skills_mcp,
            Self::SourceControl => client.supports_ui_remote_source_control,
            Self::ComputerUse => client.supports_ui_remote_computer_use,
            Self::Devices => client.supports_ui_remote_devices,
            Self::PhoneRelay => {
                client.supports_ui_remote_devices && client.supports_ui_remote_phone_relay
            }
            Self::FleetRouting => client.supports_ui_remote_fleet_routing,
            Self::Memory => client.supports_ui_remote_memory,
            Self::BotsChannels => client.supports_ui_remote_bots,
            Self::HubBot(cap) => client.supports_ui_remote_bots && client.supports(cap),
            Self::Secrets => client.supports_ui_remote_secrets,
            Self::SecretProviders => client.supports(crate::peer::MESH_CAP_UI_SECRET_PROVIDERS),
            Self::McpEdit => {
                client.supports_ui_remote_skills_mcp && client.supports_ui_remote_mcp_edit
            }
            Self::CodexHooks => client.supports_ui_remote_codex_hooks,
            Self::CodexImport => client.supports_ui_remote_codex_import,
            Self::Routines => client.supports(crate::peer::MESH_CAP_UI_REMOTE_ROUTINES),
            Self::WatchPolicy => client.supports_ui_watch_policy,
            Self::LiveAccess => client.supports_live_access,
            Self::ProviderFlows => client.supports_ui_remote_provider_flows,
            Self::Storage => client.supports_ui_remote_storage,
            Self::CloudAgents => client.supports_cloud_agents,
            Self::ProviderAccounts => client.supports_multi_account_settings,
        }
    }
}
