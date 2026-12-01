//! Control-plane handlers for `machine.status`, `machine.connect`, `machine.trust`,
//! and `machine.forget`.

use goat2_contracts::{ClientFrame, MachineInterest, MachineRef, is_ecmascript_whitespace};
use serde_json::json;

use crate::api::{
    Caller, ErrorCode, MachineConnectArgs, MachineForgetArgs, MachineStatusArgs, MachineTrustArgs,
    SurfaceResult, WsHost,
};
use crate::core::Host;

/// Validates a machine device id: 1..=256 ASCII chars, starts with an ASCII alphanumeric,
/// and contains only ASCII alphanumeric, `.`, `_`, or `-`.
pub(crate) fn validate_device_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 256 {
        return false;
    }
    bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Validates a Pen 2 node id: exactly 26 lowercase base32 characters (`a..=z` or `2..=7`).
pub(crate) fn validate_pen_node_id(id: &str) -> bool {
    id.len() == 26
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// Parses a machine interest level (`"focus"`, `"visible"`, `"summary"`).
pub(crate) fn parse_interest(value: &str) -> Option<MachineInterest> {
    match value {
        "focus" => Some(MachineInterest::Focus),
        "visible" => Some(MachineInterest::Visible),
        "summary" => Some(MachineInterest::Summary),
        _ => None,
    }
}

fn clean_machine_name(value: &str) -> Option<String> {
    let trimmed = value.trim_matches(is_ecmascript_whitespace);
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > 256
        || trimmed.chars().any(char::is_control)
        || trimmed.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// `machine.status`: read local and fleet machine status (read-only; no approval prompt).
pub(crate) async fn status(
    host: &Host,
    _caller: &Caller,
    args: MachineStatusArgs,
) -> SurfaceResult {
    if let Some(ref node_id) = args.node_id
        && !validate_device_id(node_id)
    {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let this_machine = WsHost::this_machine(host);
    let (mut machines, mut alerts) = match WsHost::fleet(host) {
        Some(Ok(snapshot)) => (snapshot.machines, snapshot.alerts),
        Some(Err(reason)) => {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "fleet_unavailable",
                crate::control::redact_host_text(host, &reason),
                true,
            );
        }
        None => (Vec::new(), host.inner.identity_alerts.list()),
    };

    if let Some(ref target) = args.node_id {
        machines.retain(|m| m.status.machine.node_id == *target);
        alerts.retain(|a| {
            a.machine.node_id == *target || a.holder.as_ref().is_some_and(|h| h.node_id == *target)
        });
        if machines.is_empty() {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "machine_not_found",
                format!("Machine '{target}' was not found."),
                false,
            );
        }
    }

    let mut out = json!({
        "thisMachine": this_machine,
        "machines": machines,
        "alerts": alerts,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.connect`: open a machine connection via `OpenMachine` and optionally apply
/// `SetMachineInterest`.
pub(crate) async fn connect(
    host: &Host,
    caller: &Caller,
    args: MachineConnectArgs,
) -> SurfaceResult {
    const PATH: &str = "machine.connect";

    if !validate_device_id(&args.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }
    let cleaned_name = match args.name.as_deref() {
        Some(raw) => match clean_machine_name(raw) {
            Some(name) => Some(name),
            None => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_machine_name",
                    "Machine name must be non-empty, at most 256 UTF-16 units, and contain no control characters.",
                    false,
                );
            }
        },
        None => None,
    };
    let parsed_interest = match args.interest.as_deref() {
        Some(raw) => match parse_interest(raw) {
            Some(level) => Some(level),
            None => {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_interest",
                    "interest must be one of: focus, visible, summary.",
                    false,
                );
            }
        },
        None => None,
    };

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let resolved_name = cleaned_name
        .or_else(|| {
            WsHost::this_machine(host)
                .filter(|m| m.node_id == args.node_id)
                .map(|m| m.name)
        })
        .or_else(|| {
            WsHost::fleet(host)
                .and_then(Result::ok)
                .and_then(|snapshot| {
                    snapshot
                        .machines
                        .into_iter()
                        .find(|m| m.status.machine.node_id == args.node_id)
                        .map(|m| m.status.machine.name)
                })
        })
        .unwrap_or_else(|| args.node_id.clone());

    let machine = MachineRef {
        node_id: args.node_id.clone(),
        name: resolved_name,
    };

    let open_frame = ClientFrame::OpenMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(
            caller,
            PATH,
            &format!("{}:open", args.client_request_id),
        ),
        machine: machine.clone(),
    };
    if let Err(error) = WsHost::command(host, open_frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    if let Some(level) = parsed_interest.clone() {
        let interest_frame = ClientFrame::SetMachineInterest {
            req_id: "mcp".to_owned(),
            client_request_id: crate::control::command_key(
                caller,
                PATH,
                &format!("{}:interest", args.client_request_id),
            ),
            machine: machine.clone(),
            level,
        };
        if let Err(error) = WsHost::command(host, interest_frame).await {
            return crate::control::command_error_to_surface(host, error);
        }
    }

    let mut out = json!({
        "connected": true,
        "machine": machine,
        "interest": parsed_interest,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.trust`: trust a changed machine identity via `TrustMachine`.
pub(crate) async fn trust(host: &Host, caller: &Caller, args: MachineTrustArgs) -> SurfaceResult {
    const PATH: &str = "machine.trust";

    if !validate_pen_node_id(&args.pen_node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_pen_node_id",
            "penNodeId must be 26 lowercase base32 characters (a-z, 2-7).",
            false,
        );
    }
    if !validate_device_id(&args.device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_device_id",
            "deviceId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let target = format!("{}:{}", args.pen_node_id, args.device_id);
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, Some(&target))
            .await
        {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let frame = ClientFrame::TrustMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        pen_node_id: args.pen_node_id.clone(),
        device_id: args.device_id.clone(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "trusted": true,
        "penNodeId": args.pen_node_id,
        "deviceId": args.device_id,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}

/// `machine.forget`: forget a bound remote machine via `ForgetMachine`.
pub(crate) async fn forget(host: &Host, caller: &Caller, args: MachineForgetArgs) -> SurfaceResult {
    const PATH: &str = "machine.forget";

    if !validate_device_id(&args.node_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "nodeId must start with a letter or digit and use only letters, digits, '.', '_' or '-' (1 to 256 characters).",
            false,
        );
    }

    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let frame = ClientFrame::ForgetMachine {
        req_id: "mcp".to_owned(),
        client_request_id: crate::control::command_key(caller, PATH, &args.client_request_id),
        node_id: args.node_id.clone(),
    };
    if let Err(error) = WsHost::command(host, frame).await {
        return crate::control::command_error_to_surface(host, error);
    }

    let mut out = json!({
        "forgotten": true,
        "nodeId": args.node_id,
    });
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
