//! First-class local-control-plane-only `connector.*` MCP tools (10 tools) with host-enforced
//! `TurnProvenanceGuard` and `ApprovalOrigin` attribution.

use goat2_contracts::{
    ApprovalOrigin, ConnectorOnboardingState, ConnectorPlacement, DecisionOption,
    is_valid_connector_account_id,
};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::catalog::{declarative_templates, starter_catalog};
use serde_json::{Value, json};

use super::*;

/// The record as an agent sees it: an account named by its address reads as its slot id. The person's
/// address is for their own screens, and an agent picks an account by id.
fn without_addresses(
    mut rec: goat2_contracts::ConnectorManifestRecord,
) -> goat2_contracts::ConnectorManifestRecord {
    for account in &mut rec.accounts {
        if account.label.contains('@') {
            account.label.clone_from(&account.id);
        }
    }
    rec
}

impl McpSurface {
    /// Dispatches one of the 10 local-control-plane-only `connector.*` tools.
    pub(super) async fn mcp_connector_tool(
        &self,
        caller: &Caller,
        path: &str,
        args: Value,
    ) -> SurfaceResult {
        // Hard boundary: `connector.*` tools are local control plane ONLY (never exposed to
        // outside / remote MCP tunnel clients).
        if outside_client_for_caller(caller).is_some() {
            return err(
                ErrorCode::PermissionDenied,
                "local_control_plane_only",
                "connector.* management tools are restricted to the local control plane.",
            );
        }
        let Some(svc) = self.mcp_state().connectors().cloned() else {
            return err(
                ErrorCode::Unavailable,
                "connectors_unavailable",
                "Connector service is not available on this host.",
            );
        };
        let str_arg = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };

        match path {
            "connector.list" => {
                let include_catalog = args
                    .get("includeCatalog")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut payload = json!({
                    "connectors": svc.registry.list().into_iter().map(without_addresses).collect::<Vec<_>>(),
                    "standingGrants": svc.standing_grants.list_grants(),
                });
                if include_catalog {
                    payload["catalog"] = json!(starter_catalog());
                    // Installed by a person with an address of their own (POST /api/connectors/install).
                    payload["templates"] = json!(declarative_templates());
                }
                SurfaceResult::ok(payload)
            }
            "connector.status" => {
                let Some(id) = str_arg("connectorId") else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId is required",
                    );
                };
                let Some(rec) = svc.registry.get(&id) else {
                    return err(
                        ErrorCode::NotFound,
                        "connector_not_found",
                        format!("Connector '{id}' is not installed."),
                    );
                };
                let tool_count = svc.cached_tool_meta(&id).len();
                SurfaceResult::ok(json!({
                    "connector": without_addresses(rec),
                    "toolCount": tool_count,
                    "health": svc.health.status(&id),
                }))
            }
            "connector.authenticate" => {
                let Some(id) = str_arg("connectorId") else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId is required",
                    );
                };
                let Some(rec) = svc.registry.get(&id) else {
                    return err(
                        ErrorCode::NotFound,
                        "connector_not_found",
                        format!("Connector '{id}' is not installed."),
                    );
                };
                if !rec.enabled || rec.onboarding_state == ConnectorOnboardingState::PendingApproval
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "approval_required",
                        "Connector must be approved by the owner before authenticating.",
                    );
                }
                let account_id = str_arg("accountId");
                SurfaceResult::ok(json!({
                    "connectorId": id,
                    "accountId": account_id,
                    "onboardingState": rec.onboarding_state,
                    "action": "open_connectors_settings_oauth",
                    "settingsPath": "/settings/skills-mcp",
                }))
            }
            "connector.restart" => {
                let Some(id) = str_arg("connectorId") else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId is required",
                    );
                };
                let Some(rec) = svc.registry.get(&id) else {
                    return err(
                        ErrorCode::NotFound,
                        "connector_not_found",
                        format!("Connector '{id}' is not installed."),
                    );
                };
                if !rec.enabled || rec.onboarding_state == ConnectorOnboardingState::PendingApproval
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "approval_required",
                        "Unapproved or disabled connectors cannot be restarted.",
                    );
                }
                let evicted = svc.proxy_pool.evict_connector(&id);
                svc.health.reset(&id);
                SurfaceResult::ok(json!({
                    "connectorId": id,
                    "restarted": true,
                    "evictedSlots": evicted,
                }))
            }
            "connector.set_instructions" => {
                let Some(id) = str_arg("connectorId") else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId is required",
                    );
                };
                let instructions = args
                    .get("instructions")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                match svc.registry.set_custom_instructions(&id, instructions) {
                    Ok(rec) => SurfaceResult::ok(json!({ "connector": without_addresses(rec) })),
                    Err(e) => err(ErrorCode::InvalidRequest, "invalid_params", e.to_string()),
                }
            }
            "connector.manage_accounts" => {
                let (Some(id), Some(action), Some(account_id)) = (
                    str_arg("connectorId"),
                    str_arg("action"),
                    str_arg("accountId"),
                ) else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId, action, and accountId are required",
                    );
                };
                if !is_valid_connector_account_id(&account_id) {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_account_id",
                        "Invalid accountId format.",
                    );
                }
                if !matches!(action.as_str(), "rename" | "set_default" | "remove") {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_action",
                        format!("Unsupported manage_accounts action '{action}'."),
                    );
                }
                if action == "remove"
                    && let Some(oauth) = self.mcp_state().oauth()
                    // Through the port, which records that the account's data stays.
                    && let Err(e) = goat2_host_ports::mcp_oauth::McpOAuthApi::revoke_account(
                        oauth.as_ref(),
                        &id,
                        Some(&account_id),
                    )
                    .await
                {
                    return err(
                        ErrorCode::Conflict,
                        "oauth_revoke_failed",
                        format!(
                            "Could not revoke OAuth credentials for account '{account_id}': {}",
                            e.message()
                        ),
                    );
                }
                let label = str_arg("label");
                let res = svc
                    .registry
                    .update_accounts(&id, |accounts| match action.as_str() {
                        "rename" => {
                            if let Some(a) = accounts.iter_mut().find(|a| a.id == account_id)
                                && let Some(new_label) = label
                            {
                                a.label = new_label;
                            }
                        }
                        "set_default" => {
                            for a in accounts.iter_mut() {
                                a.is_default = a.id == account_id;
                            }
                        }
                        "remove" => {
                            accounts.retain(|a| a.id != account_id);
                            svc.proxy_pool.evict_account(&id, &account_id);
                        }
                        _ => unreachable!(),
                    });
                match res {
                    Ok(rec) => SurfaceResult::ok(json!({ "connector": without_addresses(rec) })),
                    Err(e) => err(ErrorCode::NotFound, "connector_not_found", e.to_string()),
                }
            }
            "connector.ask_owner_share" => {
                let (Some(id), Some(scope), Some(reason)) =
                    (str_arg("connectorId"), str_arg("scope"), str_arg("reason"))
                else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId, scope, and reason are required",
                    );
                };
                if !matches!(scope.as_str(), "once" | "this_bot" | "all_team_bots") {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_scope",
                        "scope must be one of 'once', 'this_bot', or 'all_team_bots'.",
                    );
                }
                let origin = self.build_approval_origin(caller);
                // A2-P1-1: Open a real durable host `decision.request` persisted to the thread log
                // and surfaced in Web/Desktop/Mobile decision inbox so the owner can approve/deny!
                let dec_args = DecisionRequestArgs {
                    title: format!("Share connector '{id}' ({scope})?"),
                    context: format!(
                        "Connector: {id}\nRequested scope: {scope}\nReason: {reason}\nOrigin thread: {}",
                        origin.thread_id
                    ),
                    options: vec![
                        DecisionOption {
                            id: "once".to_owned(),
                            label: "Allow once".to_owned(),
                            consequence: format!("Share '{id}' for this task only."),
                        },
                        DecisionOption {
                            id: "this_bot".to_owned(),
                            label: "Allow for this bot".to_owned(),
                            consequence: format!("Grant this bot access to '{id}'."),
                        },
                        DecisionOption {
                            id: "all_team_bots".to_owned(),
                            label: "Allow for all team bots".to_owned(),
                            consequence: format!("Share '{id}' across team bots."),
                        },
                        DecisionOption {
                            id: "deny".to_owned(),
                            label: "Deny".to_owned(),
                            consequence: "Keep connector private.".to_owned(),
                        },
                    ],
                    recommended: Some(scope),
                    required_profile: Some("owner".to_owned()),
                    expires_at: None,
                    client_request_id: str_arg("clientRequestId"),
                };
                self.mcp_decision_request(caller, dec_args).await
            }
            "connector.draft_manifest" => {
                let (Some(id), Some(display_name)) =
                    (str_arg("connectorId"), str_arg("displayName"))
                else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId and displayName are required",
                    );
                };
                let provenance = svc
                    .provenance
                    .provenance(caller.thread_id.as_str(), caller.run_id.as_str());
                let receipt_hash = str_arg("decisionReceiptHash");
                if let Err(err_val) = svc.approvals.check_install_provenance(
                    &provenance,
                    &id,
                    receipt_hash.as_deref(),
                    ConnectorService::now_ms(),
                ) {
                    return err(
                        ErrorCode::PermissionDenied,
                        "install_requires_user_decision",
                        err_val.to_string(),
                    );
                }
                let url = str_arg("url");
                let actions = args
                    .get("actions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                match svc.draft_manifest_preview(&id, &display_name, url.as_deref(), &actions) {
                    Ok(preview) => SurfaceResult::ok(preview),
                    Err(e) => err(ErrorCode::InvalidRequest, "invalid_manifest", e),
                }
            }
            "connector.install" => {
                let (Some(id), Some(display_name)) =
                    (str_arg("connectorId"), str_arg("displayName"))
                else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId and displayName are required",
                    );
                };
                let placement = match str_arg("machineId") {
                    Some(machine_id) => ConnectorPlacement::MachineBound { machine_id },
                    None if str_arg("url").is_some() => ConnectorPlacement::RemoteUrl,
                    None => ConnectorPlacement::LocalHost,
                };
                let cmd_args = args
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let scopes = args
                    .get("scopes")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let provenance = svc
                    .provenance
                    .provenance(caller.thread_id.as_str(), caller.run_id.as_str());
                let origin = Some(self.build_approval_origin(caller));
                match svc.agent_request_install(
                    &provenance,
                    &id,
                    &display_name,
                    placement,
                    str_arg("url"),
                    str_arg("command"),
                    cmd_args,
                    scopes,
                    origin,
                    ConnectorService::now_ms(),
                ) {
                    Ok((draft, preview)) => SurfaceResult::ok(json!({
                        "connector": draft,
                        "approvalPreview": preview,
                        "humanApprovalRequired": true,
                    })),
                    Err(message) if message.contains("install_requires_user_decision") => err(
                        ErrorCode::PermissionDenied,
                        "install_requires_user_decision",
                        message,
                    ),
                    Err(message) => err(ErrorCode::InvalidRequest, "install_refused", message),
                }
            }
            "connector.uninstall" => {
                let Some(id) = str_arg("connectorId") else {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "connectorId is required",
                    );
                };
                let provenance = svc
                    .provenance
                    .provenance(caller.thread_id.as_str(), caller.run_id.as_str());
                let now = ConnectorService::now_ms();
                // D4 hard-refuse during any untrusted or unknown turn provenance.
                if let Err(err_val) =
                    svc.approvals
                        .check_install_provenance(&provenance, &id, None, now)
                {
                    return err(
                        ErrorCode::PermissionDenied,
                        "install_requires_user_decision",
                        err_val.to_string(),
                    );
                }
                if svc.registry.get(&id).is_none() {
                    return err(
                        ErrorCode::NotFound,
                        "not_found",
                        format!("Connector '{id}' is not installed."),
                    );
                }
                // Never allow an agent tool call to directly revoke OAuth credentials or delete
                // connector settings based on self-asserted `confirmedByUser`. Open a durable
                // owner decision instead; destructive removal executes only from authenticated
                // human Settings -> Connectors (`POST /api/connectors/uninstall`).
                let origin = self.build_approval_origin(caller);
                let dec_args = DecisionRequestArgs {
                    title: format!("Uninstall connector '{id}'?"),
                    context: format!(
                        "Connector: {id}\nOrigin thread: {}\nUninstalling revokes OAuth credentials and removes this connector's MCP configuration. Confirm in Settings -> Connectors to execute.",
                        origin.thread_id
                    ),
                    options: vec![
                        DecisionOption {
                            id: "uninstall_in_settings".to_owned(),
                            label: "Review in Settings -> Connectors".to_owned(),
                            consequence: format!(
                                "Keep '{id}' intact until you remove it in Settings -> Connectors."
                            ),
                        },
                        DecisionOption {
                            id: "cancel".to_owned(),
                            label: "Cancel".to_owned(),
                            consequence: format!("Keep connector '{id}' installed."),
                        },
                    ],
                    recommended: Some("cancel".to_owned()),
                    required_profile: Some("owner".to_owned()),
                    expires_at: None,
                    client_request_id: str_arg("clientRequestId"),
                };
                self.mcp_decision_request(caller, dec_args).await
            }
            _ => err(
                ErrorCode::NotFound,
                "unknown_connector_tool",
                format!("Unknown connector tool '{path}'."),
            ),
        }
    }

    fn build_approval_origin(&self, caller: &Caller) -> ApprovalOrigin {
        let card = self.store().card(&caller.thread_id);
        let parent_thread_id = card
            .as_ref()
            .and_then(|c| c.parent.as_ref().map(|p| p.thread_id.clone()));
        let bot_name = card
            .as_ref()
            .and_then(|c| c.bot_id.as_ref())
            .and_then(|bid| self.bot(bid))
            .map(|b| b.name);
        goat2_host_ports::connectors::provenance::build_approval_origin(
            caller.thread_id.clone(),
            parent_thread_id,
            bot_name,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HostMcp as _;
    use crate::api::McpHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{DecisionAnswerInput, RunId, ThreadId, ThreadKind};
    use goat2_host_ports::connectors::provenance::TurnProvenanceSource;
    use std::sync::Arc;

    fn test_host() -> (tempfile::TempDir, Host, Caller) {
        let dir = tempfile::tempdir().expect("tempdir");
        let store: Arc<dyn ThreadStore> =
            Arc::new(LaneAStore::open_unsynced(dir.path()).expect("store").0);
        let opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let stall = StallRecorder::open(dir.path()).expect("stall");
        let host = Host::open(opts, store, fake, stall).expect("open host");
        let caller = Caller {
            process_generation: 1,
            thread_id: ThreadId::new("thr-conn-1"),
            run_id: RunId::new("run-conn-1"),
            kind: ThreadKind::User,
        };
        (dir, host, caller)
    }

    #[test]
    fn an_agent_never_reads_the_address_that_signed_in() {
        let dir = tempfile::tempdir().unwrap();
        let svc = ConnectorService::open(dir.path()).unwrap();
        svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
            .unwrap();
        for (slot, name) in [("default", None), ("work", Some("Work"))] {
            svc.mark_oauth_account_authenticated("gmail", Some(slot), name, Some("mina@acme.dev"))
                .unwrap();
        }
        let labels = |rec: goat2_contracts::ConnectorManifestRecord| -> Vec<String> {
            rec.accounts.into_iter().map(|a| a.label).collect()
        };
        let rec = svc.registry.get("gmail").unwrap();
        assert_eq!(labels(rec.clone()), ["mina@acme.dev", "Work"]);
        assert_eq!(labels(without_addresses(rec)), ["default", "Work"]);
    }

    #[tokio::test]
    async fn connector_tools_enforce_turn_provenance_and_human_only_decision_answer() {
        let (_dir, host, caller) = test_host();
        let mcp = host.mcp();

        // 1. Unknown provenance (nothing recorded) MUST hard-refuse install, draft_manifest, uninstall
        for (path, args) in [
            (
                "connector.install",
                json!({ "connectorId": "my-api", "displayName": "My API", "url": "https://api.example.com/mcp", "clientRequestId": "i1" }),
            ),
            (
                "connector.draft_manifest",
                json!({ "connectorId": "my-api", "displayName": "My API", "url": "https://api.example.com/mcp" }),
            ),
            (
                "connector.uninstall",
                json!({ "connectorId": "my-api", "confirmedByUser": true, "clientRequestId": "u1" }),
            ),
        ] {
            let res = mcp.connector_tool(&caller, path, args).await;
            assert_eq!(
                res.error().map(|e| e.reason.as_str()),
                Some("install_requires_user_decision"),
                "unknown provenance must refuse {path}"
            );
        }

        // 2. DirectUser turn succeeds in creating PendingApproval draft (ALWAYS enabled=false)
        let svc = host.mcp_state().connectors().expect("connectors service");
        svc.provenance.record_source(
            caller.thread_id.as_str(),
            caller.run_id.as_str(),
            TurnProvenanceSource::DirectUser,
        );
        let install = mcp
            .connector_tool(
                &caller,
                "connector.install",
                json!({
                    "connectorId": "my-api",
                    "displayName": "My API",
                    "url": "https://api.example.com/mcp",
                    "clientRequestId": "i2"
                }),
            )
            .await;
        let SurfaceResult::Ok { value: val, .. } = install else {
            panic!("direct user install draft should succeed: {install:?}");
        };
        assert_eq!(val["connector"]["enabled"], false);
        assert_eq!(val["humanApprovalRequired"], true);
        let approval_id = val["approvalPreview"]["approvalId"]
            .as_str()
            .expect("approvalId")
            .to_owned();
        assert!(approval_id.starts_with("cap_"));

        // 3. Agent calling decision.answer on cap_* MUST be refused (human_approval_required)
        let answer_res = mcp
            .decision_answer(
                &caller,
                DecisionAnswerInput {
                    host: None,
                    id: approval_id,
                    option_id: Some("approve".to_owned()),
                    text: None,
                    answers: None,
                    decision: None,
                    reason: "agent attempted self-approval".to_owned(),
                },
            )
            .await;
        assert_eq!(
            answer_res.error().map(|e| e.reason.as_str()),
            Some("human_approval_required")
        );

        // 4. DirectUser `connector.uninstall` NEVER silently deletes/revokes on agent-supplied
        // `confirmedByUser: true`: it requests owner decision (and leaves the connector intact).
        let uninst = mcp
            .connector_tool(
                &caller,
                "connector.uninstall",
                json!({
                    "connectorId": "my-api",
                    "confirmedByUser": true,
                    "clientRequestId": "u2"
                }),
            )
            .await;
        // Because `thr-conn-1` has no active run in this synthetic harness, `mcp_decision_request`
        // may return an error or Ok depending on thread setup — in EVERY case the connector MUST
        // remain intact in the registry (never deleted by the agent tool!).
        let _ = uninst;
        assert!(
            svc.registry.get("my-api").is_some(),
            "agent connector.uninstall must never delete the connector directly"
        );

        // 5. Adding an untrusted source (e.g. RecalledMemory) to the same turn blocks further installs
        svc.provenance.record_source(
            caller.thread_id.as_str(),
            caller.run_id.as_str(),
            TurnProvenanceSource::RecalledMemory,
        );
        let blocked = mcp
            .connector_tool(
                &caller,
                "connector.install",
                json!({
                    "connectorId": "sneaky-api",
                    "displayName": "Sneaky API",
                    "url": "https://evil.example.com/mcp",
                    "clientRequestId": "i3"
                }),
            )
            .await;
        assert_eq!(
            blocked.error().map(|e| e.reason.as_str()),
            Some("install_requires_user_decision")
        );
    }
}
