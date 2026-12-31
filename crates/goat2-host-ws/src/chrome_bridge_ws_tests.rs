use super::*;

use goat2_contracts::{BotProfile, MachineRef};
use tungstenite::client::IntoClientRequest as _;

use crate::api::{Command, CommandReply};
use crate::http_guard::HttpGuardConfig;

const EXTENSION: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";

struct StubHost(Arc<dyn goat2_host_store::ThreadStore>);

#[async_trait::async_trait]
impl WsHost for StubHost {
    crate::empty_status_feeds!();
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn ui_token(&self) -> String {
        "token".into()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.0.clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    crate::empty_thread_feeds!();
    crate::no_running_items!();
    fn this_machine(&self) -> Option<MachineRef> {
        Some(MachineRef {
            node_id: "here".into(),
            name: "Here".into(),
        })
    }
    async fn command(&self, _: Command) -> CommandReply {
        unreachable!()
    }
}

/// The settings route on a data folder of its own, with a carrier port that was free a moment ago.
pub(super) struct Served {
    url: String,
    port: u16,
    task: JoinHandle<()>,
}

pub(super) async fn serve(data_dir: &std::path::Path, port: Option<u16>) -> Served {
    let free = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let port = port.unwrap_or_else(free);
    let (store, _) = goat2_host_store::LaneAStore::open(data_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let guard = HttpGuard::new(HttpGuardConfig::for_server(Some(address.port())));
    let router = router_on(
        Arc::new(StubHost(Arc::new(store))),
        data_dir.into(),
        "token".into(),
        guard,
        port,
    );
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Served {
        url: format!("http://{address}/api/browser/chrome-bridge/ws"),
        port,
        task,
    }
}

impl Served {
    pub(super) async fn ask(
        &self,
        query: &str,
        token: &str,
        action: Option<Value>,
    ) -> (u16, Value) {
        let client = reqwest::Client::new();
        let url = format!("{}{query}", self.url);
        let request = match action {
            Some(action) => client.post(url).json(&action),
            None => client.get(url),
        };
        let answer = request.bearer_auth(token).send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    pub(super) async fn act(&self, action: &str) -> Value {
        let (status, body) = self
            .ask("", "token", Some(json!({ "action": action })))
            .await;
        assert_eq!(status, 200, "{body}");
        body
    }

    /// The HTTP status of an upgrade, and the close code after one unusable message.
    async fn dial(&self, origins: &[&str], protocol: &str, path: &str) -> (u16, Option<u16>) {
        let mut request = format!("ws://127.0.0.1:{}{path}", self.port)
            .into_client_request()
            .unwrap();
        for origin in origins {
            request
                .headers_mut()
                .append(header::ORIGIN, origin.parse().unwrap());
        }
        request
            .headers_mut()
            .insert(header::SEC_WEBSOCKET_PROTOCOL, protocol.parse().unwrap());
        let mut socket = match tokio_tungstenite::connect_async(request).await {
            Ok((socket, _)) => socket,
            Err(tungstenite::Error::Http(refused)) => return (refused.status().as_u16(), None),
            Err(_) => return (0, None),
        };
        socket
            .send(Message::Binary(vec![0xff].into()))
            .await
            .unwrap();
        match socket.next().await {
            Some(Ok(Message::Close(Some(frame)))) => (101, Some(frame.code.into())),
            other => panic!("expected a close: {other:?}"),
        }
    }
}

#[tokio::test]
async fn the_port_is_open_only_while_on_and_only_for_extensions() {
    let dir = tempfile::tempdir().unwrap();
    let first = serve(dir.path(), None).await;
    let good = (&[EXTENSION][..], PROTOCOL, PATH);
    let (_, status) = first.ask("", "token", None).await;
    assert_eq!(
        (&status["enabled"], &status["listening"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(first.dial(good.0, good.1, good.2).await, (0, None));
    assert_eq!(
        first
            .ask("", "token", Some(json!({ "action": "pair" })))
            .await
            .0,
        409
    );

    assert_eq!(first.act("enable").await["listening"], true);
    assert_eq!(first.dial(good.0, good.1, good.2).await, (101, Some(4400)));
    let slash = format!("{EXTENSION}/");
    for (origins, protocol, path) in [
        (&["https://example.com"][..], PROTOCOL, PATH),
        (&[], PROTOCOL, PATH),
        (&[EXTENSION, "https://example.com"], PROTOCOL, PATH),
        (&[slash.as_str()], PROTOCOL, PATH),
        (&[EXTENSION], "goat2-chrome.0", PATH),
        (&[EXTENSION], PROTOCOL, "/"),
    ] {
        assert_eq!(
            first.dial(origins, protocol, path).await,
            (403, None),
            "{origins:?} {protocol} {path}"
        );
    }
    let paired = first.act("pair").await;
    let code = paired["pairing"]["code"].as_str().map(str::len);
    assert_eq!((code, &paired["codeWaits"]), (Some(6), &json!(true)));
    assert_eq!(first.act("enable").await["codeWaits"], true);

    // A restart listens again without a person, and turning off frees the port.
    let port = first.port;
    first.task.abort();
    assert!(first.task.await.unwrap_err().is_cancelled());
    while std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
        tokio::task::yield_now().await;
    }
    let second = serve(dir.path(), Some(port)).await;
    assert_eq!(second.dial(good.0, good.1, good.2).await, (101, Some(4400)));
    assert_eq!(second.act("disable").await["listening"], false);
    assert_eq!(second.dial(good.0, good.1, good.2).await, (0, None));
}

#[tokio::test]
async fn only_this_machines_window_changes_it_and_a_problem_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let served = serve(dir.path(), Some(taken.local_addr().unwrap().port())).await;
    let enable = || Some(json!({ "action": "enable" }));
    assert_eq!(served.ask("", "wrong", enable()).await.0, 401);
    let (status, body) = served.ask("?machine=there", "token", enable()).await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (501, &json!("local_only"))
    );
    assert_eq!(served.ask("", "token", None).await.1["enabled"], false);
    let blocked = served.act("enable").await;
    assert_eq!(blocked["listening"], false);
    assert!(blocked["error"].is_string());
    drop(taken);
    let opened = async { while served.ask("", "token", None).await.1["listening"] != true {} };
    tokio::time::timeout(Duration::from_secs(20), opened)
        .await
        .expect("the freed port is taken up");

    let broken = tempfile::tempdir().unwrap();
    let folder = broken.path().join("chrome-bridge");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("ws.json"), "{").unwrap();
    let (status, body) = serve(broken.path(), None)
        .await
        .ask("", "token", enable())
        .await;
    assert_eq!(
        (status, &body["error"]["code"]),
        (500, &json!("settings_unreadable"))
    );
}
