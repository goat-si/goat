use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{
    GuestShareCreateInput, GuestShareScope, GuestShareStatus, ThreadId, WebhookIngressConfig,
    WebhookIngressVerdict, WebhookSignatureEncoding,
};

use crate::gateway::share_links::{
    ClockFn, GUEST_SHARE_TOKEN_VERSION, GuestShareService, GuestShareSigningKey, MAX_CLOCK_SKEW_MS,
    MAX_LABEL_CHARS, MAX_SHARE_TTL_SECS, MIN_SHARE_TTL_SECS, RawShareMessage, ShareLinkError,
};
use crate::gateway::webhooks::{
    InboundWebhookRequest, MAX_DELIVERY_ID_LEN, MAX_FUTURE_SKEW_SECS, WebhookEndpoint,
    WebhookGatewayError, WebhookIngressGateway, WebhookSecret, compute_webhook_signature,
};
use crate::secrets::store::FileSecretStore;

struct FakeClock {
    now_ms: Arc<AtomicU64>,
}

impl FakeClock {
    fn new(start_ms: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicU64::new(start_ms)),
        }
    }

    fn clock_fn(&self) -> ClockFn {
        let now = Arc::clone(&self.now_ms);
        Arc::new(move || now.load(Ordering::SeqCst))
    }

    fn set(&self, ms: u64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }

    fn advance_ms(&self, delta_ms: u64) {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }

    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

fn test_signing_key(seed: u8) -> GuestShareSigningKey {
    GuestShareSigningKey::from_bytes([seed; 32])
}

fn default_webhook_config(webhook_id: &str) -> WebhookIngressConfig {
    WebhookIngressConfig {
        webhook_id: webhook_id.to_owned(),
        signature_header: "X-Hub-Signature-256".to_owned(),
        timestamp_header: "X-Webhook-Timestamp".to_owned(),
        signature_prefix: Some("sha256=".to_owned()),
        encoding: WebhookSignatureEncoding::Hex,
        replay_window_secs: 300,
        max_payload_bytes: 65_536,
        rate_limit_per_minute: 10,
        held: false,
    }
}

fn make_signed_webhook_request(
    webhook_id: &str,
    secret: &WebhookSecret,
    timestamp: &str,
    body: &[u8],
    delivery_id: Option<&str>,
) -> InboundWebhookRequest {
    let sig = compute_webhook_signature(
        secret,
        Some(timestamp),
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha256="),
    );
    let mut headers = BTreeMap::new();
    headers.insert("X-Webhook-Timestamp".to_owned(), timestamp.to_owned());
    headers.insert("X-Hub-Signature-256".to_owned(), sig);
    InboundWebhookRequest {
        webhook_id: webhook_id.to_owned(),
        headers,
        body: body.to_vec(),
        delivery_id: delivery_id.map(str::to_owned),
    }
}

#[test]
fn guest_share_issue_and_verify_happy_paths() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x11), clock.clock_fn());
    let thread_id = ThreadId::from("thr-alpha");

    let (snap_token, snap_record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 600,
            snapshot_seq: Some(42),
            label: Some("  Design review  ".to_owned()),
        })
        .expect("issue snapshot share");

    assert_eq!(snap_record.thread_id, thread_id);
    assert_eq!(snap_record.scope, GuestShareScope::ThreadSnapshot);
    assert_eq!(snap_record.snapshot_seq, Some(42));
    assert_eq!(snap_record.status, GuestShareStatus::Active);
    assert_eq!(snap_record.created_at_ms, 1_764_624_000_000);
    assert_eq!(snap_record.expires_at_ms, 1_764_624_600_000);
    assert!(snap_record.redacted);
    assert_eq!(snap_record.label.as_deref(), Some("Design review"));
    assert!(snap_token.as_str().starts_with("g2s1."));

    let verified_snap = service
        .verify(snap_token.as_str(), &thread_id)
        .expect("verify snapshot share");
    assert_eq!(verified_snap.share_id, snap_record.share_id);
    assert_eq!(verified_snap.thread_id, thread_id);
    assert_eq!(verified_snap.scope, GuestShareScope::ThreadSnapshot);
    assert_eq!(verified_snap.snapshot_seq, Some(42));
    assert!(verified_snap.read_only);

    let (ro_token, ro_record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue read-only share");

    let verified_ro = service
        .verify(ro_token.as_str(), &thread_id)
        .expect("verify read-only share");
    assert_eq!(verified_ro.share_id, ro_record.share_id);
    assert_eq!(verified_ro.scope, GuestShareScope::ThreadReadOnly);
    assert_eq!(verified_ro.snapshot_seq, None);
    assert!(verified_ro.read_only);

    let listed = service.list_for_thread(&thread_id);
    assert_eq!(listed.len(), 2);
}

#[test]
fn guest_share_tampered_or_malformed_tokens_rejected() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x22), clock.clock_fn());
    let other_service = GuestShareService::with_clock(test_signing_key(0x33), clock.clock_fn());
    let thread_id = ThreadId::from("thr-tamper");

    let (token, record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 600,
            snapshot_seq: Some(10),
            label: None,
        })
        .expect("issue share");

    let parts: Vec<&str> = token.as_str().split('.').collect();
    assert_eq!(parts.len(), 3);

    // Tampered payload
    let mut tampered_payload = URL_SAFE_NO_PAD.decode(parts[1]).expect("decode payload");
    tampered_payload[0] ^= 0x01;
    let tampered_payload_token = format!(
        "{}.{}.{}",
        parts[0],
        URL_SAFE_NO_PAD.encode(tampered_payload),
        parts[2]
    );
    assert_eq!(
        service.verify(&tampered_payload_token, &thread_id),
        Err(ShareLinkError::InvalidSignature)
    );

    // Tampered signature
    let mut tampered_tag = URL_SAFE_NO_PAD.decode(parts[2]).expect("decode tag");
    tampered_tag[0] ^= 0xff;
    let tampered_tag_token = format!(
        "{}.{}.{}",
        parts[0],
        parts[1],
        URL_SAFE_NO_PAD.encode(tampered_tag)
    );
    assert_eq!(
        service.verify(&tampered_tag_token, &thread_id),
        Err(ShareLinkError::InvalidSignature)
    );

    // Wrong signing key
    assert_eq!(
        other_service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::InvalidSignature)
    );

    // Wrong version prefix
    let wrong_version = format!("g2s2.{}.{}", parts[1], parts[2]);
    assert_eq!(
        service.verify(&wrong_version, &thread_id),
        Err(ShareLinkError::InvalidToken)
    );

    // Truncated token, extra segment, malformed base64
    for malformed in [
        "",
        "g2s1",
        &format!("{GUEST_SHARE_TOKEN_VERSION}.{}", parts[1]),
        &format!("{}.extra", token.as_str()),
        &format!("{GUEST_SHARE_TOKEN_VERSION}.{}.!!!not-base64!!!", parts[1]),
        &format!(
            "{GUEST_SHARE_TOKEN_VERSION}.{}.{}",
            parts[1],
            URL_SAFE_NO_PAD.encode([0u8; 16])
        ),
    ] {
        assert!(
            service.verify(malformed, &thread_id).is_err(),
            "expected malformed token to fail"
        );
    }

    // Validly signed claims with read_only = false must be rejected fail-closed
    let non_readonly_claims = serde_json::json!({
        "v": 1,
        "share_id": record.share_id,
        "thread_id": thread_id.as_str(),
        "scope": "thread_snapshot",
        "snapshot_seq": 10,
        "iat_ms": record.created_at_ms,
        "exp_ms": record.expires_at_ms,
        "nonce": "00112233445566778899aabbccddeeff",
        "read_only": false
    });
    let forged_rw =
        service.sign_raw_payload_for_test(&serde_json::to_vec(&non_readonly_claims).unwrap());
    assert_eq!(
        service.verify(&forged_rw, &thread_id),
        Err(ShareLinkError::InvalidToken)
    );
}

#[test]
fn guest_share_expiry_and_clock_skew_enforced() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x44), clock.clock_fn());
    let thread_id = ThreadId::from("thr-expiry");

    let (token, record) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 120,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue share");

    // 1 ms before expiry is valid
    clock.set(record.expires_at_ms - 1);
    assert!(service.verify(token.as_str(), &thread_id).is_ok());

    // Exactly at exp_ms is expired
    clock.set(record.expires_at_ms);
    assert_eq!(
        service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::Expired)
    );

    // Past exp_ms is expired and list_for_thread reports Expired
    clock.set(record.expires_at_ms + 5_000);
    assert_eq!(
        service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::Expired)
    );
    let listed = service.list_for_thread(&thread_id);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, GuestShareStatus::Expired);

    // Future-dated iat_ms within MAX_CLOCK_SKEW_MS is accepted, beyond is rejected
    clock.set(record.created_at_ms - MAX_CLOCK_SKEW_MS);
    assert!(service.verify(token.as_str(), &thread_id).is_ok());
    clock.set(record.created_at_ms - MAX_CLOCK_SKEW_MS - 1);
    assert_eq!(
        service.verify(token.as_str(), &thread_id),
        Err(ShareLinkError::InvalidToken)
    );
}

#[test]
fn guest_share_input_validation_bounds() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x55), clock.clock_fn());

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("   "),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::InvalidThreadId)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: MIN_SHARE_TTL_SECS - 1,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::InvalidTtl)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: MAX_SHARE_TTL_SECS + 1,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::InvalidTtl)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        }),
        Err(ShareLinkError::MissingSnapshotSeq)
    );

    assert_eq!(
        service.issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: Some("x".repeat(MAX_LABEL_CHARS + 1)),
        }),
        Err(ShareLinkError::InvalidLabel)
    );

    let (_, record) = service
        .issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-1"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: MIN_SHARE_TTL_SECS,
            snapshot_seq: None,
            label: Some("   ".to_owned()),
        })
        .expect("blank label collapses to None");
    assert_eq!(record.label, None);
}

#[test]
fn guest_share_revocation_single_idempotent_and_bulk_thread() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x66), clock.clock_fn());
    let thread_a = ThreadId::from("thr-a");
    let thread_b = ThreadId::from("thr-b");

    let (tok_a1, rec_a1) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_a.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue a1");
    let (tok_a2, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_a.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue a2");
    let (tok_b1, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_b.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue b1");

    // Revoke unknown id
    assert_eq!(service.revoke("sh_missing"), Err(ShareLinkError::NotFound));

    // Single revoke
    clock.advance_ms(5_000);
    let revoked_at_first = clock.now_ms();
    let revoked_first = service.revoke(&rec_a1.share_id).expect("revoke a1");
    assert_eq!(revoked_first.status, GuestShareStatus::Revoked);
    assert_eq!(revoked_first.revoked_at_ms, Some(revoked_at_first));
    assert_eq!(
        service.verify(tok_a1.as_str(), &thread_a),
        Err(ShareLinkError::Revoked)
    );

    // Idempotent second revoke preserves original revoked_at_ms
    clock.advance_ms(10_000);
    let revoked_second = service.revoke(&rec_a1.share_id).expect("idempotent revoke");
    assert_eq!(revoked_second.status, GuestShareStatus::Revoked);
    assert_eq!(revoked_second.revoked_at_ms, Some(revoked_at_first));

    // Bulk revoke for thread_a revokes remaining active share (a2) without touching thread_b
    let count = service.revoke_for_thread(&thread_a);
    assert_eq!(count, 1);
    assert_eq!(
        service.verify(tok_a2.as_str(), &thread_a),
        Err(ShareLinkError::Revoked)
    );
    assert!(service.verify(tok_b1.as_str(), &thread_b).is_ok());
}

#[test]
fn guest_share_cross_thread_isolation_and_unknown_share_fail_closed() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x77), clock.clock_fn());
    let thread_a = ThreadId::from("thr-a");
    let thread_b = ThreadId::from("thr-b");

    let (token, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_a.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 600,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue for thread_a");

    // Cross-thread verification must fail closed
    assert_eq!(
        service.verify(token.as_str(), &thread_b),
        Err(ShareLinkError::ScopeMismatch)
    );

    // Validly signed token referencing an unregistered share_id must fail closed
    let unregistered_claims = serde_json::json!({
        "v": 1,
        "share_id": "sh_unregistered00000000000000000000",
        "thread_id": thread_a.as_str(),
        "scope": "thread_read_only",
        "iat_ms": 1_764_624_000_000_u64,
        "exp_ms": 1_764_624_600_000_u64,
        "nonce": "ffeeddccbbaa99887766554433221100",
        "read_only": true
    });
    let valid_sig_unregistered =
        service.sign_raw_payload_for_test(&serde_json::to_vec(&unregistered_claims).unwrap());
    assert_eq!(
        service.verify(&valid_sig_unregistered, &thread_a),
        Err(ShareLinkError::RevokedOrUnknown)
    );
}

#[test]
fn guest_share_render_redacted_view_scrubs_secrets_filters_roles_and_caps_seq() {
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(test_signing_key(0x88), clock.clock_fn());
    let thread_id = ThreadId::from("thr-redact");

    let (token, _) = service
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadSnapshot,
            ttl_seconds: 600,
            snapshot_seq: Some(3),
            label: None,
        })
        .expect("issue snapshot share");
    let verified = service
        .verify(token.as_str(), &thread_id)
        .expect("verify snapshot share");

    let api_key = "sk-proj-ABCDEFGHIJKLMNOP1234";
    let bearer_secret = "abcdefgh12345678";
    let aws_key = "AKIAABCDEFGHIJKLMNOP";
    let password_val = "hunter2-super-secret";

    let raw_title = format!("Deploy notes for {api_key} and {aws_key}");
    let raw_items = [
        RawShareMessage {
            id: "m1".to_owned(),
            role: "user".to_owned(),
            text: format!("Header Authorization: Bearer {bearer_secret}\nKey {api_key}"),
            seq: 1,
            created_at_ms: 1_764_624_001_000,
        },
        RawShareMessage {
            id: "m2".to_owned(),
            role: "tool".to_owned(),
            text: "internal tool output should never appear".to_owned(),
            seq: 2,
            created_at_ms: 1_764_624_002_000,
        },
        RawShareMessage {
            id: "m2b".to_owned(),
            role: "system".to_owned(),
            text: "system prompt should never appear".to_owned(),
            seq: 2,
            created_at_ms: 1_764_624_002_100,
        },
        RawShareMessage {
            id: "m2c".to_owned(),
            role: "secret".to_owned(),
            text: "secret item should never appear".to_owned(),
            seq: 2,
            created_at_ms: 1_764_624_002_200,
        },
        RawShareMessage {
            id: "m3".to_owned(),
            role: "assistant".to_owned(),
            text: format!(r#"Config {{"password": "{password_val}"}} aws={aws_key}"#),
            seq: 3,
            created_at_ms: 1_764_624_003_000,
        },
        RawShareMessage {
            id: "m4".to_owned(),
            role: "user".to_owned(),
            text: "post-snapshot message must be excluded".to_owned(),
            seq: 4,
            created_at_ms: 1_764_624_004_000,
        },
    ];

    let view = service.render_redacted_view(&verified, &raw_title, &raw_items);
    assert!(view.redacted);
    assert!(view.read_only);
    assert_eq!(view.snapshot_seq, Some(3));
    assert!(!view.title.contains(api_key));
    assert!(!view.title.contains(aws_key));
    assert!(view.title.contains("[REDACTED]"));

    // Only m1 (user, seq 1) and m3 (assistant, seq 3) survive role + snapshot_seq filtering
    let ids: Vec<&str> = view.items.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["m1", "m3"]);

    for msg in &view.items {
        assert!(!msg.text.contains(api_key));
        assert!(!msg.text.contains(bearer_secret));
        assert!(!msg.text.contains(aws_key));
        assert!(!msg.text.contains(password_val));
        assert!(msg.text.contains("[REDACTED]"));
    }
}

#[test]
fn guest_share_debug_and_errors_redact_sensitive_material() {
    let key_bytes = [0xABu8; 32];
    let key = GuestShareSigningKey::from_bytes(key_bytes);
    let clock = FakeClock::new(1_764_624_000_000);
    let service = GuestShareService::with_clock(key.clone(), clock.clock_fn());

    let (token, _) = service
        .issue(GuestShareCreateInput {
            thread_id: ThreadId::from("thr-debug"),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue token");

    let key_dbg = format!("{key:?}");
    let tok_dbg = format!("{token:?}");
    let svc_dbg = format!("{service:?}");

    assert_eq!(key_dbg, "GuestShareSigningKey(<redacted>)");
    assert_eq!(tok_dbg, "GuestShareToken(<redacted>)");
    assert!(!key_dbg.contains("171"));
    assert!(!tok_dbg.contains(token.as_str()));
    assert!(!svc_dbg.contains("171"));

    let bad_token = "g2s1.SENTINEL_TOKEN_LEAK_CANARY.BADTAG";
    let err = service
        .verify(bad_token, &ThreadId::from("thr-debug"))
        .unwrap_err();
    assert!(!err.to_string().contains("SENTINEL_TOKEN_LEAK_CANARY"));
    assert!(!format!("{err:?}").contains("SENTINEL_TOKEN_LEAK_CANARY"));
}

#[test]
fn guest_share_signing_key_loads_from_secret_store() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = FileSecretStore::open(dir.path().join("secrets")).expect("open store");
    let clock = FakeClock::new(1_764_624_000_000);

    let key1 = GuestShareSigningKey::from_secret_store(&store, "guest_share_hmac_key")
        .expect("create key");
    let key2 = GuestShareSigningKey::from_secret_store(&store, "guest_share_hmac_key")
        .expect("reload key");

    let svc1 = GuestShareService::with_clock(key1, clock.clock_fn());
    let svc2 = GuestShareService::with_clock(key2, clock.clock_fn());
    let thread_id = ThreadId::from("thr-store");

    let (tok, _) = svc1
        .issue(GuestShareCreateInput {
            thread_id: thread_id.clone(),
            scope: GuestShareScope::ThreadReadOnly,
            ttl_seconds: 300,
            snapshot_seq: None,
            label: None,
        })
        .expect("issue");
    // svc2 shares the persisted key, so signature verification succeeds and fails closed only at
    // registry lookup (`RevokedOrUnknown`) rather than `InvalidSignature`.
    assert_eq!(
        svc2.verify(tok.as_str(), &thread_id),
        Err(ShareLinkError::RevokedOrUnknown)
    );
}

#[test]
fn webhook_valid_deliveries_hex_base64_timestamp_and_raw_modes() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"whsec_test_signing_secret_32bytes").expect("secret");

    // Mode 1: Hex + "sha256=" prefix + timestamp-bound HMAC + case-insensitive headers
    let cfg_hex = default_webhook_config("wh-hex");
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg_hex, secret.clone()))
        .expect("register hex");

    let ts = "1764624000";
    let body = br#"{"event":"push","ref":"refs/heads/main"}"#;
    let sig_upper =
        compute_webhook_signature(&secret, Some(ts), body, WebhookSignatureEncoding::Hex, None)
            .to_ascii_uppercase();
    let mut headers = BTreeMap::new();
    headers.insert("x-webhook-timestamp".to_owned(), ts.to_owned());
    headers.insert(
        "x-hub-signature-256".to_owned(),
        format!("sha256={sig_upper}"),
    );

    let decision = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-hex".to_owned(),
            headers,
            body: body.to_vec(),
            delivery_id: Some("dlv-hex-1".to_owned()),
        })
        .expect("verify hex");
    assert_eq!(decision.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(decision.delivery_id.as_deref(), Some("dlv-hex-1"));
    assert_eq!(gateway.hmac_evaluations(), 1);

    // Mode 2: Base64 + no prefix + raw-body-only HMAC (timestamp still window-checked)
    let cfg_b64 = WebhookIngressConfig {
        webhook_id: "wh-b64".to_owned(),
        signature_header: "X-Signature-B64".to_owned(),
        timestamp_header: "X-Timestamp".to_owned(),
        signature_prefix: None,
        encoding: WebhookSignatureEncoding::Base64,
        replay_window_secs: 300,
        max_payload_bytes: 4096,
        rate_limit_per_minute: 10,
        held: false,
    };
    gateway
        .register_endpoint(
            WebhookEndpoint::new(cfg_b64, secret.clone()).with_timestamp_in_signed_payload(false),
        )
        .expect("register b64");

    let sig_b64 =
        compute_webhook_signature(&secret, None, body, WebhookSignatureEncoding::Base64, None);
    let mut b64_headers = BTreeMap::new();
    b64_headers.insert("X-TIMESTAMP".to_owned(), ts.to_owned());
    b64_headers.insert("x-signature-b64".to_owned(), sig_b64);
    let b64_decision = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-b64".to_owned(),
            headers: b64_headers,
            body: body.to_vec(),
            delivery_id: Some("dlv-b64-1".to_owned()),
        })
        .expect("verify b64");
    assert_eq!(b64_decision.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(gateway.hmac_evaluations(), 2);
}

#[test]
fn webhook_hold_rejects_pre_hmac_and_releases_cleanly() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"hold_secret_key_value").expect("secret");

    let mut cfg = default_webhook_config("wh-hold");
    cfg.held = true;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register held");

    let ts = "1764624000";
    let body = br#"{"ping":true}"#;
    let valid_req = make_signed_webhook_request("wh-hold", &secret, ts, body, Some("dlv-hold-1"));

    // Valid signature while held -> RejectedHold before HMAC
    let d1 = gateway
        .verify_delivery(&valid_req)
        .expect("verify held valid");
    assert_eq!(d1.verdict, WebhookIngressVerdict::RejectedHold);
    assert_eq!(gateway.hmac_evaluations(), 0);

    // Invalid/missing signature while held -> still RejectedHold before HMAC
    let bad_req = InboundWebhookRequest {
        webhook_id: "wh-hold".to_owned(),
        headers: BTreeMap::new(),
        body: b"garbage".to_vec(),
        delivery_id: Some("dlv-hold-bad".to_owned()),
    };
    let d2 = gateway.verify_delivery(&bad_req).expect("verify held bad");
    assert_eq!(d2.verdict, WebhookIngressVerdict::RejectedHold);
    assert_eq!(gateway.hmac_evaluations(), 0);

    // Releasing hold lets the same valid delivery succeed (replay cache was NOT poisoned)
    let updated = gateway.set_held("wh-hold", false).expect("release hold");
    assert!(!updated.held);
    let d3 = gateway
        .verify_delivery(&valid_req)
        .expect("verify after release");
    assert_eq!(d3.verdict, WebhookIngressVerdict::Accepted);
    assert_eq!(gateway.hmac_evaluations(), 1);
}

#[test]
fn webhook_invalid_signature_rejected_without_poisoning_replay_cache() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"real_webhook_secret").expect("secret");
    let wrong_secret = WebhookSecret::new(b"wrong_webhook_secret").expect("wrong secret");

    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-sig"),
            secret.clone(),
        ))
        .expect("register");

    let ts = "1764624000";
    let body = br#"{"id":1}"#;

    // 1. Tampered body with same delivery_id
    let mut tampered_body =
        make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    tampered_body.body = br#"{"id":2}"#.to_vec();
    assert_eq!(
        gateway.verify_delivery(&tampered_body).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 2. Tampered timestamp header
    let mut tampered_ts =
        make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    tampered_ts
        .headers
        .insert("X-Webhook-Timestamp".to_owned(), "1764624001".to_owned());
    assert_eq!(
        gateway.verify_delivery(&tampered_ts).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 3. Wrong secret
    let wrong_key_req =
        make_signed_webhook_request("wh-sig", &wrong_secret, ts, body, Some("dlv-shared"));
    assert_eq!(
        gateway.verify_delivery(&wrong_key_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 4. Wrong prefix & malformed hex
    let mut wrong_prefix =
        make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    let sha1_sig = compute_webhook_signature(
        &secret,
        Some(ts),
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha1="),
    );
    wrong_prefix
        .headers
        .insert("X-Hub-Signature-256".to_owned(), sha1_sig);
    assert_eq!(
        gateway.verify_delivery(&wrong_prefix).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );
    wrong_prefix.headers.insert(
        "X-Hub-Signature-256".to_owned(),
        "sha256=not-hex-at-all".to_owned(),
    );
    assert_eq!(
        gateway.verify_delivery(&wrong_prefix).unwrap().verdict,
        WebhookIngressVerdict::RejectedInvalidSignature
    );

    // 5. Genuine valid delivery with the SAME delivery_id must still succeed!
    let valid_req = make_signed_webhook_request("wh-sig", &secret, ts, body, Some("dlv-shared"));
    assert_eq!(
        gateway.verify_delivery(&valid_req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_missing_signature_rejected() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"sig_required_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-missing-sig"),
            secret,
        ))
        .expect("register");

    let mut headers = BTreeMap::new();
    headers.insert("X-Webhook-Timestamp".to_owned(), "1764624000".to_owned());
    let missing = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-missing-sig".to_owned(),
            headers: headers.clone(),
            body: b"{}".to_vec(),
            delivery_id: None,
        })
        .unwrap();
    assert_eq!(
        missing.verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
    assert_eq!(gateway.hmac_evaluations(), 0);

    headers.insert("X-Hub-Signature-256".to_owned(), String::new());
    let empty = gateway
        .verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-missing-sig".to_owned(),
            headers,
            body: b"{}".to_vec(),
            delivery_id: None,
        })
        .unwrap();
    assert_eq!(
        empty.verdict,
        WebhookIngressVerdict::RejectedMissingSignature
    );
    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_replay_window_timestamp_checks() {
    let clock = FakeClock::new(1_764_624_000_000); // 1764624000 secs
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"ts_window_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-ts"),
            secret.clone(),
        ))
        .expect("register");

    let now_secs = 1_764_624_000_i64;
    let body = b"{}";

    // Stale (301s old > 300s replay window)
    let stale_ts = (now_secs - 301).to_string();
    let stale_req = make_signed_webhook_request("wh-ts", &secret, &stale_ts, body, None);
    assert_eq!(
        gateway.verify_delivery(&stale_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedTimestampOutOfWindow
    );

    // Future beyond MAX_FUTURE_SKEW_SECS
    let future_ts = (now_secs + MAX_FUTURE_SKEW_SECS + 1).to_string();
    let future_req = make_signed_webhook_request("wh-ts", &secret, &future_ts, body, None);
    assert_eq!(
        gateway.verify_delivery(&future_req).unwrap().verdict,
        WebhookIngressVerdict::RejectedTimestampOutOfWindow
    );

    // Missing, non-numeric, negative, and whitespace-padded timestamps
    for bad_ts in [
        None,
        Some(""),
        Some("abc"),
        Some("-10"),
        Some(" 1764624000 "),
    ] {
        let mut headers = BTreeMap::new();
        if let Some(val) = bad_ts {
            headers.insert("X-Webhook-Timestamp".to_owned(), val.to_owned());
        }
        headers.insert("X-Hub-Signature-256".to_owned(), "sha256=00".to_owned());
        let decision = gateway
            .verify_delivery(&InboundWebhookRequest {
                webhook_id: "wh-ts".to_owned(),
                headers,
                body: body.to_vec(),
                delivery_id: None,
            })
            .unwrap();
        assert_eq!(
            decision.verdict,
            WebhookIngressVerdict::RejectedTimestampOutOfWindow
        );
    }

    // None of the timestamp rejections should have invoked HMAC
    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_replay_deduplication_by_delivery_id_and_fallback_digest() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"replay_dedup_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-replay"),
            secret.clone(),
        ))
        .expect("register");

    let ts1 = "1764624000";
    let body = br#"{"action":"opened"}"#;
    let req_with_id =
        make_signed_webhook_request("wh-replay", &secret, ts1, body, Some("dlv-unique-1"));

    assert_eq!(
        gateway.verify_delivery(&req_with_id).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(
        gateway.verify_delivery(&req_with_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // Stripping or changing the unsigned delivery_id on the exact same signed delivery MUST still
    // be rejected as a replay, and must NOT poison the forged delivery_id for a real new delivery.
    let req_stripped_id = make_signed_webhook_request("wh-replay", &secret, ts1, body, None);
    assert_eq!(
        gateway.verify_delivery(&req_stripped_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
    let req_forged_id =
        make_signed_webhook_request("wh-replay", &secret, ts1, body, Some("dlv-future-real"));
    assert_eq!(
        gateway.verify_delivery(&req_forged_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // The legitimate new delivery with "dlv-future-real" and a distinct payload is NOT poisoned.
    let req_distinct_with_id = make_signed_webhook_request(
        "wh-replay",
        &secret,
        ts1,
        br#"{"action":"closed"}"#,
        Some("dlv-future-real"),
    );
    assert_eq!(
        gateway
            .verify_delivery(&req_distinct_with_id)
            .unwrap()
            .verdict,
        WebhookIngressVerdict::Accepted
    );

    // Without delivery_id, a distinct payload is accepted once and then deduplicated by signed digest.
    let req_no_id =
        make_signed_webhook_request("wh-replay", &secret, ts1, br#"{"action":"edited"}"#, None);
    assert_eq!(
        gateway.verify_delivery(&req_no_id).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(
        gateway.verify_delivery(&req_no_id).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // A future-skewed delivery (+55s) must remain blocked in the replay cache for as long as its
    // timestamp still falls inside the 300s replay window (e.g. at +330s).
    let ts_future = (clock.now_ms() / 1000 + 55).to_string();
    let req_future = make_signed_webhook_request(
        "wh-replay",
        &secret,
        &ts_future,
        body,
        Some("dlv-future-skew"),
    );
    assert_eq!(
        gateway.verify_delivery(&req_future).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    clock.advance_ms(330_000);
    assert_eq!(
        gateway.verify_delivery(&req_future).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // Advance past full retention (replay_window_secs + MAX_FUTURE_SKEW_SECS + 1) and send a
    // freshly signed delivery with the original id.
    clock.advance_ms(32_000);
    let ts2 = (clock.now_ms() / 1000).to_string();
    let req_after_window =
        make_signed_webhook_request("wh-replay", &secret, &ts2, body, Some("dlv-unique-1"));
    assert_eq!(
        gateway.verify_delivery(&req_after_window).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_payload_too_large_rejected_pre_hmac() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"size_limit_secret").expect("secret");
    let mut cfg = default_webhook_config("wh-size");
    cfg.max_payload_bytes = 16;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register");

    let big_body = [b'a'; 17];
    let req =
        make_signed_webhook_request("wh-size", &secret, "1764624000", &big_body, Some("dlv-big"));
    let decision = gateway.verify_delivery(&req).unwrap();
    assert_eq!(
        decision.verdict,
        WebhookIngressVerdict::RejectedPayloadTooLarge
    );
    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_rate_limit_sliding_window_and_recovery() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"rate_limit_secret").expect("secret");
    let mut cfg = default_webhook_config("wh-rate");
    cfg.rate_limit_per_minute = 2;
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret.clone()))
        .expect("register");

    let ts = "1764624000";
    for idx in 1..=2 {
        let req = make_signed_webhook_request(
            "wh-rate",
            &secret,
            ts,
            format!(r#"{{"n":{idx}}}"#).as_bytes(),
            Some(&format!("dlv-rl-{idx}")),
        );
        assert_eq!(
            gateway.verify_delivery(&req).unwrap().verdict,
            WebhookIngressVerdict::Accepted
        );
    }
    assert_eq!(gateway.hmac_evaluations(), 2);

    // 3rd request within the 60s window is rate-limited before HMAC
    clock.advance_ms(10_000);
    let req3 = make_signed_webhook_request("wh-rate", &secret, ts, br#"{"n":3}"#, Some("dlv-rl-3"));
    let limited = gateway.verify_delivery(&req3).unwrap();
    assert_eq!(limited.verdict, WebhookIngressVerdict::RejectedRateLimited);
    assert_eq!(limited.retry_after_secs, Some(50));
    assert_eq!(gateway.hmac_evaluations(), 2);

    // Advancing past the 60s window restores acceptance
    clock.advance_ms(50_000);
    let ts_next = (clock.now_ms() / 1000).to_string();
    let req4 = make_signed_webhook_request(
        "wh-rate",
        &secret,
        &ts_next,
        br#"{"n":4}"#,
        Some("dlv-rl-4"),
    );
    assert_eq!(
        gateway.verify_delivery(&req4).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
    assert_eq!(gateway.hmac_evaluations(), 3);
}

#[test]
fn webhook_registration_validation_and_unknown_endpoint() {
    let gateway = WebhookIngressGateway::new();
    assert_eq!(
        WebhookSecret::new(b"").unwrap_err(),
        WebhookGatewayError::EmptySecret
    );

    let secret = WebhookSecret::new(b"valid_secret").expect("secret");
    let mut bad_cfg = default_webhook_config("wh-bad");
    bad_cfg.replay_window_secs = 5;
    assert!(matches!(
        gateway.register_endpoint(WebhookEndpoint::new(bad_cfg, secret.clone())),
        Err(WebhookGatewayError::InvalidConfig(_))
    ));

    let mut bad_size = default_webhook_config("wh-bad-size");
    bad_size.max_payload_bytes = 0;
    assert!(matches!(
        gateway.register_endpoint(WebhookEndpoint::new(bad_size, secret.clone())),
        Err(WebhookGatewayError::InvalidConfig(_))
    ));

    let mut bad_rate = default_webhook_config("wh-bad-rate");
    bad_rate.rate_limit_per_minute = 0;
    assert!(matches!(
        gateway.register_endpoint(WebhookEndpoint::new(bad_rate, secret.clone())),
        Err(WebhookGatewayError::InvalidConfig(_))
    ));

    assert_eq!(
        gateway.set_held("wh-unknown", true),
        Err(WebhookGatewayError::UnknownEndpoint)
    );
    assert_eq!(
        gateway.verify_delivery(&InboundWebhookRequest {
            webhook_id: "wh-unknown".to_owned(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            delivery_id: None,
        }),
        Err(WebhookGatewayError::UnknownEndpoint)
    );

    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-temp"),
            secret,
        ))
        .expect("register temp");
    assert!(gateway.get_config("wh-temp").is_some());
    assert!(gateway.remove_endpoint("wh-temp"));
    assert!(!gateway.remove_endpoint("wh-temp"));
}

#[test]
fn webhook_debug_and_decisions_never_leak_secret() {
    let secret_canary = "WHSEC_ULTRA_SECRET_CANARY_9911";
    let secret = WebhookSecret::new(secret_canary.as_bytes()).expect("secret");
    let cfg = default_webhook_config("wh-canary");
    let endpoint = WebhookEndpoint::new(cfg.clone(), secret.clone());

    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    gateway
        .register_endpoint(endpoint.clone())
        .expect("register");

    let mut req = make_signed_webhook_request(
        "wh-canary",
        &secret,
        "1764624000",
        b"BODY_SECRET_CANARY_4242",
        Some("dlv-canary"),
    );
    req.headers.insert(
        "Authorization".to_owned(),
        "Bearer AUTH_HEADER_CANARY_7777".to_owned(),
    );
    let raw_sig = req.headers["X-Hub-Signature-256"].clone();
    let decision = gateway.verify_delivery(&req).expect("verify");

    let req_dbg = format!("{req:?}");
    assert!(!req_dbg.contains("AUTH_HEADER_CANARY_7777"));
    assert!(!req_dbg.contains("BODY_SECRET_CANARY_4242"));
    assert!(!req_dbg.contains(&raw_sig));
    assert!(req_dbg.contains("Authorization"));
    assert!(req_dbg.contains("body_len: 23"));

    for rendered in [
        format!("{secret:?}"),
        format!("{endpoint:?}"),
        format!("{gateway:?}"),
        format!("{cfg:?}"),
        format!("{decision:?}"),
        req_dbg,
        serde_json::to_string(&decision).expect("serialize decision"),
        serde_json::to_string(&cfg).expect("serialize cfg"),
    ] {
        assert!(
            !rendered.contains(secret_canary),
            "secret leaked in {rendered}"
        );
    }
    assert_eq!(format!("{secret:?}"), "WebhookSecret(<redacted>)");
}

#[test]
fn webhook_unsigned_timestamp_mode_blocks_mutated_timestamp_replay() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"raw_body_replay_secret").expect("secret");
    gateway
        .register_endpoint(
            WebhookEndpoint::new(default_webhook_config("wh-raw-ts"), secret.clone())
                .with_timestamp_in_signed_payload(false),
        )
        .expect("register");

    let body = br#"{"event":"deploy"}"#;
    let raw_sig = compute_webhook_signature(
        &secret,
        None,
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha256="),
    );

    let mut headers1 = BTreeMap::new();
    headers1.insert("X-Webhook-Timestamp".to_owned(), "1764624000".to_owned());
    headers1.insert("X-Hub-Signature-256".to_owned(), raw_sig.clone());
    let req1 = InboundWebhookRequest {
        webhook_id: "wh-raw-ts".to_owned(),
        headers: headers1,
        body: body.to_vec(),
        delivery_id: Some("dlv-raw-1".to_owned()),
    };
    assert_eq!(
        gateway.verify_delivery(&req1).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // Mutating the unsigned timestamp header AND delivery_id on the exact same signed body must
    // still be rejected as a replay within the retention window.
    let mut headers2 = BTreeMap::new();
    headers2.insert("X-Webhook-Timestamp".to_owned(), "1764624010".to_owned());
    headers2.insert("X-Hub-Signature-256".to_owned(), raw_sig);
    let req2 = InboundWebhookRequest {
        webhook_id: "wh-raw-ts".to_owned(),
        headers: headers2,
        body: body.to_vec(),
        delivery_id: Some("dlv-raw-2".to_owned()),
    };
    assert_eq!(
        gateway.verify_delivery(&req2).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}

#[test]
fn webhook_delivery_id_bounds_enforced_pre_hmac() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"dlv_bounds_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-dlv"),
            secret.clone(),
        ))
        .expect("register");

    let oversized = "a".repeat(MAX_DELIVERY_ID_LEN + 1);
    let req_long =
        make_signed_webhook_request("wh-dlv", &secret, "1764624000", b"{}", Some(&oversized));
    let d1 = gateway.verify_delivery(&req_long).unwrap();
    assert_eq!(d1.verdict, WebhookIngressVerdict::RejectedPayloadTooLarge);
    assert_eq!(d1.delivery_id, None);

    let req_ctrl = make_signed_webhook_request(
        "wh-dlv",
        &secret,
        "1764624000",
        b"{}",
        Some("bad\nid\tvalue"),
    );
    let d2 = gateway.verify_delivery(&req_ctrl).unwrap();
    assert_eq!(d2.verdict, WebhookIngressVerdict::RejectedPayloadTooLarge);
    assert_eq!(d2.delivery_id, None);

    assert_eq!(gateway.hmac_evaluations(), 0);
}

#[test]
fn webhook_replay_cache_capacity_fails_closed_without_evicting_live_entries() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"replay_cap_secret").expect("secret");
    gateway
        .register_endpoint(WebhookEndpoint::new(
            default_webhook_config("wh-cap"),
            secret.clone(),
        ))
        .expect("register");
    gateway.set_max_replay_entries_for_test("wh-cap", 2);

    let ts = "1764624000";
    // First delivery with delivery_id occupies 2 entries (signed_key + id_key) -> fills cap.
    let req1 = make_signed_webhook_request("wh-cap", &secret, ts, br#"{"n":1}"#, Some("dlv-cap-1"));
    assert_eq!(
        gateway.verify_delivery(&req1).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // A brand-new delivery while the cache is saturated with live entries MUST fail closed
    // instead of evicting req1.
    let req2 = make_signed_webhook_request("wh-cap", &secret, ts, br#"{"n":2}"#, Some("dlv-cap-2"));
    let saturated = gateway.verify_delivery(&req2).unwrap();
    assert_eq!(
        saturated.verdict,
        WebhookIngressVerdict::RejectedRateLimited
    );
    assert!(saturated.retry_after_secs.is_some_and(|s| s >= 1));

    // req1 was NOT evicted and is still rejected as a replay.
    assert_eq!(
        gateway.verify_delivery(&req1).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );

    // Once the retention window expires, new deliveries are accepted again.
    clock.advance_ms(362_000);
    let ts2 = (clock.now_ms() / 1000).to_string();
    let req3 =
        make_signed_webhook_request("wh-cap", &secret, &ts2, br#"{"n":3}"#, Some("dlv-cap-3"));
    assert_eq!(
        gateway.verify_delivery(&req3).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );
}

#[test]
fn webhook_reregistration_preserves_replay_cache() {
    let clock = FakeClock::new(1_764_624_000_000);
    let gateway = WebhookIngressGateway::with_clock(clock.clock_fn());
    let secret = WebhookSecret::new(b"rereg_secret").expect("secret");
    let cfg = default_webhook_config("wh-rereg");
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg.clone(), secret.clone()))
        .expect("register");

    let req = make_signed_webhook_request(
        "wh-rereg",
        &secret,
        "1764624000",
        br#"{"k":"v"}"#,
        Some("dlv-rereg-1"),
    );
    assert_eq!(
        gateway.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::Accepted
    );

    // Re-registering the same webhook_id must NOT wipe its live replay cache.
    gateway
        .register_endpoint(WebhookEndpoint::new(cfg, secret))
        .expect("re-register");
    assert_eq!(
        gateway.verify_delivery(&req).unwrap().verdict,
        WebhookIngressVerdict::RejectedReplay
    );
}
