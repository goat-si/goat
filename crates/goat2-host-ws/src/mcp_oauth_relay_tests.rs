//! The relay end to end: the home host's `remote` routes and the loopback listener of each relayed
//! sign-in against a second machine's peer routes, served on loopback, each with its own fake
//! broker. The browser is a raw HTTP/1.1 client, as a browser navigation reaches the listener.

use std::sync::Mutex;

use async_trait::async_trait;
use goat2_contracts::{
    MCP_OAUTH_REMOTE_LOGIN_PATH, MCP_OAUTH_REMOTE_REVOKE_PATH, MCP_OAUTH_REMOTE_STATUS_PATH,
    McpOAuthConnection, McpOAuthLoginRequest, McpOAuthLoginResponse, McpOAuthState,
    McpOAuthStatusResponse, is_loopback_callback_uri,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::http_guard::{HttpGuard, HttpGuardConfig};

const TOKEN: &str = "ui-token-0123456789";
const HOME_CALLBACK: &str = "http://127.0.0.1:4123/api/mcp/oauth/callback";

/// One machine's broker: records what reached it; its sign-ins carry `state=<name>-state`.
struct Broker {
    name: &'static str,
    redirects: Mutex<Vec<String>>,
    codes: Mutex<Vec<Option<String>>>,
    revoked: Mutex<Vec<String>>,
}

impl Broker {
    fn new(name: &'static str) -> Arc<Self> {
        Arc::new(Self {
            name,
            redirects: Mutex::default(),
            codes: Mutex::default(),
            revoked: Mutex::default(),
        })
    }
}

#[async_trait]
impl McpOAuthApi for Broker {
    fn status(&self) -> McpOAuthStatusResponse {
        McpOAuthStatusResponse {
            google_data_pending_purge: Vec::new(),
            connections: vec![McpOAuthConnection {
                server: format!("{}-server", self.name),
                account_id: None,
                account_label: None,
                state: McpOAuthState::SignedOut,
                issuer: None,
                scopes: vec![],
                client: None,
                expires_at_ms: None,
                updated_at_ms: None,
                error: None,
            }],
        }
    }
    async fn begin_login(
        &self,
        req: McpOAuthLoginRequest,
        redirect_uri: &str,
    ) -> Result<McpOAuthLoginResponse, McpOAuthErrorCode> {
        self.redirects.lock().unwrap().push(redirect_uri.to_owned());
        Ok(McpOAuthLoginResponse {
            server: req.server,
            authorization_url: format!(
                "https://auth.example/authorize?client_id=c&state={}-state",
                self.name
            ),
            expires_at_ms: i64::MAX,
        })
    }
    async fn complete_login(&self, cb: McpOAuthCallback) -> Result<String, McpOAuthErrorCode> {
        let mine = cb.state.as_deref() == Some(&format!("{}-state", self.name));
        self.codes.lock().unwrap().push(cb.code.clone());
        if mine {
            Ok(format!("{}-server", self.name))
        } else {
            Err(McpOAuthErrorCode::InvalidState)
        }
    }
    async fn revoke(&self, server: &str) -> Result<(), McpOAuthErrorCode> {
        self.revoked.lock().unwrap().push(server.to_owned());
        Ok(())
    }
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    format!("http://{addr}")
}

/// Reaches the `reachable` machines at `origin` (one set of peer routes) over plain HTTP; `m1` is
/// this host.
struct LoopbackRelay {
    origin: String,
    reachable: &'static [&'static str],
}

#[async_trait]
impl McpOAuthRelay for LoopbackRelay {
    fn is_this_machine(&self, machine: &str) -> bool {
        machine == "m1"
    }
    async fn call(
        &self,
        machine: &str,
        method: &'static str,
        path: &'static str,
        body: Option<Vec<u8>>,
    ) -> Result<RelayAnswer, RelayFailure> {
        if !self.reachable.contains(&machine) {
            return Err(RelayFailure::Unreachable);
        }
        let mut req = reqwest::Client::new()
            .request(method.parse().unwrap(), format!("{}{path}", self.origin));
        if let Some(body) = body {
            req = req.header("content-type", "application/json").body(body);
        }
        let resp = req.send().await.map_err(|_| RelayFailure::Unreachable)?;
        let status = resp.status();
        let json = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("application/json"));
        Ok(RelayAnswer {
            status,
            json,
            body: resp.bytes().await.unwrap().to_vec(),
        })
    }
}

struct Machines {
    home: Arc<Broker>,
    owner: Arc<Broker>,
    home_origin: String,
}

async fn machines(owner_router: Option<Router>) -> Machines {
    machines_reaching(owner_router, &["m2"]).await
}

async fn machines_reaching(
    owner_router: Option<Router>,
    reachable: &'static [&'static str],
) -> Machines {
    let home = Broker::new("home");
    let owner = Broker::new("owner");
    let owner_origin = serve(owner_router.unwrap_or_else(|| peer_router(owner.clone()))).await;
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(4123), false));
    let relay: Arc<dyn McpOAuthRelay> = Arc::new(LoopbackRelay {
        origin: owner_origin,
        reachable,
    });
    let home_origin = serve(crate::mcp_oauth_http::router(
        home.clone(),
        TOKEN.into(),
        guard,
        Some(relay),
    ))
    .await;
    Machines {
        home,
        owner,
        home_origin,
    }
}

impl Machines {
    async fn send(&self, method: &str, path: &str, body: &str) -> reqwest::Response {
        reqwest::Client::new()
            .request(
                method.parse().unwrap(),
                format!("{}{path}", self.home_origin),
            )
            .header("authorization", format!("Bearer {TOKEN}"))
            .header("content-type", "application/json")
            .body(body.to_owned())
            .send()
            .await
            .unwrap()
    }

    async fn login(&self, machine: &str, server: &str) -> reqwest::Response {
        self.send(
            "POST",
            &format!("{MCP_OAUTH_REMOTE_LOGIN_PATH}?machine={machine}"),
            &format!("{{\"server\":\"{server}\"}}"),
        )
        .await
    }
}

/// The port of a loopback callback URI.
fn port_of(redirect: &str) -> u16 {
    url::Url::parse(redirect).unwrap().port().unwrap()
}

/// A browser navigation to `127.0.0.1:<port><path_and_query>`: the status and the body.
async fn browser_get(port: u16, path_and_query: &str) -> std::io::Result<(u16, String)> {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    let request = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: document\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| std::io::Error::other("no status line"))?;
    let body = text
        .split_once("\r\n\r\n")
        .map_or(String::new(), |(_, body)| body.to_owned());
    Ok((status, body))
}

/// The home host signs in a server of machine m2: m2 starts the sign-in toward a loopback listener
/// the home host opened for this sign-in alone (not the home host's own port), the browser's
/// answer there goes to m2 once, and the home broker sees nothing.
#[tokio::test]
async fn a_remote_machines_server_signs_in_through_its_own_loopback_listener() {
    let m = machines(None).await;
    let status = m
        .send(
            "GET",
            &format!("{MCP_OAUTH_REMOTE_STATUS_PATH}?machine=m2"),
            "",
        )
        .await;
    assert_eq!(status.status(), 200);
    let status: McpOAuthStatusResponse = status.json().await.unwrap();
    assert_eq!(status.connections[0].server, "owner-server");

    let login = m.login("m2", "linear").await;
    assert_eq!(login.status(), 200);
    let login: McpOAuthLoginResponse = login.json().await.unwrap();
    assert!(login.authorization_url.contains("state=owner-state"));
    let redirect = m.owner.redirects.lock().unwrap()[0].clone();
    assert!(is_loopback_callback_uri(&redirect), "{redirect}");
    assert_ne!(redirect, HOME_CALLBACK);
    assert!(m.home.redirects.lock().unwrap().is_empty());
    let port = port_of(&redirect);

    // The home host's own callback never finishes another machine's sign-in.
    let stray = m
        .send(
            "GET",
            "/api/mcp/oauth/callback?state=owner-state&code=elsewhere",
            "",
        )
        .await;
    assert_eq!(stray.status(), 400);
    assert!(m.owner.codes.lock().unwrap().is_empty());

    let (status, page) = browser_get(
        port,
        "/api/mcp/oauth/callback?state=owner-state&code=the-code&iss=x",
    )
    .await
    .unwrap();
    assert_eq!(status, 200, "{page}");
    assert!(page.contains("owner-server"));
    assert_eq!(
        m.owner.codes.lock().unwrap().as_slice(),
        [Some("the-code".to_owned())]
    );

    // Single use: the listener is closing or gone, and a replay never reaches the owner.
    let replay = browser_get(port, "/api/mcp/oauth/callback?state=owner-state&code=again").await;
    assert!(
        matches!(replay, Err(_) | Ok((400, _))),
        "{:?}",
        replay.map(|(status, _)| status)
    );
    assert_eq!(m.owner.codes.lock().unwrap().len(), 1);

    let revoke = m
        .send(
            "POST",
            &format!("{MCP_OAUTH_REMOTE_REVOKE_PATH}?machine=m2"),
            "{\"server\":\"linear\"}",
        )
        .await;
    assert_eq!(revoke.status(), 200);
    assert_eq!(m.owner.revoked.lock().unwrap().as_slice(), ["linear"]);
    assert!(m.home.revoked.lock().unwrap().is_empty());
}

/// At most 8 relayed sign-ins wait for one machine and 32 in all; one more is refused with a
/// structured `too_many_sign_ins` before the owner hears of it, and a sign-out frees its slot.
#[tokio::test]
async fn relayed_sign_ins_are_capped_per_machine_and_in_total() {
    let m = machines_reaching(None, &["m2", "m3", "m4", "m5", "m6"]).await;
    for i in 0..8 {
        assert_eq!(m.login("m2", &format!("s{i}")).await.status(), 200, "s{i}");
    }
    let refused = m.login("m2", "s8").await;
    assert_eq!(refused.status(), 429);
    let body: serde_json::Value = refused.json().await.unwrap();
    assert_eq!(body["error"], "too_many_sign_ins", "{body}");
    assert_eq!(m.owner.redirects.lock().unwrap().len(), 8);

    // A newer sign-in for a waiting server replaces its listener instead of taking a slot.
    assert_eq!(m.login("m2", "s0").await.status(), 200);

    for machine in ["m3", "m4", "m5"] {
        for i in 0..8 {
            assert_eq!(m.login(machine, &format!("s{i}")).await.status(), 200);
        }
    }
    let full = m.login("m6", "s0").await;
    assert_eq!(full.status(), 429);
    let body: serde_json::Value = full.json().await.unwrap();
    assert_eq!(body["error"], "too_many_sign_ins", "{body}");
    assert_eq!(m.owner.redirects.lock().unwrap().len(), 33);

    // Signing out of a waiting server closes its listener and frees the slot.
    let revoke = m
        .send(
            "POST",
            &format!("{MCP_OAUTH_REMOTE_REVOKE_PATH}?machine=m2"),
            "{\"server\":\"s3\"}",
        )
        .await;
    assert_eq!(revoke.status(), 200);
    assert_eq!(m.login("m6", "s0").await.status(), 200);
}

/// The remote routes need the ui token and one valid machine; this host's own id answers locally;
/// an owner without the peer routes (an older GOAT) is `remote_outdated`, never a local answer.
#[tokio::test]
async fn remote_routes_refuse_bad_targets_and_never_fall_back_to_this_host() {
    let m = machines(None).await;
    let no_token = reqwest::Client::new()
        .get(format!(
            "{}{MCP_OAUTH_REMOTE_STATUS_PATH}?machine=m2",
            m.home_origin
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(no_token.status(), 401);
    for query in ["", "?machine=", "?machine=m2&machine=m3", "?machine=..%2Fx"] {
        let resp = m
            .send("GET", &format!("{MCP_OAUTH_REMOTE_STATUS_PATH}{query}"), "")
            .await;
        assert_eq!(resp.status(), 400, "{query}");
    }
    let local: McpOAuthStatusResponse = m
        .send(
            "GET",
            &format!("{MCP_OAUTH_REMOTE_STATUS_PATH}?machine=m1"),
            "",
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(local.connections[0].server, "home-server");
    let unreachable = m
        .send(
            "POST",
            &format!("{MCP_OAUTH_REMOTE_LOGIN_PATH}?machine=m9"),
            "{\"server\":\"linear\"}",
        )
        .await;
    assert_eq!(unreachable.status(), 503);
    assert!(m.home.redirects.lock().unwrap().is_empty());

    let older = machines(Some(Router::new())).await;
    let resp = older
        .send(
            "GET",
            &format!("{MCP_OAUTH_REMOTE_STATUS_PATH}?machine=m2"),
            "",
        )
        .await;
    assert_eq!(resp.status(), 501);
    assert!(resp.text().await.unwrap().contains("remote_outdated"));

    // An owner that refuses this machine (no ManageSettings) is a refusal, not an outdated GOAT.
    let refusing = machines(Some(
        Router::new().fallback(|| async { axum::http::StatusCode::FORBIDDEN }),
    ))
    .await;
    let resp = refusing
        .send(
            "GET",
            &format!("{MCP_OAUTH_REMOTE_STATUS_PATH}?machine=m2"),
            "",
        )
        .await;
    assert_eq!(resp.status(), 403);
    assert!(resp.text().await.unwrap().contains("remote_forbidden"));
}

/// The owner starts a relayed sign-in only toward a loopback callback, so a sign-in answer can
/// never be sent anywhere else.
#[tokio::test]
async fn the_owner_refuses_a_relayed_sign_in_that_returns_elsewhere() {
    let owner = Broker::new("owner");
    let origin = serve(peer_router(owner.clone())).await;
    for redirect in [
        "https://evil.example/api/mcp/oauth/callback",
        "http://localhost:4123/api/mcp/oauth/callback",
        "http://127.0.0.1:4123/elsewhere",
    ] {
        let resp = reqwest::Client::new()
            .post(format!("{origin}{MCP_OAUTH_PEER_LOGIN_PATH}"))
            .header("content-type", "application/json")
            .body(
                serde_json::json!({"login": {"server": "linear"}, "redirectUri": redirect})
                    .to_string(),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "{redirect}");
    }
    assert!(owner.redirects.lock().unwrap().is_empty());
}
