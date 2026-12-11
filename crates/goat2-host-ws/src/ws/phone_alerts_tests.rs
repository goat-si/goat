//! Phone alerts on a paired phone's socket (capability phone_alerts/1): the router lists the capability only when it
//! serves the host's alert feed, and forwards each alert once the phone sent set_client_presence.
use super::*;
use futures_util::StreamExt as _;
use goat2_host_ports::push::phone_alerts::{PhoneAlert, PhoneAlertHub};

struct QuietHost {
    store: Arc<dyn crate::store::ThreadStore>,
    cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
    thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
}

#[async_trait::async_trait]
impl WsHost for QuietHost {
    fn ui_token(&self) -> String {
        "tok".into()
    }
    fn this_machine(&self) -> Option<goat2_contracts::MachineRef> {
        Some(goat2_contracts::MachineRef {
            node_id: "bta2tvttcvlybk73uxfzckcji4".into(),
            name: "mbp-hub".into(),
        })
    }
    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
        self.cards_tx.subscribe()
    }
    fn watch_thread(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        (self.thread_tx.subscribe(), Vec::new())
    }
    fn live_streams(
        &self,
        _id: &goat2_contracts::ThreadId,
        _streams: &[u64],
    ) -> std::collections::HashSet<u64> {
        std::collections::HashSet::new()
    }
    fn running_items(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _id: &goat2_contracts::ThreadId,
        _item: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "unused",
        ))
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A verified client's socket on a phone router with these options, and its phone_hello capabilities.
async fn phone_socket(
    options: WsOptions,
) -> (
    Socket,
    Vec<String>,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
) {
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let host: Arc<dyn WsHost> = Arc::new(QuietHost {
        store,
        cards_tx: tokio::sync::broadcast::channel(4).0,
        thread_tx: tokio::sync::broadcast::channel(4).0,
    });
    let client = Arc::new(ServiceClient {
        id: "web-acct:0123456789abcdef".into(),
        noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
        account_verified: true,
    });
    let router = phone_router(
        host,
        Arc::new(Phones::in_memory()),
        PhoneGate::new(),
        options,
    )
    .layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let client = client.clone();
            async move {
                req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                next.run(req).await
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let hello: serde_json::Value =
        serde_json::from_str(&socket.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(hello["type"], "phone_hello");
    let capabilities = hello["hello"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    (socket, capabilities, server, tmp)
}

/// The next frame that is not a ping.
async fn next_frame(socket: &mut Socket) -> serde_json::Value {
    loop {
        let message = socket.next().await.unwrap().unwrap();
        let Ok(text) = message.into_text() else {
            continue;
        };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["type"] != "ping" {
            return value;
        }
    }
}

fn alert(event_id: &str) -> PhoneAlert {
    PhoneAlert {
        event_id: event_id.into(),
        kind: goat2_contracts::PhoneAlertKind::NeedsYou,
        thread_id: goat2_contracts::ThreadId::from("t1"),
        bot_id: Some("main".into()),
        request_id: Some("req_1".into()),
        pushed: false,
    }
}

#[tokio::test]
async fn a_phone_gets_the_hosts_alerts_once_it_sent_presence() {
    let hub = PhoneAlertHub::default();
    let (mut socket, capabilities, server, _tmp) = phone_socket(WsOptions {
        phone_alerts: Some(hub.clone()),
        ..WsOptions::default()
    })
    .await;
    assert!(
        capabilities
            .iter()
            .any(|c| c == goat2_contracts::PHONE_ALERTS_CAPABILITY),
        "{capabilities:?}"
    );
    // Nothing before presence: no forwarder runs yet, so an alert now reaches no one.
    hub.publish(alert("evt_before"));
    use futures_util::SinkExt as _;
    socket
        .send(tokio_tungstenite::tungstenite::Message::text(
            json!({"type": "set_client_presence", "seq": 1, "deviceKind": "mobile", "focused": true,
                   "visible": true, "activeThreadIds": [], "voiceActive": false, "bannersDeliverable": true})
            .to_string(),
        ))
        .await
        .unwrap();
    // set_client_presence has no answer: publish until the forwarder it starts delivers one (bounded).
    let publisher = {
        let hub = hub.clone();
        tokio::spawn(async move {
            for _ in 0..200 {
                hub.publish(alert("evt_1"));
                tokio::task::yield_now().await;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    };
    let frame = tokio::time::timeout(Duration::from_secs(10), next_frame(&mut socket))
        .await
        .unwrap();
    publisher.abort();
    assert_eq!(frame["type"], "phone_alert", "{frame}");
    assert_eq!(frame["eventId"], "evt_1");
    assert_eq!(frame["kind"], "needs_you");
    assert_eq!(frame["threadId"], "t1");
    assert_eq!(frame["botId"], "main");
    assert_eq!(frame["requestId"], "req_1");
    assert_eq!(frame["pushed"], false);
    assert!(frame.get("subId").is_none());
    server.abort();
}

#[tokio::test]
async fn a_router_without_the_feed_neither_lists_the_capability_nor_sends_alerts() {
    let (_socket, capabilities, server, _tmp) = phone_socket(WsOptions::default()).await;
    assert!(
        !capabilities
            .iter()
            .any(|c| c == goat2_contracts::PHONE_ALERTS_CAPABILITY),
        "{capabilities:?}"
    );
    server.abort();
}
