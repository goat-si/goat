//! `ConnectorService` approvals: held external-action cards and their decision scope, human and
//! agent connector installs, approval decisions and dispatch receipts.

use goat2_contracts::{
    ApprovalOrigin, ConnectorAccessLevel, ConnectorApprovalPreview, ConnectorCatalogCategory,
    ConnectorHealthStatus, ConnectorManifestRecord, ConnectorOnboardingState, ConnectorOrigin,
    ConnectorPlacement, ConnectorTier, ConnectorTierSpec, is_valid_connector_id,
};

use std::collections::BTreeSet;

use crate::catalog::{find_catalog_entry, is_person_only_id};
use crate::declarative::TemplateConfig;
use crate::provenance::{
    APPROVAL_TTL_MS, ApprovalActor, ApprovalOutcome, ProvenanceApprovalError, TurnProvenance,
    compute_install_approval_hash,
};
use crate::registry::{RegistryError, compute_surface_hash};

use super::{ConnectorService, policy, provenance, same_held_action, tool_policy};

impl ConnectorService {
    /// Registers a pending external-action card for a held tool call and returns it.
    #[allow(clippy::too_many_arguments)] // -- one held call: connector, account, bot, tool, args, target, hash, version, reason, origin, clock
    pub fn register_external_action(
        &self,
        connector_id: &str,
        account_id: &str,
        bot_id: Option<&str>,
        tool_name: &str,
        arguments: &serde_json::Value,
        recipient_or_target: Option<&str>,
        effective_payload_hash: &str,
        policy_version: u64,
        reason: &str,
        origin: Option<ApprovalOrigin>,
        // Approval ids this request already holds (one card per held item of a batch).
        taken: &std::collections::HashSet<String>,
        // Whether an unspent receipt for exactly this action exists (checked under the card lock).
        receipt_live: &dyn Fn() -> bool,
        now_ms: i64,
    ) -> Option<ConnectorApprovalPreview> {
        let (url, preset) = self.connector_context(connector_id);
        let class = policy::ExternalSendLabeler::classify_with_context(
            connector_id,
            url.as_deref(),
            preset.as_deref(),
            tool_name,
        );
        let mut allowed_scopes = tool_policy::approval_allowed_scopes(
            bot_id,
            connector_id,
            url.as_deref(),
            preset.as_deref(),
            tool_name,
            class,
            recipient_or_target,
        );
        // Offer only what the effective policy would honour on the next call: a bot's read-only
        // allow beats Ask/Auto review (never Blocked); a standing grant counts only under the D5
        // defaults (no own tier, no default write tier).
        let inherited = tool_policy::inherited_tier(&self.tool_tiers, connector_id, tool_name);
        allowed_scopes.retain(|scope| match scope {
            goat2_contracts::ApprovalDecisionScope::Once => true,
            goat2_contracts::ApprovalDecisionScope::AlwaysForThisBotReadOnly => {
                inherited != Some(goat2_contracts::ToolApprovalTier::Blocked)
            }
            goat2_contracts::ApprovalDecisionScope::StandingGrantExact => inherited.is_none(),
        });
        let preview = ConnectorApprovalPreview::ExternalAction {
            approval_id: format!("cap_{}", uuid::Uuid::new_v4().simple()),
            approval_hash: effective_payload_hash.to_owned(),
            request_id: goat2_contracts::RequestId::new(format!(
                "creq_{}",
                uuid::Uuid::new_v4().simple()
            )),
            connector_id: connector_id.to_owned(),
            account_id: account_id.to_owned(),
            tool_name: tool_name.to_owned(),
            action_class: tool_policy::host_action_class(
                connector_id,
                url.as_deref(),
                preset.as_deref(),
                tool_name,
            ),
            recipient_or_target: recipient_or_target
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned),
            arguments_preview: policy::arguments_preview(arguments),
            effective_payload_hash: effective_payload_hash.to_owned(),
            policy_version,
            bot_id: bot_id.map(str::to_owned),
            allowed_scopes,
            reason: reason.to_owned(),
            origin,
            expires_at_ms: now_ms.saturating_add(provenance::APPROVAL_TTL_MS),
        };
        // One live card per identical held action: a hold while an identical card is still open
        // (same thread, account, connector, tool, canonical arguments, policy version, bot and
        // offered scopes) returns that card, and a hold whose identical card was approved
        // meanwhile gets none (`None`: send again), so each approval maps to exactly one held
        // action.
        self.approvals.reuse_open_or_register(
            preview.clone(),
            taken,
            |open| same_held_action(open, &preview),
            receipt_live,
            now_ms,
        )
    }

    /// Checks a decision's scope against the pending card before anything is consumed.
    pub fn validate_decision_scope(
        &self,
        approval_id: &str,
        approve: bool,
        scope: goat2_contracts::ApprovalDecisionScope,
        now_ms: i64,
    ) -> Result<(), ProvenanceApprovalError> {
        if scope.is_once() {
            return Ok(());
        }
        if !approve {
            return Err(ProvenanceApprovalError::ScopeNotOffered);
        }
        let offered = self.approvals.list_pending(now_ms).into_iter().any(|p| {
            matches!(
                &p,
                ConnectorApprovalPreview::ExternalAction { approval_id: id, allowed_scopes, .. }
                    if id == approval_id && allowed_scopes.contains(&scope)
            )
        });
        if offered {
            Ok(())
        } else {
            Err(ProvenanceApprovalError::ScopeNotOffered)
        }
    }

    /// Commits a person's approval of an external-action card: always a single-use receipt bound
    /// to the card's request id and payload hash, plus the exact read-only bot allow or the exact
    /// 4-tuple standing grant when that scope was offered and chosen.
    #[allow(clippy::too_many_arguments)] // -- the card's binding fields
    fn commit_external_action_approval(
        &self,
        scope: goat2_contracts::ApprovalDecisionScope,
        // The card's request id and the thread whose call it held: only that thread spends it.
        (request_id, thread_id): (&goat2_contracts::RequestId, Option<&str>),
        connector_id: &str,
        account_id: &str,
        tool_name: &str,
        recipient_or_target: Option<&str>,
        effective_payload_hash: &str,
        policy_version: u64,
        bot_id: Option<&str>,
        now_ms: i64,
    ) -> Result<(), String> {
        let (url, preset) = self.connector_context(connector_id);
        let target = recipient_or_target.unwrap_or("");
        match scope {
            // One write: the single-use receipt only.
            goat2_contracts::ApprovalDecisionScope::Once => self
                .standing_grants
                .issue_request_bound_receipt_in_thread(
                    thread_id,
                    request_id.clone(),
                    account_id,
                    connector_id,
                    tool_name,
                    target,
                    effective_payload_hash,
                    policy_version,
                    now_ms,
                )
                .map(drop)
                .map_err(|e| e.to_string()),
            // Two files: the receipt first, then the allow; a failed allow removes the receipt
            // again, so the decision either lands whole or not at all (the card stays pending).
            goat2_contracts::ApprovalDecisionScope::AlwaysForThisBotReadOnly => {
                let Some(bot_id) = bot_id else {
                    return Err("this card has no bot".to_owned());
                };
                let receipt = self
                    .standing_grants
                    .issue_request_bound_receipt_in_thread(
                        thread_id,
                        request_id.clone(),
                        account_id,
                        connector_id,
                        tool_name,
                        target,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                    .map_err(|e| e.to_string())?;
                if let Err(e) = self.bot_read_only_allows.add(
                    goat2_contracts::BotReadOnlyAllowRecord {
                        bot_id: bot_id.to_owned(),
                        connector_id: connector_id.to_owned(),
                        account_id: account_id.to_owned(),
                        tool_name: tool_name.to_owned(),
                    },
                    url.as_deref(),
                    preset.as_deref(),
                ) {
                    if let Err(rollback) = self.standing_grants.remove_receipt(&receipt.receipt_id)
                    {
                        tracing::error!(%rollback, "could not roll back an approval receipt after its allow failed");
                    }
                    return Err(e.to_string());
                }
                Ok(())
            }
            // One file: the grant and the receipt land in a single write.
            goat2_contracts::ApprovalDecisionScope::StandingGrantExact => {
                if target.trim().is_empty() {
                    return Err("this card has no exact target".to_owned());
                }
                self.standing_grants
                    .add_grant_with_request_bound_receipt(
                        (request_id.clone(), thread_id),
                        account_id,
                        connector_id,
                        tool_name,
                        target,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                    .map(drop)
                    .map_err(|e| e.to_string())
            }
        }
    }

    /// Installs a connector from the Wave 1 starter catalog for an authenticated human owner.
    pub fn install_from_catalog_human(
        &self,
        preset_id: &str,
        placement: ConnectorPlacement,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let Some(entry) = find_catalog_entry(preset_id) else {
            return Err(RegistryError::NotFound(preset_id.to_owned()));
        };
        if entry.category == ConnectorCatalogCategory::FirstPartyChannel {
            return Err(RegistryError::NotInstallable(entry.id));
        }
        if entry.tier == ConnectorTier::Tier2Declarative {
            return self
                .install_builtin(&entry.id, &TemplateConfig::default(), &BTreeSet::new())
                .map_err(RegistryError::Refused);
        }
        if self.google_purges.blocks_sign_in(&entry.id, None) {
            return Err(RegistryError::DisconnectUnfinished);
        }
        if !is_valid_connector_id(&entry.id) {
            return Err(RegistryError::InvalidId(entry.id));
        }
        let surface_hash = compute_surface_hash(
            &[],
            &entry
                .default_url
                .as_deref()
                .and_then(|u| url::Url::parse(u).ok())
                .and_then(|u| u.host_str().map(str::to_owned))
                .into_iter()
                .collect::<Vec<_>>(),
        );
        let initial_state = if entry.oauth_supported {
            ConnectorOnboardingState::NeedsAuth
        } else {
            ConnectorOnboardingState::Installing
        };
        let initial_health = if entry.oauth_supported {
            ConnectorHealthStatus::NeedsAuth
        } else {
            ConnectorHealthStatus::Healthy
        };
        let rec = ConnectorManifestRecord {
            id: entry.id.clone(),
            display_name: entry.display_name,
            tier: entry.tier,
            origin: ConnectorOrigin::Catalog,
            placement,
            enabled: true,
            onboarding_state: initial_state,
            accounts: Vec::new(),
            custom_instructions: None,
            surface_hash,
            consented_surface_hash: None,
            health: initial_health,
            health_detail: entry.guidance_note,
            spec: ConnectorTierSpec::Mcp {
                transport: entry.transport,
                url: entry.default_url,
                command: if entry.id == "apple-apps" {
                    Some("npx".to_owned())
                } else {
                    None
                },
                args: if entry.id == "apple-apps" {
                    vec!["-y".to_owned(), "@goat2/apple-apps-mcp".to_owned()]
                } else {
                    Vec::new()
                },
                oauth_supported: entry.oauth_supported,
                byo_client_id_supported: entry.byo_client_id_supported,
                requires_macos_automation: entry.macos_only,
                requires_draft_to_send_approval: entry.requires_draft_to_send_approval,
            },
            catalog_preset_id: Some(entry.id),
        };
        self.registry.upsert(rec)
    }

    /// Agent-initiated `connector.install`: enforces D4 `TurnProvenanceGuard`, ALWAYS persists
    /// `enabled: false` (`PendingApproval`), and emits a human-only `InstallPreview` with an
    /// immutable `approval_hash`. Zero network probes or stdio spawns happen here.
    #[allow(clippy::too_many_arguments)] // -- D4 install request fields mirror connector.install wire args
    pub fn agent_request_install(
        &self,
        provenance: &TurnProvenance,
        connector_id: &str,
        display_name: &str,
        placement: ConnectorPlacement,
        server_url: Option<String>,
        command: Option<String>,
        args: Vec<String>,
        scopes: Vec<String>,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
    ) -> Result<(ConnectorManifestRecord, ConnectorApprovalPreview), String> {
        if !is_valid_connector_id(connector_id) {
            return Err(format!("invalid connector id: {connector_id}"));
        }
        // These IDs decide which definition runs and which token it gets, so only a person may install them.
        let declarative = self
            .registry
            .get(connector_id)
            .is_some_and(|rec| rec.tier == ConnectorTier::Tier2Declarative);
        if declarative || is_person_only_id(connector_id) {
            return Err(format!(
                "'{connector_id}' can only be installed by a person, in Settings > Connectors."
            ));
        }
        let allowed_domains: Vec<String> = server_url
            .as_deref()
            .and_then(|u| url::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(str::to_owned))
            .into_iter()
            .collect();
        let expires_at_ms = now_ms.saturating_add(APPROVAL_TTL_MS);
        let approval_hash = compute_install_approval_hash(
            connector_id,
            &placement,
            server_url.as_deref(),
            command.as_deref(),
            &args,
            &allowed_domains,
            &scopes,
            ConnectorAccessLevel::ReadWrite,
            &[],
            origin.as_ref(),
            expires_at_ms,
        );
        self.approvals
            .check_install_provenance(provenance, connector_id, Some(&approval_hash), now_ms)
            .map_err(|e| e.to_string())?;

        let surface_hash = compute_surface_hash(&[], &allowed_domains);
        let draft = ConnectorManifestRecord {
            id: connector_id.to_owned(),
            display_name: display_name.to_owned(),
            tier: ConnectorTier::Tier1Mcp,
            origin: ConnectorOrigin::ChatDrafted,
            placement: placement.clone(),
            enabled: false,
            onboarding_state: ConnectorOnboardingState::PendingApproval,
            accounts: Vec::new(),
            custom_instructions: None,
            surface_hash,
            consented_surface_hash: None,
            health: ConnectorHealthStatus::Stopped,
            health_detail: Some("Awaiting human approval before activation.".to_owned()),
            spec: ConnectorTierSpec::Mcp {
                transport: if server_url.is_some() {
                    "http".to_owned()
                } else {
                    "stdio".to_owned()
                },
                url: server_url.clone(),
                command: command.clone(),
                args: args.clone(),
                oauth_supported: server_url.is_some(),
                byo_client_id_supported: server_url.is_some(),
                requires_macos_automation: connector_id == "apple-apps",
                requires_draft_to_send_approval: connector_id == "gmail",
            },
            catalog_preset_id: find_catalog_entry(connector_id).map(|e| e.id),
        };
        let saved = match self.registry.get(connector_id) {
            // Never overwrite an already-active connector while drafting a new pending approval;
            // the immutable frozen draft is bound inside the pending approval entry itself.
            Some(existing) if existing.enabled => draft.clone(),
            _ => self
                .registry
                .upsert(draft.clone())
                .map_err(|e| e.to_string())?,
        };
        let approval_id = format!("cap_{}", uuid::Uuid::new_v4().simple());
        let preview = ConnectorApprovalPreview::InstallPreview {
            approval_id,
            approval_hash,
            connector_id: connector_id.to_owned(),
            display_name: display_name.to_owned(),
            placement,
            server_url,
            command,
            args,
            allowed_domains,
            scopes,
            requested_access: ConnectorAccessLevel::ReadWrite,
            allowed_accounts: Vec::new(),
            read_tools: Vec::new(),
            write_tools: Vec::new(),
            external_send_tools: Vec::new(),
            origin,
            expires_at_ms,
        };
        self.approvals
            .register_pending_with_manifest(preview.clone(), Some(draft));
        Ok((saved, preview))
    }

    /// Human-only decision endpoint activating (or disabling) a pending install approval atomically.
    /// Persists the EXACT immutable frozen install manifest captured when the preview was issued,
    /// BEFORE consuming the pending approval, so write failures never burn the approval and later
    /// drafts for the same connector ID can never hijack an earlier approval.
    pub fn decide_approval(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        approval_hash: &str,
        approve: bool,
        now_ms: i64,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError> {
        self.decide_approval_with_scope(
            actor,
            approval_id,
            approval_hash,
            approve,
            now_ms,
            goat2_contracts::ApprovalDecisionScope::Once,
        )
    }

    /// Same as decide_approval, with an explicit approval scope checked against the card.
    pub fn decide_approval_with_scope(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        approval_hash: &str,
        approve: bool,
        now_ms: i64,
        scope: goat2_contracts::ApprovalDecisionScope,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError> {
        self.validate_decision_scope(approval_id, approve, scope, now_ms)?;
        let outcome = self.approvals.decide_atomic_with_effect(
            actor,
            approval_id,
            approval_hash,
            approve,
            now_ms,
            |preview, frozen_manifest, is_approve| {
                if !scope.is_once() {
                    let offered = match preview {
                        ConnectorApprovalPreview::ExternalAction { allowed_scopes, .. } => {
                            allowed_scopes.contains(&scope)
                        }
                        _ => false,
                    };
                    if !offered {
                        return Err("approval scope is not offered on this card".to_owned());
                    }
                }
                match (preview, is_approve) {
                    (ConnectorApprovalPreview::InstallPreview { connector_id, .. }, true) => {
                        let mut rec = frozen_manifest
                            .cloned()
                            .or_else(|| self.registry.get(connector_id))
                            .ok_or_else(|| {
                                format!("Pending install manifest missing for '{connector_id}'.")
                            })?;
                        rec.enabled = true;
                        rec.consented_surface_hash = None;
                        rec.onboarding_state = ConnectorOnboardingState::NeedsAuth;
                        rec.health = ConnectorHealthStatus::NeedsAuth;
                        rec.health_detail = None;
                        self.registry.upsert(rec).map_err(|e| e.to_string())?;
                        Ok(())
                    }
                    (ConnectorApprovalPreview::InstallPreview { connector_id, .. }, false) => {
                        if let Some(mut rec) = self.registry.get(connector_id)
                            && rec.onboarding_state == ConnectorOnboardingState::PendingApproval
                        {
                            rec.enabled = false;
                            rec.onboarding_state = ConnectorOnboardingState::Disabled;
                            rec.health = ConnectorHealthStatus::Stopped;
                            rec.health_detail = Some("Installation denied by owner.".to_owned());
                            self.registry.upsert(rec).map_err(|e| e.to_string())?;
                        }
                        Ok(())
                    }
                    (
                        ConnectorApprovalPreview::DraftToSend {
                            approval_id: aid,
                            connector_id,
                            account_id,
                            effective_payload_hash,
                            policy_version,
                            to,
                            ..
                        },
                        true,
                    ) => {
                        let recipient_target = if to.is_empty() {
                            "draft".to_owned()
                        } else {
                            to.join(",")
                        };
                        let receipt = self
                            .standing_grants
                            .issue_receipt(
                                account_id,
                                connector_id,
                                "draft_send",
                                &recipient_target,
                                effective_payload_hash,
                                *policy_version,
                                now_ms,
                            )
                            .map_err(|e| e.to_string())?;
                        let dispatch_thread_id = self
                            .pending_draft_dispatches
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(aid)
                            .map(|d| d.thread_id.clone());
                        if let Some(tid) = dispatch_thread_id {
                            // Bind receipt strictly to `(approval_id, thread_id)` so a concurrent
                            // gateway retry cannot steal the receipt intended for HTTP Approve & Send.
                            self.dispatch_bound_receipts
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(aid.clone(), (tid, receipt.receipt_id));
                        } else {
                            let mut queue = self
                                .draft_send_receipts
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            queue
                                .entry((
                                    connector_id.clone(),
                                    account_id.clone(),
                                    effective_payload_hash.clone(),
                                    *policy_version,
                                ))
                                .or_default()
                                .push(receipt.receipt_id);
                        }
                        Ok(())
                    }
                    (
                        ConnectorApprovalPreview::DraftToSend {
                            approval_id: aid, ..
                        },
                        false,
                    ) => {
                        self.pending_draft_dispatches
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(aid);
                        Ok(())
                    }
                    (ConnectorApprovalPreview::ExternalAction { .. }, false) => Ok(()),
                    (
                        ConnectorApprovalPreview::ExternalAction {
                            request_id,
                            connector_id,
                            account_id,
                            tool_name,
                            recipient_or_target,
                            effective_payload_hash,
                            policy_version,
                            bot_id,
                            origin,
                            ..
                        },
                        true,
                    ) => self.commit_external_action_approval(
                        scope,
                        (request_id, origin.as_ref().map(|o| o.thread_id.as_str())),
                        connector_id,
                        account_id,
                        tool_name,
                        recipient_or_target.as_deref(),
                        effective_payload_hash,
                        *policy_version,
                        bot_id.as_deref(),
                        now_ms,
                    ),
                }
            },
        )?;
        Ok(outcome)
    }

    /// Atomically consumes the single-use Draft->Send receipt strictly bound to `(approval_id, thread_id)`.
    #[allow(clippy::too_many_arguments)] // -- binds approval_id, thread_id, account, connector, payload hash, policy version, clock
    pub fn consume_dispatch_receipt_for_approval(
        &self,
        approval_id: &str,
        thread_id: &str,
        account_id: &str,
        connector_id: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> bool {
        let mut bound = self
            .dispatch_bound_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some((stored_tid, rid)) = bound.get(approval_id).cloned() else {
            return false;
        };
        if stored_tid != thread_id {
            return false;
        }
        let ok = self.standing_grants.consume_receipt_atomic(
            &rid,
            account_id,
            connector_id,
            "draft_send",
            effective_payload_hash,
            policy_version,
            now_ms,
        );
        if ok {
            bound.remove(approval_id);
        }
        ok
    }
}
