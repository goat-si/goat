//! `goat2 connect join-qr`: the approval the window would show, the code on the person's terminal only, one refresh
//! taken whole, fixed failure messages.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{approval, execute_join_qr, person_at_terminal, terminal_text};
use crate::cli::CliOutcome;
use crate::connect::pen_control::{
    PEN_MUTATION_TIMEOUT, PenControlError, PenControlTransport, timeout_for_op,
};

/// Generated from `packages/shared/src/qrApproval.ts` and the window's `buildSafeMeshJoinQrUri` (see `generatedBy`).
const GOLDEN: &str = include_str!("../testdata/qr_golden.json");
const NOW_MS: i64 = 1_797_100_000_000;
const CODE: &str = "123456";
const CHALLENGE: &str = "Q2hhbGxlbmdlLWZpeHR1cm";
/// What the terminal shows while a new QR is asked for, and all it shows when none came.
const ASKING: &str = "Asking for a new approval QR...\n";

/// `meshJoin` as Pen answers it (`AccountMeshJoinStatus`): the account id is not part of it (`account.status` puts it
/// beside `meshJoin`; a refresh answers this object alone).
fn pending(expires_at_ms: i64) -> Value {
    json!({
        "state": "pending_approval",
        "qrChallenge": CHALLENGE,
        "qrPubKeyHash": "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU",
        "targetMeshId": "mesh_7f3a.home-1",
        "qrRequestId": "cmVxdWVzdC1maXh0dXJl",
        "requestId": "8D65 E213",
        "queuedBy": "Mac Studio",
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

#[test]
fn the_code_is_for_a_person_at_a_terminal_and_never_for_a_goat_thread() {
    let none = |_: &str| None;
    assert!(person_at_terminal(false, true, true, none));
    assert!(!person_at_terminal(true, true, true, none), "--json");
    assert!(
        !person_at_terminal(false, false, true, none),
        "stdin is a pipe"
    );
    assert!(
        !person_at_terminal(false, true, false, none),
        "stderr is a pipe"
    );
    // An agent's pseudo-terminal: its output is stored in the thread.
    for marker in ["GOAT_THREAD_ID", "GOAT_MCP_URL", "T3CODE_THREAD_ID"] {
        let env = move |name: &str| (name == marker).then(|| std::ffi::OsString::from("t-1"));
        assert!(!person_at_terminal(false, true, true, env), "{marker}");
    }
}

#[test]
fn the_countdown_rounds_up_as_the_window_does() {
    let a = approval(&pending(NOW_MS + 89_500), NOW_MS).unwrap();
    assert!(
        terminal_text(&a, NOW_MS)
            .unwrap()
            .contains("(expires in 1:30)")
    );
    let a = approval(&pending(NOW_MS + 60_001), NOW_MS).unwrap();
    assert!(
        terminal_text(&a, NOW_MS)
            .unwrap()
            .contains("(expires in 1:01)")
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
    move || Ok(json!({ "signedIn": true, "accountId": "acct-1", "meshJoin": mesh_join.clone() }))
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
    // Pen's own shape: the account id beside `meshJoin`, not in it.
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
    // The status has no challenge, so a new QR is asked for; Pen's answer carries only a new challenge and code. Filled
    // in from the status, the terminal would show them with the old request id and expiry, a QR Pen never issued.
    let no_challenge = with(pending(NOW_MS + 90_000), "qrChallenge", Value::Null);
    let challenge_and_code = || {
        Ok(
            json!({"state": "pending_approval", "qrChallenge": "RnJlc2hDaGFsbGVuZ2UxMj", "qrVerifyCode": "654321"}),
        )
    };
    let mixed = run(status_of(no_challenge), challenge_and_code, true).await;
    assert!(
        matches!(&mixed.outcome, CliOutcome::Error { code, .. } if code == "join_qr_unavailable"),
        "a new challenge with the old request id and expiry: {:?}",
        mixed.outcome
    );
    assert_eq!(mixed.terminal, ASKING);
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
    assert_eq!(r.terminal, ASKING);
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
async fn a_fault_a_new_qr_cannot_fix_is_reported_without_rotating_the_live_one() {
    // A refresh would rotate the challenge on the owner's side for nothing: only a missing or (nearly) expired QR is
    // replaced.
    for (what, mesh_join) in [
        (
            "mesh id with a space",
            with(pending(NOW_MS + 90_000), "targetMeshId", json!("mesh 1")),
        ),
        (
            "five digits",
            with(pending(NOW_MS + 90_000), "qrVerifyCode", json!("12345")),
        ),
    ] {
        let r = run(status_of(mesh_join), no_refresh, true).await;
        assert!(
            matches!(&r.outcome, CliOutcome::Error { code, .. } if code == "join_qr_unavailable"),
            "{what}: {:?}",
            r.outcome
        );
        assert_eq!(r.ops, ["account.status"], "{what}");
        assert!(r.terminal.is_empty());
    }
    // A missing challenge is replaced.
    let r = run(
        status_of(with(pending(NOW_MS + 90_000), "qrChallenge", Value::Null)),
        || Ok(refreshed()),
        true,
    )
    .await;
    assert_eq!(r.ops, ["account.status", "account.join.qr.refresh"]);
    assert!(r.terminal.contains("Code: 654 321"));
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
        assert_eq!(r.terminal, ASKING, "{want}: no code or QR on the terminal");
        holds_no_secret(&r.outcome);
    }
}
