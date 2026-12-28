//! Sign-in fills through a cell: a login typed in two steps, and fields inside frames of another origin.

use super::*;
use crate::secrets::{
    FileSecretStore, LedgerError, LedgerRequest, SecretRef, SecretRequestLedger, SecretRequests,
    system_clock,
};
use goat2_contracts::{
    RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
    SecretRequestStatus, ThreadId,
};
use std::sync::Mutex;

const USER: &str = "canary-user";
const PASSWORD: &str = "CANARY-STEP-PW-551";
const PAGE: &str = "https://app.example/login";

struct OneRequest(Mutex<SecretRequest>);

#[async_trait::async_trait]
impl SecretRequestLedger for OneRequest {
    async fn load(
        &self,
        _thread_id: &ThreadId,
        _request_id: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        Ok(Some(LedgerRequest {
            request: self.0.lock().unwrap().clone(),
            asker_active: true,
        }))
    }
    async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
        Ok("proj-1".into())
    }
    async fn record(
        &self,
        _thread_id: &ThreadId,
        request: &SecretRequest,
    ) -> Result<(), LedgerError> {
        *self.0.lock().unwrap() = request.clone();
        Ok(())
    }
}

/// A login the person saved for `origin`.
async fn saved_login(origin: &str) -> (tempfile::TempDir, Arc<SecretRequests>, SecretRef) {
    saved_login_of(origin, USER).await
}

async fn saved_login_of(
    origin: &str,
    username: &str,
) -> (tempfile::TempDir, Arc<SecretRequests>, SecretRef) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
    let (thread, id) = (ThreadId::new("t"), RequestId::from("req-login"));
    let ledger = Arc::new(OneRequest(Mutex::new(SecretRequest {
        request_id: id.clone(),
        kind: SecretRequestKind::Login,
        label: "cred".into(),
        reason: "login".into(),
        placeholder: None,
        delivery: None,
        status: SecretRequestStatus::Pending,
        site_origin: Some(origin.into()),
        requested_by: thread.clone(),
        device: None,
    })));
    let secrets = Arc::new(SecretRequests::new(store, ledger, None, system_clock()).unwrap());
    let answer = SecretRequestAnswer::SaveLogin {
        username: username.into(),
        password: PASSWORD.into(),
        authenticator_setup_key: None,
    };
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: id.clone(),
            answer,
        })
        .await
        .unwrap();
    let secret_ref = secrets.saved_ref(&thread, &id).unwrap();
    (dir, secrets, secret_ref)
}

/// The fills a desktop received, as their wire form.
type Fills = Arc<Mutex<Vec<Value>>>;

/// A sign-in page at `url` with an email field of its own and one in the frame "child-0" (`frame`).
/// It answers a login fill with `login_reply` and a secret fill as complete.
fn sign_in_page(
    relay: &Arc<TabRelay>,
    url: &'static str,
    frame: Value,
    login_reply: Value,
) -> (FakeDesktop, Fills) {
    let fills: Fills = Arc::default();
    let seen = fills.clone();
    let attached = FakeDesktop::attach(relay, move |req| {
        let wire = serde_json::to_value(req).unwrap();
        match req {
            ScreenTabRequest::Status { .. } => Some(ok(Some(
                json!({"url": url, "title": "Sign in", "phase": "loaded"}),
            ))),
            ScreenTabRequest::Observe { .. } => {
                let mut observed = page();
                observed["url"] = json!(url);
                observed["frames"] =
                    json!([{"frameId": "main", "parentFrameId": null, "url": url}, frame]);
                observed["elements"] = json!([
                    {"frameId": "main", "backendNodeId": 5, "parentBackendNodeId": null, "role": "textbox", "name": "Page email"},
                    {"frameId": "child-0", "backendNodeId": 2_000_000_007u64, "parentBackendNodeId": null, "role": "textbox", "name": "Frame email"}]);
                Some(ok(Some(observed)))
            }
            ScreenTabRequest::FillLogin { .. } => {
                seen.lock().unwrap().push(wire);
                Some(ok(Some(login_reply.clone())))
            }
            ScreenTabRequest::FillSecret { .. } => {
                seen.lock().unwrap().push(wire);
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
            other => desktop(other),
        }
    });
    (attached, fills)
}

fn child_frame(url: &str) -> Value {
    json!({"frameId": "child-0", "parentFrameId": "main", "url": url})
}

fn complete() -> Value {
    json!({"filled": true, "delivery": "complete", "filledFields": ["username", "password"]})
}

/// Runs `steps` (which push to `out`) on the open page and answers `out`; no value may show anywhere.
async fn run(s: &Supervisor, id: &str, url: &str, steps: &str) -> Value {
    let code = format!(
        "const t = await screen.openTab({{url: '{url}'}}); const out = []; \
         const attempt = async (fn) => {{ try {{ out.push(await fn()); }} catch (e) {{ out.push({{code: e.code, nothingSent: e.nothingSent, message: e.message, detail: e.detail, nextStep: e.nextStep}}); }} }}; \
         {steps} return out;"
    );
    let res = cell(s, "turn-fill", id, &code).await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert!(!res.frame.to_string().contains(PASSWORD));
    res.frame["value"].clone()
}

/// The fill's own error: a fill that names an element clicks it first, and the cell wraps what fails
/// after that click.
fn fill_error(answer: &Value) -> &Value {
    answer
        .pointer("/detail/cause")
        .filter(|cause| cause.is_object())
        .unwrap_or(answer)
}

#[tokio::test]
async fn a_login_typed_in_two_steps_needs_one_ref_and_never_a_third_fill() {
    let (_dir, secrets, secret_ref) = saved_login("https://app.example").await;
    let relay = relay();
    let (_desktop, fills) = sign_in_page(
        &relay,
        PAGE,
        child_frame("https://ads.example/"),
        json!({"filled": true, "delivery": "partial", "filledFields": ["username"]}),
    );
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets));
    let r = secret_ref.as_str();
    let steps = format!("for (let i = 0; i < 3; i++) await attempt(() => t.fillLogin('{r}'));");
    let out = run(&s, "two-steps", PAGE, &steps).await;
    assert_eq!(out[0]["filled"], true, "{out}");
    assert_eq!(out[0]["delivery"], "partial", "{out}");
    assert_eq!(out[0]["passwordRemaining"], true, "{out}");
    assert!(out[0]["nextStep"].is_string(), "{out}");
    assert_eq!(out[1]["filled"], true, "{out}");
    assert_eq!(out[1]["delivery"], "complete", "{out}");
    assert_eq!(
        out[1]["submission_diagnostics"]["schema_version"], 1,
        "{out}"
    );
    assert_eq!(out[2]["code"], "credential_unavailable", "{out}");
    let fills = fills.lock().unwrap();
    assert_eq!(fills.len(), 2);
    assert_eq!(fills[0]["op"], "fill_login");
    assert_eq!(fills[0]["username"], USER);
    // The second step types the password alone, into the page's password field.
    assert_eq!(fills[1]["op"], "fill_secret");
    assert_eq!(fills[1]["value"], PASSWORD);
    assert_eq!(fills[1]["kind"], "secret");
    assert_eq!(
        fills[1]["target"],
        json!({"kind": "selector", "selector": "input[type=\"password\"]"})
    );
}

#[tokio::test]
async fn a_partial_login_that_does_not_prove_the_password_was_left_out_spends_the_ref() {
    for reply in [
        json!({"filled": true, "delivery": "partial"}),
        json!({"filled": true, "delivery": "partial", "filledFields": []}),
        json!({"filled": true, "delivery": "partial", "filledFields": ["password"]}),
        json!({"filled": true, "delivery": "uncertain", "filledFields": ["username"]}),
    ] {
        let (_dir, secrets, secret_ref) = saved_login("https://app.example").await;
        let relay = relay();
        let (_desktop, fills) = sign_in_page(
            &relay,
            PAGE,
            child_frame("https://ads.example/"),
            reply.clone(),
        );
        let s = supervisor(&relay, None).with_secret_requests(Some(secrets));
        let r = secret_ref.as_str();
        let steps = format!("for (let i = 0; i < 2; i++) await attempt(() => t.fillLogin('{r}'));");
        let out = run(&s, "unproven", PAGE, &steps).await;
        assert!(out[0].get("passwordRemaining").is_none(), "{reply}: {out}");
        assert_eq!(out[1]["code"], "credential_unavailable", "{reply}: {out}");
        assert_eq!(fills.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn a_field_in_a_frame_of_another_origin_takes_only_that_origins_login() {
    let relay = relay();
    let (_desktop, fills) = sign_in_page(
        &relay,
        PAGE,
        child_frame("https://idp.example/embed?x=1"),
        complete(),
    );
    // Saved for the page around the frame: refused, kept, and the answer names both sites.
    let (_dir, secrets, secret_ref) = saved_login("https://app.example").await;
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets));
    let r = secret_ref.as_str();
    let steps = format!(
        "await t.observe(); await attempt(() => t.fillLogin('{r}', 'Frame email')); await attempt(() => t.fillLogin('{r}', 'Page email'));"
    );
    let out = run(&s, "wrong-site", PAGE, &steps).await;
    assert_eq!(fill_error(&out[0])["code"], "origin_mismatch", "{out}");
    let message = fill_error(&out[0])["message"].as_str().unwrap();
    assert!(message.contains("https://idp.example"), "{out}");
    assert!(message.contains("https://app.example"), "{out}");
    assert_eq!(out[1]["delivery"], "complete", "{out}");
    {
        let fills = fills.lock().unwrap();
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0]["origin"], "https://app.example");
        // A field of the page itself is still filled where the click put the focus.
        assert!(fills[0].get("target").is_none(), "{}", fills[0]);
    }
    fills.lock().unwrap().clear();

    let (_dir, secrets, secret_ref) = saved_login("https://idp.example").await;
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets));
    let r = secret_ref.as_str();
    let steps = format!(
        "await t.observe(); await attempt(() => t.fillLogin('{r}', 'Page email')); await attempt(() => t.fillLogin('{r}', 'Frame email'));"
    );
    let out = run(&s, "frame-site", PAGE, &steps).await;
    assert_eq!(fill_error(&out[0])["code"], "origin_mismatch", "{out}");
    assert_eq!(out[1]["delivery"], "complete", "{out}");
    let fills = fills.lock().unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0]["origin"], "https://idp.example");
    assert_eq!(
        fills[0]["target"],
        json!({"kind": "ref", "elementRef": {"frameId": "child-0", "backendNodeId": 2_000_000_007u64}})
    );
}

#[tokio::test]
async fn a_frame_without_an_address_belongs_to_the_page_around_it() {
    let (_dir, secrets, secret_ref) = saved_login("https://app.example").await;
    let relay = relay();
    let (_desktop, fills) = sign_in_page(&relay, PAGE, child_frame("about:srcdoc"), complete());
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets));
    let r = secret_ref.as_str();
    let steps =
        format!("await t.observe(); await attempt(() => t.fillLogin('{r}', 'Frame email'));");
    let out = run(&s, "srcdoc", PAGE, &steps).await;
    assert_eq!(out[0]["delivery"], "complete", "{out}");
    assert_eq!(fills.lock().unwrap()[0]["origin"], "https://app.example");
}

#[tokio::test]
async fn blocked_and_withheld_frames_and_blocked_pages_get_no_fill() {
    let google = "https://accounts.google.com/signin";
    let cases = [
        // The frame itself is a sign-in host only a person may use.
        (
            PAGE,
            child_frame(google),
            "accounts.google.com",
            "blocked_host",
        ),
        // An ordinary frame does not open the blocked page around it.
        (
            google,
            child_frame("https://idp.example/"),
            "idp.example",
            "auth_wall",
        ),
        (
            PAGE,
            json!({"frameId": "child-0", "parentFrameId": "main", "omitted": "cross_origin"}),
            "idp.example",
            "origin_required",
        ),
    ];
    for (url, frame, site, code) in cases {
        let (_dir, secrets, secret_ref) = saved_login(&format!("https://{site}")).await;
        let relay = relay();
        let (_desktop, fills) = sign_in_page(&relay, url, frame, complete());
        let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));
        let r = secret_ref.as_str();
        let steps =
            format!("await t.observe(); await attempt(() => t.fillLogin('{r}', 'Frame email'));");
        let out = run(&s, "closed", url, &steps).await;
        assert_eq!(fill_error(&out[0])["code"], code, "{url}: {out}");
        assert!(fills.lock().unwrap().is_empty());
        // Nothing was typed, so the person is not asked again.
        assert!(
            secrets
                .saved_ref(&ThreadId::new("t"), &RequestId::from("req-login"))
                .is_some()
        );
    }
}

#[tokio::test]
async fn a_username_the_browser_cannot_take_never_turns_a_first_step_into_a_password_fill() {
    let (_dir, secrets, secret_ref) = saved_login_of("https://app.example", "bad\u{0}user").await;
    let relay = relay();
    let (_desktop, fills) = sign_in_page(
        &relay,
        PAGE,
        child_frame("https://ads.example/"),
        complete(),
    );
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets));
    let r = secret_ref.as_str();
    let steps = format!("await attempt(() => t.fillLogin('{r}'));");
    let out = run(&s, "bad-username", PAGE, &steps).await;
    assert_eq!(out[0]["code"], "credential_unavailable", "{out}");
    assert_eq!(out[0]["nothingSent"], true, "{out}");
    assert!(fills.lock().unwrap().is_empty());
}
/// The whole way on a real headless browser: the person's saved login, a cell, and the pages it signs in on.
mod on_a_real_browser {
    use super::*;
    use crate::direct_cdp::test_support::{Route, Server, eventually, port_or_skip};
    use crate::screen::headless_browser::{
        FallbackTabPort, HeadlessBrowser, HeadlessBrowserConfig,
    };

    const SEND: &str =
        r##"<!doctype html><script>const got = (what) => fetch("/got?" + what);</script>"##;
    const EMAIL: &str = r##"<form action="/key"><input name="email" type="email" aria-label="Email"><button>Next</button></form>"##;
    const KEY: &str = r##"<h1>Second step</h1><input id="key" type="password"><script>key.addEventListener("change", () => got("key=" + key.value));</script>"##;
    const SHOP: &str =
        r##"<h1>Shop</h1><iframe src="__MEMBER__" style="width:400px;height:200px"></iframe>"##;
    const MEMBER: &str = r##"<form><input id="who" name="username" aria-label="Member email"><input id="key" type="password"></form>
<script>who.addEventListener("change", () => got("who=" + who.value)); key.addEventListener("change", () => got("key=" + key.value));</script>"##;

    async fn site() -> Server {
        let route: Route = Arc::new(|path| {
            let (path, query) = path.split_once('?').unwrap_or((path, ""));
            let body = match path {
                "/email" => EMAIL.to_owned(),
                "/key" => KEY.to_owned(),
                "/shop" => SHOP.replace("__MEMBER__", &format!("http://{query}/member")),
                "/member" => MEMBER.to_owned(),
                _ => String::new(),
            };
            ("text/html".to_owned(), Vec::new(), format!("{SEND}{body}"))
        });
        Server::start(route).await
    }

    fn headless() -> Option<(tempfile::TempDir, Arc<FallbackTabPort>, Supervisor)> {
        port_or_skip()?;
        let data = tempfile::tempdir().unwrap();
        let config = HeadlessBrowserConfig::from_vars(
            None,
            std::env::var_os("GOAT2_DIRECT_CDP_TEST_BROWSER"),
            None,
            data.path(),
        )?;
        let relay = TabRelay::new().disabled();
        relay.set_environment("env".to_owned());
        let port = Arc::new(FallbackTabPort::new(
            Arc::new(relay),
            Some(Arc::new(HeadlessBrowser::new(config))),
        ));
        let supervisor =
            Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
                .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
                .with_browser_policy(Arc::new(
                    crate::screen::browser_policy::AllowAllBrowserPolicy,
                ));
        Some((data, port, supervisor))
    }

    async fn received(server: &Server, what: &str) -> bool {
        let wanted = format!("/got?{what}");
        eventually(|| async { server.hits().iter().any(|(path, _)| *path == wanted) }).await
    }

    #[tokio::test]
    async fn a_two_step_sign_in_finishes_with_one_saved_login() {
        let Some((_data, port, s)) = headless() else {
            return;
        };
        let server = site().await;
        let origin = server.url("");
        let (_dir, secrets, secret_ref) = saved_login_of(&origin, "jun@example.test").await;
        let s = s.with_secret_requests(Some(secrets));
        let r = secret_ref.as_str();
        let steps = format!(
            "await t.observe(); await attempt(() => t.fillLogin('{r}', 'Email')); await attempt(() => t.fillLogin('{r}')); \
             await t.observe(); await t.click({{ name: 'Next' }}); await t.waitFor({{ text: 'Second step' }}); \
             await attempt(() => t.fillLogin('{r}')); \
             await attempt(() => t.evaluate('key.value')); await attempt(() => t.fillLogin('{r}'));"
        );
        let out = run(&s, "real-steps", &server.url("/email"), &steps).await;
        assert_eq!(out[0]["passwordRemaining"], true, "{out}");
        // The email page has no password field yet: nothing was typed, and the login still works.
        assert_eq!(out[1]["code"], "field_mismatch", "{out}");
        assert_eq!(out[2]["filled"], true, "{out}");
        assert_eq!(out[2]["delivery"], "complete", "{out}");
        assert_eq!(
            out[2]["submission_diagnostics"]["schema_version"], 1,
            "{out}"
        );
        assert_eq!(out[3]["code"], "redaction_refused", "{out}");
        assert_eq!(out[4]["code"], "credential_unavailable", "{out}");
        assert!(
            server
                .hits()
                .iter()
                .any(|(path, _)| *path == "/key?email=jun%40example.test"),
            "{:?}",
            server.hits()
        );
        assert!(received(&server, &format!("key={PASSWORD}")).await);
        port.shutdown().await;
    }

    #[tokio::test]
    async fn a_sign_in_frame_of_another_origin_is_filled_with_its_own_login() {
        let Some((_data, port, s)) = headless() else {
            return;
        };
        let server = site().await;
        let member = format!("localhost:{}", server.port);
        let (_dir, secrets, secret_ref) = saved_login(&format!("http://{member}")).await;
        let s = s.with_secret_requests(Some(secrets));
        let r = secret_ref.as_str();
        let steps = format!(
            // discipline-allow: test-fixed-sleep bounded poll until the browser attached the frame of another site
            "for (let i = 0; i < 50; i++) {{ const seen = await t.observe(); if (JSON.stringify(seen).includes('Member email')) break; await sleep(100); }} \
             await attempt(() => t.fillLogin('{r}')); await attempt(() => t.fillLogin('{r}', 'Member email'));"
        );
        let out = run(
            &s,
            "real-frame",
            &server.url(&format!("/shop?{member}")),
            &steps,
        )
        .await;
        assert_eq!(out[0]["code"], "origin_mismatch", "{out}");
        assert_eq!(out[1]["delivery"], "complete", "{out}");
        assert!(received(&server, &format!("who={USER}")).await);
        assert!(received(&server, &format!("key={PASSWORD}")).await);
        port.shutdown().await;
    }
}
