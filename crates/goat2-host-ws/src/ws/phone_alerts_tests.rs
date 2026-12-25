//! Phone alerts on a paired phone's socket (capability phone_alerts/1): the router lists the capability only when it
//! serves the host's alert feed, and forwards each alert once the phone sent set_client_presence.
use super::*;
use futures_util::StreamExt as _;
use goat2_host_ports::push::phone_alerts::{PhoneAlert, PhoneAlertHub};

#[path = "push_seal_tests.rs"]
mod push_seal_tests;

thread_local! {
    /// What [QuietHost] was asked on this test's thread, so a test can wait until the host got that far.
    static THREADS_REPLAYED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static COMMANDS_RUN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct QuietHost {
    dismissals: Arc<goat2_host_kit::notification_dismiss::DismissHub>,
    store: Arc<dyn crate::store::ThreadStore>,
    cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
    thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
}

#[async_trait::async_trait]
impl WsHost for QuietHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }

    fn ui_token(&self) -> String {
        "tok".into()
    }
    fn notification_dismissals(&self) -> Option<crate::api::DismissReceiver> {
        Some(self.dismissals.subscribe())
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
    fn watch_cursor(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> (
        Vec<goat2_contracts::AgentCursorSnapshot>,
        tokio::sync::mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
    ) {
        // A thread subscription asks this after it queued its replay.
        THREADS_REPLAYED.set(THREADS_REPLAYED.get() + 1);
        (Vec::new(), tokio::sync::mpsc::unbounded_channel().1)
    }
    async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
        COMMANDS_RUN.set(COMMANDS_RUN.get() + 1);
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "unused",
        ))
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A verified client's socket on a phone router with these options, and its phone_hello capabilities.
/// Who connects: a same-account browser (owner scopes) or a listed pairing with these scopes.
enum Client {
    Verified,
    Paired(Vec<String>),
}

async fn phone_socket(
    options: WsOptions,
) -> (
    Socket,
    Vec<String>,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
) {
    let (socket, capabilities, server, tmp, _, _) =
        phone_socket_as(options, Client::Verified).await;
    (socket, capabilities, server, tmp)
}

async fn phone_socket_as(
    options: WsOptions,
    who: Client,
) -> (
    Socket,
    Vec<String>,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
    Arc<goat2_host_kit::notification_dismiss::DismissHub>,
    Arc<Phones>,
) {
    let (socket, hello, server, tmp, dismissals, phones) = phone_socket_with(
        options,
        PhoneServices::default(),
        Arc::new(Phones::in_memory()),
        who,
    )
    .await;
    let capabilities = hello["hello"]["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    (socket, capabilities, server, tmp, dismissals, phones)
}

/// The same with these router services, and the whole phone_hello.
async fn phone_socket_with(
    options: WsOptions,
    services: PhoneServices,
    phones: Arc<Phones>,
    who: Client,
) -> (
    Socket,
    serde_json::Value,
    tokio::task::JoinHandle<()>,
    tempfile::TempDir,
    Arc<goat2_host_kit::notification_dismiss::DismissHub>,
    Arc<Phones>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (socket, hello, server, dismissals, phones) =
        phone_socket_on(store, options, services, phones, who).await;
    (socket, hello, server, tmp, dismissals, phones)
}

/// [phone_socket_with] on a store the test has filled.
async fn phone_socket_on(
    store: Arc<dyn crate::store::ThreadStore>,
    options: WsOptions,
    services: PhoneServices,
    phones: Arc<Phones>,
    who: Client,
) -> (
    Socket,
    serde_json::Value,
    tokio::task::JoinHandle<()>,
    Arc<goat2_host_kit::notification_dismiss::DismissHub>,
    Arc<Phones>,
) {
    let dismissals = Arc::new(goat2_host_kit::notification_dismiss::DismissHub::default());
    let host: Arc<dyn WsHost> = Arc::new(QuietHost {
        dismissals: dismissals.clone(),
        store,
        cards_tx: tokio::sync::broadcast::channel(4).0,
        thread_tx: tokio::sync::broadcast::channel(4).0,
    });
    let client = match who {
        Client::Verified => Arc::new(ServiceClient {
            id: "web-acct:0123456789abcdef".into(),
            noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
            account_verified: true,
        }),
        Client::Paired(scopes) => {
            let (id, key) = (
                "bbbbbbbbbbbbbbbbbbbbbbbbbb",
                "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI",
            );
            phones.add_phone_with_grant_for_test(
                id,
                key,
                goat2_contracts::PhoneTrustLevel::Owner,
                scopes,
            );
            Arc::new(ServiceClient {
                id: id.into(),
                noise_pub: key.into(),
                account_verified: false,
            })
        }
    };
    let router =
        phone_router_with_services(host, phones.clone(), PhoneGate::new(), options, services)
            .layer(axum::middleware::from_fn(
                move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                    // The phone socket admits a paired phone as a delivery client (temporary web is the other kind).
                    let client = Arc::new(PhoneDeliveryClient::from((*client).clone()));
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
    (socket, hello, server, dismissals, phones)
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

#[tokio::test]
async fn paired_socket_denies_uncommitted_rosters_and_keeps_remote_thread_reads_remote() {
    use futures_util::SinkExt as _;
    use tokio_tungstenite::tungstenite::Message;

    let (mut socket, _, server, _tmp, _, _) = phone_socket_as(
        WsOptions::default(),
        Client::Paired(vec!["orchestration:read".into()]),
    )
    .await;
    // QuietHost has neither an applied owner nor a dialer. A settings pivot would
    // reach the generic RPC, and falling back to the empty local store would miss
    // the remote_unreachable error from the peer forwarder.
    let machine = json!({"nodeId":"other","name":"Hub"});
    for request in [
        json!({"type":"list_bots","reqId":"list","clientRequestId":"c","machine":machine}),
        json!({"type":"subscribe_thread","subId":"sub","threadId":"chat","machine":machine}),
        json!({"type":"read_page","reqId":"page","threadId":"chat","machine":machine,"before":5,"limit":2}),
    ] {
        socket
            .send(Message::text(request.to_string()))
            .await
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(10), next_frame(&mut socket))
            .await
            .unwrap();
        assert_eq!(reply["reqId"], request["reqId"]);
        assert_eq!(reply["subId"], request["subId"]);
        if request["type"] == "list_bots" {
            assert_eq!(reply["error"]["reason"], "not_authorized");
            assert!(reply.get("value").is_none());
        } else {
            assert_eq!(reply["code"], "remote_unreachable");
        }
    }
    server.abort();
}

fn alert(event_id: &str) -> PhoneAlert {
    PhoneAlert {
        event_id: event_id.into(),
        kind: goat2_contracts::PhoneAlertKind::NeedsYou,
        thread_id: goat2_contracts::ThreadId::from("t1"),
        bot_id: Some("main".into()),
        request_id: Some("req_1".into()),
        shown: goat2_host_ports::push::content::ShownAlert {
            title: Some("Release".into()),
            body: Some("Approve the deploy to staging?".into()),
            detail: Some(goat2_contracts::PhoneAlertDetail::Approval),
            body_cut: true,
            ..Default::default()
        },
        via_push: false,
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
    // set_client_presence has no answer: the forwarder it starts subscribes to the hub; publish once it has.
    tokio::time::timeout(Duration::from_secs(10), async {
        while hub.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    hub.publish(alert("evt_1"));
    let frame = tokio::time::timeout(Duration::from_secs(10), next_frame(&mut socket))
        .await
        .unwrap();
    assert_eq!(frame["type"], "phone_alert", "{frame}");
    assert_eq!(frame["eventId"], "evt_1");
    assert_eq!(frame["kind"], "needs_you");
    assert_eq!(frame["threadId"], "t1");
    assert_eq!(frame["botId"], "main");
    assert_eq!(frame["requestId"], "req_1");
    assert_eq!(frame["preview"], "Approve the deploy to staging?");
    assert_eq!(frame["title"], "Release");
    assert_eq!(frame["detail"], "approval");
    assert_eq!(frame["bodyCut"], true);
    assert_eq!(frame["viaPush"], false);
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

#[tokio::test]
async fn phone_hello_advertises_client_ws_zstd_and_dict_hash_when_enabled() {
    let (_socket, capabilities, server, _tmp) = phone_socket(WsOptions::default()).await;
    assert!(
        capabilities
            .iter()
            .any(|c| c == goat2_contracts::CLIENT_WS_ZSTD_CAP),
        "default phone_hello must advertise client_ws.zstd/1: {capabilities:?}"
    );
    assert!(
        capabilities
            .iter()
            .any(|c| c == goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP),
        "default phone_hello must advertise pinned dict:<sha256-16>: {capabilities:?}"
    );
    server.abort();

    let (_socket, off_caps, off_server, _tmp2) = phone_socket(WsOptions {
        client_ws_zstd: false,
        ..WsOptions::default()
    })
    .await;
    assert!(
        !off_caps
            .iter()
            .any(|c| c == goat2_contracts::CLIENT_WS_ZSTD_CAP),
        "disabled client_ws_zstd must not advertise capability: {off_caps:?}"
    );
    assert!(
        !off_caps
            .iter()
            .any(|c| c == goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP),
        "disabled client_ws_zstd must not advertise dict token: {off_caps:?}"
    );
    off_server.abort();
}

async fn send_presence(socket: &mut Socket) {
    use futures_util::SinkExt as _;
    socket
        .send(tokio_tungstenite::tungstenite::Message::text(
            json!({"type": "set_client_presence", "seq": 1, "deviceKind": "mobile", "focused": true,
                   "visible": true, "activeThreadIds": [], "voiceActive": false, "bannersDeliverable": true})
            .to_string(),
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_pairing_that_may_not_read_orchestration_never_gets_alerts() {
    let hub = PhoneAlertHub::default();
    let (mut socket, _, server, _tmp, dismissals, _) = phone_socket_as(
        WsOptions {
            phone_alerts: Some(hub.clone()),
            ..WsOptions::default()
        },
        Client::Paired(vec!["settings:read".into()]),
    )
    .await;
    send_presence(&mut socket).await;
    // The connection still gets its dismissals: wait for that forwarder, then publish an alert and a dismissal.
    tokio::time::timeout(Duration::from_secs(10), async {
        while dismissals.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    hub.publish(alert("evt_hidden"));
    dismissals.emit(
        &goat2_contracts::ThreadId::from("t1"),
        None,
        goat2_contracts::NotificationDismissReason::ThreadRead,
        0,
        None,
    );
    let frame = tokio::time::timeout(Duration::from_secs(10), next_frame(&mut socket))
        .await
        .unwrap();
    assert_eq!(frame["type"], "notification_dismissed", "{frame}");
    server.abort();
}

#[tokio::test]
async fn an_alert_always_reaches_the_phone_before_a_dismissal_sent_after_it() {
    let hub = PhoneAlertHub::default();
    let (mut socket, _, server, _tmp, dismissals, _) = phone_socket_as(
        WsOptions {
            phone_alerts: Some(hub.clone()),
            ..WsOptions::default()
        },
        Client::Paired(vec!["orchestration:read".into()]),
    )
    .await;
    send_presence(&mut socket).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while hub.receiver_count() == 0 || dismissals.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // The ask is answered on the desktop right after the host let its alert through.
    for n in 0..20 {
        hub.publish(alert(&format!("evt_{n}")));
        dismissals.emit(
            &goat2_contracts::ThreadId::from("t1"),
            Some(goat2_contracts::RequestId::from("req_1")),
            goat2_contracts::NotificationDismissReason::RequestResolved,
            0,
            None,
        );
    }
    // A dismissal never overtakes the alert the host let through before it.
    let (mut alerts, mut dismissed) = (0, 0);
    for _ in 0..40 {
        let frame = tokio::time::timeout(Duration::from_secs(10), next_frame(&mut socket))
            .await
            .unwrap();
        match frame["type"].as_str() {
            Some("phone_alert") => {
                assert_eq!(frame["eventId"], format!("evt_{alerts}"));
                alerts += 1;
            }
            Some("notification_dismissed") => dismissed += 1,
            other => panic!("unexpected frame {other:?}: {frame}"),
        }
        assert!(
            dismissed <= alerts,
            "a dismissal overtook its alert ({dismissed} > {alerts})"
        );
    }
    assert_eq!((alerts, dismissed), (20, 20));
    server.abort();
}

#[tokio::test]
async fn a_pairing_granted_read_access_after_it_connected_starts_getting_alerts() {
    let hub = PhoneAlertHub::default();
    let (mut socket, _, server, _tmp, _dismissals, phones) = phone_socket_as(
        WsOptions {
            phone_alerts: Some(hub.clone()),
            ..WsOptions::default()
        },
        Client::Paired(vec!["settings:read".into()]),
    )
    .await;
    send_presence(&mut socket).await;
    // The phone's alert reader is in place even before the grant allows it to read.
    tokio::time::timeout(Duration::from_secs(10), async {
        while hub.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    phones.add_phone_with_grant_for_test(
        "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI",
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:read".into()],
    );
    hub.publish(alert("evt_after_grant"));
    let frame = tokio::time::timeout(Duration::from_secs(10), next_frame(&mut socket))
        .await
        .unwrap();
    assert_eq!(frame["type"], "phone_alert", "{frame}");
    assert_eq!(frame["eventId"], "evt_after_grant");
    server.abort();
}

#[path = "phone_flow_tests.rs"]
mod phone_flow;
