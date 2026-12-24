//! A person answers a request of a thread on another machine from a phone paired only to a hub: the phone reads the
//! hub's Inbox, opens the thread through the hub, and its answer runs on the owner. A phone, a hub or a request that
//! may not do that is refused, and the owner's request stays open.

use goat2_contracts::{Epoch, RequestKind, RequestOpened, RequestOutcome};
use goat2_host::engine::EngineEvent;
use goat2_host::phones::Phones;
use goat2_host::ws::phone::{
    PhoneDeliveryClient, PhoneGate, PhoneServices, phone_router_with_services,
    serve_phones_and_temp_web,
};
use goat2_mesh::pen::{ServiceClient, ServiceTempWeb};
use goat2_mesh::remote::Feed;

use super::*;

// Pen phone ids: 26 characters of a-z and 2-7 (phone_hello refuses any other).
const OWNER_PHONE: (&str, &str) = ("aaaaaaaaaaaaaaaaaaaaaaaaaa", "key-owner");
const READER_PHONE: (&str, &str) = ("bbbbbbbbbbbbbbbbbbbbbbbbbb", "key-reader");

pub(super) fn paired((id, key): (&str, &str)) -> PhoneDeliveryClient {
    PhoneDeliveryClient::Client(ServiceClient {
        id: id.into(),
        noise_pub: key.into(),
        account_verified: false,
    })
}

fn temporary_web() -> PhoneDeliveryClient {
    PhoneDeliveryClient::TemporaryWeb(ServiceTempWeb {
        session_id: "tws_b27_phone_answers".into(),
        // A Noise key is 43 characters of base64.
        noise_pub: "V".repeat(43),
        origin: "https://web.trygoat.ai".into(),
        expires_at_ms: u64::MAX / 2,
        idle_timeout_ms: 600_000,
        approver_phone_id: OWNER_PHONE.0.into(),
    })
}

/// The paired-phone router of one host, reached over loopback TCP instead of a Pen session.
pub(super) struct PhoneDoor {
    streams: mpsc::Sender<(PeerIo, PhoneDeliveryClient)>,
    server: tokio::task::JoinHandle<()>,
}

impl PhoneDoor {
    fn open(host: Arc<dyn WsHost>) -> Self {
        let phones = Arc::new(Phones::in_memory());
        phones.add_phone_for_test(OWNER_PHONE.0, OWNER_PHONE.1);
        phones.add_phone_with_grant_for_test(
            READER_PHONE.0,
            READER_PHONE.1,
            goat2_contracts::PhoneTrustLevel::Owner,
            vec!["orchestration:read".into()],
        );
        Self::open_for(host, phones)
    }

    pub(super) fn open_for(host: Arc<dyn WsHost>, phones: Arc<Phones>) -> Self {
        let (streams, rx) = mpsc::channel(8);
        let server = tokio::spawn(serve_phones_and_temp_web(
            rx,
            phone_router_with_services(
                host,
                phones,
                PhoneGate::new(),
                WsOptions::default(),
                PhoneServices::default(),
            ),
        ));
        Self { streams, server }
    }

    pub(super) async fn connect(&self, client: PhoneDeliveryClient) -> UiSocket {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let streams = self.streams.clone();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            streams
                .send((peer_io(Vec::new(), tcp), client))
                .await
                .unwrap();
        });
        let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
        assert_eq!(receive(&mut ws).await["type"], "phone_hello");
        ws
    }
}

impl Drop for PhoneDoor {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// Machine A is the hub the phone is paired to, machine B owns the threads.
struct HubPhone {
    mesh: Mesh,
    door: PhoneDoor,
    owner_cards: Feed,
}

impl HubPhone {
    async fn new() -> Self {
        let mesh = Mesh::new().await;
        let hub = BoundHost {
            fleet_machines: mesh.fleet_machines.clone(),
            cards: mesh.cards.clone(),
            host: mesh.a.host.clone(),
            binding: Mutex::new(None),
            child_machines: Mutex::new(Vec::new()),
            artifact_subscribed: tokio::sync::Notify::new(),
            tamper_artifact: std::sync::atomic::AtomicBool::new(false),
        };
        let owner_cards = mesh
            .cards
            .attach(serde_json::from_value(json!({"nodeId":"device-b","name":"B"})).unwrap())
            .unwrap();
        Self {
            door: PhoneDoor::open(Arc::new(hub)),
            mesh,
            owner_cards,
        }
    }

    /// The hub receives the owner's card as it is now.
    fn sync_card(&mut self, id: &ThreadId) {
        let card = self.mesh.b.host.store().card(id).unwrap();
        // The card says nothing but what its JSON carries between machines.
        let card: goat2_contracts::ThreadCard =
            serde_json::from_value(serde_json::to_value(&card).unwrap()).unwrap();
        let seq = card.card_seq;
        self.owner_cards.apply(|p| {
            let mut out = p.changed(card);
            out.extend(p.caught_up(Epoch::new("owner-cards"), seq));
            (out, ())
        });
    }

    fn is_open(&self, id: &ThreadId, request: &str) -> bool {
        let fold = self.mesh.b.host.store().fold(id).unwrap();
        fold.open_requests
            .iter()
            .any(|r| r.request_id.as_str() == request)
    }

    /// The hub keeps no copy of the thread, and its Inbox drops the item once the owner's card does.
    async fn answered(&mut self, ws: &mut UiSocket, id: &ThreadId, request: &str) {
        assert!(!self.is_open(id, request), "{request} is still open");
        assert!(self.mesh.a.host.store().card(id).is_none());
        self.sync_card(id);
        loop {
            let frame = receive(ws).await;
            if frame["type"] == "inbox" && remote_item(&frame, id).is_none() {
                return;
            }
        }
    }

    async fn close(self) {
        drop(self.door);
        self.mesh.close().await;
    }
}

fn remote_item(frame: &Value, id: &ThreadId) -> Option<Value> {
    frame["items"]
        .as_array()?
        .iter()
        .find(|i| i["machine"]["nodeId"] == "device-b" && i["from"]["threadId"] == id.as_str())
        .cloned()
}

/// The hub's Inbox item for `id`, once it is of `kind`.
async fn inbox_item(ws: &mut UiSocket, id: &ThreadId, kind: &str) -> Value {
    loop {
        let frame = receive(ws).await;
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["type"] == "inbox"
            && let Some(item) = remote_item(&frame, id)
            && item["kind"] == kind
        {
            return item;
        }
    }
}

/// Everything the phone reads when it opens the thread through the hub.
async fn opened_thread(ws: &mut UiSocket, id: &ThreadId, sub: &str) -> String {
    send(
        ws,
        json!({"type":"subscribe_thread","subId":sub,"threadId":id,"machine":remote()}),
    )
    .await;
    let mut seen = String::new();
    loop {
        let frame = receive(ws).await;
        assert_ne!(frame["type"], "error", "{frame}");
        if frame["subId"] == sub {
            seen.push_str(&frame.to_string());
        }
        if frame["type"] == "thread_caught_up" && frame["subId"] == sub {
            send(ws, json!({"type":"unsubscribe","subId":sub})).await;
            return seen;
        }
    }
}

fn resolve(key: &str, id: &ThreadId, request: &str, answer: Value) -> Value {
    let mut frame = json!({"type":"resolve_request","reqId":key,"clientRequestId":key,"threadId":id,"requestId":request,"machine":remote()});
    for (field, value) in answer.as_object().unwrap() {
        frame[field] = value.clone();
    }
    frame
}

/// A request an agent of the owner's thread opened, as the host writes it.
fn ask(host: &Host, id: &ThreadId, request: &str, kind: RequestKind, extra: Value) {
    let mut opened = json!({
        "requestId": request, "runId": null, "itemId": null, "kind": kind,
        "summary": format!("{request} needs the person"), "origin": "agent",
        "openedAt": "2026-12-23T10:00:00Z",
    });
    for (field, value) in extra.as_object().unwrap() {
        opened[field] = value.clone();
    }
    let opened: RequestOpened = serde_json::from_value(opened).unwrap();
    host.store()
        .append(id, vec![LogEvent::RequestOpened(opened)])
        .unwrap();
}

fn resolution(host: &Host, id: &ThreadId, request: &str) -> goat2_contracts::RequestResolved {
    host.store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RequestResolved(done) if done.request_id.as_str() == request => Some(done),
            _ => None,
        })
        .expect("resolved on the owner")
}

/// A thread of the owner whose engine could not start, and its resend request.
async fn failed_start(mesh: &Mesh, key: &str) -> (ThreadId, String) {
    mesh.b.fake.set_script(FakeScript {
        fail_start: Some("engine missing".into()),
        auto_finish: false,
        ..FakeScript::default()
    });
    let id = mesh
        .b
        .host
        .command(
            serde_json::from_value(json!({
                "type":"start_thread","reqId":key,"clientRequestId":key,"kind":"user","title":key,
                "modelSelection":{"instanceId":"codex","model":"test-model"},
                "cwd":"/tmp","text":"land the train",
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let request = until("resend hold", || {
        let fold = mesh.b.host.store().fold(&id)?;
        fold.open_requests
            .iter()
            .find(|r| r.kind == RequestKind::Resend)
            .map(|r| r.request_id.as_str().to_owned())
    })
    .await;
    mesh.b.fake.set_script(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    (id, request)
}

/// The phone builds people already run answer a relayed Resend or Drop from the Inbox item alone: it names its request
/// and is not truncated.
#[tokio::test]
async fn a_phone_answers_resend_and_drop_from_the_hub_s_inbox_item() {
    let mut hub = HubPhone::new().await;
    let mut ws = hub.door.connect(paired(OWNER_PHONE)).await;
    send(&mut ws, json!({"type":"subscribe_inbox","subId":"inbox"})).await;
    for outcome in ["resend", "dropped"] {
        let (id, request) = failed_start(&hub.mesh, &format!("start-{outcome}")).await;
        hub.sync_card(&id);
        let item = inbox_item(&mut ws, &id, "resend").await;
        assert_eq!(item["id"], format!("pending:{id}:{request}"));
        assert_ne!(item["truncated"], true, "{item}");
        let pending = &item["pending"];
        assert_eq!(pending["requestId"], request.as_str(), "{item}");
        send(
            &mut ws,
            json!({
                "type":"resolve_request","reqId":outcome,"clientRequestId":outcome,"outcome":outcome,
                "threadId":pending["threadId"],"requestId":pending["requestId"],"machine":item["machine"],
            }),
        )
        .await;
        let answer = command_result(&mut ws, outcome).await;
        assert_eq!(answer["ok"], true, "{answer}");
        hub.answered(&mut ws, &id, &request).await;
        let expected = if outcome == "resend" {
            until("the owner's engine started", || {
                hub.mesh.b.fake.active_turn(&id)
            })
            .await;
            RequestOutcome::Resend
        } else {
            assert!(hub.mesh.b.fake.active_turn(&id).is_none());
            RequestOutcome::Dropped
        };
        assert_eq!(
            resolution(&hub.mesh.b.host, &id, &request).outcome,
            expected
        );
    }
    drop(ws);
    hub.close().await;
}

/// Informed approval: the Inbox item names the request but never holds what is asked. The phone reads that from the
/// thread, through the hub, and answers the request the item named.
#[tokio::test]
async fn a_phone_answers_a_question_an_approval_and_a_decision_after_opening_the_thread() {
    let mut hub = HubPhone::new().await;
    let (id, _caller) = running_thread_with_caller(&hub.mesh.b).await;
    let mut ws = hub.door.connect(paired(OWNER_PHONE)).await;
    send(&mut ws, json!({"type":"subscribe_inbox","subId":"inbox"})).await;
    for (kind, answer, expected) in [
        (
            RequestKind::Question,
            json!({"outcome":"answered","text":"left"}),
            RequestOutcome::Answered,
        ),
        (
            RequestKind::Approval,
            json!({"outcome":"accept"}),
            RequestOutcome::Accept,
        ),
        (
            RequestKind::Decision,
            json!({"outcome":"decided","optionId":"canary"}),
            RequestOutcome::Decided,
        ),
    ] {
        let name = kind.as_str().to_owned();
        if kind == RequestKind::Decision {
            ask(
                &hub.mesh.b.host,
                &id,
                "ask-wave",
                kind.clone(),
                json!({"options":[
                    {"id":"canary","label":"Canary","consequence":"One machine first"},
                    {"id":"all","label":"All","consequence":"Every machine at once"},
                ]}),
            );
        } else {
            hub.mesh.b.fake.emit(
                &id,
                EngineEvent::RequestOpened {
                    turn_id: hub.mesh.b.fake.active_turn(&id).unwrap(),
                    key: name.clone(),
                    item_id: None,
                    kind: kind.clone(),
                    summary: format!("{name} from the engine"),
                    item: None,
                },
            );
        }
        let request = until("owner request opened", || {
            let fold = hub.mesh.b.host.store().fold(&id)?;
            fold.open_requests
                .iter()
                .find(|r| r.kind == kind)
                .map(|r| r.request_id.as_str().to_owned())
        })
        .await;
        hub.sync_card(&id);

        let item = inbox_item(&mut ws, &id, &name).await;
        assert_eq!(item["dock"]["requestId"], request.as_str(), "{item}");
        assert_eq!(item["dock"]["threadId"], id.as_str(), "{item}");
        assert_ne!(
            item["id"],
            format!(
                "{}:{id}:{request}",
                if kind == RequestKind::Decision {
                    "decision"
                } else {
                    "pending"
                }
            ),
            "a summary never takes the id of the owner's complete item"
        );
        assert_eq!(item["truncated"], true, "{item}");
        assert!(item["pending"].is_null(), "{item}");
        assert!(!item.to_string().contains("consequence"), "{item}");

        let opened = opened_thread(&mut ws, &id, &name).await;
        assert!(opened.contains(&request), "the thread shows {request}");
        if kind == RequestKind::Decision {
            assert!(opened.contains("Every machine at once"));
        }

        send(&mut ws, resolve(&name, &id, &request, answer)).await;
        let reply = command_result(&mut ws, &name).await;
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        let done = resolution(&hub.mesh.b.host, &id, &request);
        assert_eq!(done.outcome, expected, "{name}");
        if kind == RequestKind::Decision {
            assert_eq!(done.option_id.as_deref(), Some("canary"));
        } else {
            until("owner engine answered", || {
                hub.mesh
                    .b
                    .fake
                    .calls()
                    .iter()
                    .any(|call| {
                        matches!(call, FakeCall::Answer { thread_id, key, outcome, .. }
                            if thread_id == &id && *key == name && *outcome == expected)
                    })
                    .then_some(())
            })
            .await;
        }
        hub.answered(&mut ws, &id, &request).await;
    }
    drop(ws);
    hub.close().await;
}

/// A handoff keeps today's Inbox item (no request to answer), so the phone finds the request in the thread. Take over
/// and Finish run on the owner.
#[tokio::test]
async fn a_phone_takes_over_and_finishes_a_handoff_after_opening_the_thread() {
    let mut hub = HubPhone::new().await;
    let id = start_thread(&hub.mesh.b.host).await;
    ask(
        &hub.mesh.b.host,
        &id,
        "ho-desktop",
        RequestKind::Handoff,
        json!({"handoff":{
            "target":{"kind":"desktop","controlId":"ctl-1"},
            "title":"Finish a step in System Settings",
            "location":"The desktop on this environment.",
        }}),
    );
    hub.sync_card(&id);
    let mut ws = hub.door.connect(paired(OWNER_PHONE)).await;
    send(&mut ws, json!({"type":"subscribe_inbox","subId":"inbox"})).await;
    let item = inbox_item(&mut ws, &id, "handoff").await;
    assert!(
        item["dock"].is_null() && item["pending"].is_null(),
        "{item}"
    );
    assert!(!item.to_string().contains("ho-desktop\""), "{item}");
    assert_eq!(item["truncated"], true, "{item}");

    let opened = opened_thread(&mut ws, &id, "thread").await;
    assert!(opened.contains("ho-desktop"));
    assert!(opened.contains("Finish a step in System Settings"));
    send(
        &mut ws,
        json!({"type":"handoff_take_over","reqId":"take","clientRequestId":"take","threadId":id,"requestId":"ho-desktop","machine":remote()}),
    )
    .await;
    let taken = command_result(&mut ws, "take").await;
    assert_eq!(taken["ok"], true, "{taken}");
    assert_eq!(
        taken["value"]["handoffTakeOver"]["takenOver"], true,
        "{taken}"
    );
    assert!(
        hub.is_open(&id, "ho-desktop"),
        "taking over does not finish it"
    );
    send(
        &mut ws,
        resolve("finish", &id, "ho-desktop", json!({"outcome":"accept"})),
    )
    .await;
    let finished = command_result(&mut ws, "finish").await;
    assert_eq!(finished["ok"], true, "{finished}");
    assert_eq!(
        resolution(&hub.mesh.b.host, &id, "ho-desktop").outcome,
        RequestOutcome::Accept
    );
    hub.answered(&mut ws, &id, "ho-desktop").await;
    drop(ws);
    hub.close().await;
}

/// A pairing without `orchestration:operate` and a temporary web session read the same Inbox, id included. The hub
/// refuses their answers itself: nothing reaches the owner.
#[tokio::test]
async fn a_phone_that_may_not_operate_and_a_temporary_web_session_are_refused_by_the_hub() {
    let mut hub = HubPhone::new().await;
    let (id, request) = failed_start(&hub.mesh, "refused").await;
    hub.sync_card(&id);
    for (who, client) in [
        ("reader", paired(READER_PHONE)),
        ("temporary", temporary_web()),
    ] {
        let mut ws = hub.door.connect(client).await;
        send(&mut ws, json!({"type":"subscribe_inbox","subId":"inbox"})).await;
        let item = inbox_item(&mut ws, &id, "resend").await;
        assert_eq!(item["pending"]["requestId"], request.as_str(), "{who}");
        let dials = hub
            .mesh
            .dialer
            .dials
            .load(std::sync::atomic::Ordering::SeqCst);
        for (key, frame) in [
            (
                "answer",
                resolve("answer", &id, &request, json!({"outcome":"resend"})),
            ),
            (
                "take",
                json!({"type":"handoff_take_over","reqId":"take","clientRequestId":"take","threadId":id,"requestId":request,"machine":remote()}),
            ),
            (
                "secret",
                json!({"type":"answer_secret_request","reqId":"secret","clientRequestId":"secret","threadId":id,"requestId":request,"machine":remote(),"answer":{"type":"save","secret":"123456"}}),
            ),
        ] {
            send(&mut ws, frame).await;
            let refused = command_result(&mut ws, key).await;
            assert_eq!(refused["ok"], false, "{who} {key}: {refused}");
            assert_eq!(
                refused["error"]["reason"], "not_authorized",
                "{who} {key}: {refused}"
            );
        }
        assert_eq!(
            hub.mesh
                .dialer
                .dials
                .load(std::sync::atomic::Ordering::SeqCst),
            dials,
            "{who} reached the owner"
        );
        assert!(hub.is_open(&id, &request), "{who}");
        drop(ws);
    }
    hub.close().await;
}

/// The hub's own role decides on the owner: only a full peer may answer, also for a phone that may operate the hub.
#[tokio::test]
async fn a_hub_that_is_no_full_peer_of_the_owner_is_refused_by_the_owner() {
    let mut hub = HubPhone::new().await;
    let (id, request) = failed_start(&hub.mesh, "narrow-hub").await;
    hub.sync_card(&id);
    for (key, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        hub.mesh.access.set_member_role("node-a", role);
        let mut ws = hub.door.connect(paired(OWNER_PHONE)).await;
        send(
            &mut ws,
            resolve(key, &id, &request, json!({"outcome":"resend"})),
        )
        .await;
        let refused = command_result(&mut ws, key).await;
        assert_eq!(refused["ok"], false, "{key}: {refused}");
        assert!(hub.is_open(&id, &request), "{key}");
        drop(ws);
    }
    // The same phone, hub and request with the full role: the role was the only reason.
    hub.mesh.access.set_member_role("node-a", PeerRole::Peer);
    let mut ws = hub.door.connect(paired(OWNER_PHONE)).await;
    send(
        &mut ws,
        resolve("full", &id, &request, json!({"outcome":"dropped"})),
    )
    .await;
    let answer = command_result(&mut ws, "full").await;
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(!hub.is_open(&id, &request));
    drop(ws);
    hub.close().await;
}

/// Owner decision 2026-12-23: a full-access escalation is approved only in the desktop app of the machine that asks.
/// Its id leaves that machine neither on the card nor in the hub's Inbox, and an answer that names it anyway is
/// refused from a phone on the hub, from the hub's own desktop, from the hub as a peer and from a phone paired to the
/// owner itself.
#[tokio::test]
async fn an_escalation_is_answered_by_no_other_device() {
    let mut hub = HubPhone::new().await;
    let id = start_thread(&hub.mesh.b.host).await;
    let request = format!("escalation_{}", "a".repeat(64));
    ask(
        &hub.mesh.b.host,
        &id,
        &request,
        RequestKind::Approval,
        json!({"summary":"Send to a full-access thread"}),
    );
    let card = hub.mesh.b.host.store().card(&id).unwrap();
    assert!(card.needs_you.is_some());
    assert!(!serde_json::to_string(&card).unwrap().contains(&request));
    hub.sync_card(&id);

    let mut phone = hub.door.connect(paired(OWNER_PHONE)).await;
    send(
        &mut phone,
        json!({"type":"subscribe_inbox","subId":"inbox"}),
    )
    .await;
    let item = inbox_item(&mut phone, &id, "approval").await;
    assert!(
        item["dock"].is_null() && item["pending"].is_null(),
        "{item}"
    );
    assert_eq!(item["truncated"], true, "{item}");
    assert!(!item.to_string().contains("escalation_"), "{item}");

    let mut desktop = hub.mesh.connect().await;
    for (who, ws) in [("phone", &mut phone), ("hub desktop", &mut desktop)] {
        send(ws, resolve(who, &id, &request, json!({"outcome":"accept"}))).await;
        let refused = command_result(ws, who).await;
        assert_eq!(refused["ok"], false, "{who}: {refused}");
        // The hub refuses it itself: only its own open escalations get past this check there.
        assert_eq!(
            refused["error"]["message"], "this approval is no longer open",
            "{who}: {refused}"
        );
        assert!(hub.is_open(&id, &request), "{who}");
    }

    // A hub that forwards the answer anyway: the owner refuses every peer, also one with the full role.
    let mut frame = resolve("forwarded", &id, &request, json!({"outcome":"accept"}));
    frame.as_object_mut().unwrap().remove("machine");
    let hub_peer = Peer {
        node_id: "node-a".into(),
        name: "A".into(),
    };
    let forwarded = WsHost::handle_peer_rpc_with_access(
        &hub.mesh.b.host,
        &hub_peer,
        PeerRpcRequest::new(
            "forwarded",
            goat2_host_peer::rpc::PeerRpcBody::UiThreadControl {
                frame: serde_json::from_value(frame).unwrap(),
                from_phone: false,
                device: None,
            },
        ),
        &hub.mesh.access,
    )
    .await;
    assert!(!forwarded.ok, "{forwarded:?}");
    assert_eq!(forwarded.error.unwrap().reason, "human_required");
    assert!(hub.is_open(&id, &request));

    let owner_door = PhoneDoor::open(Arc::new(hub.mesh.b.host.clone()));
    let mut direct = owner_door.connect(paired(OWNER_PHONE)).await;
    let mut frame = resolve("direct", &id, &request, json!({"outcome":"accept"}));
    frame.as_object_mut().unwrap().remove("machine");
    send(&mut direct, frame).await;
    let refused = command_result(&mut direct, "direct").await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    // Refused for who answers, before the approval is looked up.
    assert_eq!(
        refused["error"]["message"], "this approval requires a person in the local app",
        "{refused}"
    );
    assert!(hub.is_open(&id, &request));
    drop((phone, desktop, direct, owner_door));
    hub.close().await;
}
