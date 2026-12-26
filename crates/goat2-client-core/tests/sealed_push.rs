//! The shared goat.push.seal.v1 vectors, opened by the Rust reference.

use goat2_client_core::notifications::replay_ledger::{
    PushAdmission, PushLedger, ReplayVerdict, ReplayWindow, STALE_SKEW_MS,
};
use goat2_client_core::notifications::sealed_push::{OpenError, PushSealKey};
use goat2_contracts::sealed_push::{SealedPushEnvelope, SealedPushOp, SealedPushPayload};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json"
    ))
    .unwrap()
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap().to_owned()
}

fn root_b64(v: &Value) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let hex = text(v, "ikmHex");
    let raw: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    URL_SAFE_NO_PAD.encode(raw)
}

fn key(v: &Value) -> PushSealKey {
    PushSealKey::new(
        &text(v, "accountId"),
        &text(v, "deviceId"),
        "env_1",
        v["keyEpoch"].as_u64().unwrap() as u32,
        &root_b64(v),
    )
    .unwrap()
}

fn envelope(v: &Value) -> SealedPushEnvelope {
    SealedPushEnvelope {
        device_id: text(v, "deviceId"),
        v: 1,
        kid: text(v, "kid"),
        ep: v["keyEpoch"].as_u64().unwrap() as u32,
        seq: v["seq"].as_u64().unwrap(),
        op: SealedPushOp::parse(&text(v, "op")).unwrap(),
        collapse_token: text(v, "collapseToken"),
        ct: text(v, "ct"),
    }
}

#[test]
fn sealed_push_vectors_open() {
    let f = fixture();
    for v in f["vectors"].as_array().unwrap() {
        let payload = key(v).open(&envelope(v)).unwrap();
        assert_eq!(
            serde_json::to_string(&payload).unwrap(),
            text(v, "plaintext")
        );
    }
    let [ok, long] = f["boundaries"].as_array().unwrap().as_slice() else {
        panic!("two boundaries");
    };
    assert_eq!(key(ok).open_bytes(&envelope(ok)).unwrap().len(), 2048);
    assert_eq!(
        key(long).open_bytes(&envelope(long)).unwrap_err(),
        OpenError::Envelope
    );
}

#[test]
fn sealed_push_tampering_never_opens() {
    let f = fixture();
    let good = &f["vectors"][0];
    let cases = f["tampered"].as_array().unwrap();
    assert_eq!(cases.len(), 9);
    for case in cases {
        let mut v = good.clone();
        for (k, changed) in case["change"].as_object().unwrap() {
            v[k] = changed.clone();
        }
        let refused = key(&v).open(&envelope(&v)).unwrap_err();
        let want = if case["name"] == "tampered_kid" {
            OpenError::Key
        } else {
            OpenError::Authentication
        };
        assert_eq!(refused, want, "{}", case["name"]);
    }
}

#[test]
fn sealed_push_from_another_computer_is_refused() {
    let v = &fixture()["vectors"][0];
    let other = PushSealKey::new(
        &text(v, "accountId"),
        &text(v, "deviceId"),
        "env_2",
        1,
        &root_b64(v),
    )
    .unwrap();
    assert_eq!(other.open(&envelope(v)).unwrap_err(), OpenError::Payload);
}

#[test]
fn sealed_push_replay_traces() {
    for trace in fixture()["replayTraces"].as_array().unwrap() {
        let mut stored = serde_json::to_string(&ReplayWindow::default()).unwrap();
        for step in trace["steps"].as_array().unwrap() {
            // Read back from storage at every step, as a phone does.
            let mut window: ReplayWindow = serde_json::from_str(&stored).unwrap();
            let verdict = match window.take(step["seq"].as_u64().unwrap()) {
                ReplayVerdict::Accept => "accept",
                ReplayVerdict::Duplicate => "duplicate",
                ReplayVerdict::TooOld => "too_old",
                ReplayVerdict::Invalid => "invalid",
            };
            assert_eq!(verdict, step["verdict"], "{} {step}", trace["name"]);
            assert_eq!(window.highest, step["highestSeq"].as_u64().unwrap());
            assert_eq!(
                format!("{:032x}", window.bitmap),
                text(step, "windowBitmapHex")
            );
            stored = serde_json::to_string(&window).unwrap();
        }
    }
}

#[test]
fn sealed_push_ledger_clears_and_ages() {
    let f = fixture();
    let read = |i: usize| -> SealedPushPayload {
        serde_json::from_str(&text(&f["vectors"][i], "plaintext")).unwrap()
    };
    let (alert, clear) = (read(0), read(1));
    let now = alert.ts_ms;
    let mut ledger = PushLedger::default();
    assert_eq!(ledger.admit(&alert, 1, now), PushAdmission::Show);
    assert_eq!(ledger.admit(&clear, 5, now), PushAdmission::Clear);
    // An ask sealed before its thread was cleared arrives late: gone. A newer one shows.
    assert_eq!(ledger.admit(&alert, 4, now), PushAdmission::AlreadyCleared);
    assert_eq!(ledger.admit(&alert, 6, now), PushAdmission::Show);
    assert_eq!(
        ledger.admit(&alert, 6, now),
        PushAdmission::Refused(ReplayVerdict::Duplicate)
    );
    let late = now + i64::from(alert.ttl_sec) * 1000 + STALE_SKEW_MS;
    assert_eq!(ledger.admit(&alert, 7, late), PushAdmission::Show);
    assert_eq!(ledger.admit(&alert, 8, late + 1), PushAdmission::Stale);
    // Clears are bounded; the oldest goes first.
    for i in 0..300u64 {
        let mut c = clear.clone();
        c.structural_key = format!("env:env_1/thr:t{i}");
        assert_eq!(ledger.admit(&c, 100 + i, now), PushAdmission::Clear);
    }
    assert_eq!(ledger.cleared.len(), 256);
    assert!(ledger.cleared.contains_key("env:env_1/thr:t299"));
    assert!(!ledger.cleared.contains_key("env:env_1/thr:t0"));
}

#[test]
fn p2_9c_sealed_push_rejects_oversized_inputs_before_decode_or_decrypt() {
    use goat2_contracts::sealed_push::{MAX_SEALED_PUSH_CT_CHARS, MAX_SEALED_PUSH_SEQ};

    let f = fixture();
    let good = &f["vectors"][0];
    let seal_key = key(good);
    let good_env = envelope(good);

    // 1. PushSealKey::new rejects wrong-length / oversized root_b64 and oversized identifiers pre-decode.
    assert!(PushSealKey::new("acct", "dev", "env", 1, &"A".repeat(1024 * 1024)).is_none());
    assert!(PushSealKey::new(&"a".repeat(300), "dev", "env", 1, &root_b64(good)).is_none());
    assert!(PushSealKey::new("acct", &"d".repeat(300), "env", 1, &root_b64(good)).is_none());
    assert!(PushSealKey::new("acct", "dev", &"e".repeat(300), 1, &root_b64(good)).is_none());
    assert!(PushSealKey::new("", "dev", "env", 1, &root_b64(good)).is_none());

    // 2. Oversized ct is rejected as OpenError::Envelope before base64 decode / decrypt.
    let mut oversized_ct = good_env.clone();
    oversized_ct.ct = "A".repeat(MAX_SEALED_PUSH_CT_CHARS + 1);
    assert_eq!(
        seal_key.open_bytes(&oversized_ct).unwrap_err(),
        OpenError::Envelope
    );
    let mut huge_ct = good_env.clone();
    huge_ct.ct = "A".repeat(1024 * 1024);
    assert_eq!(seal_key.open(&huge_ct).unwrap_err(), OpenError::Envelope);

    // 3. Undersized ct (too short to contain >0 plaintext + 16-byte tag) rejected pre-decode.
    let mut short_ct = good_env.clone();
    short_ct.ct = "AAAAAAAAAAAAAAAAAAAAAA".into(); // 22 chars = 16 bytes (tag only, 0 plaintext)
    assert_eq!(
        seal_key.open_bytes(&short_ct).unwrap_err(),
        OpenError::Envelope
    );

    // 4. Oversized or non-hex collapse_token rejected as OpenError::Envelope BEFORE HKDF/AAD/AEAD
    //    (previously reached AEAD and returned OpenError::Authentication after allocating huge AAD).
    let mut oversized_collapse = good_env.clone();
    oversized_collapse.collapse_token = std::iter::repeat_n('a', 1024).collect();
    assert_eq!(
        seal_key.open_bytes(&oversized_collapse).unwrap_err(),
        OpenError::Envelope
    );
    let mut bad_hex_collapse = good_env.clone();
    bad_hex_collapse.collapse_token = std::iter::repeat_n('Z', 32).collect();
    assert_eq!(
        seal_key.open_bytes(&bad_hex_collapse).unwrap_err(),
        OpenError::Envelope
    );

    // 5. Out-of-range seq (0 or > MAX_SEALED_PUSH_SEQ) rejected as OpenError::Envelope pre-decrypt.
    let mut zero_seq = good_env.clone();
    zero_seq.seq = 0;
    assert_eq!(
        seal_key.open_bytes(&zero_seq).unwrap_err(),
        OpenError::Envelope
    );
    let mut huge_seq = good_env.clone();
    huge_seq.seq = MAX_SEALED_PUSH_SEQ + 1;
    assert_eq!(
        seal_key.open_bytes(&huge_seq).unwrap_err(),
        OpenError::Envelope
    );

    // 6. Oversized device_id rejected as OpenError::Envelope pre-decode.
    let mut oversized_dev = good_env.clone();
    oversized_dev.device_id = "d".repeat(300);
    assert_eq!(
        seal_key.open_bytes(&oversized_dev).unwrap_err(),
        OpenError::Envelope
    );

    // 7. Oversized kid rejected as OpenError::Key immediately.
    let mut oversized_kid = good_env;
    oversized_kid.kid = "K".repeat(1024);
    assert_eq!(
        seal_key.open_bytes(&oversized_kid).unwrap_err(),
        OpenError::Key
    );
}
