//! The checks of a gateway call that are made again before the same request is sent a second time. A refresh or a new
//! session can take half a minute, and a person may have taken the tool, the account or a standing approval away in it.

use axum::http::StatusCode;
use axum::response::Response;
use goat2_contracts::{BotReadOnlyAllowRecord, SessionScope, ToolApprovalTier};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::policy::D5Peek;
use goat2_host_ports::connectors::scope::{BotScopeEvaluator, ScopeDecision};
use serde_json::Value;

use super::McpOAuthBroker;
use super::gateway::{GatewayGrant, access_not_recorded, refusal};
use super::gateway_transfer::WorkspaceCall;
use super::refusal_text::{plain, server_label};

/// Which approval the called tools need, and which reads a person allowed for good.
pub(super) struct ApprovalRules {
    tiers: Vec<Option<ToolApprovalTier>>,
    default_write: Option<ToolApprovalTier>,
    allows: Vec<BotReadOnlyAllowRecord>,
}

impl ApprovalRules {
    pub(super) fn now(service: &ConnectorService, server: &str, payload: &Value) -> Self {
        let mut allows = service.bot_read_only_allows.list();
        allows.retain(|allow| allow.connector_id == server);
        Self {
            tiers: called_tools(payload)
                .map(|name| service.tool_tiers.tier_for(server, name))
                .collect(),
            default_write: service.tool_tiers.default_write_tier(),
            allows,
        }
    }

    /// Whether what they allowed is allowed under later ones too. A new permission takes none away.
    fn hold_under(&self, later: &Self) -> bool {
        self.tiers == later.tiers
            && self.default_write == later.default_write
            && self.allows.iter().all(|allow| later.allows.contains(allow))
    }
}

/// A call that a standing approval let through.
pub(super) struct StandingUse {
    pub(super) tool_name: String,
    pub(super) target: Option<String>,
    pub(super) payload_hash: String,
    pub(super) spends: bool,
}

/// What the first check of a call went by.
pub(super) struct ReplayGate<'a> {
    pub(super) broker: &'a McpOAuthBroker,
    pub(super) grant: &'a GatewayGrant,
    pub(super) account_id: Option<&'a str>,
    pub(super) preset: Option<&'a str>,
    pub(super) workspace: Option<&'a WorkspaceCall>,
    /// The request, None for an answer of the engine, which calls nothing.
    pub(super) payload: Option<&'a Value>,
    pub(super) policy_version: u64,
    /// None without a connector service.
    pub(super) rules: Option<ApprovalRules>,
    pub(super) standing: Vec<StandingUse>,
}

impl ReplayGate<'_> {
    /// Whether the request may still be sent. The error is the answer when it may not.
    #[allow(clippy::result_large_err)] // -- the error is the HTTP answer, as elsewhere in the gateway
    pub(super) fn check(&self) -> Result<(), Response> {
        let server = self.grant.server.as_str();
        let shown = server_label(server);
        let denied = |code, message| Err(refusal(StatusCode::FORBIDDEN, code, message));
        let Some(limits) = self.broker.limits_for(&self.grant.thread_id, server) else {
            return denied(
                "mcp_oauth_scope_denied",
                format!("This thread may not use the MCP server '{shown}'."),
            );
        };
        let bindings = limits.bindings.as_ref();
        if bindings.map_or(0, |b| b.policy_version) != self.policy_version
            || !SessionScope::opens_server(bindings, server, self.account_id)
        {
            return denied(
                "connector_policy_changed",
                format!(
                    "What this bot may do on '{shown}' changed during the call. It was not sent again."
                ),
            );
        }
        if self.broker.disconnect_unfinished(server) {
            return Err(access_not_recorded(
                server,
                "this connector is being disconnected",
            ));
        }
        if let Some(workspace) = self.workspace {
            workspace.check()?;
        }
        let Some(payload) = self.payload else {
            return Ok(());
        };
        let service = self.broker.connectors_service();
        let record = service.as_ref().and_then(|svc| svc.registry.get(server));
        let scope = SessionScope::on_server(bindings, server, self.account_id, record.is_some());
        let blocked = service
            .as_ref()
            .map(|svc| svc.tool_tiers.blocked_tool_names(server))
            .unwrap_or_default();
        for name in called_tools(payload) {
            if !scope.allows(name) || blocked.iter().any(|b| b == name) {
                return denied(
                    "connector_tool_denied",
                    format!(
                        "The tool '{}' of '{shown}' may not be called any more.",
                        plain(name, 80)
                    ),
                );
            }
        }
        let Some(service) = service else {
            return Ok(());
        };
        if let Some(record) = &record
            && let ScopeDecision::Deny { code, message } = BotScopeEvaluator::evaluate_jsonrpc_body(
                record,
                self.account_id,
                bindings,
                &service.cached_tool_meta_for_account(server, self.account_id),
                payload,
            )
        {
            return denied(code, message);
        }
        let rules = ApprovalRules::now(&service, server, payload);
        if !self.rules.as_ref().is_some_and(|r| r.hold_under(&rules)) {
            return denied(
                "tool_approval_required",
                format!(
                    "The approval rules of '{shown}' changed during the call. It was not sent again."
                ),
            );
        }
        for used in &self.standing {
            let still = service.standing_grants.peek_d5_policy_with_spend(
                server,
                Some(&self.grant.upstream_url),
                self.preset,
                self.account_id.unwrap_or("default"),
                &used.tool_name,
                used.target.as_deref(),
                &used.payload_hash,
                None,
                self.policy_version,
                ConnectorService::now_ms(),
                used.spends,
            );
            if !matches!(
                still,
                D5Peek::ConsentRequired {
                    standing_grant_matches: true,
                    ..
                }
            ) {
                return denied(
                    "external_send_consent_required",
                    format!(
                        "The standing approval for '{}' on '{shown}' ended during the call. It was not sent again.",
                        plain(&used.tool_name, 80)
                    ),
                );
            }
        }
        Ok(())
    }
}

/// The tools a request calls. A call without a name counts as the empty one.
fn called_tools(payload: &Value) -> impl Iterator<Item = &str> {
    let items = match payload {
        Value::Array(items) => items.as_slice(),
        item => std::slice::from_ref(item),
    };
    items
        .iter()
        .filter(|item| item.get("method").and_then(Value::as_str) == Some("tools/call"))
        .map(|item| {
            let name = item.pointer("/params/name").and_then(Value::as_str);
            name.unwrap_or_default()
        })
}
