use goat2_contracts::*;
use serde_json::{Value, json};

fn round<T: serde::de::DeserializeOwned + serde::Serialize + schemars::JsonSchema>(v: Value) {
    let schema = codegen::schema_value::<T>();
    jsonschema::validate(&schema, &v).unwrap();
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<T>(v.clone()).unwrap()).unwrap(),
        v
    );
}

fn control(kind: &str, args: Value) -> Value {
    json!({"sessionId":"s","epoch":"e","scopeRevision":1,"clientEventId":"event","kind":kind,"args":args})
}

#[test]
fn controls_are_closed_and_typed() {
    for (kind, args) in [
        ("typed_input", json!({"text":"hello"})),
        (
            "save_summary",
            json!({"targetRef":"thread","summary":"notes"}),
        ),
        ("interrupt", json!({"outputGeneration":"g"})),
        ("select_scope", json!({"targetRef":"ref"})),
        ("propose", json!({"targetRef":"ref","goal":"check"})),
        ("decide", json!({"requestId":"r","approve":false})),
        ("cancel_job", json!({"jobId":"j"})),
        ("playback", json!({"outputGeneration":"g","heardMs":10})),
        ("resync", json!({"afterSeq":3})),
        ("stop", json!({})),
        (
            "provider_event",
            json!({"type":"speech_start","itemId":"i"}),
        ),
    ] {
        round::<LiveV2ClientFrame>(control(kind, args));
    }
    for bad in [
        control("typed_input", json!({})),
        control("stop", json!({"targetRef":"a"})),
        control("unknown", json!({})),
        control("provider_event", json!({"type":"decide","approve":true})),
        control("typed_input", json!({"text":"a".repeat(8193)})),
    ] {
        assert!(serde_json::from_value::<LiveV2ClientFrame>(bad).is_err());
    }
}

#[test]
fn envelopes_and_legacy_are_distinct() {
    let legacy =
        json!({"type":"transcript_delta","sessionId":"s","turnId":1,"role":"user","delta":"a"});
    round::<LiveVoiceServerEvent>(legacy.clone());
    assert!(serde_json::from_value::<LiveV2ServerFrame>(legacy).is_err());
    let mut frame =
        json!({"sessionId":"s","epoch":"e","seq":1,"scopeRevision":0,"v":2,"payload":{}});
    for kind in ["error", "closed"] {
        for code in [
            "mic_denied",
            "mic_busy",
            "host_offline",
            "transport_unavailable",
            "revoked",
            "limit",
            "user_end",
        ] {
            frame["payload"] =
                json!({"kind":kind,"code":code,"recoverable":false,"retryAfterMs":250});
            round::<LiveV2ServerFrame>(frame.clone());
        }
    }
    frame["payload"] = json!({"kind":"caption","segmentId":"a","utteranceId":"u","turnId":"t","role":"assistant","rev":2,"op":"interrupt","heardChars":9});
    round::<LiveV2ServerFrame>(frame.clone());
    for (k, v) in [
        ("v", json!(1)),
        ("epoch", json!("")),
        ("seq", json!(9007199254740992_u64)),
        ("payload", json!({"kind":"caption"})),
    ] {
        let mut bad = frame.clone();
        bad[k] = v;
        assert!(serde_json::from_value::<LiveV2ServerFrame>(bad).is_err());
    }
}

#[test]
fn negotiation() {
    let features = json!({"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]});
    let mut caps = features.clone();
    caps["transports"] = json!(["codex_webrtc", "openai_webrtc", "gemini_pcm", "local_stt"]);
    caps["providers"] = json!(["codex", "openai", "gemini", "local"]);
    round::<LiveV2Capabilities>(caps);
    let mut start = json!({"targetRef":"r","media":{"kind":"codex_webrtc","offer":"sdp"}});
    round::<LiveV2Start>(start.clone());
    start["media"]["sampleRateHz"] = json!(16000);
    assert!(serde_json::from_value::<LiveV2Start>(start).is_err());
    let mut started = json!({"sessionId":"s","scopeRevision":0,"epoch":"e","acceptedFeatures":features,"expiresAt":1800000000000_u64,"media":{"kind":"local_stt","format":"pcm16","sampleRateHz":16000}});
    round::<LiveV2Started>(started.clone());
    started["expiresAt"] = json!(9007199254740992_u64);
    assert!(serde_json::from_value::<LiveV2Started>(started).is_err());
}

#[test]
fn bounded_decoders_and_snapshot_round_trip() {
    assert_eq!(
        LiveV2ClientFrame::decode(&vec![b' '; LIVE_V2_CLIENT_MAX_BYTES + 1]),
        Err(LiveV2Code::Limit)
    );
    assert_eq!(
        LiveV2ServerFrame::decode(&vec![b' '; LIVE_V2_SERVER_MAX_BYTES + 1]),
        Err(LiveV2Code::Limit)
    );
    assert_eq!(
        LiveV2ClientFrame::decode(b"{}"),
        Err(LiveV2Code::InvalidFrame)
    );
    let work = json!({"jobId":"j","revision":1,"state":"needs_confirmation","targetRef":"r","title":"edit","actions":["approve","decline"],"links":[],"requestId":"q"});
    let mut frame = json!({"sessionId":"s","epoch":"e","seq":2,"scopeRevision":0,"v":2,"payload":{
 "kind":"snapshot","throughSeq":2,"activeSegments":[{"firstSeq":1,"caption":{"turnId":"t","role":"user","segmentId":"seg","utteranceId":"u","rev":1,"op":"replace","text":"hi"}}],
 "recentFinals":[],"generations":[],"jobs":[work],"notices":[]}});
    round::<LiveV2ServerFrame>(frame.clone());
    let mut parsed = LiveV2ServerFrame::decode(&serde_json::to_vec(&frame).unwrap()).unwrap();
    parsed.v = 1;
    assert!(serde_json::to_vec(&parsed).is_err());
    frame["payload"] = json!({"kind":"phase","input":"speech","output":"playing","turnId":"t"});
    round::<LiveV2ServerFrame>(frame);
}

#[test]
fn missing_replacement_and_incomplete_snapshot_are_invalid() {
    let mut frame = json!({"sessionId":"s","epoch":"e","seq":1,"scopeRevision":0,"v":2,
    "payload":{"kind":"caption","segmentId":"a","utteranceId":"u","turnId":"t","role":"assistant","rev":2,"op":"replace"}});
    let schema = codegen::schema_value::<LiveV2ServerFrame>();
    assert!(jsonschema::validate(&schema, &frame).is_err());
    assert!(serde_json::from_value::<LiveV2ServerFrame>(frame.clone()).is_err());
    let mut c = frame["payload"].take();
    c.as_object_mut().unwrap().remove("kind");
    c["op"] = json!("interrupt");
    frame["payload"] = json!({"kind":"snapshot","throughSeq":1,"activeSegments":[],"recentFinals":[{"firstSeq":1,"caption":c}],"generations":[],"jobs":[],"notices":[]});
    assert!(jsonschema::validate(&schema, &frame).is_err());
    assert!(serde_json::from_value::<LiveV2ServerFrame>(frame.clone()).is_err());
    frame["payload"]["recentFinals"][0]["caption"]["text"] = json!("heard");
    round::<LiveV2ServerFrame>(frame);
}

#[test]
fn interrupt_is_assistant_only_for_streams_and_snapshots() {
    let mut c = json!({"kind":"caption","turnId":"t","role":"user","segmentId":"s","utteranceId":"u","rev":1,"op":"interrupt","text":"hi"});
    let stream = c.clone();
    c.as_object_mut().unwrap().remove("kind");
    let snapshot = json!({"kind":"snapshot","throughSeq":1,"activeSegments":[],"recentFinals":[{"firstSeq":1,"caption":c}],"generations":[],"jobs":[],"notices":[]});
    let schema = codegen::schema_value::<LiveV2ServerFrame>();
    for payload in [snapshot, stream] {
        let frame =
            json!({"v":2,"sessionId":"s","epoch":"e","seq":1,"scopeRevision":0,"payload":payload});
        assert!(serde_json::from_value::<LiveV2ServerFrame>(frame.clone()).is_err());
        assert!(jsonschema::validate(&schema, &frame).is_err());
    }
}

#[test]
fn approval_payload_is_optional_closed_and_shared_with_the_clients() {
    let golden: Value = serde_json::from_str(include_str!(
        "../../goat2-client-core/tests/fixtures/live-v2-approval.json"
    ))
    .unwrap();
    for frame in ["withApproval", "snapshotWithApproval", "withoutApproval"] {
        round::<LiveV2ServerFrame>(golden[frame].clone());
    }
    round::<LiveV2ClientFrame>(golden["decide"].clone());
    round::<LiveV2ClientFrame>(control("decide", json!({"requestId":"r","approve":true})));
    for field in ["action", "text", "digest"] {
        let mut bad = golden["withApproval"].clone();
        bad["payload"]["approval"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(serde_json::from_value::<LiveV2ServerFrame>(bad).is_err());
    }
}
