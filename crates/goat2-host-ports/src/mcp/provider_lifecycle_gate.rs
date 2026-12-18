//! Gate-target parsing and write-approval policy specs for provider lifecycle and extended
//! control-plane write tools.

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Compute the `GatePolicy` target string for pre-key authorization in `call_pipeline.rs`.
/// Returns `None` when the call is a read-only inspection (`action: "status"`) that does not
/// require write approval, or `Some(target_opt)` for write-gated actions.
pub fn pre_key_gate_target(path: &str, args: &Value) -> Option<Option<String>> {
    let raw_host = args
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_instance = || {
        args.get("instanceId")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    };
    match path {
        "provider.install" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("start");
            if action == "status" {
                return None;
            }
            if action == "remove" {
                let inst = raw_instance();
                return Some(Some(match raw_host {
                    Some(h) => format!("remove:instance:{inst}|mcp_host:{h}"),
                    None => format!("remove:instance:{inst}"),
                }));
            }
            Some(raw_host.map(|h| format!("mcp_host:{h}")))
        }
        "provider.login" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("start");
            if action == "status" {
                return None;
            }
            let handoff = args
                .get("handoff")
                .and_then(Value::as_str)
                .unwrap_or("auto");
            if action == "start" && handoff == "aside" {
                let inst = args
                    .get("instanceId")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                return Some(Some(match raw_host {
                    Some(h) => format!("aside:{inst}|mcp_host:{h}"),
                    None => format!("aside:local:{inst}"),
                }));
            }
            Some(raw_host.map(|h| format!("mcp_host:{h}")))
        }
        "provider.remove" | "provider.logout" => {
            let inst = raw_instance();
            Some(Some(match raw_host {
                Some(h) => format!("instance:{inst}|mcp_host:{h}"),
                None => format!("instance:{inst}"),
            }))
        }
        "provider.add" | "provider.auth_respond" => Some(raw_host.map(|h| format!("mcp_host:{h}"))),
        _ => None,
    }
}

/// Policy fields for provider lifecycle write-gate approvals (used by `goat2-host-control-runtime`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderGateSpec {
    pub scope: String,
    pub full_access_bypass: bool,
    pub allow_session: bool,
    pub summary: String,
    pub detail: String,
    pub handoff_title: String,
}

/// Deterministic single-call approval target binding `workflow.run`'s security-sensitive fields
/// (interpreter, script path or inline digest, expected SHA-256, workspace write flag, network
/// mode, and payload digest) so an approval cannot be reused for a different script or mode.
pub fn workflow_run_gate_target(args: &crate::mcp::control_extended::WorkflowRunArgs) -> String {
    let mut h = Sha256::new();
    let interp = args.interpreter.trim();
    let net = args.network.as_deref().unwrap_or("deny").trim();
    let write = args.allow_workspace_write.unwrap_or(false);
    h.update(b"workflow.run:v1\0");
    h.update(interp.as_bytes());
    h.update([0]);
    if let Some(path) = args.script_path.as_deref() {
        h.update(b"file\0");
        h.update(path.as_bytes());
    } else if let Some(script) = args.script.as_deref() {
        h.update(b"inline\0");
        h.update(script.as_bytes());
    }
    h.update([0]);
    if let Some(expected) = args.expected_sha256.as_deref() {
        h.update(expected.trim().to_ascii_lowercase().as_bytes());
    }
    h.update([0, u8::from(write), 0]);
    h.update(net.as_bytes());
    h.update([0]);
    if let Some(payload) = &args.payload {
        h.update(payload.to_string().as_bytes());
    }
    let digest = format!("{:x}", h.finalize());
    let source_label = if let Some(path) = args.script_path.as_deref() {
        let safe_name = std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("script");
        let safe_short: String = safe_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(32)
            .collect();
        format!(
            "file:{}",
            if safe_short.is_empty() {
                "script"
            } else {
                safe_short.as_str()
            }
        )
    } else {
        "inline".to_owned()
    };
    format!(
        "interp={interp};src={source_label};write={write};net={net};digest={}",
        &digest[..16]
    )
}

type ScopedInstanceTarget<'a> = (&'a str, Option<(&'a str, &'a str)>);

fn parse_scoped_instance_target<'a>(
    raw: &'a str,
    err: &'static str,
) -> Result<ScopedInstanceTarget<'a>, &'static str> {
    let rest = raw.strip_prefix("instance:").ok_or(err)?;
    match rest.split_once('|') {
        Some((inst, host_part)) => {
            if !crate::control::provider::validate_instance_id(inst) {
                return Err(err);
            }
            let (node_id, label) = host_part
                .strip_prefix("host:")
                .and_then(|h| h.split_once(':'))
                .filter(|(id, lbl)| !id.is_empty() && !id.contains(':') && !lbl.is_empty())
                .ok_or(err)?;
            Ok((inst, Some((node_id, label))))
        }
        None => {
            if !crate::control::provider::validate_instance_id(rest) {
                return Err(err);
            }
            Ok((rest, None))
        }
    }
}

/// Compute per-action `GatePolicy` fields for provider/settings/machine write tools.
pub fn gate_policy_spec(
    path: &str,
    target: Option<&str>,
    settings_write_scope: &str,
) -> Result<ProviderGateSpec, &'static str> {
    match path {
        "provider.remove" | "provider.logout" => {
            let err = "provider.remove and provider.logout require a valid target instanceId.";
            let (inst, remote) = parse_scoped_instance_target(target.ok_or(err)?, err)?;
            let (scope, where_label) = match remote {
                Some((node_id, label)) => (
                    format!("{path}:host:{node_id}:instance:{inst}"),
                    format!(" on {label}"),
                ),
                None => (format!("{path}:instance:{inst}"), String::new()),
            };
            Ok(ProviderGateSpec {
                scope: scope.clone(),
                full_access_bypass: true,
                allow_session: false,
                summary: format!("Allow this agent to run {path}{where_label}?"),
                detail: format!(
                    "The agent wants to run {path} for provider instance '{inst}'{where_label} to remove a provider instance or sign out its credentials."
                ),
                handoff_title: format!(
                    "This needs a person's explicit {scope} approval for {path} on '{inst}'{where_label}. GOAT asked them on the needs-you card; call again once they answer."
                ),
            })
        }
        "provider.install" if target.is_some_and(|t| t.starts_with("remove:")) => {
            let err = "provider.install (remove) requires a valid target instanceId.";
            let rest = target.and_then(|t| t.strip_prefix("remove:")).ok_or(err)?;
            let (inst, remote) = parse_scoped_instance_target(rest, err)?;
            let (scope, where_label) = match remote {
                Some((node_id, label)) => (
                    format!("provider.install.remove:host:{node_id}:instance:{inst}"),
                    format!(" on {label}"),
                ),
                None => (
                    format!("provider.install.remove:instance:{inst}"),
                    String::new(),
                ),
            };
            Ok(ProviderGateSpec {
                scope: scope.clone(),
                full_access_bypass: true,
                allow_session: false,
                summary: format!("Allow this agent to uninstall a provider CLI{where_label}?"),
                detail: format!(
                    "The agent wants to run provider.install (remove) for '{inst}'{where_label} to uninstall a GOAT-managed provider CLI."
                ),
                handoff_title: format!(
                    "Uninstalling provider CLI '{inst}'{where_label} needs explicit {scope} approval. GOAT asked them on the needs-you card; call again once they answer."
                ),
            })
        }
        "provider.login" if target.is_some_and(|t| t.starts_with("aside:")) => {
            let rest = target.and_then(|t| t.strip_prefix("aside:")).unwrap_or("");
            if rest.trim().is_empty() {
                return Err("provider.login with handoff 'aside' requires a target scope.");
            }
            Ok(ProviderGateSpec {
                scope: format!("provider.aside_oauth:{rest}"),
                full_access_bypass: true,
                allow_session: false,
                summary: "Open provider sign-in in Aside Browser?".to_owned(),
                detail: format!(
                    "The agent wants to open a provider sign-in tab in Aside Browser ({rest}) via provider.login (handoff: aside). Approve only if you want to complete this sign-in in Aside."
                ),
                handoff_title: "Opening provider sign-in in Aside Browser needs a person's explicit single-call approval. GOAT asked them on the needs-you card; call again once they answer.".to_owned(),
            })
        }
        "machine.hide" | "machine.unhide" => Ok(ProviderGateSpec {
            scope: settings_write_scope.to_owned(),
            full_access_bypass: true,
            allow_session: true,
            summary: "Allow this agent to hide or show a machine?".to_owned(),
            detail: format!(
                "The agent wants to run {path} to change whether a bound machine shows in this host's fleet views."
            ),
            handoff_title: format!(
                "This needs a person's {settings_write_scope} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
            ),
        }),
        "workflow.run" => {
            let bound = target
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or("workflow.run requires a bound execution target.")?;
            let scope = format!("workflow.run:{bound}");
            Ok(ProviderGateSpec {
                scope,
                full_access_bypass: true,
                allow_session: false,
                summary: "Allow this agent to run a sandboxed workflow script?".to_owned(),
                detail: format!(
                    "The agent wants to execute a sandboxed dynamic workflow script via workflow.run ({bound}). Approve only if you trust this exact script, workspace write mode, and network setting."
                ),
                handoff_title: format!(
                    "Running workflow.run ({bound}) needs a person's explicit single-call approval. GOAT asked them on the needs-you card; call again once they answer."
                ),
            })
        }
        _ => {
            if let Some((node_id, label)) = target
                .and_then(|t| t.strip_prefix("host:"))
                .and_then(|rest| rest.split_once(':'))
                .filter(|(id, lbl)| !id.is_empty() && !lbl.is_empty())
            {
                Ok(ProviderGateSpec {
                    scope: format!("{settings_write_scope}:host:{node_id}"),
                    full_access_bypass: true,
                    allow_session: true,
                    summary: format!("Allow this agent to change GOAT settings on {label}?"),
                    detail: format!(
                        "The agent wants to run {path} on remote machine '{label}' ({node_id}) to change host settings or providers."
                    ),
                    handoff_title: format!(
                        "This needs a person's {settings_write_scope} approval for {path} on {label}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            } else {
                Ok(ProviderGateSpec {
                    scope: settings_write_scope.to_owned(),
                    full_access_bypass: true,
                    allow_session: true,
                    summary: "Allow this agent to change GOAT settings?".to_owned(),
                    detail: format!(
                        "The agent wants to run {path} to change host settings, providers, or machines."
                    ),
                    handoff_title: format!(
                        "This needs a person's {settings_write_scope} approval for {path}. GOAT asked them on the needs-you card; call again once they answer."
                    ),
                })
            }
        }
    }
}

/// Parsed form of a pre-key gate target that may carry an `mcp_host:` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedGateTarget<'a> {
    Plain(Option<&'a str>),
    McpHost(&'a str),
    InstanceMcpHost { instance: &'a str, host: &'a str },
    RemoveInstanceMcpHost { instance: &'a str, host: &'a str },
    AsideMcpHost { instance: &'a str, host: &'a str },
}

pub fn parse_gate_target(target: Option<&str>) -> ParsedGateTarget<'_> {
    if let Some(raw_host) = target.and_then(|t| t.strip_prefix("mcp_host:")) {
        ParsedGateTarget::McpHost(raw_host)
    } else if let Some(rest) = target.and_then(|t| t.strip_prefix("instance:"))
        && let Some((instance, host)) = rest.split_once("|mcp_host:")
    {
        ParsedGateTarget::InstanceMcpHost { instance, host }
    } else if let Some(rest) = target.and_then(|t| t.strip_prefix("remove:instance:"))
        && let Some((instance, host)) = rest.split_once("|mcp_host:")
    {
        ParsedGateTarget::RemoveInstanceMcpHost { instance, host }
    } else if let Some(rest) = target.and_then(|t| t.strip_prefix("aside:"))
        && let Some((instance, host)) = rest.split_once("|mcp_host:")
    {
        ParsedGateTarget::AsideMcpHost { instance, host }
    } else {
        ParsedGateTarget::Plain(target)
    }
}
