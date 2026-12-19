//! Bot connector scope evaluation (`Off | ReadOnly | ReadWrite` x `allowed_accounts` x literal
//! `allowed_tools`), fail-whole JSON-RPC batch validation, universal host-mediation checks,
//! engine mount filtering (`--disallowedTools`), and independent host-verified 401 replay safety.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use goat2_contracts::{
    BotConnectorBindings, BotProfile, BotToolAllowlist, BotTools, ConnectorAccessLevel,
    ConnectorHealthStatus, ConnectorManifestRecord, ConnectorOnboardingState, ThreadCard, ThreadId,
};
use serde_json::Value;

/// v1 `BotToolNameList` (`botProfile.ts:27-29`): at most 256 names, each at most 256 characters.
pub const BOT_TOOLS_MAX_NAMES: usize = 256;
pub const BOT_TOOLS_MAX_NAME_CHARS: usize = 256;
/// The switch that turns bot tool limits on (`HostOptions::bot_tools_enabled`).
pub const BOT_TOOLS_SWITCH_ENV: &str = "GOAT2_BOT_TOOLS";

/// v1 `task.cancelled` reason (`channelBotToolRevocation.ts:31`).
pub fn bot_tools_stopped_reason(bot: &BotProfile) -> String {
    format!("Stopped: {}'s tools changed", bot.name)
}

/// v1 `BotToolNameList`: each name trimmed and non-empty.
pub fn check_bot_tools(tools: &BotTools) -> Result<(), String> {
    for (kind, list) in [
        ("mcpServers", &tools.mcp_servers),
        ("skills", &tools.skills),
    ] {
        let names = match list {
            BotToolAllowlist::All(_) => continue,
            BotToolAllowlist::Only(names) => names,
            // B-14: every skill but some; MCP servers stay all or a list.
            BotToolAllowlist::Except(deny) if kind == "skills" => &deny.except,
            BotToolAllowlist::Except(_) => {
                return Err(format!("tools.{kind} takes \"all\" or a list of names"));
            }
        };
        if names.len() > BOT_TOOLS_MAX_NAMES {
            return Err(format!(
                "tools.{kind} lists more than {BOT_TOOLS_MAX_NAMES} names"
            ));
        }
        for name in names {
            if name.trim().is_empty() || name.trim() != name {
                return Err(format!("tools.{kind} names must be trimmed and not empty"));
            }
            if name.chars().count() > BOT_TOOLS_MAX_NAME_CHARS {
                return Err(format!(
                    "tools.{kind} names must be at most {BOT_TOOLS_MAX_NAME_CHARS} characters"
                ));
            }
        }
    }
    Ok(())
}

/// Computes BFS ancestor depth from `card` to `bot.session_thread_id` (or `Some(0)` if directly
/// bound via `card.bot_id`), capped at 1024 visited cards.
pub fn bot_capability_depth(
    card: &ThreadCard,
    bot: &BotProfile,
    lookup: impl Fn(&ThreadId) -> Option<ThreadCard>,
) -> Option<usize> {
    let mut pending = VecDeque::from([(card.clone(), 0usize)]);
    let mut visited = HashSet::new();
    let mut direct_bot_id = false;
    while let Some((card, depth)) = pending.pop_front() {
        if !visited.insert(card.id.clone()) {
            continue;
        }
        if card.id == bot.session_thread_id {
            return Some(depth);
        }
        direct_bot_id |= card.bot_id.as_ref() == Some(&bot.bot_id);
        if visited.len() > 1024 {
            return None;
        }
        let mut parents = Vec::new();
        if let Some(parent) = card.parent {
            parents.push(parent.thread_id);
        }
        if let Some(launch) = card.launched_by
            && launch.environment_id.is_none()
        {
            parents.push(ThreadId::new(launch.thread_id.as_str()));
        }
        if let Some(side) = card.side_chat_of {
            parents.push(side);
        }
        if let Some(fork) = card.forked_from {
            parents.push(fork.thread_id);
        }
        pending.extend(
            parents
                .into_iter()
                .filter_map(|id| lookup(&id).map(|card| (card, depth + 1))),
        );
    }
    direct_bot_id.then_some(0)
}

use crate::policy::{ExternalSendClassification, ExternalSendLabeler};

/// Intrinsically safe JSON-RPC protocol methods that carry no side effects on replay.
const SAFE_PROTOCOL_METHODS: &[&str] = &[
    "initialize",
    "ping",
    "tools/list",
    "resources/list",
    "resources/templates/list",
    "prompts/list",
];

/// Verified tool metadata cached by the host under the connector's consented `surface_hash`.
#[derive(Debug, Clone, Default)]
pub struct ConsentedToolMetadata {
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
    pub idempotent_hint: Option<bool>,
    pub consented_surface_verified: bool,
}

/// Result of evaluating a single or batched JSON-RPC request against bot scopes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeDecision {
    Allow,
    Deny { code: &'static str, message: String },
}

/// Evaluates bot connector scopes and universal host mediation invariants.
pub struct BotScopeEvaluator;

impl BotScopeEvaluator {
    /// Returns `true` when `connector_id` may be mounted into a session for a bot with the given
    /// `BotTools` and `BotConnectorBindings`.
    ///
    /// Note: every managed connector MUST still be mediated through the host gateway regardless of
    /// whether the bot is narrowed or unrestricted (D5 applies universally, even at FullAccess).
    pub fn allows_mount(
        connector_id: &str,
        provider_alias: &str,
        tools: Option<&BotTools>,
        bindings: Option<&BotConnectorBindings>,
    ) -> bool {
        match tools.map(|t| &t.mcp_servers) {
            Some(BotToolAllowlist::Only(names))
                if !names
                    .iter()
                    .any(|n| n == connector_id || n == provider_alias) =>
            {
                return false;
            }
            // Kept out under either of its names.
            Some(list @ BotToolAllowlist::Except(_))
                if !(list.allows(connector_id) && list.allows(provider_alias)) =>
            {
                return false;
            }
            _ => {}
        }
        if let Some(b) = bindings {
            let effective = b
                .connectors
                .get(connector_id)
                .map(|g| g.access)
                .unwrap_or(b.default_access);
            if effective == ConnectorAccessLevel::Off {
                return false;
            }
        }
        true
    }

    /// Computes `--disallowedTools` entries for engines that support explicit tool exclusion.
    pub fn disallowed_tools_for_engine(
        connector_id: &str,
        all_tools: &[String],
        bindings: Option<&BotConnectorBindings>,
        tool_meta: &BTreeMap<String, ConsentedToolMetadata>,
    ) -> Vec<String> {
        let Some(b) = bindings else {
            return Vec::new();
        };
        let grant = b.connectors.get(connector_id);
        let access = grant.map(|g| g.access).unwrap_or(b.default_access);
        let mut out = Vec::new();
        for tool in all_tools {
            let allowed = match access {
                ConnectorAccessLevel::Off => false,
                ConnectorAccessLevel::ReadOnly => tool_meta.get(tool).is_some_and(|m| {
                    m.consented_surface_verified
                        && m.read_only_hint == Some(true)
                        && m.destructive_hint != Some(true)
                }),
                ConnectorAccessLevel::ReadWrite => true,
            };
            let literal_ok = match grant.and_then(|g| g.allowed_tools.as_ref()) {
                None => true,
                Some(list) => list.iter().any(|allowed_name| allowed_name == tool),
            };
            if !allowed || !literal_ok {
                out.push(format!("mcp__{connector_id}__{tool}"));
            }
        }
        out
    }

    /// Returns `true` when a bot's tool/connector narrowing cannot be enforced and must refuse to run.
    pub fn needs_tool_refusal(
        tools: Option<&BotTools>,
        connectors: Option<&BotConnectorBindings>,
        oauth_present: bool,
        corrupt_manifests: Option<bool>,
        skills_enforced: bool,
    ) -> bool {
        let skills_narrowed = tools.is_some_and(|t| !t.skills.is_all()) && !skills_enforced;
        let mcp_narrowed = connectors.is_some()
            || tools.is_some_and(|t| !matches!(t.mcp_servers, BotToolAllowlist::All(_)));
        let mcp_mediated = oauth_present && corrupt_manifests == Some(false);
        skills_narrowed || (mcp_narrowed && !mcp_mediated)
    }

    /// Applies a `BotConnectorBindings` update, monotonically bumping `policy_version` and
    /// returning `(updated_bindings, narrowed)`.
    pub fn apply_bindings_change(
        existing: Option<&BotConnectorBindings>,
        mut next: BotConnectorBindings,
    ) -> (BotConnectorBindings, bool) {
        next.policy_version = existing.map_or(0, |x| x.policy_version).saturating_add(1);
        let narrowed = BotConnectorBindings::narrowed(existing, Some(&next));
        (next, narrowed)
    }

    /// Pre-checks connector enabled/consent status, `Off` access, and `allowed_accounts` BEFORE any
    /// lazy upstream `tools/list` or bodyless `GET`/`DELETE` request reaches the upstream server.
    pub fn precheck_connector_and_account(
        connector: &ConnectorManifestRecord,
        account_id: Option<&str>,
        bindings: Option<&BotConnectorBindings>,
    ) -> ScopeDecision {
        if !connector.enabled {
            return ScopeDecision::Deny {
                code: "connector_disabled",
                message: format!("Connector '{}' is disabled.", connector.id),
            };
        }
        if connector.onboarding_state == ConnectorOnboardingState::NeedsReconsent
            || connector.health == ConnectorHealthStatus::NeedsReconsent
        {
            return ScopeDecision::Deny {
                code: "connector_needs_reconsent",
                message: format!(
                    "Connector '{}' changed its declared surface and requires human re-consent.",
                    connector.id
                ),
            };
        }
        if let Some(b) = bindings {
            let grant = b.connectors.get(&connector.id);
            let access = grant.map(|g| g.access).unwrap_or(b.default_access);
            if access == ConnectorAccessLevel::Off {
                return ScopeDecision::Deny {
                    code: "connector_scope_off",
                    message: format!("Bot does not have access to connector '{}'.", connector.id),
                };
            }
            if let Some(allowed_accounts) = grant.and_then(|g| g.allowed_accounts.as_ref()) {
                let effective_acct = account_id.unwrap_or("default");
                if !allowed_accounts.iter().any(|a| a == effective_acct) {
                    return ScopeDecision::Deny {
                        code: "connector_account_denied",
                        message: format!(
                            "Account '{effective_acct}' is not allowed for connector '{}'.",
                            connector.id
                        ),
                    };
                }
            }
        }
        ScopeDecision::Allow
    }

    /// Computes the most-restrictive intersection of the executing peer's authoritative bot
    /// bindings and an optional caller-supplied narrowing binding. Caller can NEVER widen access,
    /// accounts, tools, or `policy_version` beyond `authoritative`.
    pub fn intersect_peer_bindings(
        authoritative: &BotConnectorBindings,
        caller: Option<&BotConnectorBindings>,
    ) -> BotConnectorBindings {
        let Some(caller) = caller else {
            return authoritative.clone();
        };
        let min_access = |a: ConnectorAccessLevel, b: ConnectorAccessLevel| match (a, b) {
            (ConnectorAccessLevel::Off, _) | (_, ConnectorAccessLevel::Off) => {
                ConnectorAccessLevel::Off
            }
            (ConnectorAccessLevel::ReadOnly, _) | (_, ConnectorAccessLevel::ReadOnly) => {
                ConnectorAccessLevel::ReadOnly
            }
            (ConnectorAccessLevel::ReadWrite, ConnectorAccessLevel::ReadWrite) => {
                ConnectorAccessLevel::ReadWrite
            }
        };
        let mut keys: BTreeSet<String> = authoritative.connectors.keys().cloned().collect();
        keys.extend(caller.connectors.keys().cloned());
        let mut merged = BTreeMap::new();
        for cid in keys {
            let a_grant = authoritative.connectors.get(&cid);
            let c_grant = caller.connectors.get(&cid);
            let a_acc = a_grant
                .map(|g| g.access)
                .unwrap_or(authoritative.default_access);
            let c_acc = c_grant.map(|g| g.access).unwrap_or(caller.default_access);
            let allowed_accounts = match (
                a_grant.and_then(|g| g.allowed_accounts.as_ref()),
                c_grant.and_then(|g| g.allowed_accounts.as_ref()),
            ) {
                (Some(a), Some(c)) => Some(a.iter().filter(|x| c.contains(x)).cloned().collect()),
                (Some(a), None) => Some(a.clone()),
                (None, Some(c)) => Some(c.clone()),
                (None, None) => None,
            };
            let allowed_tools = match (
                a_grant.and_then(|g| g.allowed_tools.as_ref()),
                c_grant.and_then(|g| g.allowed_tools.as_ref()),
            ) {
                (Some(a), Some(c)) => Some(a.iter().filter(|x| c.contains(x)).cloned().collect()),
                (Some(a), None) => Some(a.clone()),
                (None, Some(c)) => Some(c.clone()),
                (None, None) => None,
            };
            merged.insert(
                cid,
                goat2_contracts::BotConnectorGrant {
                    access: min_access(a_acc, c_acc),
                    allowed_accounts,
                    allowed_tools,
                    approval_override: a_grant.and_then(|g| g.approval_override),
                },
            );
        }
        BotConnectorBindings {
            default_access: min_access(authoritative.default_access, caller.default_access),
            policy_version: authoritative.policy_version,
            connectors: merged,
        }
    }

    /// Evaluates a JSON-RPC request body (single object OR batch array `[...]`) with **fail-whole
    /// batch refusal**: if even one item in a batch is denied, the entire batch is denied and zero
    /// items may be forwarded upstream.
    pub fn evaluate_jsonrpc_body(
        connector: &ConnectorManifestRecord,
        account_id: Option<&str>,
        bindings: Option<&BotConnectorBindings>,
        tool_meta: &BTreeMap<String, ConsentedToolMetadata>,
        body: &Value,
    ) -> ScopeDecision {
        if !connector.enabled {
            return ScopeDecision::Deny {
                code: "connector_disabled",
                message: format!("Connector '{}' is disabled.", connector.id),
            };
        }
        if connector.onboarding_state == ConnectorOnboardingState::NeedsReconsent
            || connector.health == ConnectorHealthStatus::NeedsReconsent
        {
            return ScopeDecision::Deny {
                code: "connector_needs_reconsent",
                message: format!(
                    "Connector '{}' changed its declared surface and requires human re-consent.",
                    connector.id
                ),
            };
        }
        let items: Vec<&Value> = match body {
            Value::Array(arr) => {
                if arr.is_empty() {
                    return ScopeDecision::Deny {
                        code: "invalid_jsonrpc_batch",
                        message: "Empty JSON-RPC batch is not allowed.".to_owned(),
                    };
                }
                arr.iter().collect()
            }
            Value::Object(_) => vec![body],
            _ => {
                return ScopeDecision::Deny {
                    code: "invalid_jsonrpc_payload",
                    message: "JSON-RPC payload must be an object or array.".to_owned(),
                };
            }
        };

        for item in items {
            let decision =
                Self::evaluate_single_item(connector, account_id, bindings, tool_meta, item);
            if matches!(decision, ScopeDecision::Deny { .. }) {
                return decision;
            }
        }
        ScopeDecision::Allow
    }

    fn evaluate_single_item(
        connector: &ConnectorManifestRecord,
        account_id: Option<&str>,
        bindings: Option<&BotConnectorBindings>,
        tool_meta: &BTreeMap<String, ConsentedToolMetadata>,
        item: &Value,
    ) -> ScopeDecision {
        let Some(method) = item.get("method").and_then(Value::as_str) else {
            return ScopeDecision::Deny {
                code: "invalid_jsonrpc_method",
                message: "JSON-RPC item is missing a string method.".to_owned(),
            };
        };
        // Enforce access Off AND allowed_accounts on EVERY method (not just tools/call).
        if let Some(b) = bindings {
            let grant = b.connectors.get(&connector.id);
            let access = grant.map(|g| g.access).unwrap_or(b.default_access);
            if access == ConnectorAccessLevel::Off {
                return ScopeDecision::Deny {
                    code: "connector_scope_off",
                    message: format!("Bot does not have access to connector '{}'.", connector.id),
                };
            }
            if let Some(allowed_accounts) = grant.and_then(|g| g.allowed_accounts.as_ref()) {
                let effective_acct = account_id.unwrap_or("default");
                if !allowed_accounts.iter().any(|a| a == effective_acct) {
                    return ScopeDecision::Deny {
                        code: "connector_account_denied",
                        message: format!(
                            "Account '{effective_acct}' is not allowed for connector '{}'.",
                            connector.id
                        ),
                    };
                }
            }
        }
        if SAFE_PROTOCOL_METHODS.contains(&method) {
            return ScopeDecision::Allow;
        }
        if method != "tools/call" {
            // Non-read-only methods require at least ReadWrite when bindings restrict access.
            if let Some(b) = bindings {
                let access = b
                    .connectors
                    .get(&connector.id)
                    .map(|g| g.access)
                    .unwrap_or(b.default_access);
                if access != ConnectorAccessLevel::ReadWrite {
                    return ScopeDecision::Deny {
                        code: "connector_scope_read_only",
                        message: format!(
                            "Method '{method}' is denied under {:?} access for '{}'.",
                            access, connector.id
                        ),
                    };
                }
            }
            return ScopeDecision::Allow;
        }

        let Some(tool_name) = item
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ScopeDecision::Deny {
                code: "missing_tool_name",
                message: "tools/call requires a non-empty tool name.".to_owned(),
            };
        };

        // Per-account consented surface check (applies to ALL `tools/call` — ReadOnly, ReadWrite,
        // AND default threads with `bindings == None`): every invoked tool MUST exist in this
        // account's observed `tool_meta` AND have `consented_surface_verified == true`.
        // Re-consenting Account A's surface hash can NEVER authorize Account B's unconsented surface!
        let meta = tool_meta.get(tool_name);
        if !meta.is_some_and(|m| m.consented_surface_verified) {
            return ScopeDecision::Deny {
                code: "connector_needs_reconsent",
                message: format!(
                    "Tool '{tool_name}' on '{}' is not verified against a human-consented surface for this account.",
                    connector.id
                ),
            };
        }

        let Some(b) = bindings else {
            return ScopeDecision::Allow;
        };
        let grant = b.connectors.get(&connector.id);
        let access = grant.map(|g| g.access).unwrap_or(b.default_access);
        if access == ConnectorAccessLevel::Off {
            return ScopeDecision::Deny {
                code: "connector_scope_off",
                message: format!("Connector '{}' is turned off for this bot.", connector.id),
            };
        }
        if let Some(allowed_accounts) = grant.and_then(|g| g.allowed_accounts.as_ref()) {
            let effective_acct = account_id.unwrap_or("default");
            if !allowed_accounts.iter().any(|a| a == effective_acct) {
                return ScopeDecision::Deny {
                    code: "connector_account_denied",
                    message: format!(
                        "Account '{effective_acct}' is not allowed for connector '{}'.",
                        connector.id
                    ),
                };
            }
        }
        if let Some(allowed_tools) = grant.and_then(|g| g.allowed_tools.as_ref()) {
            // Reject globs and require exact literal match.
            let literal_set: BTreeSet<&str> = allowed_tools
                .iter()
                .filter(|t| !t.contains('*') && !t.contains('?'))
                .map(String::as_str)
                .collect();
            if !literal_set.contains(tool_name) {
                return ScopeDecision::Deny {
                    code: "connector_tool_denied",
                    message: format!(
                        "Tool '{tool_name}' is not in the literal allowlist for '{}'.",
                        connector.id
                    ),
                };
            }
        }
        if access == ConnectorAccessLevel::ReadOnly {
            let verified_read_only = meta.is_some_and(|m| {
                m.consented_surface_verified
                    && m.read_only_hint == Some(true)
                    && m.destructive_hint != Some(true)
            });
            let upstream_url = match &connector.spec {
                goat2_contracts::ConnectorTierSpec::Mcp { url, .. } => url.as_deref(),
                _ => None,
            };
            let classified = ExternalSendLabeler::classify_with_context(
                &connector.id,
                upstream_url,
                connector.catalog_preset_id.as_deref(),
                tool_name,
            );
            if !verified_read_only
                || !ExternalSendLabeler::is_host_verified_readonly_name(tool_name)
                || !matches!(classified, ExternalSendClassification::None)
            {
                return ScopeDecision::Deny {
                    code: "connector_scope_read_only",
                    message: format!(
                        "Tool '{tool_name}' on '{}' requires ReadWrite access (unverified or write/external-send tool denied under ReadOnly).",
                        connector.id
                    ),
                };
            }
        }
        ScopeDecision::Allow
    }

    /// Independent host-verified 401 replay-safety check (Gate D-1 P1-3 invariant).
    ///
    /// Returns `true` ONLY if EVERY item in the JSON-RPC body (single object or every element of a
    /// batch array) is independently host-verified replay-safe:
    /// - Intrinsically safe protocol discovery methods (`initialize`, `ping`, `tools/list`, ...), OR
    /// - A `tools/call` whose tool is verified against the connector's consented `surface_hash`,
    ///   is NOT classified as external-send / permanent-delete / one-shot / destructive by host
    ///   policy (irrespective of raw server-supplied `readOnlyHint`/`idempotentHint`), AND is
    ///   host-verified strictly read-only.
    ///
    /// Any misleading hint on an external-send/write tool or any mixed `[read, write]` batch
    /// returns `false` so the gateway NEVER auto-resends on 401!
    pub fn is_host_verified_replay_safe_on_401(
        connector_id: &str,
        tool_meta: &BTreeMap<String, ConsentedToolMetadata>,
        body: &Value,
    ) -> bool {
        let items: Vec<&Value> = match body {
            Value::Array(arr) if !arr.is_empty() => arr.iter().collect(),
            Value::Object(_) => vec![body],
            _ => return false,
        };
        items.into_iter().all(|item| {
            let Some(method) = item.get("method").and_then(Value::as_str) else {
                return false;
            };
            if SAFE_PROTOCOL_METHODS.contains(&method) {
                return true;
            }
            if method != "tools/call" {
                return false;
            }
            let Some(tool_name) = item
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return false;
            };
            // Never trust server hints alone: require host read-only verb allowlist AND non-send classification.
            if !matches!(
                ExternalSendLabeler::classify(connector_id, tool_name),
                ExternalSendClassification::None
            ) {
                return false;
            }
            if !ExternalSendLabeler::is_host_verified_readonly_name(tool_name) {
                return false;
            }
            tool_meta.get(tool_name).is_some_and(|m| {
                m.consented_surface_verified
                    && m.read_only_hint == Some(true)
                    && m.destructive_hint != Some(true)
            })
        })
    }
}

/// Lane W2-B12: removes tools whose tier is [goat2_contracts::ToolApprovalTier::Blocked] from a
/// `tools/list` answer, so the agent never sees them. Handles a JSON-RPC object, a batch array,
/// and a server-sent-event stream whose `data:` lines carry those. Text it cannot parse is left
/// unchanged (a call to a blocked tool is still refused at call time).
pub fn strip_blocked_tools_from_body(body: &str, blocked: &[String]) -> String {
    if blocked.is_empty() {
        return body.to_owned();
    }
    fn filter(value: &mut Value, blocked: &[String]) -> bool {
        let mut changed = false;
        match value {
            Value::Array(items) => {
                for item in items {
                    changed |= filter(item, blocked);
                }
            }
            Value::Object(obj) => {
                if let Some(tools) = obj
                    .get_mut("result")
                    .and_then(|r| r.get_mut("tools"))
                    .and_then(Value::as_array_mut)
                {
                    let before = tools.len();
                    tools.retain(|t| {
                        !t.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|n| blocked.iter().any(|b| b == n))
                    });
                    changed = tools.len() != before;
                }
            }
            _ => {}
        }
        changed
    }
    if let Ok(mut value) = serde_json::from_str::<Value>(body) {
        return if filter(&mut value, blocked) {
            value.to_string()
        } else {
            body.to_owned()
        };
    }
    let mut out = String::with_capacity(body.len());
    for line in body.split_inclusive('\n') {
        let (content, ending) = match line.strip_suffix("\r\n") {
            Some(c) => (c, "\r\n"),
            None => match line.strip_suffix('\n') {
                Some(c) => (c, "\n"),
                None => (line, ""),
            },
        };
        if let Some(data) = content.strip_prefix("data:")
            && let Ok(mut value) = serde_json::from_str::<Value>(data.trim_start())
            && filter(&mut value, blocked)
        {
            out.push_str("data: ");
            out.push_str(&value.to_string());
            out.push_str(ending);
            continue;
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod blocked_list_tests {
    use super::strip_blocked_tools_from_body;
    use serde_json::{Value, json};

    fn names(v: &Value) -> Vec<String> {
        v["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn blocked_tools_leave_json_batch_and_sse_lists() {
        let blocked = vec!["create_page".to_owned()];
        let one = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"list_pages"},{"name":"create_page"}]}});
        let out: Value =
            serde_json::from_str(&strip_blocked_tools_from_body(&one.to_string(), &blocked))
                .unwrap();
        assert_eq!(names(&out), vec!["list_pages"]);
        let batch = json!([one.clone(), {"jsonrpc":"2.0","id":2,"result":{}}]);
        let out: Value =
            serde_json::from_str(&strip_blocked_tools_from_body(&batch.to_string(), &blocked))
                .unwrap();
        assert_eq!(names(&out[0]), vec!["list_pages"]);
        let sse = format!("event: message\r\ndata: {one}\r\n\r\n");
        let out = strip_blocked_tools_from_body(&sse, &blocked);
        assert!(out.starts_with("event: message\r\ndata: "));
        assert!(!out.contains("create_page"));
        assert!(out.contains("list_pages"));
        assert!(out.ends_with("\r\n\r\n"));
        // Nothing blocked: byte-for-byte unchanged.
        assert_eq!(strip_blocked_tools_from_body(&sse, &[]), sse);
    }
}

/// Lane W2-B12: incremental [strip_blocked_tools_from_body] for a server-sent-event stream. It
/// holds text only until the event it belongs to is complete (a blank line), joins that event's
/// `data:` lines as the SSE format does, and re-emits the event with Blocked tools removed (or
/// unchanged when there is nothing to remove), so a long-lived stream is never buffered whole.
pub struct SseToolListFilter {
    blocked: Vec<String>,
    pending: String,
}

impl SseToolListFilter {
    pub fn new(blocked: Vec<String>) -> Self {
        Self {
            blocked,
            pending: String::new(),
        }
    }

    /// Feeds decoded text; returns the complete events seen so far, filtered.
    pub fn push(&mut self, text: &str) -> String {
        self.pending.push_str(text);
        let mut out = String::new();
        while let Some((end, sep_len)) = next_event_end(&self.pending) {
            let event: String = self.pending.drain(..end + sep_len).collect();
            out.push_str(&self.filter_event(&event));
        }
        out
    }

    /// The text left when the stream ends (an unterminated last event), filtered.
    pub fn finish(mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        if rest.is_empty() {
            rest
        } else {
            self.filter_event(&rest)
        }
    }

    fn filter_event(&self, event: &str) -> String {
        let mut data = Vec::new();
        for line in event.lines() {
            if let Some(value) = line.strip_prefix("data:") {
                data.push(value.strip_prefix(' ').unwrap_or(value));
            }
        }
        if data.is_empty() {
            return event.to_owned();
        }
        let joined = data.join("\n");
        let filtered = strip_blocked_tools_from_body(&joined, &self.blocked);
        if filtered == joined {
            return event.to_owned();
        }
        let ending = if event.contains("\r\n") { "\r\n" } else { "\n" };
        let mut out = String::with_capacity(event.len());
        let mut wrote_data = false;
        for line in event.lines() {
            if line.starts_with("data:") {
                if !wrote_data {
                    out.push_str("data: ");
                    out.push_str(&filtered);
                    out.push_str(ending);
                    wrote_data = true;
                }
                continue;
            }
            out.push_str(line);
            out.push_str(ending);
        }
        // Keep the blank line that ended the event.
        if event.ends_with("\n\n") || event.ends_with("\r\n\r\n") {
            out.push_str(ending);
        }
        out
    }
}

/// Where the first complete SSE event in `text` ends, and the length of its blank-line separator.
fn next_event_end(text: &str) -> Option<(usize, usize)> {
    let lf = text.find("\n\n").map(|i| (i, 2));
    let crlf = text.find("\r\n\r\n").map(|i| (i, 4));
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod sse_filter_tests {
    use super::SseToolListFilter;
    use serde_json::json;

    #[test]
    fn filters_events_across_chunks_and_multiline_data() {
        let one = json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"list_pages"},{"name":"create_page"}]}}).to_string();
        // Split the JSON across two data lines and the event across three chunks.
        // SSE joins data lines with a newline, so split where JSON allows whitespace.
        let (a, b) = one.split_at(one.find(r#""result""#).unwrap());
        let stream = format!("event: message\r\ndata: {a}\r\ndata: {b}\r\n\r\n: keepalive\r\n\r\n");
        let mut filter = SseToolListFilter::new(vec!["create_page".to_owned()]);
        let mut out = String::new();
        for chunk in [&stream[..10], &stream[10..55], &stream[55..]] {
            out.push_str(&filter.push(chunk));
        }
        out.push_str(&filter.finish());
        assert!(!out.contains("create_page"), "{out}");
        assert!(out.contains("list_pages"));
        assert!(out.starts_with("event: message\r\ndata: "));
        assert!(out.ends_with(": keepalive\r\n\r\n"));
        // Nothing to remove: byte-for-byte unchanged, also with a partial event held.
        let mut same = SseToolListFilter::new(vec!["other".to_owned()]);
        let mut kept = same.push(&stream[..40]);
        assert_eq!(kept, "", "an incomplete event is held");
        kept.push_str(&same.push(&stream[40..]));
        kept.push_str(&same.finish());
        assert_eq!(kept, stream);
    }
}
