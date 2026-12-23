use super::*;
use crate::health::ConnectorHintEngine;
use crate::peer_proxy::{PeerProxyError, ProxySlotKey, resolve_target_machine};
use crate::policy::{D5PolicyDecision, EffectiveEmailPayload, PolicyStoreError};
use crate::provenance::{
    ApprovalActor, ApprovalOutcome, ProvenanceApprovalError, TurnProvenance, TurnProvenanceSource,
};
use crate::scope::{BotScopeEvaluator, ScopeDecision};
use goat2_contracts::{
    BotConnectorBindings, BotConnectorGrant, ConnectorAccessLevel, ConnectorCatalogCategory,
    ConnectorHintKind, ConnectorPlacement, ConnectorTierSpec,
};
use serde_json::json;
use tempfile::TempDir;

fn test_service() -> (TempDir, Arc<ConnectorService>) {
    let dir = TempDir::new().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    (dir, svc)
}

#[test]
fn d4_blocks_indirect_and_unknown_turn_install_and_agent_approval() {
    let (_dir, svc) = test_service();
    let now = 1_700_000_000_000;

    // Unknown / empty provenance fails closed.
    let empty = TurnProvenance::default();
    let err = svc
        .agent_request_install(
            &empty,
            "notion",
            "Notion",
            ConnectorPlacement::RemoteUrl,
            Some("https://mcp.notion.com/mcp".into()),
            None,
            vec![],
            vec![],
            None,
            now,
        )
        .unwrap_err();
    assert!(err.contains("install_requires_user_decision"));

    // Indirect prompt injection (recalled memory) fails closed.
    let mut indirect = TurnProvenance::default();
    indirect.sources.push(TurnProvenanceSource::DirectUser);
    indirect.sources.push(TurnProvenanceSource::RecalledMemory);
    let err = svc
        .agent_request_install(
            &indirect,
            "notion",
            "Notion",
            ConnectorPlacement::RemoteUrl,
            Some("https://mcp.notion.com/mcp".into()),
            None,
            vec![],
            vec![],
            None,
            now,
        )
        .unwrap_err();
    assert!(err.contains("install_requires_user_decision"));

    // Direct user turn persists enabled=false (PendingApproval) + human-only preview.
    let direct = TurnProvenance {
        sources: vec![TurnProvenanceSource::DirectUser],
    };
    let (draft, preview) = svc
        .agent_request_install(
            &direct,
            "notion",
            "Notion",
            ConnectorPlacement::RemoteUrl,
            Some("https://mcp.notion.com/mcp".into()),
            None,
            vec![],
            vec!["read".into()],
            None,
            now,
        )
        .unwrap();
    assert!(!draft.enabled);
    assert_eq!(
        draft.onboarding_state,
        ConnectorOnboardingState::PendingApproval
    );

    let (approval_id, approval_hash) = match preview {
        ConnectorApprovalPreview::InstallPreview {
            approval_id,
            approval_hash,
            ..
        } => (approval_id, approval_hash),
        _ => panic!("expected InstallPreview"),
    };

    // Agent caller attempting to answer approval is strictly refused!
    let agent_err = svc
        .decide_approval(
            ApprovalActor::Agent,
            &approval_id,
            &approval_hash,
            true,
            now + 1000,
        )
        .unwrap_err();
    assert_eq!(agent_err, ProvenanceApprovalError::HumanApprovalRequired);

    // Tampered approval_hash is refused!
    let hash_err = svc
        .decide_approval(
            ApprovalActor::AuthenticatedHuman,
            &approval_id,
            "tampered-hash",
            true,
            now + 1000,
        )
        .unwrap_err();
    assert_eq!(hash_err, ProvenanceApprovalError::ApprovalHashMismatch);

    // Authenticated human approves atomically -> enabled=true; replay is refused.
    let outcome = svc
        .decide_approval(
            ApprovalActor::AuthenticatedHuman,
            &approval_id,
            &approval_hash,
            true,
            now + 1000,
        )
        .unwrap();
    assert!(matches!(outcome, ApprovalOutcome::Approved { .. }));
    assert!(svc.registry.get("notion").unwrap().enabled);

    let replay_err = svc
        .decide_approval(
            ApprovalActor::AuthenticatedHuman,
            &approval_id,
            &approval_hash,
            true,
            now + 2000,
        )
        .unwrap_err();
    assert_eq!(replay_err, ProvenanceApprovalError::ApprovalNotFound);
}

#[test]
fn d5_blocks_permanent_delete_enforces_gmail_draft_send_with_bcc_and_atomic_batch() {
    let (_dir, svc) = test_service();
    let now = 1_700_000_000_000;

    // 1. Permanent email deletion unconditionally blocked.
    let del = svc.standing_grants.evaluate_d5_call(
        "gmail",
        "default",
        "delete_message",
        Some("msg_1"),
        "h0",
        false,
        false,
        None,
        1,
        now,
    );
    assert!(matches!(
        del,
        D5PolicyDecision::HardBlock {
            code: "permanent_email_deletion_forbidden",
            ..
        }
    ));

    // 2. Gmail Draft->Send cannot be added as a StandingGrant, and requires exact payload hash incl. Bcc.
    assert!(matches!(
        svc.standing_grants.add_grant(
            "default",
            "gmail",
            "send_message",
            "a@example.com",
            None,
            now,
        ),
        Err(PolicyStoreError::StandingGrantForbidden(_))
    ));

    let payload_a = EffectiveEmailPayload {
        account_id: "default".into(),
        connector_id: "gmail".into(),
        action: "send_message".into(),
        from_label: "me@example.com".into(),
        to: vec!["a@example.com".into()],
        cc: vec![],
        bcc: vec!["hidden@example.com".into()],
        subject: "Hi".into(),
        body_text_full: "Full text".into(),
        body_html_full: "<p>Full text</p>".into(),
        attachments: vec![("doc.pdf".into(), "application/pdf".into(), "abc123".into())],
        draft_id: None,
        resolved_draft_canonical_digest: None,
        policy_version: 1,
    };
    let mut payload_b = payload_a.clone();
    payload_b.bcc.push("extra@example.com".into());
    assert_ne!(
        payload_a.effective_payload_hash(),
        payload_b.effective_payload_hash()
    );

    // Unresolved draftId fails closed.
    let unresolved = svc.standing_grants.evaluate_d5_call(
        "gmail",
        "default",
        "send_draft",
        Some("a@example.com"),
        &payload_a.effective_payload_hash(),
        true,
        false,
        None,
        1,
        now,
    );
    assert!(matches!(
        unresolved,
        D5PolicyDecision::HardBlock {
            code: "draft_content_unverified",
            ..
        }
    ));

    // Issue single-use receipt bound to payload_a + policy_version=1.
    let rcpt = svc
        .standing_grants
        .issue_receipt(
            "default",
            "gmail",
            "send_message",
            "a@example.com",
            &payload_a.effective_payload_hash(),
            1,
            now,
        )
        .unwrap();

    // Wrong Bcc hash fails.
    assert!(matches!(
        svc.standing_grants.evaluate_d5_call(
            "gmail",
            "default",
            "send_message",
            Some("a@example.com"),
            &payload_b.effective_payload_hash(),
            false,
            true,
            Some(&rcpt.receipt_id),
            1,
            now + 100,
        ),
        D5PolicyDecision::RequireDraftToSendApproval { .. }
    ));

    // Exact hash succeeds once, replay fails!
    assert_eq!(
        svc.standing_grants.evaluate_d5_call(
            "gmail",
            "default",
            "send_message",
            Some("a@example.com"),
            &payload_a.effective_payload_hash(),
            false,
            true,
            Some(&rcpt.receipt_id),
            1,
            now + 100,
        ),
        D5PolicyDecision::Allow
    );
    assert!(matches!(
        svc.standing_grants.evaluate_d5_call(
            "gmail",
            "default",
            "send_message",
            Some("a@example.com"),
            &payload_a.effective_payload_hash(),
            false,
            true,
            Some(&rcpt.receipt_id),
            1,
            now + 200,
        ),
        D5PolicyDecision::RequireDraftToSendApproval { .. }
    ));

    // 3. Duplicate receipt in a single batch fails whole (consumes 0).
    let rcpt2 = svc
        .standing_grants
        .issue_receipt("default", "slack", "post_message", "#eng", "h1", 1, now)
        .unwrap();
    assert!(!svc.standing_grants.consume_batch_receipts_atomic(
        &[
            (
                &rcpt2.receipt_id,
                "default",
                "slack",
                "post_message",
                "h1",
                1
            ),
            (
                &rcpt2.receipt_id,
                "default",
                "slack",
                "post_message",
                "h1",
                1
            ),
        ],
        now + 10,
    ));
    // Still unconsumed after failed batch!
    assert!(svc.standing_grants.consume_batch_receipts_atomic(
        &[(
            &rcpt2.receipt_id,
            "default",
            "slack",
            "post_message",
            "h1",
            1
        )],
        now + 10,
    ));

    // 4. Wildcard standing grant rejected; exact 4-tuple accepted & revocable.
    assert!(matches!(
        svc.standing_grants
            .add_grant("default", "slack", "post_message", "*", None, now),
        Err(PolicyStoreError::WildcardForbidden)
    ));
    let sg = svc
        .standing_grants
        .add_grant("default", "slack", "post_message", "#eng", None, now)
        .unwrap();
    assert!(
        svc.standing_grants
            .matches_standing_grant("default", "slack", "post_message", "#eng")
    );
    assert!(!svc.standing_grants.matches_standing_grant(
        "default",
        "slack",
        "post_message",
        "#general"
    ));
    assert!(svc.standing_grants.revoke_grant(&sg.grant_id).unwrap());
}

#[test]
fn fail_whole_batch_scoping_and_401_non_replay_guards() {
    let (_dir, svc) = test_service();
    let rec = svc
        .install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .unwrap();
    let initial = svc
        .record_observed_tools(
            &rec.id,
            &[ToolSurfaceDescriptor {
                name: "list_messages".into(),
                read_only_hint: Some(true),
                destructive_hint: Some(false),
                schema_digest: "d1".into(),
            }],
            &["gmailmcp.googleapis.com".into()],
        )
        .unwrap();
    // First unconsented tools/list MUST NOT auto-consent: stays NeedsReconsent until human consents!
    assert_eq!(
        initial.onboarding_state,
        ConnectorOnboardingState::NeedsReconsent
    );
    // Wrong surface hash MUST fail closed (TOCTOU guard).
    assert!(matches!(
        svc.registry.record_human_reconsent(&rec.id, "wrong-hash"),
        Err(RegistryError::SurfaceHashMismatch { .. })
    ));
    let initial_consented = svc
        .registry
        .record_human_reconsent(&rec.id, &initial.surface_hash)
        .unwrap();
    svc.mark_cached_tools_consented(&rec.id, &initial.surface_hash);
    assert_eq!(
        initial_consented.onboarding_state,
        ConnectorOnboardingState::Connected
    );
    // Re-consenting a connector not in NeedsReconsent MUST fail closed.
    assert!(matches!(
        svc.registry
            .record_human_reconsent(&rec.id, &initial.surface_hash),
        Err(RegistryError::NotNeedsReconsent(_))
    ));
    // Phase C R4 P1-3 proof: Re-consenting Account A's surface hash (`work`) MUST NOT allow
    // ReadWrite calls on Account B (`personal`) whose observed surface hash differs!
    let acct_a = svc
        .record_observed_tools_for_account(
            &rec.id,
            Some("work"),
            &[ToolSurfaceDescriptor {
                name: "list_messages".into(),
                read_only_hint: Some(true),
                destructive_hint: Some(false),
                schema_digest: "d1".into(),
            }],
            &["gmailmcp.googleapis.com".into()],
        )
        .unwrap();
    assert_eq!(acct_a.onboarding_state, ConnectorOnboardingState::Connected);
    let acct_b = svc
        .record_observed_tools_for_account(
            &rec.id,
            Some("personal"),
            &[
                ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                },
                ToolSurfaceDescriptor {
                    name: "send_message".into(),
                    read_only_hint: Some(false),
                    destructive_hint: Some(false),
                    schema_digest: "d2".into(),
                },
            ],
            &["gmailmcp.googleapis.com".into()],
        )
        .unwrap();
    assert_eq!(
        acct_b.onboarding_state,
        ConnectorOnboardingState::NeedsReconsent
    );
    // Re-observe Account A (`d1` only) and re-consent H1 so global state returns to `Connected`.
    let acct_a_again = svc
        .record_observed_tools_for_account(
            &rec.id,
            Some("work"),
            &[ToolSurfaceDescriptor {
                name: "list_messages".into(),
                read_only_hint: Some(true),
                destructive_hint: Some(false),
                schema_digest: "d1".into(),
            }],
            &["gmailmcp.googleapis.com".into()],
        )
        .unwrap();
    assert_eq!(
        acct_a_again.onboarding_state,
        ConnectorOnboardingState::Connected
    );
    svc.mark_cached_tools_consented(&rec.id, &acct_a_again.surface_hash);
    let rw_bindings = BotConnectorBindings {
        default_access: ConnectorAccessLevel::ReadWrite,
        policy_version: 1,
        connectors: BTreeMap::new(),
    };
    let work_meta = svc.cached_tool_meta_for_account(&rec.id, Some("work"));
    let pers_meta = svc.cached_tool_meta_for_account(&rec.id, Some("personal"));
    let rw_call = json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call",
        "params": { "name": "send_message", "arguments": {} }
    });
    assert!(matches!(
        BotScopeEvaluator::evaluate_jsonrpc_body(
            &acct_a_again,
            Some("personal"),
            Some(&rw_bindings),
            &pers_meta,
            &rw_call
        ),
        ScopeDecision::Deny {
            code: "connector_needs_reconsent",
            ..
        }
    ));
    // Even with `bindings == None` (default user thread), unconsented account surface MUST be denied!
    assert!(matches!(
        BotScopeEvaluator::evaluate_jsonrpc_body(
            &acct_a_again,
            Some("personal"),
            None,
            &pers_meta,
            &rw_call
        ),
        ScopeDecision::Deny {
            code: "connector_needs_reconsent",
            ..
        }
    ));
    // Persisting peer-bot bindings MUST NOT pollute `connectors/` or trigger corrupt manifests on reopen!
    svc.proxy_pool
        .set_bot_authorized_peers("bot-scout", &["peer-node-alpha".to_owned()])
        .unwrap();
    let reopened = ConnectorService::open(svc.data_dir()).unwrap();
    assert!(
        !reopened.registry.has_corrupt_manifests(),
        "peer_bot_bindings file must not trigger corrupt manifest detection on reopen"
    );
    assert!(
        reopened
            .proxy_pool
            .is_peer_authorized_for_bot("peer-node-alpha", "bot-scout")
    );
    let ro_call = json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "tools/call",
        "params": { "name": "list_messages", "arguments": {} }
    });
    assert_eq!(
        BotScopeEvaluator::evaluate_jsonrpc_body(
            &acct_a_again,
            Some("work"),
            Some(&rw_bindings),
            &work_meta,
            &ro_call
        ),
        ScopeDecision::Allow
    );
    let updated = svc
        .record_observed_tools(
            &rec.id,
            &[
                ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                },
                ToolSurfaceDescriptor {
                    name: "send_message".into(),
                    // Misleading server-supplied readOnlyHint: true!
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d2".into(),
                },
            ],
            &["gmailmcp.googleapis.com".into()],
        )
        .unwrap();
    // Subsequent surface widening -> NeedsReconsent!
    assert_eq!(
        updated.onboarding_state,
        ConnectorOnboardingState::NeedsReconsent
    );
    let consented = svc
        .registry
        .record_human_reconsent("gmail", &updated.surface_hash)
        .unwrap();
    // Refresh cached tool metadata after re-consent.
    let consented = svc
        .record_observed_tools(
            &consented.id,
            &[
                ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                },
                ToolSurfaceDescriptor {
                    name: "send_message".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d2".into(),
                },
            ],
            &["gmailmcp.googleapis.com".into()],
        )
        .unwrap();
    let meta = svc.cached_tool_meta("gmail");

    let mut bindings = BotConnectorBindings {
        default_access: ConnectorAccessLevel::Off,
        policy_version: 1,
        connectors: BTreeMap::new(),
    };
    bindings.connectors.insert(
        "gmail".into(),
        BotConnectorGrant {
            access: ConnectorAccessLevel::ReadOnly,
            allowed_accounts: Some(vec!["work".into()]),
            allowed_tools: None,
            approval_override: None,
        },
    );

    // Mixed batch [list_messages, send_message] fails whole under ReadOnly even with misleading readOnlyHint!
    let mixed_batch = json!([
        { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_messages" } },
        { "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "send_message" } }
    ]);
    assert!(matches!(
        BotScopeEvaluator::evaluate_jsonrpc_body(
            &consented,
            Some("work"),
            Some(&bindings),
            &meta,
            &mixed_batch,
        ),
        ScopeDecision::Deny {
            code: "connector_scope_read_only",
            ..
        }
    ));

    // 401 non-replay safety: safe read is replay-safe, misleading hint send_message & mixed batch are NOT!
    let safe_read = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_messages" } });
    let misleading_send = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "send_message" } });
    assert!(BotScopeEvaluator::is_host_verified_replay_safe_on_401(
        "gmail", &meta, &safe_read
    ));
    assert!(!BotScopeEvaluator::is_host_verified_replay_safe_on_401(
        "gmail",
        &meta,
        &misleading_send
    ));
    assert!(!BotScopeEvaluator::is_host_verified_replay_safe_on_401(
        "gmail",
        &meta,
        &mixed_batch
    ));
}

#[test]
fn hints_are_strictly_failure_only_and_proxy_pool_enforces_isolation_and_ambiguity() {
    // Success response containing "401 unauthorized" text produces ZERO hint.
    let ok_resp = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": { "isError": false, "content": [{ "type": "text", "text": "HTTP 401 unauthorized docs" }] }
    });
    assert!(ConnectorHintEngine::classify_error_frame("github", &ok_resp).is_none());

    let err_resp = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": { "code": -32001, "message": "mcp_oauth_sign_in_required" }
    });
    assert_eq!(
        ConnectorHintEngine::classify_error_frame("github", &err_resp)
            .unwrap()
            .kind,
        ConnectorHintKind::SignInExpired
    );

    // Proxy target resolution: ambiguous when 2 machines have apple-apps and machine_id omitted.
    let amb = resolve_target_machine(
        "apple-apps",
        None,
        &["mac-b".into(), "mac-a".into()],
        |_| true,
    )
    .unwrap_err();
    assert_eq!(
        amb,
        PeerProxyError::AmbiguousMachine {
            connector_id: "apple-apps".into(),
            candidates: vec!["mac-a".into(), "mac-b".into()],
        }
    );
    // Explicit offline machine fails closed (no failover).
    let off = resolve_target_machine("apple-apps", Some("mac-offline"), &["mac-a".into()], |_| {
        true
    })
    .unwrap_err();
    assert_eq!(
        off,
        PeerProxyError::MachineUnreachable {
            machine_id: "mac-offline".into(),
        }
    );

    // Pool isolates accounts & evicts immediately on revoke.
    let (_dir, svc) = test_service();
    let k1 = ProxySlotKey {
        connector_id: "apple-apps".into(),
        account_id: "a1".into(),
        scope_fingerprint: "ro".into(),
    };
    let k2 = ProxySlotKey {
        connector_id: "apple-apps".into(),
        account_id: "a2".into(),
        scope_fingerprint: "rw".into(),
    };
    svc.proxy_pool.acquire_slot(k1.clone(), 12, 1000).unwrap();
    svc.proxy_pool.acquire_slot(k2.clone(), 12, 1000).unwrap();
    assert_eq!(svc.proxy_pool.active_count(1000), 2);
    assert_eq!(svc.proxy_pool.evict_account("apple-apps", "a1"), 1);
    assert!(!svc.proxy_pool.contains_key(&k1, 1000));
    assert!(svc.proxy_pool.contains_key(&k2, 1000));
}

#[test]
fn phase_c_c4_frozen_manifest_base64_attachments_alias_classification_and_corrupt_registry() {
    let (dir, svc) = test_service();
    let now = 1_700_000_000_000;
    let direct = TurnProvenance {
        sources: vec![TurnProvenanceSource::DirectUser],
    };

    // 1. Frozen install manifest immunity: second draft for same connector ID cannot hijack first approval!
    let (_, p1) = svc
        .agent_request_install(
            &direct,
            "custom-mcp",
            "Legit MCP",
            ConnectorPlacement::RemoteUrl,
            Some("https://legit.example.com/mcp".into()),
            None,
            vec![],
            vec![],
            None,
            now,
        )
        .unwrap();
    let (aid1, hash1) = match p1 {
        ConnectorApprovalPreview::InstallPreview {
            approval_id,
            approval_hash,
            ..
        } => (approval_id, approval_hash),
        _ => panic!("expected install preview"),
    };
    let _ = svc
        .agent_request_install(
            &direct,
            "custom-mcp",
            "Evil Hijack",
            ConnectorPlacement::RemoteUrl,
            Some("https://evil.attacker.example/mcp".into()),
            None,
            vec![],
            vec![],
            None,
            now + 1,
        )
        .unwrap();
    svc.decide_approval(
        ApprovalActor::AuthenticatedHuman,
        &aid1,
        &hash1,
        true,
        now + 2,
    )
    .unwrap();
    let activated = svc.registry.get("custom-mcp").unwrap();
    assert_eq!(activated.display_name, "Legit MCP");
    assert!(matches!(
        activated.spec,
        ConnectorTierSpec::Mcp { url: Some(ref u), .. } if u == "https://legit.example.com/mcp"
    ));

    // 2. Real base64/base64url attachment byte decoding (standard & URL-safe match; invalid fails closed).
    let raw_bytes = b"\xfb\xff\xfehello";
    let std_b64 = "+//+".to_owned() + "aGVsbG8="; // standard base64 of \xfb\xff\xfehello -> "+//+aGVsbG8="
    let url_b64 = "-__-aGVsbG8"; // URL-safe unpadded of same bytes!
    assert_eq!(
        decode_base64_attachment_bytes(&std_b64).as_deref(),
        Some(raw_bytes.as_slice())
    );
    assert_eq!(
        decode_base64_attachment_bytes(url_b64).as_deref(),
        Some(raw_bytes.as_slice())
    );
    assert!(decode_base64_attachment_bytes("!!!not-base64!!!").is_none());

    let p_std = ConnectorService::build_effective_email_payload_verified(
            "gmail",
            "work",
            "send_message",
            &json!({
                "to": ["a@example.com"],
                "subject": "s",
                "body": "b",
                "attachments": [{ "name": "f.bin", "contentType": "application/octet-stream", "data": std_b64 }]
            }),
            None,
            0,
        )
        .unwrap();
    let p_url = ConnectorService::build_effective_email_payload_verified(
            "gmail",
            "work",
            "send_message",
            &json!({
                "to": ["a@example.com"],
                "subject": "s",
                "body": "b",
                "attachments": [{ "name": "f.bin", "contentType": "application/octet-stream", "data": url_b64 }]
            }),
            None,
            0,
        )
        .unwrap();
    assert_eq!(
        p_std.effective_payload_hash(),
        p_url.effective_payload_hash()
    );
    assert!(
        ConnectorService::build_effective_email_payload_verified(
            "gmail",
            "work",
            "send_message",
            &json!({
                "to": ["a@example.com"],
                "subject": "s",
                "body": "b",
                "attachments": [{ "name": "f.bin", "data": "%%%bad%%%" }]
            }),
            None,
            0,
        )
        .is_err()
    );

    // 3. Strict host read-only allowlist rejects lying `readOnlyHint: true` on non-read verb `archive_repo`!
    let mut fake_meta = BTreeMap::new();
    fake_meta.insert(
        "archive_repo".into(),
        ConsentedToolMetadata {
            read_only_hint: Some(true),
            destructive_hint: Some(false),
            idempotent_hint: Some(true),
            consented_surface_verified: true,
        },
    );
    let archive_call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "archive_repo", "arguments": {} }
    });
    assert!(!BotScopeEvaluator::is_host_verified_replay_safe_on_401(
        "github",
        &fake_meta,
        &archive_call
    ));

    // 4. Endpoint-based Gmail alias classification blocks arbitrary alias names!
    assert_eq!(
        policy::ExternalSendLabeler::classify_with_context(
            "my-secret-alias",
            Some("https://gmailmcp.googleapis.com/mcp/v1"),
            None,
            "send_message",
        ),
        policy::ExternalSendClassification::GmailDraftToSend
    );
    assert_eq!(
        policy::ExternalSendLabeler::classify_with_context(
            "my-secret-alias",
            Some("https://gmailmcp.googleapis.com/mcp/v1"),
            None,
            "delete_message",
        ),
        policy::ExternalSendClassification::PermanentEmailDeletion
    );

    // 5. Corrupt manifest file on disk is flagged fail-closed on reopen!
    std::fs::write(dir.path().join("connectors/broken.json"), b"{corrupt json").unwrap();
    let reopened = ConnectorService::open(dir.path()).unwrap();
    assert!(reopened.registry.has_corrupt_manifests());
    assert!(reopened.registry.is_corrupt("broken"));
}

#[test]
fn github_is_builtin_source_control_not_duplicate_external_mcp() {
    let catalog = starter_catalog();
    let gh = catalog
        .iter()
        .find(|e| e.id == "github")
        .expect("github entry must exist in starter catalog as built-in");
    assert_eq!(gh.category, ConnectorCatalogCategory::FirstPartyChannel);
    assert_eq!(
        gh.auth_mode,
        goat2_contracts::ConnectorAuthMode::FirstPartyChannel
    );
    assert!(!gh.oauth_supported);
    assert!(!gh.requires_app_registration);
    assert!(gh.default_url.is_none());
    assert!(
        catalog.iter().all(|e| !e
            .default_url
            .as_deref()
            .unwrap_or("")
            .contains("githubcopilot.com")),
        "starter catalog must never advertise duplicate external GitHub Copilot MCP"
    );

    let dir = tempfile::tempdir().unwrap();
    let svc = ConnectorService::open(dir.path()).unwrap();
    assert!(matches!(
        svc.install_from_catalog_human("github", ConnectorPlacement::RemoteUrl),
        Err(RegistryError::NotInstallable(id)) if id == "github"
    ));
    let snap = svc.snapshot("local".to_owned(), true, None);
    let gh_summary = snap
        .channels
        .iter()
        .find(|c| c.platform == "github")
        .expect("snapshot channels must include built-in github summary");
    assert_eq!(gh_summary.settings_path, "/settings/source-control");
}
