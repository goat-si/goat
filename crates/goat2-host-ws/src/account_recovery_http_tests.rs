//! Tests for the account recovery routes and the fleet-reset sign-in.
use super::*;
use axum::http::{Method, Request};
use goat2_host_mesh::caller_authority::{CallerOrigin, with_origin};
use tower_service::Service as _;

type Answer = Box<dyn Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync>;

struct Pen {
    calls: Mutex<Vec<(Value, Duration)>>,
    answer: Answer,
}

impl Pen {
    fn new(
        answer: impl Fn(&Value) -> Result<Value, PenAccountError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            answer: Box::new(answer),
        })
    }

    /// The requests of one op.
    fn asked(&self, op: &str) -> Vec<(Value, Duration)> {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|c| c.0["op"] == op).cloned().collect()
    }
}

#[async_trait]
impl PenAccountClient for Pen {
    async fn call(&self, request: Value, timeout: Duration) -> Result<Value, PenAccountError> {
        self.calls.lock().unwrap().push((request.clone(), timeout));
        (self.answer)(&request)
    }
}

const RECOVERY_ROUTES: [(&str, &str, &str); 3] = [
    ("GET", "/api/account/denied", ""),
    ("POST", "/api/account/denied/clear", r#"{"id":"AAAA BBBB"}"#),
    (
        "POST",
        "/api/account/fleet/reset",
        r#"{"provider":"google","deviceCode":"dc","confirmPhrase":"RESET FLEET"}"#,
    ),
];

fn local(pen: &Arc<Pen>) -> Router {
    router_with_client(
        pen.clone(),
        AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
        "tok".to_owned(),
        HttpGuard::for_server(0),
    )
}

async fn send(mut app: Router, token: &str, method: &str, path: &str, body: &str) -> (u16, Value) {
    let request = Request::builder()
        .method(method.parse::<Method>().unwrap())
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap();
    let resp = app.call(request).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
async fn recovery_routes_need_the_ui_token_and_a_local_caller() {
    let pen = Pen::new(|_| Ok(json!({})));
    for (method, path, body) in RECOVERY_ROUTES {
        let (status, _) = send(local(&pen), "wrong", method, path, body).await;
        assert_eq!(status, 401, "{path}");
        let (status, out) = with_origin(
            CallerOrigin::Remote,
            send(local(&pen), "tok", method, path, body),
        )
        .await;
        assert_eq!(status, 403, "{path}");
        assert_eq!(out["error"], "REMOTE_SELF_LOCKOUT_BLOCKED", "{path}");
    }
    assert!(pen.calls.lock().unwrap().is_empty(), "Pen was asked");
}

#[tokio::test]
async fn the_phone_router_has_no_recovery_route() {
    let pen = Pen::new(|_| Ok(json!({})));
    let phone = || {
        phone_account_router_with_client(
            pen.clone(),
            None,
            AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL),
            None,
        )
    };
    for (method, path, body) in RECOVERY_ROUTES {
        let (status, _) = send(phone(), "tok", method, path, body).await;
        assert_eq!(status, 404, "{path}");
    }
    let (status, _) = send(phone(), "tok", "POST", "/api/account/logout", "{}").await;
    assert_ne!(status, 404, "the phone router itself answers");
    assert!(pen.calls.lock().unwrap().is_empty(), "Pen was asked");
}

#[tokio::test]
async fn denials_are_listed_without_keys_and_cleared_by_id() {
    let pen = Pen::new(|r| match r["op"].as_str() {
        Some("account.denied") => Ok(json!({ "denied": [
            { "id": "AAAA BBBB", "fingerprint": "AAAA BBBB CCCC DDDD EEEE FFFF 0000 1111 2222 3333", "name": "Old laptop",
              "deniedUntilMs": 1_800_000_000_000_i64, "strikes": 2, "signPub": "SIGN", "noisePub": "NOISE" },
            { "id": "not an id", "fingerprint": "x", "name": "", "deniedUntilMs": 1, "strikes": 1 },
        ] })),
        Some("account.undeny") => Ok(json!({ "cleared": r["subject"] == "AAAA BBBB" })),
        _ => Ok(json!({})),
    });
    let (status, out) = send(local(&pen), "tok", "GET", "/api/account/denied", "").await;
    assert_eq!(status, 200);
    assert_eq!(
        out,
        json!({ "denied": [{
            "id": "AAAA BBBB",
            "fingerprint": "AAAA BBBB CCCC DDDD EEEE FFFF 0000 1111 2222 3333",
            "name": "Old laptop",
            "deniedUntilMs": 1_800_000_000_000_i64,
            "strikes": 2
        }] })
    );

    let clear = "/api/account/denied/clear";
    for (id, cleared) in [("AAAA BBBB", true), ("CCCC DDDD", false)] {
        let body = json!({ "id": id }).to_string();
        let (status, out) = send(local(&pen), "tok", "POST", clear, &body).await;
        assert_eq!((status, &out["cleared"]), (200, &json!(cleared)), "{id}");
    }
    for body in [
        r#"{"id":""}"#,
        r#"{"id":"AAAA"}"#,
        r#"{"id":"AAAA BBBB; x"}"#,
        "{}",
        "no",
    ] {
        let (status, _) = send(local(&pen), "tok", "POST", clear, body).await;
        assert_eq!(status, 400, "{body}");
    }
    assert_eq!(pen.asked("account.undeny").len(), 2);
}

#[tokio::test]
async fn an_older_pen_lists_no_denials_and_cannot_reset() {
    let pen = Pen::new(|r| match r["op"].as_str() {
        Some("account.status") => Ok(json!({})),
        op => Err(PenAccountError::Refused(format!("unknown op {op:?}"))),
    });
    let (status, out) = send(local(&pen), "tok", "GET", "/api/account/denied", "").await;
    assert_eq!((status, out), (200, json!({ "denied": [] })));
    let (_, path, body) = RECOVERY_ROUTES[2];
    let (status, out) = send(local(&pen), "tok", "POST", path, body).await;
    assert_eq!(status, 501);
    assert_eq!(out["error"], "fleet_reset_unsupported");
}

fn sign_in_pen(echo: Option<&'static str>) -> Arc<Pen> {
    Pen::new(move |r| {
        Ok(match r["op"].as_str() {
            Some("account.login") => json!({
                "deviceCode": "dc", "userCode": "ABCD-EFGH", "verificationUri": "https://auth.example.com/device",
                "expiresIn": 600, "interval": 5, "intent": echo,
            }),
            _ => json!({}),
        })
    })
}

const LOGIN: &str = "/api/account/login";

fn login_body(intent: Option<&str>) -> String {
    let mut body = json!({ "provider": "google", "localCallbackOrigin": "http://127.0.0.1:4310" });
    if let Some(intent) = intent {
        body["intent"] = json!(intent);
    }
    body.to_string()
}

#[tokio::test]
async fn a_reset_sign_in_has_no_direct_url_and_an_ordinary_one_keeps_it() {
    let pen = sign_in_pen(None);
    for intent in [None, Some("login")] {
        let (status, out) = send(local(&pen), "tok", "POST", LOGIN, &login_body(intent)).await;
        assert_eq!(status, 200, "{out}");
        assert!(out["directOAuthUrl"].is_string(), "{out}");
        assert!(out.get("intent").is_none(), "{out}");
    }
    assert!(
        pen.asked("account.login")
            .iter()
            .all(|c| c.0.get("intent").is_none()),
        "an older Pen sees the request it always saw"
    );

    let pen = sign_in_pen(Some("fleet_reset"));
    let body = login_body(Some("fleet_reset"));
    let (status, out) = send(local(&pen), "tok", "POST", LOGIN, &body).await;
    assert_eq!(status, 200, "{out}");
    assert!(out.get("directOAuthUrl").is_none(), "{out}");
    assert_eq!(out["intent"], "fleet_reset");
    assert_eq!(out["userCode"], "ABCD-EFGH");
    assert_eq!(pen.asked("account.login")[0].0["intent"], "fleet_reset");

    let (status, out) = send(local(&pen), "tok", "POST", LOGIN, &login_body(Some("x"))).await;
    assert_eq!((status, &out["error"]), (400, &json!("invalid_intent")));
    assert_eq!(pen.asked("account.login").len(), 1);
}

#[tokio::test]
async fn a_reset_sign_in_a_pen_started_as_an_ordinary_one_is_dropped() {
    let pen = sign_in_pen(None);
    let body = login_body(Some("fleet_reset"));
    let (status, out) = send(local(&pen), "tok", "POST", LOGIN, &body).await;
    assert_eq!(status, 501);
    assert_eq!(out["error"], "fleet_reset_unsupported");
    assert!(!out.to_string().contains("dc"), "no code is handed out");
}

#[tokio::test]
async fn a_reset_needs_the_phrase_and_passes_the_recovery_code_on() {
    let pen = Pen::new(|r| {
        Ok(match r["op"].as_str() {
            Some("account.fleet.reset.complete") => json!({
                "bound": true, "signedIn": true, "accountId": "acct_1", "provider": "google"
            }),
            _ => json!({}),
        })
    });
    let path = RECOVERY_ROUTES[2].1;
    for body in [
        json!({ "provider": "google", "deviceCode": "dc" }),
        json!({ "provider": "google", "deviceCode": "dc", "confirmPhrase": "reset fleet" }),
        json!({ "provider": "google", "deviceCode": " ", "confirmPhrase": "RESET FLEET" }),
        json!({ "provider": "google", "deviceCode": "dc", "confirmPhrase": "RESET FLEET", "recoveryCode": "a\nb" }),
        json!({ "provider": "google", "deviceCode": "dc", "confirmPhrase": "RESET FLEET", "loginUrl": "http://x.example" }),
    ] {
        let (status, _) = send(local(&pen), "tok", "POST", path, &body.to_string()).await;
        assert_eq!(status, 400, "{body}");
    }
    assert!(pen.calls.lock().unwrap().is_empty(), "Pen was asked");

    let body = json!({
        "provider": "google", "deviceCode": "dc", "confirmPhrase": "RESET FLEET", "recoveryCode": " AAAA-BBBB "
    });
    let (status, out) = send(local(&pen), "tok", "POST", path, &body.to_string()).await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(out["authenticated"], true);
    assert!(!out.to_string().contains("AAAA-BBBB"), "{out}");
    let asked = pen.asked("account.fleet.reset.complete");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, PEN_LOGIN_COMPLETE_TIMEOUT);
    assert_eq!(
        asked[0].0,
        json!({
            "op": "account.fleet.reset.complete", "provider": "google", "loginUrl": DEFAULT_LOGIN_URL, "deviceCode": "dc",
            "expiresIn": 600, "interval": 2, "confirmPhrase": "RESET FLEET", "recoveryCode": "AAAA-BBBB"
        })
    );
}

#[tokio::test]
async fn a_reset_is_refused_while_the_account_is_being_deleted() {
    let pen = Pen::new(|_| Ok(json!({ "deleting": true })));
    let (_, path, body) = RECOVERY_ROUTES[2];
    let (status, out) = send(local(&pen), "tok", "POST", path, body).await;
    assert_eq!((status, &out["error"]), (409, &json!("account_deleting")));
    assert!(pen.asked("account.fleet.reset.complete").is_empty());
}

#[tokio::test]
async fn reset_errors_keep_their_code_and_a_lost_answer_says_so() {
    let coded = |code: &str| PenAccountError::Coded {
        code: code.into(),
        message: "m".into(),
    };
    let cases = [
        (coded("reset_intent_required"), 403, "reset_intent_required"),
        (
            coded("recovery_code_required"),
            403,
            "recovery_code_required",
        ),
        (coded("invalid_recovery_code"), 403, "invalid_recovery_code"),
        (coded("mesh_mismatch"), 409, "mesh_mismatch"),
        (
            coded("reset_applied_sign_in_again"),
            409,
            "reset_applied_sign_in_again",
        ),
        (coded("fleet_reset_blocked"), 409, "fleet_reset_blocked"),
        (
            coded("fleet_reset_bind_pending"),
            409,
            "fleet_reset_bind_pending",
        ),
        (
            coded("fleet_reset_rate_limited"),
            429,
            "fleet_reset_rate_limited",
        ),
        (coded("fleet_reset_waiting"), 428, "fleet_reset_waiting"),
        (
            coded("fleet_reset_answer_lost"),
            502,
            "fleet_reset_answer_lost",
        ),
        (coded("something_new"), 502, "pen_request_refused"),
        (
            PenAccountError::Refused("the sign-in expired".into()),
            410,
            "code_expired",
        ),
        (
            PenAccountError::Unavailable("Pen did not answer in time.".into()),
            502,
            "fleet_reset_answer_lost",
        ),
        (
            PenAccountError::Protocol("cut".into()),
            502,
            "fleet_reset_answer_lost",
        ),
        (
            PenAccountError::Unavailable(PEN_NOT_RUNNING.into()),
            503,
            "pen_unavailable",
        ),
    ];
    let (_, path, body) = RECOVERY_ROUTES[2];
    for (err, want, code) in cases {
        let shown = format!("{err:?}");
        let pen = Pen::new(move |r| match r["op"].as_str() {
            Some("account.fleet.reset.complete") => Err(err.clone()),
            _ => Ok(json!({})),
        });
        let (status, out) = send(local(&pen), "tok", "POST", path, body).await;
        assert_eq!((status, &out["error"]), (want, &json!(code)), "{shown}");
    }
}

#[tokio::test]
async fn status_carries_the_recovery_fields_of_a_join_and_a_displacement() {
    let status = async |answer: Value| {
        let pen = Pen::new(move |_| Ok(answer.clone()));
        send(local(&pen), "tok", "GET", "/api/account/status", "")
            .await
            .1
    };
    let out = status(json!({
        "bound": false,
        "meshJoin": {
            "state": "refused", "listedHostCount": 2, "refusalCode": "denied_by_member",
            "deniedUntilMs": 1_800_000_000_000_i64, "fleetResetSupported": true
        },
        "fleetResetDisplaced": { "displacedAtMs": 1_700_000_000_000_i64, "actorNodeName": "New laptop" }
    }))
    .await;
    let join = &out["meshJoin"];
    assert_eq!(join["listedHostCount"], 2, "{out}");
    assert_eq!(join["refusalCode"], "denied_by_member");
    assert_eq!(join["deniedUntilMs"], 1_800_000_000_000_i64);
    assert_eq!(join["fleetResetSupported"], true);
    assert_eq!(
        out["fleetResetDisplaced"],
        json!({ "displacedAtMs": 1_700_000_000_000_i64, "actorNodeName": "New laptop" })
    );

    let out = status(json!({
        "bound": false, "meshJoin": { "state": "refused", "refusalCode": "a_newer_code", "listedHostCount": 0 }
    }))
    .await;
    assert_eq!(out["meshJoin"]["refusalCode"], "other", "{out}");
    assert_eq!(out["meshJoin"]["listedHostCount"], 0);

    let out = status(json!({ "bound": false, "meshJoin": { "state": "joining" } })).await;
    let join = out["meshJoin"].as_object().unwrap();
    for absent in ["listedHostCount", "refusalCode", "deniedUntilMs"] {
        assert!(!join.contains_key(absent), "{absent} in {out}");
    }
    assert_eq!(join["fleetResetSupported"], false);
    assert!(out.get("fleetResetDisplaced").is_none(), "{out}");
}
