//! The MCP paths of GOAT apps: `goat_apps.discover` and `app.<slug>.<tool>` for everybody an app is open to, and
//! `goat_apps.list` and `goat_apps.manage` for the owner's own conversations. What they do is in [crate::apps].

use goat2_contracts::goat_app::split_app_tool;
use goat2_host_kit::primitives::sha256_hex;
pub use goat2_host_mcp_catalog::APP_TOOL;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::provider_lifecycle::ProviderGateSpec;
use crate::api::{ErrorCode, SurfaceResult};

pub const DISCOVER: &str = "goat_apps.discover";
pub const LIST: &str = "goat_apps.list";
pub const MANAGE: &str = "goat_apps.manage";

/// What [MANAGE] can do. `goat_apps.<action>` is the same call with the action's own arguments.
pub const ACTIONS: [&str; 18] = [
    "preview_github",
    "install_github",
    "preview_release",
    "install_release",
    "preview_local",
    "install_local",
    "update_sha",
    "update_release",
    "uninstall",
    "set_permissions",
    "set_bridge",
    "bind_secret",
    "bind_webhook",
    "pin_rail",
    "open",
    "close",
    "remix_local",
    "publish_prepare",
];

/// `goat_apps.discover`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiscoverArgs {
    #[serde(default)]
    pub query: Option<String>,
}

/// `goat_apps.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListArgs {
    #[serde(default)]
    pub app_id: Option<String>,
}

/// `goat_apps.manage`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManageArgs {
    pub action: String,
    #[serde(default)]
    pub args: Value,
    pub client_request_id: String,
}

pub fn handles(path: &str) -> bool {
    matches!(path, DISCOVER | LIST | MANAGE | APP_TOOL) || split_app_tool(path).is_some()
}

/// `app.<slug>.<tool>` as [APP_TOOL], with the tool's path and arguments in its own, and `goat_apps.<action>` as
/// [MANAGE]. Every app tool is one path to the router, so no check before the hub's own can answer differently for an
/// app that is installed.
pub fn one_path(path: &str, mut args: Value) -> (&str, Value) {
    if split_app_tool(path).is_some() {
        return (APP_TOOL, json!({ "path": path, "args": args }));
    }
    match path.strip_prefix("goat_apps.") {
        Some("get") => (LIST, args),
        Some(action) if ACTIONS.contains(&action) => {
            let mut call = json!({ "action": action });
            let key = args
                .as_object_mut()
                .and_then(|args| args.remove("clientRequestId"));
            if let Some(key) = key {
                call["clientRequestId"] = key;
            }
            call["args"] = args;
            (MANAGE, call)
        }
        _ => (path, args),
    }
}

/// What the control gate is told about one call of [MANAGE]: which call it is, and `change`, what the person reads.
pub fn gate_target(call: &ManageArgs, change: &str) -> String {
    let digest = sha256_hex(json!([call, change]).to_string().as_bytes());
    format!("{digest}\n{change}")
}

/// Whether a call of [MANAGE] that did not succeed changed nothing, so that the same call may come again once the person
/// answered or the cause is gone. Everything is decided before the first change. Only a failure inside GOAT can come later.
pub fn may_come_again(result: &SurfaceResult) -> bool {
    match result {
        SurfaceResult::Ok { .. } => false,
        SurfaceResult::NeedsHuman { .. } => true,
        SurfaceResult::Error { error } => {
            !matches!(error.code, ErrorCode::Internal | ErrorCode::UnknownOutcome)
        }
    }
}

pub(super) fn gate_spec(target: Option<&str>) -> Result<ProviderGateSpec, &'static str> {
    let bound = target.and_then(|target| target.split_once('\n'));
    let (digest, change) = bound.ok_or("goat_apps.manage requires its checked change.")?;
    Ok(ProviderGateSpec {
        scope: format!("goat_apps.manage:{digest}"),
        full_access_bypass: true,
        allow_session: false,
        // Always the same title: a Decline earlier in the run is found by it.
        summary: "Allow this agent to manage GOAT apps?".to_owned(),
        detail: format!("The agent wants to {change} Approve only if you want exactly this."),
        handoff_title: "Managing GOAT apps needs a person's approval of this exact call here. GOAT asked them on the needs-you card; call again with the same arguments once they answer.".to_owned(),
    })
}
