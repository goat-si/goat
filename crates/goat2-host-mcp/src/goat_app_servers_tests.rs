use std::net::SocketAddr;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};

use super::*;
use crate::oauth::net_guard::Resolve;

const BEARER: &str = "canary-of-the-bridge";

/// A server that keeps sessions. The name of a tool says what it does with the call.
#[derive(Default)]
struct Fake {
    /// Each request: the tool of a call, else its method, and the session it names.
    asked: Mutex<Vec<String>>,
    opened: AtomicU64,
    /// Where "away" sends a client.
    away: String,
}

impl Fake {
    fn asked(&self) -> String {
        std::mem::take(&mut *self.asked.lock().unwrap()).join(", ")
    }
}

async fn handle(State(fake): State<Arc<Fake>>, headers: HeaderMap, body: String) -> Response {
    let header = |name: &str| headers.get(name).map_or("", |v| v.to_str().unwrap());
    let (sent, session) = (header("authorization"), header("mcp-session-id"));
    if !sent.starts_with("Bearer canary-") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let asked: Value = serde_json::from_str(&body).unwrap();
    let method = asked["method"].as_str().unwrap();
    let tool = asked["params"]["name"].as_str().unwrap_or(method);
    let line = format!("{tool} {session}").trim_end().to_owned();
    fake.asked.lock().unwrap().push(line);
    let answer = |result: Value| json!({"jsonrpc": "2.0", "id": asked["id"], "result": result});
    let stream = |events: String| ([("content-type", "text/event-stream")], events);
    match (method, tool) {
        ("initialize", _) => {
            let session = format!("s-{}", fake.opened.fetch_add(1, Ordering::Relaxed) + 1);
            let hello = answer(json!({"protocolVersion": "2025-06-18"}));
            ([("mcp-session-id", session)], axum::Json(hello)).into_response()
        }
        ("notifications/initialized", _) => StatusCode::ACCEPTED.into_response(),
        (_, "echo") => {
            let said = json!({"content": [{"type": "text", "text": sent}]});
            let news = json!({"jsonrpc": "2.0", "method": "notifications/progress"});
            stream(format!("data: {news}\n\ndata: {}\n\n", answer(said))).into_response()
        }
        (_, "fail") => {
            let error = json!({"code": 1, "message": format!("no {sent}")});
            let refused = json!({"jsonrpc": "2.0", "id": asked["id"], "error": error});
            axum::Json(refused).into_response()
        }
        (_, "forget") if session != "s-1" => axum::Json(answer(json!({}))).into_response(),
        (_, "forget" | "gone") => StatusCode::NOT_FOUND.into_response(),
        (_, "forgotten") => StatusCode::BAD_REQUEST.into_response(),
        (_, "empty") => axum::Json(json!({"jsonrpc": "2.0", "id": asked["id"]})).into_response(),
        (_, "word") => axum::Json(answer(json!("done"))).into_response(),
        (_, "lost") => stream("data: {}\n\n".into()).into_response(),
        (_, "away") => {
            let to = [("location", fake.away.clone())];
            (StatusCode::TEMPORARY_REDIRECT, to).into_response()
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn serve(fake: Arc<Fake>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let routes = axum::Router::new().route("/mcp", axum::routing::post(handle));
    let routes = routes.with_state(fake);
    tokio::spawn(async move { axum::serve(listener, routes).await });
    url
}

/// One session carries the calls of an app until its server ends it or its secret changes. No answer holds the secret,
/// nothing is followed to another address, and a call that may have run is not sent again.
#[tokio::test]
async fn an_app_talks_to_its_server_in_one_session() {
    let elsewhere = Arc::new(Fake::default());
    let away = serve(elsewhere.clone()).await;
    let fake = Arc::new(Fake {
        away,
        ..Fake::default()
    });
    let url = serve(fake.clone()).await;
    let servers = GoatAppServers::default();
    let call = async |bearer: &str, tool: &str| {
        let server = RemoteServer {
            app_id: "bridge".into(),
            url: url.clone(),
            on_this_computer: true,
            bearer: SecretPlaintext::new(bearer),
        };
        let call = json!({"name": tool, "arguments": {}});
        servers.request(&server, "tools/call", call).await
    };
    let opened = |n: u8| format!("initialize, notifications/initialized s-{n}");
    let echo = call(BEARER, "echo").await.unwrap();
    assert_eq!(echo["content"][0]["text"], "Bearer [REDACTED]");
    let refused = RemoteError::Refused("no Bearer [REDACTED]".into());
    assert_eq!(call(BEARER, "fail").await, Err(refused));
    let asked = format!("{}, echo s-1, fail s-1", opened(1));
    assert_eq!(fake.asked(), asked);

    // The server has ended the session, so nobody has looked at the call yet. That is tried once more.
    assert_eq!(call(BEARER, "forget").await, Ok(json!({})));
    let asked = format!("forget s-1, {}, forget s-2", opened(2));
    assert_eq!(fake.asked(), asked);
    let gone = Err(RemoteError::Protocol("HTTP 404".into()));
    assert_eq!(call(BEARER, "gone").await, gone);
    let asked = format!("gone s-2, {}, gone s-3", opened(3));
    assert_eq!(fake.asked(), asked);

    // The last one is how many servers answer about a session they have forgotten.
    for tool in ["empty", "word", "lost", "busy", "away", "forgotten"] {
        let failed = call(BEARER, tool).await.unwrap_err();
        assert!(matches!(failed, RemoteError::Protocol(_)), "{failed:?}");
        assert_eq!(fake.asked(), format!("{tool} s-3"));
    }
    assert_eq!(elsewhere.asked(), "");

    assert!(call(BEARER, "echo").await.is_ok());
    assert_eq!(fake.asked(), format!("{}, echo s-4", opened(4)));

    assert!(call("canary-after-it", "echo").await.is_ok());
    assert_eq!(fake.asked(), format!("{}, echo s-5", opened(5)));
    let refused = call("another", "echo").await;
    assert_eq!(refused, Err(RemoteError::Unauthorized));
}

struct Names;

#[async_trait]
impl Resolve for Names {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        let found: &[&str] = match host {
            "inside.example" => &["10.0.0.7"],
            "cloud.example" => &["169.254.169.254"],
            "here.example" | "localhost" => &["127.0.0.1"],
            "both.example" => &["93.184.215.14", "127.0.0.1"],
            _ => return Err(std::io::ErrorKind::NotFound.into()),
        };
        let at = |ip: &&str| SocketAddr::new(ip.parse().unwrap(), port);
        Ok(found.iter().map(at).collect())
    }
}

/// A name of the internet that leads into this network or to this computer gets no secret, and only the owner's own
/// word opens this computer.
#[tokio::test]
async fn a_server_is_called_only_where_the_owner_may_mean_it() {
    let servers = GoatAppServers::new(NetGuard::new(Arc::new(Names)));
    let private = "it leads to a private network, to this computer or to nobody";
    let private = RemoteError::Address(private);
    let plain = RemoteError::Address("it is not encrypted");
    let nowhere = RemoteError::Unreachable;
    for (url, on_this_computer, refused) in [
        ("https://inside.example/mcp", false, &private),
        ("https://inside.example/mcp", true, &private),
        ("https://cloud.example/mcp", true, &private),
        ("https://here.example/mcp", false, &private),
        ("https://both.example/mcp", false, &private),
        ("https://192.168.0.9/mcp", true, &private),
        ("http://127.0.0.1:9/mcp", false, &private),
        ("http://93.184.215.14/mcp", false, &plain),
        ("https://nowhere.example/mcp", false, &nowhere),
    ] {
        let server = RemoteServer {
            app_id: "bridge".into(),
            url: url.into(),
            on_this_computer,
            bearer: SecretPlaintext::new(BEARER),
        };
        let asked = servers.request(&server, "tools/list", json!({})).await;
        assert_eq!(asked.as_ref(), Err(refused), "{url} {on_this_computer}");
    }
}
