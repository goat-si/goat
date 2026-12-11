//! GitHub App sign-in against a loopback fake GitHub (never a real forge).

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicI64;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

const CLIENT: &str = "Iv23liTestClient";
const HOST: &str = "github.com";
const ACCESS_1: &str = "ghu_access_one_0123456789";
const ACCESS_2: &str = "ghu_access_two_0123456789";
const REFRESH_1: &str = "ghr_refresh_one_0123456789";
const REFRESH_2: &str = "ghr_refresh_two_0123456789";
const DEVICE: &str = "device_code_secret_0123456789";

#[derive(Default)]
struct FakeState {
    device: VecDeque<Value>,
    token: VecDeque<Value>,
    /// Bearer token -> login.
    users: HashMap<String, String>,
    /// (path, body) of every request.
    seen: Vec<(String, String)>,
    /// Port the verification_uri names; 0 = the fake's own.
    verification_port: u16,
    /// When set, a device-code request signals the first Notify and waits for the second.
    device_hold: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

struct FakeGithub {
    port: u16,
    state: Arc<Mutex<FakeState>>,
}

impl FakeGithub {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(FakeState::default()));
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let state = shared.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let (head_end, length) = loop {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_string();
                            let length = head
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse::<usize>().ok())?
                                })
                                .unwrap_or(0);
                            break (end + 4, length);
                        }
                    };
                    while buf.len() < head_end + length {
                        let Ok(n) = socket.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let body = String::from_utf8_lossy(&buf[head_end..]).to_string();
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split(' ').nth(1))
                        .unwrap_or("")
                        .to_owned();
                    let bearer = head.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().strip_prefix("Bearer ").map(str::to_owned))?
                    });
                    let hold = (path == "/login/device/code")
                        .then(|| state.lock().unwrap().device_hold.clone())
                        .flatten();
                    if let Some((seen, release)) = hold {
                        seen.notify_one();
                        release.notified().await;
                    }
                    let (status, reply) = {
                        let mut s = state.lock().unwrap();
                        s.seen.push((path.clone(), body));
                        match path.as_str() {
                            "/login/device/code" => {
                                let port = if s.verification_port == 0 {
                                    port
                                } else {
                                    s.verification_port
                                };
                                let mut answer = s.device.pop_front().unwrap_or_else(|| {
                                    json!({
                                        "device_code": DEVICE,
                                        "user_code": "ABCD-1234",
                                        "verification_uri": "",
                                        "expires_in": 900,
                                        "interval": 1,
                                    })
                                });
                                if answer["verification_uri"] == "" {
                                    answer["verification_uri"] =
                                        json!(format!("http://127.0.0.1:{port}/login/device"));
                                }
                                (200, answer)
                            }
                            "/login/oauth/access_token" => (
                                200,
                                s.token
                                    .pop_front()
                                    .unwrap_or_else(|| json!({"error": "authorization_pending"})),
                            ),
                            "/api/v3/user" => match bearer.and_then(|t| s.users.get(&t).cloned()) {
                                Some(login) => (200, json!({"login": login})),
                                None => (401, json!({"message": "Bad credentials"})),
                            },
                            _ => (404, json!({})),
                        }
                    };
                    let text = reply.to_string();
                    let response = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                        text.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Self { port, state }
    }

    fn endpoints(&self) -> config::EndpointFn {
        let port = self.port;
        Arc::new(move |host: &str| {
            (host == HOST).then(|| GithubEndpoints {
                web: url::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
                api: url::Url::parse(&format!("http://127.0.0.1:{port}/api/v3/")).unwrap(),
            })
        })
    }

    fn user(&self, token: &str, login: &str) {
        self.state
            .lock()
            .unwrap()
            .users
            .insert(token.to_owned(), login.to_owned());
    }

    fn token(&self, answer: Value) {
        self.state.lock().unwrap().token.push_back(answer);
    }

    fn refresh_requests(&self) -> usize {
        self.state
            .lock()
            .unwrap()
            .seen
            .iter()
            .filter(|(p, b)| p == "/login/oauth/access_token" && b.contains("refresh_token"))
            .count()
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    data: PathBuf,
    store: Arc<CredentialStore>,
    app: GithubAppCredentials,
    clock: Arc<AtomicI64>,
    fake: FakeGithub,
}

const T0: i64 = 1_800_000_000_000;

fn options(
    fake: &FakeGithub,
    clock: &Arc<AtomicI64>,
    config: Option<GithubAppConfig>,
) -> GithubAppOptions {
    let clock = clock.clone();
    GithubAppOptions {
        config,
        endpoints: Some(fake.endpoints()),
        refresher: false,
        poll_unit: Duration::from_millis(10),
        clock: Some(Arc::new(move || clock.load(Ordering::SeqCst))),
    }
}

fn config() -> GithubAppConfig {
    GithubAppConfig::new(CLIENT, Some("GOAT for GitHub"), None, None).unwrap()
}

async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let store = CredentialStore::open(data.join("forge-credentials")).unwrap();
    let fake = FakeGithub::start().await;
    let clock = Arc::new(AtomicI64::new(T0));
    let app = GithubAppCredentials::new(
        data.clone(),
        store.clone(),
        options(&fake, &clock, Some(config())),
    );
    Harness {
        _dir: dir,
        data,
        store,
        app,
        clock,
        fake,
    }
}

fn grant(access: &str, refresh: &str) -> Value {
    json!({
        "access_token": access,
        "expires_in": 28800,
        "refresh_token": refresh,
        "refresh_token_expires_in": 15_897_600,
        "token_type": "bearer",
        "scope": "",
    })
}

impl Harness {
    fn host_status(&self) -> ForgeGithubAppHostStatus {
        self.app
            .status()
            .hosts
            .into_iter()
            .find(|h| h.host == HOST)
            .unwrap()
    }

    /// Wait (bounded) until the flow for HOST has ended.
    async fn settled(&self) -> ForgeGithubAppHostStatus {
        for _ in 0..1000 {
            let status = self.host_status();
            if status.state != ForgeGithubAppState::Pending {
                return status;
            }
            // discipline-allow: test-fixed-sleep bounded poll (10 s max) until the host-side flow reports an end state; no fixed wait is relied on.
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("sign-in did not settle");
    }

    async fn sign_in(&self, access: &str, refresh: &str, login: &str) {
        self.fake.user(access, login);
        self.fake.token(grant(access, refresh));
        self.app
            .handle(ForgeGithubAppAction::Start, Some(HOST))
            .await
            .unwrap();
        let status = self.settled().await;
        assert_eq!(status.state, ForgeGithubAppState::SignedIn, "{status:?}");
    }

    fn record(&self) -> AppRecordView {
        self.store
            .app_records()
            .unwrap()
            .into_iter()
            .find(|r| r.origin == "https://github.com")
            .unwrap()
    }

    async fn stored_token(&self) -> Result<String, CredentialError> {
        let id = self
            .store
            .find_for_origin("https://github.com")?
            .ok_or(CredentialError::Unavailable)?;
        let snapshot = self.store.source(id, None).snapshot().await?;
        Ok(snapshot.value().unwrap().expose().to_owned())
    }

    fn record_bytes(&self) -> String {
        let mut all = String::new();
        for entry in std::fs::read_dir(self.data.join("forge-credentials")).unwrap() {
            all.push_str(&String::from_utf8_lossy(
                &std::fs::read(entry.unwrap().path()).unwrap(),
            ));
        }
        all
    }
}

#[test]
fn config_validation_and_defaults() {
    let c = GithubAppConfig::new(" Iv23abc ", None, None, None).unwrap();
    assert_eq!(c.client_id, "Iv23abc");
    assert_eq!(c.hosts, vec!["github.com".to_owned()]);
    assert_eq!(c.app_name, "GitHub App");
    assert!(GithubAppConfig::new("", None, None, None).is_err());
    assert!(GithubAppConfig::new("bad id", None, None, None).is_err());
    let hosts = vec!["GHE.Example.com".to_owned(), "ghe.example.com".to_owned()];
    assert_eq!(
        GithubAppConfig::new("x", None, Some(&hosts), None)
            .unwrap()
            .hosts,
        vec!["ghe.example.com".to_owned()]
    );
    assert!(GithubAppConfig::new("x", None, Some(&["https://evil".to_owned()]), None).is_err());
    assert!(GithubAppConfig::new("x", None, Some(&[]), None).is_err());
    assert!(GithubAppConfig::new("x", None, None, Some("http://github.com/apps/x")).is_err());
    assert!(GithubAppConfig::new("x", None, None, Some("https://github.com/apps/x")).is_ok());
}

#[test]
fn config_file_is_read_and_explained() {
    let dir = tempfile::tempdir().unwrap();
    let ConfigState::Off(reason) = load_config(dir.path()) else {
        // A build with GOAT2_GITHUB_APP_CLIENT_ID set has a default; nothing more to check here.
        return;
    };
    assert!(reason.contains("github-app.json"), "{reason}");
    std::fs::write(
        dir.path().join(config::CONFIG_FILE),
        br#"{"clientId":"Iv23x","extra":1}"#,
    )
    .unwrap();
    assert!(matches!(load_config(dir.path()), ConfigState::Off(r) if r.contains("not valid")));
    std::fs::write(
        dir.path().join(config::CONFIG_FILE),
        br#"{"clientId":"Iv23x","hosts":["github.com","ghe.acme.com"],"appName":"Acme"}"#,
    )
    .unwrap();
    let ConfigState::On(config) = load_config(dir.path()) else {
        panic!("config should load");
    };
    assert_eq!(config.hosts, vec!["github.com", "ghe.acme.com"]);
    assert_eq!(config.app_name, "Acme");
}

#[test]
fn endpoints_per_host_kind() {
    let gh = endpoints_for("github.com").unwrap();
    assert_eq!(gh.web.as_str(), "https://github.com/");
    assert_eq!(
        gh.api.join("user").unwrap().as_str(),
        "https://api.github.com/user"
    );
    let tenant = endpoints_for("acme.ghe.com").unwrap();
    assert_eq!(tenant.api.as_str(), "https://api.acme.ghe.com/");
    let ghes = endpoints_for("ghe.acme.com:8443").unwrap();
    assert_eq!(
        ghes.api.join("user").unwrap().as_str(),
        "https://ghe.acme.com:8443/api/v3/user"
    );
}

#[tokio::test]
async fn not_configured_hides_with_reason() {
    let dir = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(dir.path().join("forge-credentials")).unwrap();
    let fake = FakeGithub::start().await;
    let clock = Arc::new(AtomicI64::new(T0));
    let app = GithubAppCredentials::new(dir.path().into(), store, options(&fake, &clock, None));
    let status = app
        .handle(ForgeGithubAppAction::Status, None)
        .await
        .unwrap();
    assert!(!status.configured);
    assert!(status.hosts.is_empty());
    assert!(
        status
            .unavailable_reason
            .unwrap()
            .contains("github-app.json")
    );
    let err = app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap_err();
    assert!(matches!(err, GithubAppError::NotConfigured(_)));
}

#[tokio::test]
async fn host_outside_the_allowlist_is_refused() {
    let h = harness().await;
    let err = h
        .app
        .handle(ForgeGithubAppAction::Start, Some("ghe.example.com"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, GithubAppError::InvalidRequest(m) if m.contains("only signs in to github.com"))
    );
    let err = h
        .app
        .handle(ForgeGithubAppAction::Start, Some("github.com/evil"))
        .await
        .unwrap_err();
    assert!(matches!(err, GithubAppError::InvalidRequest(_)));
    assert!(h.fake.state.lock().unwrap().seen.is_empty());
}

#[tokio::test]
async fn device_flow_stores_a_verified_sealed_session() {
    let h = harness().await;
    h.fake.token(json!({"error": "authorization_pending"}));
    h.fake.token(json!({"error": "slow_down", "interval": 1}));
    h.fake.user(ACCESS_1, "octocat");
    h.fake.token(grant(ACCESS_1, REFRESH_1));
    let status = h
        .app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    let pending = status.hosts.iter().find(|s| s.host == HOST).unwrap();
    assert_eq!(pending.state, ForgeGithubAppState::Pending);
    let prompt = pending.prompt.clone().unwrap();
    assert_eq!(prompt.user_code, "ABCD-1234");
    assert_eq!(prompt.expires_at, T0 + 900_000);
    assert!(!format!("{status:?}").contains(DEVICE));

    let done = h.settled().await;
    assert_eq!(done.state, ForgeGithubAppState::SignedIn);
    assert_eq!(done.account.as_deref(), Some("octocat"));
    assert_eq!(done.access_expires_at, Some(T0 + 28_800_000));
    assert_eq!(
        done.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::SignedIn
    );

    // Lane F's step 1 (the plain stored source) serves it with the verified account.
    let id = h
        .store
        .find_for_origin("https://github.com")
        .unwrap()
        .unwrap();
    let snapshot = h.store.source(id, None).snapshot().await.unwrap();
    assert_eq!(snapshot.identity().account(), Some("octocat"));
    assert_eq!(snapshot.value().unwrap().expose(), ACCESS_1);

    // On disk: no refresh token and no device code; the access token is stored like every stored
    // credential.
    let bytes = h.record_bytes();
    assert!(!bytes.contains(REFRESH_1));
    assert!(!bytes.contains(DEVICE));
    assert!(bytes.contains(ACCESS_1));
    let record = h.record();
    let app = record.app.as_ref().unwrap();
    assert_eq!(app.refresh_expires_at, Some(T0 + 15_897_600_000));
    assert_eq!(
        h.app
            .inner
            .open(&record.id, record.generation, app.refresh.as_ref().unwrap())
            .unwrap()
            .expose(),
        REFRESH_1
    );
    // The key lives in the host's secrets folder, apart from the ciphertext.
    assert!(
        h.data
            .join("secrets")
            .join(format!("{KEY_NAME}.bin"))
            .is_file()
    );
}

#[tokio::test]
async fn denied_and_refused_flows_store_nothing() {
    let h = harness().await;
    h.fake.token(json!({"error": "access_denied"}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    let status = h.settled().await;
    assert_eq!(status.state, ForgeGithubAppState::SignedOut);
    assert_eq!(
        status.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Denied
    );

    h.fake.token(json!({"error": "expired_token"}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    assert_eq!(
        h.settled().await.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Expired
    );

    h.fake
        .token(json!({"error": "unsupported_grant_type", "error_description": "<b>x</b>"}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    let failed = h.settled().await.last_result.unwrap();
    assert_eq!(failed.outcome, ForgeGithubAppOutcome::Failed);
    assert!(failed.message.contains("unsupported_grant_type"));
    assert!(!failed.message.contains("<b>"));
    assert!(h.store.app_records().unwrap().is_empty());
}

#[tokio::test]
async fn unverified_account_or_malformed_grant_stores_nothing() {
    let h = harness().await;
    // No user for this token: GET /user answers 401.
    h.fake.token(grant(ACCESS_1, REFRESH_1));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    let status = h.settled().await;
    assert_eq!(
        status.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Failed
    );
    assert!(h.store.app_records().unwrap().is_empty());

    // A refresh token without its own expiry is not a usable grant.
    h.fake.user(ACCESS_1, "octocat");
    h.fake
        .token(json!({"access_token": ACCESS_1, "expires_in": 28800, "refresh_token": REFRESH_1}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    assert_eq!(
        h.settled().await.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Failed
    );
    // An expiring token without a refresh token is not either (review r2 P2).
    h.fake
        .token(json!({"access_token": ACCESS_1, "expires_in": 28800}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    assert_eq!(
        h.settled().await.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Failed
    );
    // An access expiry out of range is not either.
    h.fake
        .token(json!({"access_token": ACCESS_1, "expires_in": 0}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    assert_eq!(
        h.settled().await.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Failed
    );
    assert!(h.store.app_records().unwrap().is_empty());
}

#[tokio::test]
async fn verification_page_must_be_on_the_hosts_origin() {
    let h = harness().await;
    h.fake.state.lock().unwrap().verification_port = 1;
    let err = h
        .app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap_err();
    assert!(matches!(err, GithubAppError::Unavailable(_)));
    let endpoints = h.fake.endpoints()(HOST).unwrap();
    let code = |uri: &str, interval: i64, expires: i64| DeviceCodeResponse {
        device_code: Some(DEVICE.into()),
        user_code: Some("ABCD-1234".into()),
        verification_uri: Some(uri.into()),
        expires_in: Some(expires),
        interval: Some(interval),
        error: None,
    };
    let base = format!("http://127.0.0.1:{}", h.fake.port);
    assert!(
        validate_device_code(
            code(&format!("{base}/login/device"), 5, 900),
            &endpoints,
            T0
        )
        .is_some()
    );
    for bad in [
        format!("http://user@127.0.0.1:{}/login/device", h.fake.port),
        format!("{base}/login/device?next=x"),
        format!("http://localhost:{}/login/device", h.fake.port),
        "https://github.com.evil/login/device".to_owned(),
    ] {
        assert!(
            validate_device_code(code(&bad, 5, 900), &endpoints, T0).is_none(),
            "{bad}"
        );
    }
    assert!(validate_device_code(code(&format!("{base}/x"), 0, 900), &endpoints, T0).is_none());
    assert!(validate_device_code(code(&format!("{base}/x"), 61, 900), &endpoints, T0).is_none());
    assert!(validate_device_code(code(&format!("{base}/x"), 5, 3600), &endpoints, T0).is_none());
}

/// Each step of a device sign-in is announced to watchers (the host pushes `sign_in_changed`), and
/// the status read after the announcement already shows it: the code, the finished sign-in, the
/// sign-out, a cancel.
#[tokio::test]
async fn every_device_flow_step_is_announced_to_watchers() {
    let h = harness().await;
    let mut rx = h.app.watch_changes();
    h.fake.user(ACCESS_1, "octocat");
    h.fake.token(json!({"error": "authorization_pending"}));
    h.fake.token(grant(ACCESS_1, REFRESH_1));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    assert!(rx.has_changed().unwrap(), "the code is announced");
    rx.borrow_and_update();
    assert_eq!(h.host_status().state, ForgeGithubAppState::Pending);
    tokio::time::timeout(Duration::from_secs(10), rx.changed())
        .await
        .expect("the finished sign-in is announced in time")
        .unwrap();
    assert_eq!(h.host_status().state, ForgeGithubAppState::SignedIn);
    h.app
        .handle(ForgeGithubAppAction::SignOut, Some(HOST))
        .await
        .unwrap();
    assert!(rx.has_changed().unwrap(), "the sign-out is announced");
    rx.borrow_and_update();
    h.fake.token(json!({"error": "authorization_pending"}));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    rx.borrow_and_update();
    h.app
        .handle(ForgeGithubAppAction::Cancel, Some(HOST))
        .await
        .unwrap();
    assert!(rx.has_changed().unwrap(), "the cancel is announced");
}

#[tokio::test]
async fn cancel_and_sign_out_end_a_pending_flow_before_it_can_store() {
    let h = harness().await;
    h.fake.user(ACCESS_1, "octocat");
    // The first polls stay pending; a token is queued afterwards.
    for _ in 0..3 {
        h.fake.token(json!({"error": "authorization_pending"}));
    }
    h.fake.token(grant(ACCESS_1, REFRESH_1));
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    let status = h
        .app
        .handle(ForgeGithubAppAction::Cancel, Some(HOST))
        .await
        .unwrap();
    let host = status.hosts.into_iter().find(|s| s.host == HOST).unwrap();
    assert_eq!(host.state, ForgeGithubAppState::SignedOut);
    assert_eq!(
        host.last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Cancelled
    );
    // discipline-allow: test-fixed-sleep negative window only: the deterministic commit fence is proven in a_stale_flow_never_overwrites_a_newer_session.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(h.store.app_records().unwrap().is_empty());

    // Sign-out while pending ends the flow the same way.
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    h.app
        .handle(ForgeGithubAppAction::SignOut, Some(HOST))
        .await
        .unwrap();
    // discipline-allow: test-fixed-sleep negative window only: the deterministic commit fence is proven in a_stale_flow_never_overwrites_a_newer_session.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(h.store.app_records().unwrap().is_empty());
    assert_eq!(h.host_status().state, ForgeGithubAppState::SignedOut);
}

#[tokio::test]
async fn a_stale_flow_never_overwrites_a_newer_session() {
    let h = harness().await;
    // Flow 1 starts while the store is empty, then flow 2 completes first.
    h.app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap();
    let flow_1 = h.app.inner.flows.lock().unwrap()[HOST]
        .current
        .as_ref()
        .unwrap()
        .id;
    h.app
        .inner
        .flows
        .lock()
        .unwrap()
        .get_mut(HOST)
        .unwrap()
        .current
        .take()
        .unwrap()
        .abort
        .abort();
    h.sign_in(ACCESS_2, REFRESH_2, "octocat").await;
    // Flow 1 commits afterwards with what it expected at its start (no record): refused.
    let (abort, _reg) = AbortHandle::new_pair();
    h.app
        .inner
        .flows
        .lock()
        .unwrap()
        .get_mut(HOST)
        .unwrap()
        .current = Some(Flow {
        id: flow_1,
        prompt: Some(ForgeGithubAppPrompt {
            user_code: "ABCD-1234".into(),
            verification_uri: "https://github.com/login/device".into(),
            expires_at: T0 + 1000,
        }),
        abort,
    });
    let stale = validate_grant(
        serde_json::from_value(grant(ACCESS_1, REFRESH_1)).unwrap(),
        T0,
    )
    .unwrap();
    assert!(!h.app.inner.commit(
        HOST,
        flow_1,
        &AppExpect::Absent,
        CLIENT,
        T0 + 1000,
        "octocat".into(),
        stale
    ));
    assert_eq!(h.stored_token().await.unwrap(), ACCESS_2);
    assert_eq!(
        h.host_status().last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Failed
    );
}

#[tokio::test]
async fn a_second_sign_in_reuses_the_record_and_a_saved_token_blocks_it() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    let first = h.record();
    h.app
        .handle(ForgeGithubAppAction::SignOut, Some(HOST))
        .await
        .unwrap();
    assert!(h.stored_token().await.is_err());
    h.sign_in(ACCESS_2, REFRESH_2, "octocat").await;
    let second = h.record();
    assert_eq!(first.id, second.id);
    assert!(second.generation > first.generation);
    assert_eq!(h.store.app_records().unwrap().len(), 1);

    let dir = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(dir.path().join("forge-credentials")).unwrap();
    store
        .create(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: None,
                secret_kind: None,
            },
            crate::forge::credentials::CredentialMaterial::Value(SecretValue::new("ghp_saved")),
        )
        .unwrap();
    let app = GithubAppCredentials::new(
        dir.path().into(),
        store,
        options(&h.fake, &h.clock, Some(config())),
    );
    let err = app
        .handle(ForgeGithubAppAction::Start, Some(HOST))
        .await
        .unwrap_err();
    assert!(matches!(err, GithubAppError::InvalidRequest(m) if m.contains("saved token")));
}

#[tokio::test]
async fn refresh_before_expiry_rotates_the_stored_token() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    let before = h.record();
    // Not due yet.
    assert_eq!(
        h.app.refresh_record(&before.id).await,
        RefreshOutcome::Fresh
    );
    assert_eq!(h.fake.refresh_requests(), 0);
    // Within five minutes of expiry.
    h.clock.store(T0 + 28_800_000 - 60_000, Ordering::SeqCst);
    h.fake.user(ACCESS_2, "octocat");
    h.fake.token(grant(ACCESS_2, REFRESH_2));
    assert_eq!(
        h.app.refresh_record(&before.id).await,
        RefreshOutcome::Refreshed
    );
    let after = h.record();
    assert_eq!(after.generation, before.generation + 1);
    assert_eq!(h.stored_token().await.unwrap(), ACCESS_2);
    let sealed = after.app.as_ref().unwrap().refresh.as_ref().unwrap();
    assert_eq!(
        h.app
            .inner
            .open(&after.id, after.generation, sealed)
            .unwrap()
            .expose(),
        REFRESH_2
    );
    let body = h.fake.state.lock().unwrap().seen.last().cloned().unwrap();
    assert_eq!(body.0, "/api/v3/user");
    assert!(!h.record_bytes().contains(REFRESH_2));
}

#[tokio::test]
async fn refresh_failures_keep_a_valid_token_and_fail_closed_after_expiry() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    let id = h.record().id;
    let source = h.app.source_for_host(HOST).unwrap();
    h.clock.store(T0 + 28_800_000 - 60_000, Ordering::SeqCst);
    // A refusal GitHub may lift later (no token, unknown error): keep the still-valid token.
    h.fake.token(json!({"error": "temporarily_unavailable"}));
    assert_eq!(h.app.refresh_record(&id).await, RefreshOutcome::Kept);
    let snapshot = source.snapshot().await.unwrap();
    assert_eq!(snapshot.identity().account(), Some("octocat"));
    // Past expiry with the refresh still failing: the source fails closed.
    h.clock.store(T0 + 28_800_000 + 1, Ordering::SeqCst);
    h.fake.token(json!({"error": "temporarily_unavailable"}));
    assert_eq!(
        source.snapshot().await.unwrap_err(),
        CredentialError::Unavailable
    );
    assert!(h.record().active);
}

#[tokio::test]
async fn bad_refresh_token_signs_out_but_a_stale_refresh_never_signs_out_a_newer_session() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    let stale = h.record();
    h.clock.store(T0 + 28_800_000 - 60_000, Ordering::SeqCst);
    // A newer sign-in lands after a refresh read the record.
    h.sign_in(ACCESS_2, REFRESH_2, "octocat").await;
    assert_eq!(
        h.app
            .inner
            .end(&stale, HOST, "GitHub ended the sign-in. Sign in again."),
        RefreshOutcome::Superseded
    );
    assert_eq!(h.stored_token().await.unwrap(), ACCESS_2);

    // The current record's refresh is refused for good: signed out.
    h.clock.store(T0 + 2 * 28_800_000, Ordering::SeqCst);
    h.fake.token(json!({"error": "bad_refresh_token"}));
    let current = h.record();
    assert_eq!(
        h.app.refresh_record(&current.id).await,
        RefreshOutcome::SignedOut
    );
    assert!(h.stored_token().await.is_err());
    let status = h.host_status();
    assert_eq!(status.state, ForgeGithubAppState::SignedOut);
    assert!(
        status
            .last_result
            .unwrap()
            .message
            .contains("Sign in again")
    );
    assert!(h.record().app.unwrap().refresh.is_none());
}

#[tokio::test]
async fn a_refresh_for_another_account_fails_closed() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    h.clock.store(T0 + 28_800_000 - 60_000, Ordering::SeqCst);
    h.fake.user(ACCESS_2, "someone-else");
    h.fake.token(grant(ACCESS_2, REFRESH_2));
    assert_eq!(
        h.app.refresh_record(&h.record().id).await,
        RefreshOutcome::SignedOut
    );
    assert!(h.stored_token().await.is_err());
}

#[tokio::test]
async fn sessions_the_config_no_longer_covers_are_signed_out() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    // Another client id now configured.
    let other = GithubAppConfig::new("Iv23liOther", None, None, None).unwrap();
    let app = GithubAppCredentials::new(
        h.data.clone(),
        h.store.clone(),
        options(&h.fake, &h.clock, Some(other)),
    );
    assert!(app.source_for_host(HOST).is_none());
    app.refresh_due().await;
    assert!(h.stored_token().await.is_err());
    assert_eq!(h.fake.refresh_requests(), 0);
}

#[tokio::test]
async fn background_refresher_keeps_the_plain_source_fresh() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    h.clock.store(T0 + 28_800_000 - 60_000, Ordering::SeqCst);
    h.fake.user(ACCESS_2, "octocat");
    h.fake.token(grant(ACCESS_2, REFRESH_2));
    let mut opts = options(&h.fake, &h.clock, Some(config()));
    opts.refresher = true;
    let _app = GithubAppCredentials::new(h.data.clone(), h.store.clone(), opts);
    for _ in 0..1000 {
        if h.stored_token().await.ok().as_deref() == Some(ACCESS_2) {
            return;
        }
        // discipline-allow: test-fixed-sleep bounded poll (10 s max) until the refresher has rotated the record.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the refresher did not rotate the token");
}

#[tokio::test]
async fn sealed_refresh_token_is_bound_to_record_and_generation() {
    let h = harness().await;
    let a = CredentialId::parse(&uuid::Uuid::new_v4().to_string()).unwrap();
    let b = CredentialId::parse(&uuid::Uuid::new_v4().to_string()).unwrap();
    let sealed = h
        .app
        .inner
        .seal(&a, 3, &SecretValue::new(REFRESH_1))
        .unwrap();
    assert!(!sealed.ciphertext.contains(&hex(REFRESH_1.as_bytes())));
    assert_eq!(
        h.app.inner.open(&a, 3, &sealed).unwrap().expose(),
        REFRESH_1
    );
    assert!(h.app.inner.open(&b, 3, &sealed).is_none());
    assert!(h.app.inner.open(&a, 4, &sealed).is_none());
}

#[tokio::test]
async fn no_token_reaches_debug_or_errors() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    let debug = format!(
        "{:?} {:?} {:?}",
        h.record(),
        h.app.status(),
        h.app.inner.options
    );
    for secret in [ACCESS_1, REFRESH_1, DEVICE] {
        assert!(!debug.contains(secret), "{secret} in {debug}");
    }
}

/// Review r2 P1: a sign-out while the device-code request is in flight ends the flow; the late answer
/// never shows a code, starts a poll or stores anything.
#[tokio::test]
async fn sign_out_during_the_device_code_request_wins() {
    let h = harness().await;
    let seen = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    h.fake.state.lock().unwrap().device_hold = Some((seen.clone(), release.clone()));
    h.fake.user(ACCESS_1, "octocat");
    h.fake.token(grant(ACCESS_1, REFRESH_1));
    let app = h.app.clone();
    let start =
        tokio::spawn(async move { app.handle(ForgeGithubAppAction::Start, Some(HOST)).await });
    tokio::time::timeout(Duration::from_secs(10), seen.notified())
        .await
        .expect("the device-code request reached the fake");
    // Reserved before the request: the status already says a sign-in is starting.
    assert_eq!(h.host_status().state, ForgeGithubAppState::Pending);
    h.app
        .handle(ForgeGithubAppAction::SignOut, Some(HOST))
        .await
        .unwrap();
    release.notify_one();
    let refused = start.await.unwrap().unwrap_err();
    assert!(
        matches!(refused, GithubAppError::InvalidRequest(_)),
        "{refused:?}"
    );
    let status = h.host_status();
    assert_eq!(status.state, ForgeGithubAppState::SignedOut);
    assert!(status.prompt.is_none());
    assert!(h.store.app_records().unwrap().is_empty());
    let polls = h
        .fake
        .state
        .lock()
        .unwrap()
        .seen
        .iter()
        .filter(|(p, _)| p == "/login/oauth/access_token")
        .count();
    assert_eq!(polls, 0);
}

/// Review r2 P1: the plain stored source (lane F's step 1) never serves an expired App token, nor one
/// the current configuration no longer covers, nor any App record once no sign-in service runs.
#[tokio::test]
async fn the_plain_stored_source_fails_closed_for_app_records() {
    let h = harness().await;
    h.sign_in(ACCESS_1, REFRESH_1, "octocat").await;
    assert_eq!(h.stored_token().await.unwrap(), ACCESS_1);
    // Expired, with the refresh not yet done (an outage): refused.
    h.clock.store(T0 + 28_800_000, Ordering::SeqCst);
    assert_eq!(
        h.stored_token().await.unwrap_err(),
        CredentialError::Unavailable
    );
    h.clock.store(T0, Ordering::SeqCst);
    assert_eq!(h.stored_token().await.unwrap(), ACCESS_1);
    // Another client id configured: refused at once, before any sweep.
    let other = GithubAppConfig::new("Iv23liOther", None, None, None).unwrap();
    let other_app = GithubAppCredentials::new(
        h.data.clone(),
        h.store.clone(),
        options(&h.fake, &h.clock, Some(other)),
    );
    assert_eq!(
        h.stored_token().await.unwrap_err(),
        CredentialError::Unavailable
    );
    drop(other_app);
    // No sign-in service registered any more: refused.
    assert_eq!(
        h.stored_token().await.unwrap_err(),
        CredentialError::Unavailable
    );
    assert!(h.record().active);
}

/// Review r2 P2: a token that arrives after the code's deadline, or after the app setup changed, is
/// never stored.
#[tokio::test]
async fn a_late_or_reconfigured_commit_stores_nothing() {
    let h = harness().await;
    let commit = |deadline: i64, client: &str| {
        let (abort, _reg) = AbortHandle::new_pair();
        h.app
            .inner
            .flows
            .lock()
            .unwrap()
            .entry(HOST.to_owned())
            .or_default()
            .current = Some(Flow {
            id: 99,
            prompt: None,
            abort,
        });
        let grant = validate_grant(
            serde_json::from_value(grant(ACCESS_1, REFRESH_1)).unwrap(),
            T0,
        )
        .unwrap();
        h.app.inner.commit(
            HOST,
            99,
            &AppExpect::Absent,
            client,
            deadline,
            "octocat".into(),
            grant,
        )
    };
    assert!(!commit(T0, CLIENT));
    assert_eq!(
        h.host_status().last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Expired
    );
    assert!(!commit(T0 + 60_000, "Iv23liOther"));
    assert_eq!(
        h.host_status().last_result.unwrap().outcome,
        ForgeGithubAppOutcome::Failed
    );
    assert!(h.store.app_records().unwrap().is_empty());
    assert!(commit(T0 + 60_000, CLIENT));
    assert_eq!(h.stored_token().await.unwrap(), ACCESS_1);
}
