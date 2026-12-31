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

const ASIDE_THREAD_MCP_ON: &str = "aside_thread_mcp_on:";

/// The gate target of a provider.update that turns on shareActiveThreadMcp. It gives other programs the identity of a
/// running thread, so outside a person's full-access run each such call needs its own approval.
pub fn aside_thread_mcp_gate_target(instance_id: &str) -> String {
    format!("{ASIDE_THREAD_MCP_ON}{instance_id}")
}

pub fn is_aside_thread_mcp_target(target: &str) -> bool {
    target.starts_with(ASIDE_THREAD_MCP_ON)
}

/// Whether a workflow.run target names paths outside the workspace: one line each after the first.
pub fn workflow_target_has_asks(target: &str) -> bool {
    target.trim().contains('\n')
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
/// mode and ports, asked paths, and payload digest) so an approval cannot be reused for a different
/// script or mode.
pub fn workflow_run_gate_target(args: &crate::mcp::control_extended::WorkflowRunArgs) -> String {
    let asks = goat2_host_projects::workflow_access::resolve_workflow_asks(
        args.filesystem_ask.as_deref().unwrap_or_default(),
    );
    workflow_run_gate_target_with(args, &asks)
}

/// [workflow_run_gate_target] for `asks` that were already resolved. The first line identifies the call.
/// Each further line is one path to show the person ([gate_policy_spec]), and with any of them the
/// approval also binds the call's `clientRequestId`.
pub fn workflow_run_gate_target_with(
    args: &crate::mcp::control_extended::WorkflowRunArgs,
    asks: &[goat2_host_projects::sandbox::FilesystemAskRule],
) -> String {
    let label = |text: &str| -> String {
        text.trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(32)
            .collect()
    };
    let write = args.allow_workspace_write.unwrap_or(false);
    let net = args.network.as_deref().unwrap_or("deny");
    let ports = args.allow_local_ports.as_deref().unwrap_or_default();
    let (kind, source) = match (&args.script_path, &args.script) {
        (Some(path), _) => ("file", path.as_str()),
        (None, script) => ("inline", script.as_deref().unwrap_or_default()),
    };
    let payload = args.payload.as_ref().map(Value::to_string);
    let port_list = ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut fields: Vec<Vec<u8>> = [
        "workflow.run:v2",
        args.interpreter.trim(),
        kind,
        source,
        &args
            .expected_sha256
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase(),
        if write { "write" } else { "read" },
        net.trim(),
        &port_list,
        payload.as_deref().unwrap_or_default(),
    ]
    .iter()
    .map(|field| field.as_bytes().to_vec())
    .collect();
    for ask in asks {
        fields.push(ask.path.as_os_str().as_encoded_bytes().to_vec());
        fields.push(vec![u8::from(ask.access.writes()), u8::from(ask.recursive)]);
    }
    if !asks.is_empty() {
        fields.push(args.client_request_id.as_bytes().to_vec());
    }
    // Each field with its length, so no two calls hash the same bytes.
    let mut h = Sha256::new();
    for field in &fields {
        h.update((field.len() as u64).to_be_bytes());
        h.update(field);
    }
    let digest = format!("{:x}", h.finalize());

    let source_label = if kind == "file" {
        let name = std::path::Path::new(source)
            .file_name()
            .and_then(|n| n.to_str())
            .map(label)
            .filter(|name| !name.is_empty());
        format!("file:{}", name.as_deref().unwrap_or("script"))
    } else {
        "inline".to_owned()
    };
    let ports = if ports.is_empty() {
        String::new()
    } else {
        format!(";ports={port_list}")
    };
    let mut target = format!(
        "interp={};src={source_label};write={write};net={}{ports};digest={digest}",
        label(&args.interpreter),
        label(net),
    );
    for ask in asks {
        // Debug form: a path cannot fake another line or hide characters.
        target.push_str(&format!(
            "\n{} {:?}{}",
            if ask.access.writes() {
                "read and change"
            } else {
                "read"
            },
            ask.path,
            if ask.recursive {
                " and everything in it"
            } else {
                ""
            },
        ));
    }
    target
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
        "provider.update" if target.is_some_and(is_aside_thread_mcp_target) => {
            let target = target.unwrap_or_default();
            let instance = &target[ASIDE_THREAD_MCP_ON.len()..];
            Ok(ProviderGateSpec {
                scope: format!("{settings_write_scope}:{target}"),
                full_access_bypass: true,
                allow_session: false,
                summary: "Let Aside act as the active GOAT thread?".to_owned(),
                detail: format!(
                    "The agent wants to turn on \"Share active GOAT thread\" for the Aside account '{instance}'. While an Aside turn runs, every program on this computer with a full-access GOAT MCP token can then act as that thread. Approve only if you asked for this."
                ),
                handoff_title: format!(
                    "Sharing the active GOAT thread with the Aside account '{instance}' needs a person's explicit approval. GOAT asked them on the needs-you card; call again with the same arguments once they answer."
                ),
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
            let (bound, asks) = target
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| t.split_once('\n').unwrap_or((t, "")))
                .ok_or("workflow.run requires a bound execution target.")?;
            let scope = format!("workflow.run:{bound}");
            if !asks.is_empty() {
                // Access outside the workspace: an approval covers these exact paths for this exact call.
                return Ok(ProviderGateSpec {
                    scope,
                    full_access_bypass: true,
                    allow_session: false,
                    summary: "Allow a sandboxed workflow script to use paths outside its workspace?".to_owned(),
                    detail: format!(
                        "The agent wants to execute a sandboxed dynamic workflow script via workflow.run ({bound}). For this run only, the script could:\n{asks}\nApprove only if you trust this exact script with these paths."
                    ),
                    handoff_title: "Using paths outside the workspace needs a person's approval of these exact paths. GOAT asked them on the needs-you card; call again with the same arguments, clientRequestId included, once they answer.".to_owned(),
                });
            }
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
        super::goat_apps::MANAGE => super::goat_apps::gate_spec(target),
        _ if crate::mcp::pen_pairing::is_write_path(path) => {
            let (digest, what) = target
                .and_then(|t| t.split_once('|'))
                .filter(|(d, what)| {
                    d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()) && !what.is_empty()
                })
                .ok_or("pen.* writes require their checked target.")?;
            Ok(ProviderGateSpec {
                scope: format!("{path}:{digest}"),
                full_access_bypass: true,
                allow_session: false,
                summary: format!("Allow this agent to run {path}?"),
                detail: format!("The agent wants to {what}"),
                handoff_title: format!(
                    "{path} needs a person's approval of this exact call. GOAT asked them on the needs-you card; call again with the same arguments once they answer."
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
