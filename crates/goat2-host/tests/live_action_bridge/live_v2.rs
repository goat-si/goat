//! Exercise the actual Running host port. Only the engine and media handshake are fake.
use super::pen_client::{MESH_ID, PHONE_ID, PHONE_KEY, SELF_NODE_ID, pen_client_stream};
use super::{Id, State, create, test_config};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LiveV2Code, LiveV2Observation, LiveV2Payload as Payload, LiveV2ServerFrame as Frame,
    LiveV2Started, LiveV2Work, LiveVoiceByokHandshake, LiveVoiceByokProvider,
};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::pen_service::SERVICE;
use goat2_host::server::{Running, start_with_engine};
use goat2_host::speech::realtime::byok::{
    ByokRealtimeBroker, ByokRealtimeError, ByokSessionRequest,
};
use goat2_host::ws::phone::{
    PhoneGate, PhoneServices, accept_phone_delivery, phone_router_with_services, serve_phones,
};
use goat2_mesh::pen::{DeliveryPin, PenChannel, ServiceFrom, ServiceKey, listen_deliveries};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::time::{Duration, timeout};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};

struct Media;
#[async_trait::async_trait]
impl ByokRealtimeBroker for Media {
    fn configured_providers(&self) -> Vec<LiveVoiceByokProvider> {
        vec![LiveVoiceByokProvider::Openai]
    }
    async fn negotiate(
        &self,
        _: ByokSessionRequest,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        Ok(LiveVoiceByokHandshake::WebrtcSdp {
            sdp_answer: "v=0".into(),
        })
    }
}

async fn start(dir: &tempfile::TempDir) -> (Running, Arc<FakeEngine>) {
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    let host = start_with_engine(test_config(dir.path()), Some(engine.clone()))
        .await
        .unwrap();
    host.speech.live_voice().set_byok_broker(Arc::new(Media));
    (host, engine)
}

fn offer(target: &Id) -> Value {
    json!({"targetRef":target,"media":{"kind":"openai_webrtc","offer":"v=0"}})
}

struct Call {
    ws: WebSocketStream<TcpStream>,
    session: LiveV2Started,
}

impl Call {
    async fn send(&mut self, event: &str, kind: &str, args: Value) {
        let s = &self.session;
        let frame = json!({"sessionId":s.session_id,"epoch":s.epoch,"scopeRevision":s.scope_revision,
            "clientEventId":event,"kind":kind,"args":args});
        self.ws
            .send(Message::text(frame.to_string()))
            .await
            .unwrap();
    }
    async fn propose(&mut self, event: &str, target: &Id, goal: &str) {
        self.send(event, "propose", json!({"targetRef":target,"goal":goal}))
            .await;
    }
    async fn next(&mut self) -> Payload {
        let message = timeout(Duration::from_secs(5), self.ws.next())
            .await
            .expect("live response")
            .unwrap()
            .unwrap();
        let frame = Frame::decode(&message.into_data()).unwrap();
        assert_eq!(frame.session_id, self.session.session_id);
        assert_eq!(frame.epoch, self.session.epoch);
        assert_eq!(frame.scope_revision, self.session.scope_revision);
        frame.payload
    }
    async fn work(&mut self, state: State) -> LiveV2Work {
        loop {
            match self.next().await {
                Payload::Work(w) if w.state == state => return w,
                Payload::Work(w)
                    if matches!(w.state, State::Running | State::Proposed | State::Accepted) =>
                {
                    continue;
                }
                other => panic!("expected {state:?}, received {other:?}"),
            }
        }
    }
    async fn list(&mut self, target: &Id) {
        self.propose("list", target, "thread.list").await;
        let result = self.work(State::Succeeded).await;
        assert_eq!(result.title.as_str(), "thread.list");
        assert!(result.request_id.is_none());
        assert!(result.links.iter().any(|link| link.target_ref == *target));
    }
}

#[tokio::test]
async fn paired_phone_can_explore_but_not_dispatch_and_revocation_closes_live() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("mesh")).unwrap();
    let pairing = json!({
        "id": PHONE_ID,
        "noisePub": PHONE_KEY,
        "name": "Live test",
        "platform": "ios",
        "pairedAt": "2026-12-01T00:00:00Z",
        "scopes": ["orchestration:read", "orchestration:operate"]
    });
    std::fs::write(
        dir.path().join("mesh/phones.json"),
        json!({"phones": [pairing]}).to_string(),
    )
    .unwrap();
    let (host, engine) = start(&dir).await;
    let target = create(&host, cwd.path(), "phone").await;
    let phones = host
        .host
        .phones_or_init(|| panic!("Running must initialize phones"));
    let gate = PhoneGate::new();
    let router = phone_router_with_services(
        Arc::new(host.host.clone()),
        phones.clone(),
        gate.clone(),
        Default::default(),
        PhoneServices {
            speech: Some(host.speech.clone()),
            ..Default::default()
        },
    );
    let (tx, rx) = mpsc::channel(2);
    let server = tokio::spawn(serve_phones(rx, router));
    let key = ServiceKey::random();
    let (_pin, pin) = watch::channel(DeliveryPin {
        channel: PenChannel::Release,
        key: key.clone(),
        name: SERVICE.into(),
        mesh: MESH_ID.into(),
        self_id: SELF_NODE_ID.into(),
    });
    let mut listener = listen_deliveries(pin).await.unwrap();
    let port = listener.port;
    let paired = phones.clone();
    let forward = tokio::spawn(async move {
        while let Some(d) = listener.deliveries.recv().await {
            let ServiceFrom::Client(client) = d.identity.from else {
                panic!("expected phone")
            };
            let stream = accept_phone_delivery(&paired, client, d.rest, d.stream).unwrap();
            tx.send(stream).await.unwrap();
        }
    });

    // Live can be the first socket for this device. POST must not require a prior /ws.
    assert!(!phones.rows()[0].connected);
    let mut http = pen_client_stream(port, &key, PHONE_ID, PHONE_KEY).await;
    let body = offer(&target).to_string();
    let request = format!(
        "POST /api/speech/live/v2/sessions HTTP/1.1\r\nHost: pen\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    http.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    timeout(Duration::from_secs(5), http.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    let (status, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(status.starts_with("HTTP/1.1 201 "), "{response}");
    let session: LiveV2Started = serde_json::from_str(body).unwrap();
    assert!(!phones.rows()[0].connected);
    assert!(session.accepted_features.work_scopes.is_empty());
    assert!(
        session
            .accepted_features
            .observations
            .contains(&LiveV2Observation::Thread)
    );
    let stream = pen_client_stream(port, &key, PHONE_ID, PHONE_KEY).await;
    let url = format!("ws://pen/ws/speech/live/v2/{}", session.session_id.as_str());
    let (ws, _) = client_async(url, stream).await.unwrap();
    let mut call = Call { ws, session };
    assert!(matches!(call.next().await, Payload::Snapshot(_)));
    assert!(phones.rows()[0].connected);
    call.list(&target).await;
    call.propose("write", &target, "thread.send:queue change")
        .await;
    assert!(matches!(call.next().await, Payload::Error(e) if e.code == LiveV2Code::NotAllowed));
    assert!(engine.turn_attempts().is_empty());
    phones.remove(&[PHONE_ID.to_owned()]).await.unwrap();
    timeout(Duration::from_secs(5), async {
        assert!(matches!(call.next().await, Payload::Closed(s) if s.code == LiveV2Code::Revoked));
        assert!(matches!(
            call.ws.next().await,
            None | Some(Ok(Message::Close(_)))
        ));
        while host.speech.live_voice().active_session_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("revoke closes socket and releases session");
    gate.close_all();
    forward.abort();
    server.abort();
    host.shutdown().await;
}

#[tokio::test]
async fn owner_reads_decides_receives_completion_notice_and_switches_scope() {
    use goat2_contracts::{LiveV2Capabilities, LiveV2Scope, LiveV2Transport};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let dir = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let (host, engine) = start(&dir).await;
    let target = create(&host, cwd.path(), "first").await;
    let other = create(&host, cwd.path(), "second").await;
    let addr = ("127.0.0.1", host.ready.port);
    let base = format!("http://{}:{}/api/speech/live/v2", addr.0, addr.1);
    let client = reqwest::Client::new();
    let caps: LiveV2Capabilities = client
        .get(format!("{base}/capabilities"))
        .bearer_auth(&host.ui_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(caps.transports.contains(&LiveV2Transport::OpenaiWebrtc));
    assert!(caps.features.work_scopes.is_empty());
    let response = client
        .post(format!("{base}/sessions"))
        .bearer_auth(&host.ui_token)
        .json(&offer(&target))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::CREATED);
    let session: LiveV2Started = response.json().await.unwrap();
    assert_eq!(session.scope_revision, 1);
    assert_eq!(session.accepted_features.work_scopes, [LiveV2Scope::Thread]);
    let mut req = format!(
        "ws://{}:{}/ws/speech/live/v2/{}",
        addr.0,
        addr.1,
        session.session_id.as_str()
    )
    .into_client_request()
    .unwrap();
    req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", host.ui_token).parse().unwrap(),
    );
    let (ws, _) = client_async(req, TcpStream::connect(addr).await.unwrap())
        .await
        .unwrap();
    let mut call = Call { ws, session };
    assert!(matches!(call.next().await, Payload::Snapshot(_)));
    call.list(&target).await;
    for approve in [false, true] {
        let (proposal, decision) = if approve {
            ("second", "approve")
        } else {
            ("first", "deny")
        };
        call.propose(proposal, &target, "thread.send:queue synthetic question")
            .await;
        let pending = call.work(State::NeedsConfirmation).await;
        assert!(engine.turn_attempts().is_empty());
        call.send(
            decision,
            "decide",
            json!({"requestId":pending.request_id.unwrap(),"approve":approve}),
        )
        .await;
        let result = call
            .work(if approve {
                State::Succeeded
            } else {
                State::Declined
            })
            .await;
        assert_eq!(result.job_id, pending.job_id);
        if approve {
            let Payload::Snapshot(snapshot) = call.next().await else {
                panic!("expected completion notice")
            };
            assert!(
                snapshot
                    .notices
                    .iter()
                    .any(|notice| notice.job_id == result.job_id
                        && Some(&notice.notice_id) == result.notice_id.as_ref())
            );
            assert_eq!(engine.turn_attempts().len(), 1);
        }
    }
    call.send("switch", "select_scope", json!({"targetRef":other}))
        .await;
    call.session.scope_revision = 2;
    assert!(
        matches!(call.next().await, Payload::Snapshot(s) if s.jobs.is_empty() && s.notices.is_empty())
    );
    call.propose("old", &target, "thread.list").await;
    assert!(matches!(call.next().await, Payload::Error(e) if e.code == LiveV2Code::NotAllowed));
    call.propose("new", &other, "thread.status").await;
    assert_eq!(call.work(State::Succeeded).await.target_ref, other);
    call.ws.close(None).await.unwrap();
    host.shutdown().await;
}
