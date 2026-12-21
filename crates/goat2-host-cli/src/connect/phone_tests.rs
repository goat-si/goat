use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::Message as AxumWsMsg;
use axum::extract::{State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, PhoneInvite, PhoneInviteEndReason, PhonePairingOutcome,
    PhoneRow,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use super::{
    PhoneAdmitHttpClient, PhoneTerminal, execute_phone_command, execute_phone_invite_wait,
    run_phone_approve, run_phone_deny, run_phone_invite_wait, run_phone_list, run_phone_pending,
};
use crate::cli::CliOutcome;
use crate::cli::client::HostClient;
use crate::connect::ConnectPhoneCommand;

const TEST_TOKEN: &str = "secret-cli-phone-test-token";
const INVITE_ID: &str = "_AbCdEfGhIjKlMnO";
const PAIRING_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const ADMIT_ID: &str = "AbCdEfGhIjKlMnOp";
const DEVICE_ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";

struct MockTerminal {
    stderr: Vec<String>,
    answers: VecDeque<Option<String>>,
    /// Optional signal fired right after `read_line` is entered (for testing async WS cancellation).
    prompted_tx: Option<oneshot::Sender<()>>,
    /// Optional barrier held inside `read_line` when simulating a slow user.
    hold_rx: Option<oneshot::Receiver<()>>,
}

impl MockTerminal {
    fn with_answers(answers: impl IntoIterator<Item = Option<String>>) -> Self {
        Self {
            stderr: Vec::new(),
            answers: answers.into_iter().collect(),
            prompted_tx: None,
            hold_rx: None,
        }
    }

    fn blocking_until(prompted_tx: oneshot::Sender<()>, hold_rx: oneshot::Receiver<()>) -> Self {
        Self {
            stderr: Vec::new(),
            answers: VecDeque::new(),
            prompted_tx: Some(prompted_tx),
            hold_rx: Some(hold_rx),
        }
    }

    fn combined_stderr(&self) -> String {
        self.stderr.join("")
    }
}

impl PhoneTerminal for MockTerminal {
    fn write_stderr(&mut self, text: &str) {
        self.stderr.push(text.to_owned());
    }

    fn read_line(
        &mut self,
        prompt: &str,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + '_>> {
        self.stderr.push(prompt.to_owned());
        if let Some(tx) = self.prompted_tx.take() {
            let _ = tx.send(());
        }
        if let Some(rx) = self.hold_rx.take() {
            return Box::pin(async move {
                let _ = rx.await;
                None
            });
        }
        let next = self.answers.pop_front().flatten();
        Box::pin(async move { next })
    }
}

type WaitingQrEntry = (String, String, String, String, String, String);
type CreateInviteHook = Box<dyn Fn(&str, &mpsc::UnboundedSender<HostFrame>) + Send>;

#[derive(Clone, Default)]
struct MockHostState {
    phones: Arc<Mutex<Vec<PhoneRow>>>,
    waiting_qr: Arc<Mutex<Vec<WaitingQrEntry>>>,
    admits: Arc<Mutex<Vec<Value>>>,
    approve_http_calls: Arc<Mutex<Vec<Value>>>,
    deny_http_calls: Arc<Mutex<Vec<Value>>>,
    ws_answers: Arc<Mutex<Vec<(String, bool)>>>,
    /// Optional sender notified when `SubscribePhones` arrives, delivering frames into the live WS stream.
    live_push_tx: Arc<Mutex<Option<mpsc::UnboundedSender<HostFrame>>>>,
    /// Optional scripted WS action invoked after `CreatePhoneInvite` arrives.
    on_create_invite: Arc<Mutex<Option<CreateInviteHook>>>,
    /// Override HTTP status/body for `GET /api/account/phone-admits`.
    http_pending_override: Arc<Mutex<Option<(StatusCode, Value)>>>,
    /// Override HTTP response for `POST /api/account/phone-admits/approve`.
    http_approve_override: Arc<Mutex<Option<(StatusCode, Value)>>>,
    /// Override HTTP response for `POST /api/account/phone-admits/deny`.
    http_deny_override: Arc<Mutex<Option<(StatusCode, Value)>>>,
}

async fn start_mock_host(
    data_dir: Option<&std::path::Path>,
    state: MockHostState,
) -> (u16, String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let canonical_dir = data_dir.map(|d| {
        let canon = std::fs::canonicalize(d).unwrap();
        let data_str = canon.display().to_string();
        let record = crate::server::HostJson {
            pid: std::process::id(),
            port,
            instance: "inst-phone-cli".into(),
            version: "0.2.0".into(),
            token: Some(TEST_TOKEN.into()),
            data_dir: data_str.clone(),
            ..Default::default()
        };
        let host_json = canon.join("host.json");
        std::fs::write(&host_json, serde_json::to_vec(&record).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&host_json, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        data_str
    });

    let app = Router::new()
        .route(
            "/health",
            get({
                let canonical_dir = canonical_dir.clone();
                move || {
                    let canonical_dir = canonical_dir.clone().unwrap_or_default();
                    async move {
                        Json(json!({
                            "pid": std::process::id(),
                            "instance": "inst-phone-cli",
                            "dataDir": canonical_dir,
                        }))
                    }
                }
            }),
        )
        .route(
            "/api/account/phone-admits",
            get(|State(st): State<MockHostState>, headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != format!("Bearer {TEST_TOKEN}") {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "unauthorized", "message": "bad token" })),
                    )
                        .into_response();
                }
                if let Some((code, body)) = st.http_pending_override.lock().unwrap().clone() {
                    return (code, Json(body)).into_response();
                }
                let list = st.admits.lock().unwrap().clone();
                (StatusCode::OK, Json(json!({ "requests": list }))).into_response()
            }),
        )
        .route(
            "/api/account/phone-admits/approve",
            post(
                |State(st): State<MockHostState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != format!("Bearer {TEST_TOKEN}") {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({ "error": "unauthorized" })),
                        )
                            .into_response();
                    }
                    st.approve_http_calls.lock().unwrap().push(body.clone());
                    if let Some((code, resp)) = st.http_approve_override.lock().unwrap().clone() {
                        return (code, Json(resp)).into_response();
                    }
                    let id = body["id"].as_str().unwrap_or("").to_owned();
                    let code = body.get("code").and_then(Value::as_str).map(str::to_owned);
                    let mut admits = st.admits.lock().unwrap();
                    let Some(pos) = admits.iter().position(|a| a["id"] == id) else {
                        return (StatusCode::OK, Json(json!({ "id": id, "state": "absent" })))
                            .into_response();
                    };
                    if let Some(given) = code
                        && admits[pos]["code"].as_str() != Some(given.as_str())
                    {
                        return (
                            StatusCode::CONFLICT,
                            Json(json!({
                                "error": "verification_code_mismatch",
                                "message": "verification code does not match"
                            })),
                        )
                            .into_response();
                    }
                    admits.remove(pos);
                    (
                        StatusCode::OK,
                        Json(json!({
                            "id": id,
                            "state": "approved",
                            "deviceId": DEVICE_ID,
                        })),
                    )
                        .into_response()
                },
            ),
        )
        .route(
            "/api/account/phone-admits/deny",
            post(
                |State(st): State<MockHostState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != format!("Bearer {TEST_TOKEN}") {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({ "error": "unauthorized" })),
                        )
                            .into_response();
                    }
                    st.deny_http_calls.lock().unwrap().push(body.clone());
                    if let Some((code, resp)) = st.http_deny_override.lock().unwrap().clone() {
                        return (code, Json(resp)).into_response();
                    }
                    let id = body["id"].as_str().unwrap_or("").to_owned();
                    let mut admits = st.admits.lock().unwrap();
                    let Some(pos) = admits.iter().position(|a| a["id"] == id) else {
                        return (StatusCode::OK, Json(json!({ "id": id, "state": "absent" })))
                            .into_response();
                    };
                    admits.remove(pos);
                    (StatusCode::OK, Json(json!({ "id": id, "state": "denied" })))
                        .into_response()
                },
            ),
        )
        .route(
            "/ws",
            get(
                |State(st): State<MockHostState>, headers: HeaderMap, ws: WebSocketUpgrade| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert_eq!(auth, format!("Bearer {TEST_TOKEN}"));
                    ws.on_upgrade(move |mut socket| async move {
                        let (tx, mut rx) = mpsc::unbounded_channel::<HostFrame>();
                        *st.live_push_tx.lock().unwrap() = Some(tx.clone());
                        let mut phone_sub_id: Option<String> = None;

                        loop {
                            tokio::select! {
                                Some(frame) = rx.recv() => {
                                    let text = serde_json::to_string(&frame).unwrap();
                                    if socket.send(AxumWsMsg::Text(text.into())).await.is_err() {
                                        break;
                                    }
                                }
                                msg = socket.recv() => {
                                    let Some(Ok(AxumWsMsg::Text(text))) = msg else {
                                        break;
                                    };
                                    let frame: ClientFrame = serde_json::from_str(&text).unwrap();
                                    match frame {
                                        ClientFrame::SubscribePhones { sub_id } => {
                                            phone_sub_id = Some(sub_id.clone());
                                            let phones = st.phones.lock().unwrap().clone();
                                            let _ = tx.send(HostFrame::Phones {
                                                sub_id: sub_id.clone(),
                                                phones,
                                            });
                                            let waiting = st.waiting_qr.lock().unwrap().clone();
                                            for (pid, iid, code, name, platform, exp) in waiting {
                                                let _ = tx.send(HostFrame::PhonePairing {
                                                    sub_id: sub_id.clone(),
                                                    pairing_id: pid,
                                                    invite_id: iid,
                                                    code,
                                                    name,
                                                    platform,
                                                    expires_at: exp,
                                                });
                                            }
                                        }
                                        ClientFrame::CreatePhoneInvite { req_id, .. } => {
                                            let reply = HostFrame::CommandResult {
                                                req_id,
                                                ok: true,
                                                value: Some(CommandValue {
                                                    phone_invite: Some(Box::new(PhoneInvite {
                                                        invite_id: INVITE_ID.into(),
                                                        qr: "goat://pair?p=v1_headless_test_qr"
                                                            .into(),
                                                        expires_at: "2030-01-01T00:02:00Z".into(),
                                                    })),
                                                    ..Default::default()
                                                }),
                                                error: None,
                                            };
                                            let _ = tx.send(reply);
                                            if let Some(ref sid) = phone_sub_id
                                                && let Some(cb) = st.on_create_invite.lock().unwrap().as_ref()
                                            {
                                                cb(sid, &tx);
                                            }
                                        }
                                        ClientFrame::AnswerPhonePairing { req_id, pairing_id, accept, .. } => {
                                            st.ws_answers.lock().unwrap().push((pairing_id.clone(), accept));
                                            st.waiting_qr.lock().unwrap().retain(|w| w.0 != pairing_id);
                                            let reply = HostFrame::CommandResult {
                                                req_id,
                                                ok: true,
                                                value: Some(CommandValue::default()),
                                                error: None,
                                            };
                                            let _ = tx.send(reply);
                                        }
                                        ClientFrame::Unsubscribe { .. } => {}
                                        other => panic!("unexpected frame: {other:?}"),
                                    }
                                }
                            }
                        }
                    })
                },
            ),
        )
        .with_state(state);

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base_url = format!("http://127.0.0.1:{port}");
    (port, base_url, handle)
}

fn sample_admit() -> Value {
    json!({
        "id": ADMIT_ID,
        "deviceName": "Jun's iPhone",
        "platform": "ios",
        "email": "owner@trygoat.ai",
        "code": "482913",
        "fingerprint": "8D65 E213 AAAA BBBB",
        "at": 1_760_000_000_000u64,
        "expiresAt": 1_760_000_600_000u64,
    })
}

async fn connect_ws(port: u16) -> HostClient {
    HostClient::connect_ws_url(&format!("ws://127.0.0.1:{port}/ws"), TEST_TOKEN)
        .await
        .unwrap()
}

#[tokio::test]
async fn qr_wait_approves_on_yes_and_exact_six_digit_code() {
    for user_reply in ["y\n", "482 913\n"] {
        let state = MockHostState::default();
        *state.on_create_invite.lock().unwrap() = Some(Box::new(|sub_id, tx| {
            let _ = tx.send(HostFrame::PhonePairing {
                sub_id: sub_id.to_owned(),
                pairing_id: PAIRING_ID.into(),
                invite_id: INVITE_ID.into(),
                code: "482913".into(),
                name: "Jun's iPhone".into(),
                platform: "ios".into(),
                expires_at: "2030-01-01T00:02:00Z".into(),
            });
        }));
        let (port, _, handle) = start_mock_host(None, state.clone()).await;
        let mut ws = connect_ws(port).await;
        let mut term = MockTerminal::with_answers([Some(user_reply.to_owned())]);

        let outcome = run_phone_invite_wait(&mut ws, &mut term, None).await;
        ws.close().await;
        handle.abort();

        let CliOutcome::Applied(val) = outcome else {
            panic!("expected Applied, got {outcome:?}");
        };
        assert_eq!(val["accepted"], true);
        assert_eq!(val["decision"], "approved");
        assert_eq!(val["pairingId"], PAIRING_ID);
        assert_eq!(
            state.ws_answers.lock().unwrap().as_slice(),
            &[(PAIRING_ID.to_owned(), true)]
        );
        let stderr = term.combined_stderr();
        assert!(stderr.contains("goat://pair?p=v1_headless_test_qr"));
        assert!(stderr.contains("482 913"));
    }
}

#[tokio::test]
async fn qr_wait_declines_on_no_empty_or_eof_and_rejects_mismatched_code() {
    for (reply, expect_err) in [
        (Some("n\n".to_owned()), false),
        (Some("\n".to_owned()), false),
        (None, false),
        (Some("000000\n".to_owned()), true),
    ] {
        let state = MockHostState::default();
        *state.on_create_invite.lock().unwrap() = Some(Box::new(|sub_id, tx| {
            let _ = tx.send(HostFrame::PhonePairing {
                sub_id: sub_id.to_owned(),
                pairing_id: PAIRING_ID.into(),
                invite_id: INVITE_ID.into(),
                code: "482913".into(),
                name: "Jun's iPhone".into(),
                platform: "ios".into(),
                expires_at: "2030-01-01T00:02:00Z".into(),
            });
        }));
        let (port, _, handle) = start_mock_host(None, state.clone()).await;
        let mut ws = connect_ws(port).await;
        let mut term = MockTerminal::with_answers([reply]);

        let outcome = run_phone_invite_wait(&mut ws, &mut term, None).await;
        ws.close().await;
        handle.abort();

        assert_eq!(
            state.ws_answers.lock().unwrap().as_slice(),
            &[(PAIRING_ID.to_owned(), false)]
        );
        if expect_err {
            assert!(
                matches!(outcome, CliOutcome::Error { ref code, .. } if code == "verification_code_mismatch"),
                "expected mismatch error, got {outcome:?}"
            );
        } else {
            let CliOutcome::Applied(val) = outcome else {
                panic!("expected Applied decline, got {outcome:?}");
            };
            assert_eq!(val["accepted"], false);
            assert_eq!(val["decision"], "declined");
        }
    }
}

#[tokio::test]
async fn qr_wait_handles_invite_ended_pairing_ended_and_timeout() {
    // 1. Invite ends while waiting for QR scan.
    let state1 = MockHostState::default();
    *state1.on_create_invite.lock().unwrap() = Some(Box::new(|sub_id, tx| {
        let _ = tx.send(HostFrame::PhoneInviteEnded {
            sub_id: sub_id.to_owned(),
            invite_id: INVITE_ID.into(),
            reason: PhoneInviteEndReason::Replaced,
        });
    }));
    let (port1, _, handle1) = start_mock_host(None, state1).await;
    let mut ws1 = connect_ws(port1).await;
    let mut term1 = MockTerminal::with_answers([]);
    let out1 = run_phone_invite_wait(&mut ws1, &mut term1, None).await;
    ws1.close().await;
    handle1.abort();
    assert!(matches!(out1, CliOutcome::Error { ref code, .. } if code == "phone_invite_ended"));

    // 2. Pairing ends on another surface while operator prompt is open (synchronized via oneshot, no sleep).
    let state2 = MockHostState::default();
    let (sub_tx, sub_rx) = oneshot::channel::<String>();
    let sub_tx = Arc::new(Mutex::new(Some(sub_tx)));
    *state2.on_create_invite.lock().unwrap() = Some(Box::new(move |sub_id, tx| {
        let _ = tx.send(HostFrame::PhonePairing {
            sub_id: sub_id.to_owned(),
            pairing_id: PAIRING_ID.into(),
            invite_id: INVITE_ID.into(),
            code: "482913".into(),
            name: "Jun's iPhone".into(),
            platform: "ios".into(),
            expires_at: "2030-01-01T00:02:00Z".into(),
        });
        if let Some(s) = sub_tx.lock().unwrap().take() {
            let _ = s.send(sub_id.to_owned());
        }
    }));
    let (port2, _, handle2) = start_mock_host(None, state2.clone()).await;
    let mut ws2 = connect_ws(port2).await;
    let (prompted_tx, prompted_rx) = oneshot::channel();
    let (hold_tx, hold_rx) = oneshot::channel();
    let mut term2 = MockTerminal::blocking_until(prompted_tx, hold_rx);

    let push_slot = state2.live_push_tx.clone();
    tokio::spawn(async move {
        let sub_id = sub_rx.await.unwrap();
        let _ = prompted_rx.await;
        if let Some(tx) = push_slot.lock().unwrap().as_ref() {
            let _ = tx.send(HostFrame::PhonePairingEnded {
                sub_id,
                pairing_id: PAIRING_ID.into(),
                outcome: PhonePairingOutcome::Expired,
            });
        }
    });
    let out2 = run_phone_invite_wait(&mut ws2, &mut term2, None).await;
    let _ = hold_tx.send(());
    ws2.close().await;
    handle2.abort();
    assert!(matches!(out2, CliOutcome::Error { ref code, .. } if code == "phone_pairing_ended"));

    // 3. Explicit short deadline timeout when nobody scans QR.
    let state3 = MockHostState::default();
    let (port3, _, handle3) = start_mock_host(None, state3).await;
    let mut ws3 = connect_ws(port3).await;
    let mut term3 = MockTerminal::with_answers([]);
    let out3 = run_phone_invite_wait(&mut ws3, &mut term3, Some(Duration::from_millis(60))).await;
    ws3.close().await;
    handle3.abort();
    assert!(matches!(out3, CliOutcome::Error { ref code, .. } if code == "timeout"));
}

#[tokio::test]
async fn execute_phone_invite_wait_and_approve_discover_verified_host_and_enforce_non_interactive_guards()
 {
    let dir = tempfile::tempdir().unwrap();
    let state = MockHostState::default();
    state.admits.lock().unwrap().push(sample_admit());
    let (_port, _base, handle) = start_mock_host(Some(dir.path()), state.clone()).await;

    // Non-interactive `execute_phone_command` pending and approve (even WITH `--verify-code`)
    // must fail closed with `interactive_terminal_required`.
    let pending_non_tty =
        execute_phone_command(dir.path(), &ConnectPhoneCommand::Pending, false).await;
    assert!(
        matches!(
            pending_non_tty,
            CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required"
        ),
        "expected interactive_terminal_required, got {pending_non_tty:?}"
    );
    let missing_code = execute_phone_command(
        dir.path(),
        &ConnectPhoneCommand::Approve {
            request_id: ADMIT_ID.into(),
            verify_code: None,
        },
        false,
    )
    .await;
    assert!(
        matches!(
            missing_code,
            CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required"
        ),
        "expected interactive_terminal_required, got {missing_code:?}"
    );
    let with_code_non_tty = execute_phone_command(
        dir.path(),
        &ConnectPhoneCommand::Approve {
            request_id: ADMIT_ID.into(),
            verify_code: Some("482913".into()),
        },
        false,
    )
    .await;
    assert!(
        matches!(
            with_code_non_tty,
            CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required"
        ),
        "expected interactive_terminal_required, got {with_code_non_tty:?}"
    );
    assert!(state.approve_http_calls.lock().unwrap().is_empty());

    // Interactive (`person_at_terminal == true`) `execute_phone_command` approve WITH matching
    // `--verify-code` succeeds end-to-end.
    let ok = execute_phone_command(
        dir.path(),
        &ConnectPhoneCommand::Approve {
            request_id: ADMIT_ID.into(),
            verify_code: Some("482913".into()),
        },
        true,
    )
    .await;
    handle.abort();

    let CliOutcome::Applied(val) = ok else {
        panic!("expected Applied, got {ok:?}");
    };
    assert_eq!(val["kind"], "account_admit");
    assert_eq!(val["state"], "approved");
    assert_eq!(val["deviceId"], DEVICE_ID);

    // Non-interactive `--phone --wait` error helper via `execute_phone_invite_wait` ttl guard.
    let ttl_err = execute_phone_invite_wait(dir.path(), 120).await;
    assert!(matches!(ttl_err, CliOutcome::Error { ref code, .. } if code == "invalid_arguments"));
}

#[tokio::test]
async fn phone_list_and_pending_combine_account_admits_and_qr_pairings() {
    let state = MockHostState::default();
    state.phones.lock().unwrap().push(PhoneRow {
        id: DEVICE_ID.into(),
        name: "Work iPhone".into(),
        platform: "ios".into(),
        paired_at: "2026-12-01T10:00:00Z".into(),
        last_seen_at: None,
        connected: true,
    });
    state.admits.lock().unwrap().push(sample_admit());
    state.waiting_qr.lock().unwrap().push((
        PAIRING_ID.into(),
        INVITE_ID.into(),
        "918273".into(),
        "Travel Android".into(),
        "android".into(),
        "2030-01-01T00:02:00Z".into(),
    ));
    let (port, base_url, handle) = start_mock_host(None, state).await;
    let http = PhoneAdmitHttpClient::new(base_url, TEST_TOKEN.into()).unwrap();
    let mut ws = connect_ws(port).await;

    let list_out = run_phone_list(&mut ws).await;
    let CliOutcome::Applied(list_val) = list_out else {
        panic!("expected Applied, got {list_out:?}");
    };
    assert_eq!(list_val["phones"][0]["id"], DEVICE_ID);
    assert_eq!(list_val["phones"][0]["connected"], true);

    let mut term = MockTerminal::with_answers([]);
    let pending_out = run_phone_pending(&http, &mut ws, Some(&mut term)).await;
    ws.close().await;
    handle.abort();

    let CliOutcome::Applied(pending_val) = pending_out else {
        panic!("expected Applied, got {pending_out:?}");
    };
    assert_eq!(pending_val["shownOnTerminal"], true);
    let reqs = pending_val["requests"].as_array().unwrap();
    assert_eq!(reqs.len(), 2);
    let admit = reqs.iter().find(|r| r["id"] == ADMIT_ID).unwrap();
    assert_eq!(admit["kind"], "account_admit");
    assert!(admit.get("code").is_none());
    assert_eq!(admit["email"], "owner@trygoat.ai");
    assert_eq!(admit["fingerprint"], "8D65 E213 AAAA BBBB");
    let qr = reqs.iter().find(|r| r["id"] == PAIRING_ID).unwrap();
    assert_eq!(qr["kind"], "qr_pairing");
    assert!(qr.get("code").is_none());
    assert_eq!(qr["platform"], "android");

    // SAS codes must NEVER appear in structured JSON, and MUST appear cleanly on interactive stderr.
    let serialized = pending_val.to_string();
    assert!(!serialized.contains("482913"));
    assert!(!serialized.contains("918273"));
    let stderr = term.combined_stderr();
    assert!(stderr.contains("Verification code: 482 913"));
    assert!(stderr.contains("Verification code: 918 273"));
    assert!(stderr.contains(ADMIT_ID));
    assert!(stderr.contains(PAIRING_ID));
}

#[tokio::test]
async fn account_admit_approve_and_deny_verify_sas_code_and_reject_mismatch() {
    let state = MockHostState::default();
    state.admits.lock().unwrap().push(sample_admit());
    let (port, base_url, handle) = start_mock_host(None, state.clone()).await;
    let http = PhoneAdmitHttpClient::new(base_url, TEST_TOKEN.into()).unwrap();
    let mut ws = connect_ws(port).await;

    // 0. Without a terminal (`None`), even a matching --verify-code is refused.
    let non_tty = run_phone_approve(&http, &mut ws, ADMIT_ID, Some("482913"), None).await;
    assert!(
        matches!(non_tty, CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required")
    );
    assert!(state.approve_http_calls.lock().unwrap().is_empty());

    // 1. Mismatch with --verify-code refuses BEFORE calling POST /approve.
    let mut tty = MockTerminal::with_answers([]);
    let mismatch =
        run_phone_approve(&http, &mut ws, ADMIT_ID, Some("000000"), Some(&mut tty)).await;
    assert!(
        matches!(mismatch, CliOutcome::Error { ref code, .. } if code == "verification_code_mismatch")
    );
    assert!(state.approve_http_calls.lock().unwrap().is_empty());

    // 2. Interactive approve cancels on empty Enter and refuses on wrong code.
    let mut cancel_term = MockTerminal::with_answers([Some("\n".into())]);
    let cancelled = run_phone_approve(&http, &mut ws, ADMIT_ID, None, Some(&mut cancel_term)).await;
    assert!(matches!(cancelled, CliOutcome::Error { ref code, .. } if code == "cancelled"));
    assert!(cancel_term.combined_stderr().contains("482 913"));

    let mut wrong_term = MockTerminal::with_answers([Some("111222\n".into())]);
    let wrong = run_phone_approve(&http, &mut ws, ADMIT_ID, None, Some(&mut wrong_term)).await;
    assert!(
        matches!(wrong, CliOutcome::Error { ref code, .. } if code == "verification_code_mismatch")
    );
    assert!(state.approve_http_calls.lock().unwrap().is_empty());

    // 3. Interactive approve with matching code (spaces allowed) succeeds.
    let mut ok_term = MockTerminal::with_answers([Some("482 913\n".into())]);
    let ok = run_phone_approve(&http, &mut ws, ADMIT_ID, None, Some(&mut ok_term)).await;
    let CliOutcome::Applied(approved) = ok else {
        panic!("expected Applied, got {ok:?}");
    };
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["deviceId"], DEVICE_ID);
    assert_eq!(
        state.approve_http_calls.lock().unwrap()[0]["code"],
        "482913"
    );

    // 4. Re-adding a second admit and denying it calls POST /deny.
    state.admits.lock().unwrap().push(sample_admit());
    let denied = run_phone_deny(&http, &mut ws, ADMIT_ID).await;
    let CliOutcome::Applied(denied_val) = denied else {
        panic!("expected Applied deny, got {denied:?}");
    };
    assert_eq!(denied_val["state"], "denied");
    assert_eq!(state.deny_http_calls.lock().unwrap()[0]["id"], ADMIT_ID);

    // 5. Missing ID returns request_not_found; absent state from server returns request_not_found.
    let missing = run_phone_approve(
        &http,
        &mut ws,
        "MissingReq123456",
        Some("482913"),
        Some(&mut tty),
    )
    .await;
    assert!(matches!(missing, CliOutcome::Error { ref code, .. } if code == "request_not_found"));

    ws.close().await;
    handle.abort();
}

#[tokio::test]
async fn qr_pairing_pending_approve_mismatch_and_deny_over_ws() {
    let state = MockHostState::default();
    state.waiting_qr.lock().unwrap().push((
        PAIRING_ID.into(),
        INVITE_ID.into(),
        "654321".into(),
        "Lab Phone".into(),
        "android".into(),
        "2030-01-01T00:02:00Z".into(),
    ));
    let (port, base_url, handle) = start_mock_host(None, state.clone()).await;
    let http = PhoneAdmitHttpClient::new(base_url, TEST_TOKEN.into()).unwrap();
    let mut ws = connect_ws(port).await;
    let mut tty = MockTerminal::with_answers([]);

    // Mismatch refuses without sending AnswerPhonePairing.
    let mismatch =
        run_phone_approve(&http, &mut ws, PAIRING_ID, Some("000000"), Some(&mut tty)).await;
    assert!(
        matches!(mismatch, CliOutcome::Error { ref code, .. } if code == "verification_code_mismatch")
    );
    assert!(state.ws_answers.lock().unwrap().is_empty());

    // Exact code approves via AnswerPhonePairing { accept: true }.
    let ok = run_phone_approve(&http, &mut ws, PAIRING_ID, Some("654 321"), Some(&mut tty)).await;
    let CliOutcome::Applied(ok_val) = ok else {
        panic!("expected Applied, got {ok:?}");
    };
    assert_eq!(ok_val["kind"], "qr_pairing");
    assert_eq!(ok_val["state"], "approved");

    // Re-add QR pairing and deny via AnswerPhonePairing { accept: false }.
    state.waiting_qr.lock().unwrap().push((
        PAIRING_ID.into(),
        INVITE_ID.into(),
        "654321".into(),
        "Lab Phone".into(),
        "android".into(),
        "2030-01-01T00:02:00Z".into(),
    ));
    let denied = run_phone_deny(&http, &mut ws, PAIRING_ID).await;
    let CliOutcome::Applied(denied_val) = denied else {
        panic!("expected Applied, got {denied:?}");
    };
    assert_eq!(denied_val["kind"], "qr_pairing");
    assert_eq!(denied_val["state"], "denied");
    assert_eq!(
        state.ws_answers.lock().unwrap().as_slice(),
        &[
            (PAIRING_ID.to_owned(), true),
            (PAIRING_ID.to_owned(), false)
        ]
    );

    ws.close().await;
    handle.abort();
}

#[tokio::test]
async fn http_error_messages_scrub_host_bearer_token() {
    let state = MockHostState::default();
    state.admits.lock().unwrap().push(sample_admit());
    *state.http_approve_override.lock().unwrap() = Some((
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "error": "internal_error",
            "message": format!("leaked token {TEST_TOKEN} inside message"),
        }),
    ));
    let (port, base_url, handle) = start_mock_host(None, state).await;
    let http = PhoneAdmitHttpClient::new(base_url, TEST_TOKEN.into()).unwrap();
    let mut ws = connect_ws(port).await;
    let mut tty = MockTerminal::with_answers([]);

    let err = run_phone_approve(&http, &mut ws, ADMIT_ID, Some("482913"), Some(&mut tty)).await;
    ws.close().await;
    handle.abort();

    let CliOutcome::Error { code, message } = err else {
        panic!("expected Error, got {err:?}");
    };
    assert_eq!(code, "internal_error");
    assert!(!message.contains(TEST_TOKEN));
    assert!(message.contains("[REDACTED]"));
}

#[tokio::test]
async fn p0_non_interactive_pending_and_approve_refused_and_json_omits_sas_code() {
    use crate::cli::args::CliCommand;
    use crate::cli::output::format_outcome;
    use crate::cli::{EXIT_ERROR, run_args};
    use crate::connect::{ConnectCommand, person_at_terminal};

    // Agent thread env markers, --json, and non-TTY stdin/stderr MUST all fail person_at_terminal.
    for marker in ["GOAT_THREAD_ID", "GOAT_MCP_URL", "T3CODE_THREAD_ID"] {
        let env = move |name: &str| (name == marker).then(|| std::ffi::OsString::from("t-1"));
        assert!(!person_at_terminal(false, true, true, env), "{marker}");
    }
    assert!(!person_at_terminal(true, true, true, |_| None));
    assert!(!person_at_terminal(false, false, true, |_| None));
    assert!(!person_at_terminal(false, true, false, |_| None));
    assert!(person_at_terminal(false, true, true, |_| None));

    let dir = tempfile::tempdir().unwrap();
    let state = MockHostState::default();
    state.admits.lock().unwrap().push(sample_admit());
    let (port, base_url, handle) = start_mock_host(Some(dir.path()), state.clone()).await;

    // Full CLI dispatch (`run_args`) with `--json` MUST refuse both `phone pending` and `phone approve`.
    let dir_str = dir.path().display().to_string();
    let cli_pending = run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        dir_str.clone(),
        "connect".into(),
        "phone".into(),
        "pending".into(),
    ])
    .await;
    assert_eq!(cli_pending.exit_code, EXIT_ERROR);
    let cli_pending_json: Value = serde_json::from_str(&cli_pending.stdout).unwrap();
    assert_eq!(cli_pending_json["code"], "interactive_terminal_required");
    assert!(!cli_pending.stdout.contains("482913"));

    let cli_approve = run_args(vec![
        "--json".into(),
        "--data-dir".into(),
        dir_str,
        "connect".into(),
        "phone".into(),
        "approve".into(),
        ADMIT_ID.into(),
        "--verify-code".into(),
        "482913".into(),
    ])
    .await;
    assert_eq!(cli_approve.exit_code, EXIT_ERROR);
    let cli_approve_json: Value = serde_json::from_str(&cli_approve.stdout).unwrap();
    assert_eq!(cli_approve_json["code"], "interactive_terminal_required");

    // Non-interactive (agent / pipe / --json) `connect phone pending` MUST be refused.
    let pending_refused =
        execute_phone_command(dir.path(), &ConnectPhoneCommand::Pending, false).await;
    assert!(
        matches!(
            pending_refused,
            CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required"
        ),
        "expected interactive_terminal_required for non-interactive pending, got {pending_refused:?}"
    );

    // Direct `run_phone_pending` with `terminal: None` MUST also refuse before querying host.
    let http = PhoneAdmitHttpClient::new(base_url, TEST_TOKEN.into()).unwrap();
    let mut ws = connect_ws(port).await;
    let direct_pending_refused = run_phone_pending(&http, &mut ws, None).await;
    assert!(
        matches!(
            direct_pending_refused,
            CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required"
        ),
        "expected interactive_terminal_required, got {direct_pending_refused:?}"
    );
    ws.close().await;

    // Non-interactive `connect phone approve --verify-code` MUST ALSO be refused.
    let approve_refused = execute_phone_command(
        dir.path(),
        &ConnectPhoneCommand::Approve {
            request_id: ADMIT_ID.into(),
            verify_code: Some("482913".into()),
        },
        false,
    )
    .await;
    handle.abort();
    assert!(
        matches!(
            approve_refused,
            CliOutcome::Error { ref code, .. } if code == "interactive_terminal_required"
        ),
        "expected interactive_terminal_required for non-interactive approve, got {approve_refused:?}"
    );
    assert!(
        state.approve_http_calls.lock().unwrap().is_empty(),
        "non-interactive approve must never contact /approve"
    );

    // Belt-and-suspenders: JSON output formatter must NEVER emit the 6-digit SAS code.
    let pending_cmd = CliCommand::Connect(ConnectCommand::Phone(ConnectPhoneCommand::Pending));
    let rendered = format_outcome(
        &CliOutcome::Applied(json!({ "requests": [sample_admit()] })),
        Some(&pending_cmd),
        true,
    );
    assert!(
        !rendered.stdout.contains("482913"),
        "JSON stdout leaked SAS code: {}",
        rendered.stdout
    );
    let parsed: Value = serde_json::from_str(&rendered.stdout).unwrap();
    assert!(parsed["requests"][0].get("code").is_none());
}

#[tokio::test]
async fn p1_pending_handles_pen_unavailable_and_sign_in_required_vs_real_auth_rejection() {
    let state = MockHostState::default();
    let (port, base_url, handle) = start_mock_host(None, state.clone()).await;
    let http = PhoneAdmitHttpClient::new(base_url, TEST_TOKEN.into()).unwrap();
    let mut ws = connect_ws(port).await;
    let mut term = MockTerminal::with_answers([]);

    // 1. HTTP 503 pen_unavailable with empty qr_pairings returns empty pending list.
    *state.http_pending_override.lock().unwrap() = Some((
        StatusCode::SERVICE_UNAVAILABLE,
        json!({ "error": "pen_unavailable", "message": "pen daemon offline" }),
    ));
    let out_503 = run_phone_pending(&http, &mut ws, Some(&mut term)).await;
    let CliOutcome::Applied(val_503) = out_503 else {
        panic!("expected empty Applied for 503 pen_unavailable, got {out_503:?}");
    };
    assert_eq!(val_503["requests"], json!([]));
    assert_eq!(val_503["shownOnTerminal"], false);

    // 2. HTTP 401 sign_in_required preserves sign_in_required in map_http_failure AND returns empty pending list.
    *state.http_pending_override.lock().unwrap() = Some((
        StatusCode::UNAUTHORIZED,
        json!({ "error": "sign_in_required", "message": "sign in to view phone admits" }),
    ));
    let direct_401 = http.list_pending().await.unwrap_err();
    assert!(
        matches!(
            direct_401,
            CliOutcome::Error { ref code, ref message }
                if code == "sign_in_required" && message.contains("sign in to view phone admits")
        ),
        "expected sign_in_required from map_http_failure, got {direct_401:?}"
    );
    let out_401_signed_out = run_phone_pending(&http, &mut ws, Some(&mut term)).await;
    let CliOutcome::Applied(val_401) = out_401_signed_out else {
        panic!("expected empty Applied for 401 sign_in_required, got {out_401_signed_out:?}");
    };
    assert_eq!(val_401["requests"], json!([]));

    // 3. HTTP 401 sign_in_required on approve also preserves sign_in_required (not local UI auth failure).
    *state.http_pending_override.lock().unwrap() = None;
    state.admits.lock().unwrap().push(sample_admit());
    *state.http_approve_override.lock().unwrap() = Some((
        StatusCode::UNAUTHORIZED,
        json!({ "error": "sign_in_required", "message": "sign in required to approve" }),
    ));
    let approve_signed_out =
        run_phone_approve(&http, &mut ws, ADMIT_ID, Some("482913"), Some(&mut term)).await;
    assert!(
        matches!(
            approve_signed_out,
            CliOutcome::Error { ref code, .. } if code == "sign_in_required"
        ),
        "expected sign_in_required on approve, got {approve_signed_out:?}"
    );
    *state.http_approve_override.lock().unwrap() = None;

    // 4. Real local UI auth rejection (401 unauthorized and 403 forbidden) MUST still fail with unauthorized.
    *state.http_pending_override.lock().unwrap() = Some((
        StatusCode::UNAUTHORIZED,
        json!({ "error": "unauthorized", "message": "missing or invalid bearer token" }),
    ));
    let out_401_real = run_phone_pending(&http, &mut ws, Some(&mut term)).await;
    assert!(
        matches!(
            out_401_real,
            CliOutcome::Error { ref code, ref message }
                if code == "unauthorized" && message.contains("local UI authentication")
        ),
        "expected real unauthorized error, got {out_401_real:?}"
    );

    *state.http_pending_override.lock().unwrap() = Some((
        StatusCode::FORBIDDEN,
        json!({ "error": "forbidden", "message": "origin rejected" }),
    ));
    let out_403_real = run_phone_pending(&http, &mut ws, Some(&mut term)).await;
    assert!(
        matches!(
            out_403_real,
            CliOutcome::Error { ref code, ref message }
                if code == "unauthorized" && message.contains("local UI authentication")
        ),
        "expected real forbidden->unauthorized error, got {out_403_real:?}"
    );

    ws.close().await;
    handle.abort();
}
