// Parity-Pair: packages/goat2-client/src/remoteCommandGates.ts
// Parity-Pair: packages/goat2-client/src/remoteSettingsFeeds.ts
// Parity-Pair: packages/goat2-client/src/remoteStorageCleanup.ts
//! on itself. Also classifies every `goat2-contracts` `ClientFrame` variant by `machine` field
//! support and wire header shape so [`crate::rpc::envelope::build_routed_rpc_envelope`] fails

use crate::indexes::js_trim;
use crate::routing::{HostEnvironmentId, MAX_MACHINE_NAME_UTF16, RoutingError, WireMachineRef};
use crate::rpc::codec::safe_json_error_reason;
use crate::rpc::types::MAX_RPC_FRAME_BYTES;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

pub use crate::rpc::remote_gates_tables::{
    CLIENT_FRAME_BARE_HEADERS, CLIENT_FRAME_LOCAL_ONLY, CLIENT_FRAME_MACHINE_SCOPED_REFUSED,
    CLIENT_FRAME_OPTIONAL_MACHINE_REF, CLIENT_FRAME_REQUEST_NO_CID_HEADERS,
    CLIENT_FRAME_REQUIRED_MACHINE_REF, CLIENT_FRAME_SCREEN_RELAY_MACHINE,
    CLIENT_FRAME_SUBSCRIPTION_HEADERS, REMOTE_BOT_COMMAND_TYPES, REMOTE_PANEL_COMMAND_TYPES,
    REMOTE_PROVIDER_FLOW_COMMAND_TYPES, REMOTE_PROVIDER_SETUP_COMMAND_TYPES,
    REMOTE_ROUTINE_COMMAND_TYPES, REMOTE_SETTINGS_COMMAND_TYPES, REMOTE_SKILLS_MCP_COMMAND_TYPES,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandGateFlags {
    #[serde(default)]
    pub remote_panels: bool,
    #[serde(default)]
    pub remote_settings: bool,
    #[serde(default)]
    pub remote_storage_supported: Option<bool>,
    #[serde(default)]
    pub remote_provider_setup: bool,
    #[serde(default)]
    pub remote_provider_flows_supported: Option<bool>,
    #[serde(default)]
    pub remote_mcp_edit: bool,
    #[serde(default)]
    pub remote_source_control: bool,
    #[serde(default)]
    pub remote_computer_use: bool,
    #[serde(default)]
    pub remote_devices: bool,
    #[serde(default)]
    pub remote_secrets: bool,
    #[serde(default)]
    pub remote_memory: bool,
    #[serde(default)]
    pub remote_fleet_routing: bool,
    #[serde(default)]
    pub cloud_agents: bool,
    #[serde(default)]
    pub remote_bots: bool,
    #[serde(default)]
    pub remote_routines: bool,
    #[serde(default)]
    pub remote_skills_mcp: bool,
    #[serde(default)]
    pub remote_conversation_branching: bool,
    #[serde(default)]
    pub multi_account_settings_supported: Option<bool>,
}

impl RemoteCommandGateFlags {
    pub const fn none() -> Self {
        Self {
            remote_panels: false,
            remote_settings: false,
            remote_storage_supported: None,
            remote_provider_setup: false,
            remote_provider_flows_supported: None,
            remote_mcp_edit: false,
            remote_source_control: false,
            remote_computer_use: false,
            remote_devices: false,
            remote_secrets: false,
            remote_memory: false,
            remote_fleet_routing: false,
            cloud_agents: false,
            remote_bots: false,
            remote_routines: false,
            remote_skills_mcp: false,
            remote_conversation_branching: false,
            multi_account_settings_supported: None,
        }
    }

    pub const fn all_supported() -> Self {
        Self {
            remote_panels: true,
            remote_settings: true,
            remote_storage_supported: Some(true),
            remote_provider_setup: true,
            remote_provider_flows_supported: Some(true),
            remote_mcp_edit: true,
            remote_source_control: true,
            remote_computer_use: true,
            remote_devices: true,
            remote_secrets: true,
            remote_memory: true,
            remote_fleet_routing: true,
            cloud_agents: true,
            remote_bots: true,
            remote_routines: true,
            remote_skills_mcp: true,
            remote_conversation_branching: true,
            multi_account_settings_supported: Some(true),
        }
    }

    /// Extract remote command gate flags from a `HostFrame::HostStatus` wire JSON object.
    pub fn from_host_status_object(status: &Map<String, Value>) -> Self {
        let flag = |key: &str| status.get(key).and_then(Value::as_bool) == Some(true);
        Self {
            remote_panels: flag("remotePanels"),
            remote_settings: flag("remoteSettings"),
            remote_storage_supported: Some(flag("remoteStorage")),
            remote_provider_setup: flag("remoteProviderSetup"),
            remote_provider_flows_supported: Some(flag("remoteProviderFlows")),
            remote_mcp_edit: flag("remoteMcpEdit"),
            remote_source_control: flag("remoteSourceControl"),
            remote_computer_use: flag("remoteComputerUse"),
            remote_devices: flag("remoteDevices"),
            remote_secrets: flag("remoteSecrets"),
            remote_memory: flag("remoteMemory"),
            remote_fleet_routing: flag("remoteFleetRouting"),
            cloud_agents: flag("cloudAgents"),
            remote_bots: flag("remoteBots"),
            remote_routines: flag("remoteRoutines"),
            remote_skills_mcp: flag("remoteSkillsMcp"),
            remote_conversation_branching: flag("remoteConversationBranching"),
            multi_account_settings_supported: Some(flag("multiAccountSettings")),
        }
    }

    pub fn from_host_status_json(raw_json: &str) -> Result<Self, &'static str> {
        if raw_json.len() > MAX_RPC_FRAME_BYTES {
            return Err("host_status JSON exceeds frame size limit");
        }
        let value: Value =
            serde_json::from_str(raw_json).map_err(|e| safe_json_error_reason(&e))?;
        let obj = value
            .as_object()
            .ok_or("host_status JSON must be a JSON object")?;
        if obj.get("type").and_then(Value::as_str) != Some("host_status") {
            return Err("expected host_status frame type");
        }
        Ok(Self::from_host_status_object(obj))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RemoteGateCheckError {
    #[error(transparent)]
    Routing(#[from] RoutingError),
    #[error("invalid gate check JSON: {0}")]
    InvalidJson(&'static str),
}

fn sanitize_gate_machine(machine: &WireMachineRef) -> Result<WireMachineRef, RoutingError> {
    let env_id = HostEnvironmentId::parse(js_trim(&machine.node_id))?;
    let trimmed_name = js_trim(&machine.name);
    let name = if trimmed_name.is_empty() {
        env_id.as_str().to_owned()
    } else if trimmed_name.encode_utf16().count() > MAX_MACHINE_NAME_UTF16
        || trimmed_name.chars().any(char::is_control)
        || trimmed_name.contains(['\u{2028}', '\u{2029}'])
    {
        return Err(RoutingError::InvalidMachineName);
    } else {
        trimmed_name.to_owned()
    };
    Ok(WireMachineRef {
        node_id: env_id.into_string(),
        name,
    })
}

/// (host environment ID space, never Pen node ID; clean display name), then evaluate
pub fn check_remote_command_gate_json(
    method: &str,
    params_json: &str,
    machine: Option<&WireMachineRef>,
    flags: &RemoteCommandGateFlags,
) -> Result<Option<RemoteCommandBlock>, RemoteGateCheckError> {
    if params_json.len() > MAX_RPC_FRAME_BYTES {
        return Err(RemoteGateCheckError::InvalidJson(
            "params_json exceeds frame size limit",
        ));
    }
    let parsed: Value = serde_json::from_str(params_json)
        .map_err(|e| RemoteGateCheckError::InvalidJson(safe_json_error_reason(&e)))?;
    let obj = parsed.as_object().ok_or(RemoteGateCheckError::InvalidJson(
        "params_json must be a JSON object",
    ))?;
    if let Some(tid) = obj.get("threadId")
        && !tid.is_null()
        && !tid.is_string()
    {
        return Err(RemoteGateCheckError::InvalidJson(
            "params_json.threadId must be a string",
        ));
    }
    let sanitized_machine = match machine {
        Some(m) => Some(sanitize_gate_machine(m)?),
        None => None,
    };
    Ok(remote_command_capability_block_for_params(
        method,
        obj,
        sanitized_machine.as_ref(),
        flags,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteGateCategory {
    Panels,
    Settings,
    ProviderFlows,
    Storage,
    Branching,
}

/// Wire fields (`code`, `reason`, `message`, `retryable`) match `CommandError` in
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCommandBlock {
    pub category: RemoteGateCategory,
    pub code: String,
    pub reason: String,
    pub message: String,
    pub retryable: bool,
}

/// Classification of a `goat2-contracts::ClientFrame` variant's `machine` field support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientFrameMachineSupport {
    OptionalMachineRef,
    RequiredMachineRef,
    MachineScopedButRefused,
    ScreenRelayMachine,
    LocalOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientFrameWireHeaderKind {
    Command,
    RequestNoClientRequestId,
    Subscription,
    Bare,
}

fn contains_sorted(table: &[&str], key: &str) -> bool {
    table.binary_search(&key).is_ok()
}

pub fn is_remote_panel_command(method: &str) -> bool {
    contains_sorted(REMOTE_PANEL_COMMAND_TYPES, method)
}

pub fn is_remote_settings_command(method: &str) -> bool {
    contains_sorted(REMOTE_SETTINGS_COMMAND_TYPES, method)
}

pub fn is_remote_provider_setup_command(method: &str) -> bool {
    contains_sorted(REMOTE_PROVIDER_SETUP_COMMAND_TYPES, method)
}

pub fn is_remote_provider_flow_command(method: &str) -> bool {
    contains_sorted(REMOTE_PROVIDER_FLOW_COMMAND_TYPES, method)
}

pub fn is_remote_bot_command(method: &str) -> bool {
    contains_sorted(REMOTE_BOT_COMMAND_TYPES, method)
}

pub fn is_remote_routine_command(method: &str) -> bool {
    contains_sorted(REMOTE_ROUTINE_COMMAND_TYPES, method)
}

pub fn is_remote_skills_mcp_command(method: &str) -> bool {
    contains_sorted(REMOTE_SKILLS_MCP_COMMAND_TYPES, method)
}

/// Classify a canonical snake_case `ClientFrame` wire `type` tag by its `machine` field support.
/// Returns `None` for unknown methods not present in `goat2-contracts::ClientFrame`.
pub fn classify_client_frame_machine_support(method: &str) -> Option<ClientFrameMachineSupport> {
    if contains_sorted(CLIENT_FRAME_OPTIONAL_MACHINE_REF, method) {
        Some(ClientFrameMachineSupport::OptionalMachineRef)
    } else if contains_sorted(CLIENT_FRAME_REQUIRED_MACHINE_REF, method) {
        Some(ClientFrameMachineSupport::RequiredMachineRef)
    } else if contains_sorted(CLIENT_FRAME_MACHINE_SCOPED_REFUSED, method) {
        Some(ClientFrameMachineSupport::MachineScopedButRefused)
    } else if contains_sorted(CLIENT_FRAME_SCREEN_RELAY_MACHINE, method) {
        Some(ClientFrameMachineSupport::ScreenRelayMachine)
    } else if contains_sorted(CLIENT_FRAME_LOCAL_ONLY, method) {
        Some(ClientFrameMachineSupport::LocalOnly)
    } else if method == "set_thread_project" {
        // #7315: the tables follow the contract, which gets this frame with the host's side. Until then a phone may
        Some(ClientFrameMachineSupport::OptionalMachineRef)
    } else {
        None
    }
}

/// Classify the canonical outer wire envelope header kind for a known `ClientFrame` wire `type`.
/// Returns `None` for unknown methods not present in `goat2-contracts::ClientFrame`.
pub fn classify_client_frame_wire_header(method: &str) -> Option<ClientFrameWireHeaderKind> {
    classify_client_frame_machine_support(method)?;
    if contains_sorted(CLIENT_FRAME_SUBSCRIPTION_HEADERS, method) {
        Some(ClientFrameWireHeaderKind::Subscription)
    } else if contains_sorted(CLIENT_FRAME_BARE_HEADERS, method) {
        Some(ClientFrameWireHeaderKind::Bare)
    } else if contains_sorted(CLIENT_FRAME_REQUEST_NO_CID_HEADERS, method) {
        Some(ClientFrameWireHeaderKind::RequestNoClientRequestId)
    } else {
        Some(ClientFrameWireHeaderKind::Command)
    }
}

pub fn is_remote_branching_command(method: &str) -> bool {
    contains_sorted(CLIENT_FRAME_MACHINE_SCOPED_REFUSED, method)
}

pub fn method_supports_remote_machine_with_gates(
    method: &str,
    flags: &RemoteCommandGateFlags,
) -> bool {
    method_supports_remote_machine(method)
        || (flags.remote_conversation_branching && is_remote_branching_command(method))
}

pub fn method_supports_remote_machine(method: &str) -> bool {
    matches!(
        classify_client_frame_machine_support(method),
        Some(
            ClientFrameMachineSupport::OptionalMachineRef
                | ClientFrameMachineSupport::RequiredMachineRef
        )
    )
}

pub fn remote_machine_label(machine: &WireMachineRef) -> &str {
    let trimmed = js_trim(&machine.name);
    if trimmed.is_empty() {
        &machine.node_id
    } else {
        trimmed
    }
}

pub fn remote_panels_outdated_error(machine: &WireMachineRef) -> RemoteCommandBlock {
    let label = remote_machine_label(machine);
    RemoteCommandBlock {
        category: RemoteGateCategory::Panels,
        code: "unavailable".into(),
        reason: "remote_outdated".into(),
        message: format!(
            "This host runs an older GOAT 2; update it to use remote Files, terminal and Git on {label}."
        ),
        retryable: false,
    }
}

pub fn remote_settings_outdated_error(machine: &WireMachineRef) -> RemoteCommandBlock {
    let label = remote_machine_label(machine);
    RemoteCommandBlock {
        category: RemoteGateCategory::Settings,
        code: "failed_precondition".into(),
        reason: "remote_outdated".into(),
        message: format!(
            "This host runs an older GOAT 2; update it to manage settings on {label}."
        ),
        retryable: false,
    }
}

pub fn remote_provider_flows_outdated_error(machine: &WireMachineRef) -> RemoteCommandBlock {
    let label = remote_machine_label(machine);
    RemoteCommandBlock {
        category: RemoteGateCategory::ProviderFlows,
        code: "failed_precondition".into(),
        reason: "remote_outdated".into(),
        message: format!(
            "Update GOAT 2 on this machine to install or sign in to providers on {label} from here."
        ),
        retryable: false,
    }
}

pub fn remote_storage_outdated_error(machine: &WireMachineRef) -> RemoteCommandBlock {
    let label = remote_machine_label(machine);
    RemoteCommandBlock {
        category: RemoteGateCategory::Storage,
        code: "failed_precondition".into(),
        reason: "remote_outdated".into(),
        message: format!("This host runs an older GOAT 2; update it to manage storage on {label}."),
        retryable: false,
    }
}

pub fn remote_branching_outdated_error(machine: &WireMachineRef) -> RemoteCommandBlock {
    let label = remote_machine_label(machine);
    RemoteCommandBlock {
        category: RemoteGateCategory::Branching,
        code: "failed_precondition".into(),
        reason: "remote_outdated".into(),
        message: format!(
            "Update GOAT 2 on the connected host to edit earlier messages and switch versions on {label}."
        ),
        retryable: false,
    }
}

pub fn params_has_thread_id(params: &Map<String, Value>) -> bool {
    params
        .get("threadId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
}

pub fn remote_panel_capability_block(
    method: &str,
    has_thread_id: bool,
    machine: Option<&WireMachineRef>,
    remote_panels: bool,
) -> Option<RemoteCommandBlock> {
    if remote_panels {
        return None;
    }
    let machine = machine?;
    let is_thread_scoped_list_refs = method == "list_refs" && has_thread_id;
    if !is_remote_panel_command(method) && !is_thread_scoped_list_refs {
        return None;
    }
    if method == "forge_providers" && !has_thread_id {
        return None;
    }
    Some(remote_panels_outdated_error(machine))
}

pub fn remote_settings_capability_block(
    method: &str,
    has_thread_id: bool,
    machine: Option<&WireMachineRef>,
    flags: &RemoteCommandGateFlags,
) -> Option<RemoteCommandBlock> {
    let target = machine?;
    let gate = |supported: bool| {
        if supported {
            None
        } else {
            Some(remote_settings_outdated_error(target))
        }
    };

    if matches!(method, "run_storage_cleanup" | "subscribe_storage_cleanup") {
        return if flags.remote_storage_supported != Some(true) {
            Some(remote_storage_outdated_error(target))
        } else {
            None
        };
    }
    if method == "patch_provider_accounts" {
        return gate(flags.multi_account_settings_supported == Some(true));
    }
    if is_remote_provider_setup_command(method) {
        return gate(flags.remote_provider_setup);
    }
    if method == "upsert_mcp_server" {
        return gate(flags.remote_mcp_edit);
    }
    if method == "forge_github_app" || (method == "forge_providers" && !has_thread_id) {
        return gate(flags.remote_source_control);
    }
    if matches!(
        method,
        "computer_use_permissions"
            | "computer_use_install_driver"
            | "list_computer_use_apps"
            | "revoke_computer_use_app"
    ) {
        return gate(flags.remote_computer_use);
    }
    if method == "device_settings" {
        return gate(flags.remote_devices);
    }
    if matches!(
        method,
        "list_secrets" | "create_secret" | "rotate_secret" | "revoke_secret"
    ) {
        return gate(flags.remote_secrets);
    }
    if method.starts_with("memory_") && method != "memory_turn_receipt" {
        return gate(flags.remote_memory);
    }
    if method == "fleet_routing" {
        return gate(flags.remote_fleet_routing);
    }
    if method == "cloud_agent" {
        return gate(flags.cloud_agents);
    }
    if is_remote_bot_command(method) {
        return gate(flags.remote_bots);
    }
    if is_remote_routine_command(method) {
        return gate(flags.remote_routines);
    }
    if is_remote_skills_mcp_command(method) && !has_thread_id {
        return gate(flags.remote_skills_mcp);
    }
    if is_remote_provider_flow_command(method)
        && flags.remote_provider_flows_supported != Some(true)
    {
        return Some(remote_provider_flows_outdated_error(target));
    }
    if flags.remote_settings || !is_remote_settings_command(method) {
        return None;
    }
    Some(remote_settings_outdated_error(target))
}

pub fn remote_command_capability_block(
    method: &str,
    has_thread_id: bool,
    machine: Option<&WireMachineRef>,
    flags: &RemoteCommandGateFlags,
) -> Option<RemoteCommandBlock> {
    if is_remote_branching_command(method) && !flags.remote_conversation_branching {
        return machine.map(remote_branching_outdated_error);
    }
    remote_panel_capability_block(method, has_thread_id, machine, flags.remote_panels)
        .or_else(|| remote_settings_capability_block(method, has_thread_id, machine, flags))
}

pub fn remote_command_capability_block_for_params(
    method: &str,
    params: &Map<String, Value>,
    machine: Option<&WireMachineRef>,
    flags: &RemoteCommandGateFlags,
) -> Option<RemoteCommandBlock> {
    remote_command_capability_block(method, params_has_thread_id(params), machine, flags)
}
