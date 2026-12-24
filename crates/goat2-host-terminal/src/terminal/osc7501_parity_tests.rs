//! `:`-delimited OSC 7501 frames: the raw parser and herdr-core's own `status` events must agree.
//!
//! The expected statuses were captured from a private hc 0.1.23 core that ran a program printing each frame.

use serde_json::{Value, json};

use super::osc7501::*;

/// base64 of "Sign in to continue".
const SIGN_IN: &str = "U2lnbiBpbiB0byBjb250aW51ZQ==";

fn framed(payload: &str) -> Vec<u8> {
    format!("\x1b]7501;{payload}\x07").into_bytes()
}

fn only_update(payload: &str) -> ProgramStateRecord {
    let events = Osc7501Parser::new().feed(&framed(payload));
    match events.as_slice() {
        [Osc7501Event::Update(record)] => record.clone(),
        other => panic!("{payload}: expected one update, got {other:?}"),
    }
}

/// What both paths must agree on.
type Shown = Option<(
    ProgramStateKind,
    Option<BlockedKind>,
    Option<String>,
    Option<String>,
)>;

fn shown(store: &ProgramStateStore) -> Shown {
    store
        .effective_status()
        .map(|s| (s.state, s.blocked_kind, s.title, s.message))
}

/// Frame payload, and the `status` hc reported for it (null: hc ignored the frame).
fn captured() -> Vec<(String, Value)> {
    let long = |n: usize, c: char| c.to_string().repeat(n);
    vec![
        (
            format!("state=blocked:kind=auth:app=example-cli:msg={SIGN_IN}"),
            json!({"app": "example-cli", "kind": "auth", "msg": "Sign in to continue", "state": "blocked"}),
        ),
        (
            "state=idle:app=example-cli".into(),
            json!({"app": "example-cli", "state": "idle"}),
        ),
        (
            "kind=auth:state=blocked:msg=aGk=".into(),
            json!({"kind": "auth", "msg": "hi", "state": "blocked"}),
        ),
        // Padding is optional.
        (
            format!("state=working:msg={}", SIGN_IN.trim_end_matches('=')),
            json!({"msg": "Sign in to continue", "state": "working"}),
        ),
        (
            "state=working:title=VCB0aXRsZQ==".into(),
            json!({"state": "working", "title": "T title"}),
        ),
        // The last of a repeated field counts, and a field without `=` is skipped.
        (
            "state=working:msg=b25l:msg=dHdv".into(),
            json!({"msg": "two", "state": "working"}),
        ),
        (
            "state=working:junk:msg=aGk=".into(),
            json!({"msg": "hi", "state": "working"}),
        ),
        (
            "state=working: msg=aGk=".into(),
            json!({"msg": "hi", "state": "working"}),
        ),
        // A field with a character no value may have is dropped; the record stays.
        (
            "state=blocked:kind=question:msg=notbase64!!".into(),
            json!({"kind": "question", "state": "blocked"}),
        ),
        ("state=working:app=a;b".into(), json!({"state": "working"})),
        // An unknown kind never costs the blocked state.
        (
            "state=blocked:kind=weird:msg=aGk=".into(),
            json!({"msg": "hi", "state": "blocked"}),
        ),
        ("state=blocked:kind=".into(), json!({"state": "blocked"})),
        ("state=idle:kind=auth".into(), json!({"state": "idle"})),
        (
            "state=working:progress=150".into(),
            json!({"state": "working"}),
        ),
        ("state=working:msg=".into(), json!({"state": "working"})),
        (
            format!("state=working:msg={}", b64(&long(2048, 'x'))),
            json!({"msg": long(2048, 'x'), "state": "working"}),
        ),
        // Text that does not decode to at most 2048 bytes (192 for a title) of UTF-8 without
        // control characters rejects the whole record.
        (
            format!("state=working:msg={}", b64(&long(2049, 'x'))),
            Value::Null,
        ),
        (
            format!("state=working:title={}", b64(&long(300, 't'))),
            Value::Null,
        ),
        ("state=working:msg=hello".into(), Value::Null),
        ("state=working:msg=a_bc".into(), Value::Null),
        ("state=working:msg=//5hYg==".into(), Value::Null),
        ("state=working:msg=TDEKTDIg7ZWc6riA".into(), Value::Null),
        ("state=working:msg=YRtbMzFtcmVk".into(), Value::Null),
        ("state=working:title=YQpi:msg=b2s=".into(), Value::Null),
        ("state=dancing:msg=aGk=".into(), Value::Null),
    ]
}

fn b64(text: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(text)
}

#[test]
fn colon_frames_give_the_same_state_kind_and_message_as_hc_status_events() {
    for (payload, status) in captured() {
        let mut raw = ProgramStateStore::new();
        raw.feed_bytes(&framed(&payload));
        let mut core = ProgramStateStore::new();
        core.apply_hc_status_event(&json!({
            "records": {}, "reported": true, "status": status, "status_ms": 1
        }));
        assert_eq!(shown(&raw), shown(&core), "{payload}");
        // Both paths feed one store in the service: the second report of one frame changes nothing.
        assert!(
            !raw.apply_hc_status_event(&json!({"records": {}, "status": status})),
            "{payload}"
        );
    }
}

#[test]
fn colon_frames_split_at_every_byte_parse_the_same() {
    let payload = format!("state=blocked:kind=auth:app=example-cli:msg={SIGN_IN}");
    let frame = framed(&payload);
    for at in 1..frame.len() {
        let mut parser = Osc7501Parser::new();
        let mut events = parser.feed(&frame[..at]);
        events.extend(parser.feed(&frame[at..]));
        assert_eq!(
            events,
            vec![Osc7501Event::Update(only_update(&payload))],
            "split at {at}"
        );
    }
    let mut parser = Osc7501Parser::new();
    let one_by_one: Vec<_> = frame.iter().flat_map(|b| parser.feed(&[*b])).collect();
    assert_eq!(
        one_by_one,
        vec![Osc7501Event::Update(only_update(&payload))]
    );
    let record = only_update(&payload);
    assert_eq!(record.blocked_kind, Some(BlockedKind::Auth));
    assert_eq!(record.message.as_deref(), Some("Sign in to continue"));
}

#[test]
fn semicolon_frames_keep_colons_urls_and_plain_text() {
    let record = only_update("state=working;id=task:7/a;msg=see https://x.example/a:b?c=d");
    assert_eq!(record.id.as_deref(), Some("task:7/a"));
    assert_eq!(
        record.message.as_deref(),
        Some("see https://x.example/a:b?c=d")
    );
    // The first field may hold the colon, and text may look like a field of the other grammar.
    let record = only_update("id=a:b;state=done");
    assert_eq!(
        (record.id.as_deref(), record.state),
        (Some("a:b"), ProgramStateKind::Done)
    );
    let record = only_update("msg=was:state=idle;state=blocked;kind=question");
    assert_eq!(record.state, ProgramStateKind::Blocked);
    assert_eq!(record.message.as_deref(), Some("was:state=idle"));
    // Only `:` frames carry base64.
    let record = only_update(&format!("state=working;msg={SIGN_IN}"));
    assert_eq!(record.message.as_deref(), Some(SIGN_IN));
}

#[test]
fn colon_frames_name_child_records_and_clear() {
    let record = only_update("state=working:id=sub-1:msg=aGk=");
    assert_eq!(record.id.as_deref(), Some("sub-1"));
    assert_eq!(only_update("clear:id=sub-1").state, ProgramStateKind::Clear);
    assert_eq!(only_update("clear").state, ProgramStateKind::Clear);
    assert_eq!(
        Osc7501Parser::new().feed(&framed(&format!("state=working:id={}", "a".repeat(200)))),
        vec![Osc7501Event::Rejected(OscParseRejectReason::InvalidId)]
    );
}

#[test]
fn the_field_that_holds_the_state_shows_the_delimiter() {
    // hc drops a field with a character it does not allow and keeps the record.
    for frame in [
        "app=example-cli:state=idle:note=a;b",
        "note=a;b:state=idle:app=example-cli",
    ] {
        assert_eq!(only_update(frame).state, ProgramStateKind::Idle, "{frame}");
    }
    let record = only_update("id=task:7;state=working;msg=see: state=idle");
    assert_eq!(record.state, ProgramStateKind::Working);
    assert_eq!(record.message.as_deref(), Some("see: state=idle"));
}
