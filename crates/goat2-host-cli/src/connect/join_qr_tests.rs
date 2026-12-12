//! `goat2 connect join-qr`: the approval the window would show, the code on the person's terminal only, one refresh
//! taken whole, fixed failure messages.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{approval, execute_join_qr};
use crate::cli::CliOutcome;
use crate::connect::pen_control::{
    PEN_MUTATION_TIMEOUT, PenControlError, PenControlTransport, timeout_for_op,
};

/// Generated from `packages/shared/src/qrApproval.ts` and the window's `buildSafeMeshJoinQrUri` (see `generatedBy`).
const GOLDEN: &str = include_str!("../testdata/qr_golden.json");
const NOW_MS: i64 = 1_797_100_000_000;
const CODE: &str = "123456";
const CHALLENGE: &str = "Q2hhbGxlbmdlLWZpeHR1cm";

fn pending(expires_at_ms: i64) -> Value {
    json!({
        "state": "pending_approval",
        "qrChallenge": CHALLENGE,
        "qrPubKeyHash": "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU",
        "targetMeshId": "mesh_7f3a.home-1",
        "accountId": "acct-1",
        "qrRequestId": "cmVxdWVzdC1maXh0dXJl",
        "qrApproverNodeId": "node-A.studio_2",
        "qrExpiresAt": expires_at_ms,
        "qrVerifyCode": "123 456",
    })
}

/// A refresh as Pen answers it: the whole status with a new challenge, request id, expiry and code.
fn refreshed() -> Value {
    let mut v = pending(NOW_MS + 90_000);
    v["qrChallenge"] = json!("RnJlc2hDaGFsbGVuZ2UxMj");
    v["qrRequestId"] = json!("bmV3LXJlcXVlc3QtaWQ");
    v["qrVerifyCode"] = json!("654321");
    v
}

fn with(mut v: Value, key: &str, value: Value) -> Value {
    if value.is_null() {
        v.as_object_mut().unwrap().remove(key);
    } else {
        v[key] = value;
    }
    v
}

#[test]
fn the_uri_is_the_one_the_window_builds_and_the_phone_accepts() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    assert_eq!(golden["nowMs"].as_i64(), Some(NOW_MS));
    let cases = golden["uriCases"].as_array().unwrap();
    assert!(cases.len() >= 10);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let built = approval(&case["meshJoin"], NOW_MS).map(|a| a.uri);
        assert_eq!(built.as_deref(), case["uri"].as_str(), "{name}");
        assert_eq!(
            case["phoneAccepts"].as_bool(),
            Some(built.is_some()),
            "{name}: the phone parser"
        );
    }
}

#[test]
fn anything_off_gives_no_qr() {
    let base = || pending(NOW_MS + 90_000);
    let cases = [
        ("another state", with(base(), "state", json!("joined"))),
        (
            "short challenge",
            with(base(), "qrChallenge", json!("Q2hhbGxlbmdlLWZpeHR1c")),
        ),
        (
            "challenge not base64url",
            with(base(), "qrChallenge", json!("Q2hhbGxlbmdlLWZpeHR1+m")),
        ),
        (
            "short key hash",
            with(
                base(),
                "qrPubKeyHash",
                json!("47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuF"),
            ),
        ),
        (
            "mesh id with a space",
            with(base(), "targetMeshId", json!("mesh 1")),
        ),
        ("no account", with(base(), "accountId", Value::Null)),
        ("no expiry", with(base(), "qrExpiresAt", Value::Null)),
        ("five digits", with(base(), "qrVerifyCode", json!("12345"))),
        ("not digits", with(base(), "qrVerifyCode", json!("12a456"))),
        ("no code", with(base(), "qrVerifyCode", Value::Null)),
    ];
    for (what, mesh_join) in cases {
        assert_eq!(approval(&mesh_join, NOW_MS), None, "{what}");
    }
}

#[test]
fn the_refresh_waits_for_pen_as_a_mutation_does() {
    assert_eq!(
        timeout_for_op("account.join.qr.refresh"),
        PEN_MUTATION_TIMEOUT
    );
}

type Answer = Result<Value, PenControlError>;

/// Pen answering `account.status` and `account.join.qr.refresh`; every op it got.
struct Pen {
    status: Box<dyn Fn() -> Answer + Send + Sync>,
    refresh: Box<dyn Fn() -> Answer + Send + Sync>,
    ops: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl PenControlTransport for Pen {
    async fn call(&self, request: Value) -> Answer {
        let op = request["op"].as_str().unwrap_or("").to_owned();
        self.ops.lock().unwrap().push(op.clone());
        match op.as_str() {
            "account.status" => (self.status)(),
            "account.join.qr.refresh" => (self.refresh)(),
            other => Err(PenControlError::UnsupportedOp(other.to_owned())),
        }
    }
}

struct Run {
    outcome: CliOutcome,
    terminal: String,
    ops: Vec<String>,
}

async fn run(
    status: impl Fn() -> Answer + Send + Sync + 'static,
    refresh: impl Fn() -> Answer + Send + Sync + 'static,
    terminal: bool,
) -> Run {
    let ops = Arc::new(Mutex::new(Vec::new()));
    let pen = Pen {
        status: Box::new(status),
        refresh: Box::new(refresh),
        ops: ops.clone(),
    };
    let mut out: Vec<u8> = Vec::new();
    let outcome = execute_join_qr(
        &pen,
        terminal.then_some(&mut out as &mut (dyn std::io::Write + Send)),
        &|| NOW_MS,
    )
    .await;
    let ops = ops.lock().unwrap().clone();
    Run {
        outcome,
        terminal: String::from_utf8(out).unwrap(),
        ops,
    }
}

fn status_of(mesh_join: Value) -> impl Fn() -> Answer + Send + Sync + 'static {
    move || Ok(json!({ "meshJoin": mesh_join.clone() }))
}

fn no_refresh() -> Answer {
    panic!("no refresh expected")
}

fn applied(outcome: &CliOutcome) -> &Value {
    match outcome {
        CliOutcome::Applied(v) => v,
        other => panic!("not applied: {other:?}"),
    }
}

fn holds_no_secret(outcome: &CliOutcome) {
    let text = match outcome {
        CliOutcome::Applied(v) => v.to_string(),
        CliOutcome::Error { code, message } => format!("{code} {message}"),
        other => format!("{other:?}"),
    };
    for secret in [
        CODE,
        "123 456",
        "654321",
        CHALLENGE,
        "RnJlc2hDaGFsbGVuZ2UxMj",
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[tokio::test]
async fn a_live_qr_and_its_code_go_to_the_terminal_and_never_into_the_outcome() {
    let r = run(status_of(pending(NOW_MS + 90_000)), no_refresh, true).await;
    assert_eq!(
        applied(&r.outcome),
        &json!({"state": "pending_approval", "expiresAt": NOW_MS + 90_000, "shownOnTerminal": true})
    );
    assert_eq!(r.ops, ["account.status"], "a live QR is not replaced");
    assert!(
        r.terminal.contains("Code: 123 456   (expires in 1:30)"),
        "{}",
        r.terminal
    );
    assert!(
        r.terminal
            .contains("Anyone who can see or record this terminal")
    );
    assert!(r.terminal.contains('\u{2580}') && r.terminal.contains("\x1b[38;5;16;48;5;231m"));
    holds_no_secret(&r.outcome);
}

#[tokio::test]
async fn without_a_terminal_nothing_is_refreshed_or_shown() {
    for expires_at in [NOW_MS + 90_000, NOW_MS - 1_000] {
        let r = run(
            move || Ok(json!({"account": {"meshJoin": pending(expires_at)}})),
            no_refresh,
            false,
        )
        .await;
        assert_eq!(
            applied(&r.outcome),
            &json!({"state": "pending_approval", "shownOnTerminal": false})
        );
        assert_eq!(r.ops, ["account.status"]);
        assert!(r.terminal.is_empty());
    }
}

#[tokio::test]
async fn an_expired_or_nearly_expired_qr_is_replaced_once_and_the_live_edge_is_kept() {
    for expires_at in [NOW_MS - 1_000, NOW_MS + 25_000] {
        let r = run(status_of(pending(expires_at)), || Ok(refreshed()), true).await;
        assert_eq!(
            r.ops,
            ["account.status", "account.join.qr.refresh"],
            "{expires_at}"
        );
        assert_eq!(applied(&r.outcome)["shownOnTerminal"], true);
        assert!(r.terminal.contains("Code: 654 321"), "{}", r.terminal);
        assert!(!r.terminal.contains("123 456"));
        holds_no_secret(&r.outcome);
    }
    let edge = run(status_of(pending(NOW_MS + 25_001)), no_refresh, true).await;
    assert_eq!(edge.ops, ["account.status"]);
    assert!(edge.terminal.contains("Code: 123 456"));
}

#[tokio::test]
async fn a_refresh_is_taken_whole_or_not_at_all() {
    // The status QR is live but has no code, so it is refreshed; Pen's answer carries only a new code. Filled in from the
    // status, the terminal would pair the old challenge with the new code (one wrong entry burns the challenge).
    let codeless = with(pending(NOW_MS + 90_000), "qrVerifyCode", Value::Null);
    let only_code = || Ok(json!({"state": "pending_approval", "qrVerifyCode": "654321"}));
    let mixed = run(status_of(codeless), only_code, true).await;
    assert!(
        matches!(&mixed.outcome, CliOutcome::Error { code, .. } if code == "join_qr_unavailable"),
        "an old challenge with a new code: {:?}",
        mixed.outcome
    );
    assert!(mixed.terminal.is_empty(), "{}", mixed.terminal);
    // Only the rotated challenge and code came back: the old request id and expiry must not complete them.
    let partial = || {
        Ok(
            json!({"state": "pending_approval", "qrChallenge": "RnJlc2hDaGFsbGVuZ2UxMj", "qrVerifyCode": "654321"}),
        )
    };
    let r = run(status_of(pending(NOW_MS - 1_000)), partial, true).await;
    assert!(
        matches!(&r.outcome, CliOutcome::Error { code, .. } if code == "join_qr_unavailable"),
        "{:?}",
        r.outcome
    );
    assert!(r.terminal.is_empty());
    holds_no_secret(&r.outcome);
    // A refresh nested as `meshJoin` is read the same way.
    let nested = run(
        status_of(pending(NOW_MS - 1_000)),
        || Ok(json!({"meshJoin": refreshed()})),
        true,
    )
    .await;
    assert!(nested.terminal.contains("Code: 654 321"));
}

#[tokio::test]
async fn a_machine_that_does_not_wait_is_told_so_without_a_refresh() {
    let joined = run(status_of(json!({"state": "joined"})), no_refresh, true).await;
    assert_eq!(
        applied(&joined.outcome),
        &json!({"state": "joined", "shownOnTerminal": false})
    );
    assert_eq!(joined.ops, ["account.status"]);
    assert!(joined.terminal.is_empty());
    let none = run(
        || Ok(json!({"account": {"status": "signed_in"}})),
        no_refresh,
        true,
    )
    .await;
    assert_eq!(
        applied(&none.outcome),
        &json!({"state": "none", "shownOnTerminal": false})
    );
    let odd = run(
        status_of(json!({"state": "Pending Approval\u{1b}"})),
        no_refresh,
        true,
    )
    .await;
    assert_eq!(
        applied(&odd.outcome),
        &json!({"state": "unknown", "shownOnTerminal": false})
    );
}

#[tokio::test]
async fn failures_are_fixed_messages_that_never_echo_pen() {
    let leaky = format!("code {CODE} for challenge {CHALLENGE}");
    let status_failures = [
        (
            PenControlError::NotRunning(leaky.clone()),
            "pen_not_running",
        ),
        (
            PenControlError::Transport(leaky.clone()),
            "pen_transport_error",
        ),
        (
            PenControlError::UnsupportedOp(leaky.clone()),
            "unsupported_daemon_op",
        ),
        (PenControlError::Refused(leaky.clone()), "pen_refused"),
    ];
    for (err, want) in status_failures {
        let err = std::sync::Mutex::new(Some(err));
        let r = run(
            move || Err(err.lock().unwrap().take().unwrap()),
            no_refresh,
            true,
        )
        .await;
        assert!(
            matches!(&r.outcome, CliOutcome::Error { code, .. } if code == want),
            "{want}: {:?}",
            r.outcome
        );
        holds_no_secret(&r.outcome);
    }
    let refresh_failures = [
        (
            PenControlError::Refused(format!("qr_rate_limited: {leaky}")),
            "join_qr_rate_limited",
        ),
        (
            PenControlError::Refused(format!(
                "account join state changed while refreshing QR {leaky}"
            )),
            "join_qr_refresh_refused",
        ),
        (
            PenControlError::NotRunning(leaky.clone()),
            "pen_not_running",
        ),
    ];
    for (err, want) in refresh_failures {
        let err = std::sync::Mutex::new(Some(err));
        let r = run(
            status_of(pending(NOW_MS - 1_000)),
            move || Err(err.lock().unwrap().take().unwrap()),
            true,
        )
        .await;
        assert!(
            matches!(&r.outcome, CliOutcome::Error { code, .. } if code == want),
            "{want}: {:?}",
            r.outcome
        );
        assert!(r.terminal.is_empty());
        holds_no_secret(&r.outcome);
    }
}
