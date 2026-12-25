//! Single canonical routed RPC envelope builder (`R-19A`).
//!
//! Structurally eliminates dropped `machine` refs on iOS and Android by combining:
//! 1. Strict ID-space validation (`HostEnvironmentId` vs 26-char Pen transport node IDs).
//! 2. Exhaustive `ClientFrame` remote-routing classification (`remote_gates`): fails closed on
//!    local-only, screen-relay, refused (`rewind_branch`/`switch_branch`), or unknown remote RPCs.
//! 3. Optional `HostStatus` capability gate enforcement (`remote_command_capability_block`).
//! 4. Automatic `machine: { "nodeId", "name" }` injection for remote peers (`target_node_id !=
//!    transport_env_id`) and required-machine frames, plus redundant self-`machine` stripping on
//!    local `OptionalMachineRef` frames.
//! 5. Exact wire header synthesis (`reqId` + `clientRequestId`, `reqId`-only, `subId`-only, or
//!    bare) matching `goat2-contracts::ClientFrame` closed schemas.

use crate::indexes::{REMOTE_MACHINE_ID_PREFIX, js_trim};
use crate::routing::{
    HostEnvironmentId, MAX_MACHINE_NAME_UTF16, RoutingError, WireMachineRef, parse_remote_thread_id,
};
use crate::rpc::codec::{check_size, safe_json_error_reason, validate_identifier};
use crate::rpc::remote_gates::{
    ClientFrameMachineSupport, ClientFrameWireHeaderKind, RemoteCommandBlock,
    RemoteCommandGateFlags, classify_client_frame_machine_support,
    classify_client_frame_wire_header, remote_command_capability_block_for_params,
};
use crate::rpc::types::MAX_RPC_FRAME_BYTES;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;
use thiserror::Error;

const RESERVED_ENVELOPE_KEYS: &[&str] = &["type", "reqId", "clientRequestId", "subId"];
const THREAD_ID_FIELDS: &[&str] = &["threadId", "targetThreadId", "parentThreadId", "sideChatOf"];

fn is_unparsed_remote_id(id: &str) -> bool {
    js_trim(id).starts_with(REMOTE_MACHINE_ID_PREFIX) || parse_remote_thread_id(id).is_some()
}

/// Validated, serialized Host WS routed RPC envelope ready to transmit over `transport_env_id`.
///
/// `Debug` redacts `payload_json` so application payloads never leak into logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutedRpcEnvelope {
    pub method: String,
    pub target_node_id: String,
    pub transport_env_id: String,
    pub is_remote: bool,
    pub injected_machine: Option<WireMachineRef>,
    pub wire_header_kind: ClientFrameWireHeaderKind,
    pub payload_json: String,
}

impl fmt::Debug for RoutedRpcEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoutedRpcEnvelope")
            .field("method", &self.method)
            .field("target_node_id", &self.target_node_id)
            .field("transport_env_id", &self.transport_env_id)
            .field("is_remote", &self.is_remote)
            .field("injected_machine", &self.injected_machine)
            .field("wire_header_kind", &self.wire_header_kind)
            .field("payload_json", &"[REDACTED]")
            .finish()
    }
}

/// Fail-closed error surface for [`build_routed_rpc_envelope`] and
/// [`build_routed_rpc_envelope_with_gates`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RoutedRpcError {
    #[error("invalid identifier `{field}`: {reason}")]
    InvalidIdentifier { field: String, reason: String },
    #[error("invalid host environment id for `{field}`")]
    InvalidHostEnvironmentId { field: String },
    #[error("pen transport node id cannot be used for `{field}`")]
    ConflatedPenNodeId { field: String },
    #[error("invalid params_json: {reason}")]
    InvalidParamsJson { reason: String },
    #[error("params_json must not override reserved wire key `{key}`")]
    ReservedEnvelopeKey { key: String },
    #[error("params_json.threadId must not carry unparsed `goat2-remote:` prefix")]
    UnparsedRemoteThreadId,
    #[error("invalid params_json.machine: {reason}")]
    InvalidMachineRef { reason: String },
    #[error("params_json.machine.nodeId conflicts with target_node_id")]
    ConflictingMachineTarget,
    #[error("method `{method}` is local-only and cannot be routed to a remote peer")]
    LocalOnlyRemoteAttempt { method: String },
    #[error("method `{method}` does not support remote peer execution yet")]
    RemoteUnsupported { method: String },
    #[error("unknown method `{method}` cannot be routed to a remote peer")]
    UnknownRemoteMethod { method: String },
    #[error("method `{method}` requires a non-empty `client_request_id`")]
    MissingClientRequestId { method: String },
    #[error("remote command gate blocked `{method}` ({}): {}", block.reason, block.message)]
    RemoteCapabilityBlocked {
        method: String,
        block: RemoteCommandBlock,
    },
    #[error("routed RPC frame of {bytes} bytes exceeds limit of {limit} bytes")]
    PayloadTooLarge { bytes: u64, limit: u64 },
}

fn parse_env_id(field: &str, raw: &str) -> Result<HostEnvironmentId, RoutedRpcError> {
    HostEnvironmentId::parse(js_trim(raw)).map_err(|err| match err {
        RoutingError::ConflatedPenNodeId => RoutedRpcError::ConflatedPenNodeId {
            field: field.into(),
        },
        _ => RoutedRpcError::InvalidHostEnvironmentId {
            field: field.into(),
        },
    })
}

fn clean_name(raw: &str) -> Option<String> {
    let trimmed = js_trim(raw);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > MAX_MACHINE_NAME_UTF16
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_existing_machine(val: &Value) -> Result<WireMachineRef, RoutedRpcError> {
    let obj = val
        .as_object()
        .ok_or_else(|| RoutedRpcError::InvalidMachineRef {
            reason: "machine must be a closed { nodeId, name } object".into(),
        })?;
    for key in obj.keys() {
        if key != "nodeId" && key != "name" {
            return Err(RoutedRpcError::InvalidMachineRef {
                reason: "machine must contain only `nodeId` and `name`".into(),
            });
        }
    }
    let raw_node_id = obj.get("nodeId").and_then(Value::as_str).ok_or_else(|| {
        RoutedRpcError::InvalidMachineRef {
            reason: "machine.nodeId must be a string".into(),
        }
    })?;
    let env_id = parse_env_id("params.machine.nodeId", raw_node_id)?;
    let raw_name = obj.get("name").and_then(Value::as_str).ok_or_else(|| {
        RoutedRpcError::InvalidMachineRef {
            reason: "machine.name must be a string".into(),
        }
    })?;
    let name = clean_name(raw_name).ok_or_else(|| RoutedRpcError::InvalidMachineRef {
        reason: "machine.name must be non-empty and free of control characters".into(),
    })?;
    Ok(WireMachineRef {
        node_id: env_id.into_string(),
        name,
    })
}

fn validate_id_field(field: &str, value: &str) -> Result<(), RoutedRpcError> {
    validate_identifier(field, value).map_err(|err| match err {
        crate::rpc::RpcError::InvalidRequest { field, reason } => {
            RoutedRpcError::InvalidIdentifier { field, reason }
        }
        _ => RoutedRpcError::InvalidIdentifier {
            field: field.into(),
            reason: "invalid identifier".into(),
        },
    })
}

/// Build the single canonical routed Host WS RPC envelope.
///
/// Validates ID spaces, `remote_gates` machine-routing rules, reserved envelope keys, and wire
/// header shape; auto-injects `machine: { "nodeId", "name" }` when `target_node_id !=
/// transport_env_id` (or when required by the `ClientFrame` schema); and fails closed on
/// local-only, refused, or unknown remote attempts.
///
/// For connected hosts where `HostStatus` `remote*` capability flags are known, prefer
/// [`build_routed_rpc_envelope_with_gates`] so outdated hosts are also refused before sending.
pub fn build_routed_rpc_envelope(
    method: &str,
    params_json: &str,
    target_node_id: &str,
    transport_env_id: &str,
    req_id: &str,
    client_request_id: Option<&str>,
) -> Result<RoutedRpcEnvelope, RoutedRpcError> {
    build_routed_rpc_envelope_with_gates(
        method,
        params_json,
        target_node_id,
        None,
        transport_env_id,
        req_id,
        client_request_id,
        None,
    )
}

/// Build a canonical routed Host WS RPC envelope with optional human-readable `target_machine_name`
/// and connected-host `RemoteCommandGateFlags` enforcement.
#[allow(clippy::too_many_arguments)] // -- canonical routed envelope builder keeps explicit target/transport/gate wire inputs
pub fn build_routed_rpc_envelope_with_gates(
    method: &str,
    params_json: &str,
    target_node_id: &str,
    target_machine_name: Option<&str>,
    transport_env_id: &str,
    req_id: &str,
    client_request_id: Option<&str>,
    gate_flags: Option<&RemoteCommandGateFlags>,
) -> Result<RoutedRpcEnvelope, RoutedRpcError> {
    validate_id_field("method", method)?;
    let target_env = parse_env_id("target_node_id", target_node_id)?;
    let transport_env = parse_env_id("transport_env_id", transport_env_id)?;

    let wire_header_kind =
        classify_client_frame_wire_header(method).unwrap_or(ClientFrameWireHeaderKind::Command);
    match wire_header_kind {
        ClientFrameWireHeaderKind::Bare => {
            if !req_id.is_empty() {
                validate_id_field("req_id", req_id)?;
            }
        }
        _ => {
            validate_id_field("req_id", req_id)?;
        }
    }
    if let Some(cid) = client_request_id {
        validate_id_field("client_request_id", cid)?;
    }

    check_size(params_json.len(), MAX_RPC_FRAME_BYTES).map_err(|_| {
        RoutedRpcError::PayloadTooLarge {
            bytes: params_json.len() as u64,
            limit: MAX_RPC_FRAME_BYTES as u64,
        }
    })?;

    let mut obj: Map<String, Value> = match serde_json::from_str::<Value>(params_json) {
        Ok(Value::Object(map)) => map,
        Ok(_) => {
            return Err(RoutedRpcError::InvalidParamsJson {
                reason: "params_json must be a JSON object".into(),
            });
        }
        Err(err) => {
            return Err(RoutedRpcError::InvalidParamsJson {
                reason: safe_json_error_reason(&err).into(),
            });
        }
    };

    for &key in RESERVED_ENVELOPE_KEYS {
        if obj.contains_key(key) {
            return Err(RoutedRpcError::ReservedEnvelopeKey {
                key: key.to_owned(),
            });
        }
    }

    for &field in THREAD_ID_FIELDS {
        if let Some(val) = obj.get(field)
            && !val.is_null()
        {
            let Some(tid) = val.as_str() else {
                return Err(RoutedRpcError::InvalidParamsJson {
                    reason: format!("params_json.{field} must be a string"),
                });
            };
            if is_unparsed_remote_id(tid) {
                return Err(RoutedRpcError::UnparsedRemoteThreadId);
            }
        }
    }
    // mark_read_many names its threads in entries.
    let entries = obj.get("entries").and_then(Value::as_array);
    if entries.into_iter().flatten().any(|entry| {
        let id = entry.get("threadId").and_then(Value::as_str);
        id.is_some_and(is_unparsed_remote_id)
    }) {
        return Err(RoutedRpcError::UnparsedRemoteThreadId);
    }

    let cleaned_target_name =
        match target_machine_name {
            Some(raw) if !js_trim(raw).is_empty() => Some(clean_name(raw).ok_or_else(|| {
                RoutedRpcError::InvalidMachineRef {
                    reason:
                        "target_machine_name must be free of control characters and within limit"
                            .into(),
                }
            })?),
            _ => None,
        };

    let is_remote = target_env.as_str() != transport_env.as_str();
    let support = classify_client_frame_machine_support(method);

    // Inspect any caller-supplied `machine` field before routing so conflicting targets or
    // non-object/null machine values fail closed instead of being silently overwritten.
    let existing_machine = if let Some(raw_machine) = obj.get("machine") {
        if matches!(support, Some(ClientFrameMachineSupport::ScreenRelayMachine)) && !is_remote {
            // `desktop_screen_attach` carries `ScreenRelayMachine`, not `MachineRef`, on local calls.
            None
        } else {
            let parsed = parse_existing_machine(raw_machine)?;
            if parsed.node_id != target_env.as_str() {
                return Err(RoutedRpcError::ConflictingMachineTarget);
            }
            Some(parsed)
        }
    } else {
        None
    };

    let resolved_machine = || -> WireMachineRef {
        let name = existing_machine
            .as_ref()
            .map(|m| m.name.clone())
            .or_else(|| cleaned_target_name.clone())
            .unwrap_or_else(|| target_env.as_str().to_owned());
        WireMachineRef {
            node_id: target_env.as_str().to_owned(),
            name,
        }
    };

    // The branching frames are routable only through a host known to forward them.
    let branching_open = gate_flags.is_some_and(|flags| flags.remote_conversation_branching);
    let injected_machine = if is_remote {
        match support {
            Some(ClientFrameMachineSupport::MachineScopedButRefused) if !branching_open => {
                return Err(RoutedRpcError::RemoteUnsupported {
                    method: method.to_owned(),
                });
            }
            Some(
                ClientFrameMachineSupport::OptionalMachineRef
                | ClientFrameMachineSupport::RequiredMachineRef
                | ClientFrameMachineSupport::MachineScopedButRefused,
            ) => {
                let machine_ref = resolved_machine();
                if let Some(flags) = gate_flags
                    && let Some(block) = remote_command_capability_block_for_params(
                        method,
                        &obj,
                        Some(&machine_ref),
                        flags,
                    )
                {
                    return Err(RoutedRpcError::RemoteCapabilityBlocked {
                        method: method.to_owned(),
                        block,
                    });
                }
                obj.insert(
                    "machine".into(),
                    serde_json::json!({
                        "nodeId": machine_ref.node_id,
                        "name": machine_ref.name,
                    }),
                );
                Some(machine_ref)
            }
            Some(
                ClientFrameMachineSupport::LocalOnly
                | ClientFrameMachineSupport::ScreenRelayMachine,
            ) => {
                return Err(RoutedRpcError::LocalOnlyRemoteAttempt {
                    method: method.to_owned(),
                });
            }
            None => {
                return Err(RoutedRpcError::UnknownRemoteMethod {
                    method: method.to_owned(),
                });
            }
        }
    } else {
        match support {
            Some(ClientFrameMachineSupport::RequiredMachineRef) => {
                let machine_ref = resolved_machine();
                obj.insert(
                    "machine".into(),
                    serde_json::json!({
                        "nodeId": machine_ref.node_id,
                        "name": machine_ref.name,
                    }),
                );
                Some(machine_ref)
            }
            Some(ClientFrameMachineSupport::OptionalMachineRef) => {
                // Canonical local calls omit redundant self-`machine` so local-only phone guards
                // that reject `machine: Some(...)` never trip on self-addressed frames.
                obj.remove("machine");
                None
            }
            Some(ClientFrameMachineSupport::MachineScopedButRefused) => {
                obj.remove("machine");
                None
            }
            Some(ClientFrameMachineSupport::ScreenRelayMachine) => None,
            Some(ClientFrameMachineSupport::LocalOnly) | None => {
                if existing_machine.is_some() {
                    return Err(RoutedRpcError::LocalOnlyRemoteAttempt {
                        method: method.to_owned(),
                    });
                }
                None
            }
        }
    };

    // Synthesize exact outer Host WS envelope headers matching `goat2-contracts::ClientFrame`.
    obj.insert("type".into(), Value::String(method.to_owned()));
    match wire_header_kind {
        ClientFrameWireHeaderKind::Command => {
            obj.insert("reqId".into(), Value::String(req_id.to_owned()));
            match client_request_id {
                Some(cid) => {
                    obj.insert("clientRequestId".into(), Value::String(cid.to_owned()));
                }
                None if support.is_some() => {
                    return Err(RoutedRpcError::MissingClientRequestId {
                        method: method.to_owned(),
                    });
                }
                None => {}
            }
        }
        ClientFrameWireHeaderKind::RequestNoClientRequestId => {
            obj.insert("reqId".into(), Value::String(req_id.to_owned()));
        }
        ClientFrameWireHeaderKind::Subscription => {
            obj.insert("subId".into(), Value::String(req_id.to_owned()));
        }
        ClientFrameWireHeaderKind::Bare => {}
    }

    let payload_json = serde_json::to_string(&Value::Object(obj)).map_err(|_| {
        RoutedRpcError::InvalidParamsJson {
            reason: "failed to serialize routed RPC envelope".into(),
        }
    })?;
    check_size(payload_json.len(), MAX_RPC_FRAME_BYTES).map_err(|_| {
        RoutedRpcError::PayloadTooLarge {
            bytes: payload_json.len() as u64,
            limit: MAX_RPC_FRAME_BYTES as u64,
        }
    })?;

    Ok(RoutedRpcEnvelope {
        method: method.to_owned(),
        target_node_id: target_env.into_string(),
        transport_env_id: transport_env.into_string(),
        is_remote,
        injected_machine,
        wire_header_kind,
        payload_json,
    })
}
