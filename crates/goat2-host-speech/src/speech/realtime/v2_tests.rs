use super::super::tests::spawn_test_server;
use goat2_contracts::*;
use reqwest::StatusCode;

#[tokio::test]
async fn v2_capabilities_are_guarded_and_do_not_grant_actions() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let client = reqwest::Client::new();
    let url = format!("{base}/api/speech/live/v2/capabilities");
    assert_eq!(
        client.get(&url).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let response = client
        .get(url)
        .bearer_auth(service.ui_token())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let caps: LiveV2Capabilities = response.json().await.unwrap();
    assert!(caps.transports.contains(&LiveV2Transport::OpenaiWebrtc));
    assert!(caps.features.work_scopes.is_empty());
    assert!(!caps.features.can_type && !caps.features.can_save_summary);
    service.shutdown().await;
    server.abort();
}

use super::super::v2;
use crate::speech::{SpeechService, live_action::*};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc},
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

fn offer() -> Value {
    json!({"targetRef":"thread:a","media":{"kind":"openai_webrtc","offer":"v=0"}})
}
async fn begin(base: &str, service: &SpeechService) -> LiveV2Started {
    let response = reqwest::Client::new()
        .post(format!("{base}{}", v2::SESSIONS_PATH))
        .bearer_auth(service.ui_token())
        .json(&offer())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    response.json().await.unwrap()
}
async fn connect(
    base: &str,
    service: &SpeechService,
    started: &LiveV2Started,
) -> Result<Socket, u16> {
    let url = format!(
        "{}/ws/speech/live/v2/{}",
        base.replacen("http", "ws", 1),
        started.session_id.as_str()
    );
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", service.ui_token()).parse().unwrap(),
    );
    match tokio_tungstenite::connect_async(req).await {
        Ok((socket, _)) => Ok(socket),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(_) => panic!("unexpected handshake failure"),
    }
}
async fn send(ws: &mut Socket, s: &LiveV2Started, n: u32, kind: &str, args: Value) {
    let frame = json!({"sessionId":s.session_id,"epoch":s.epoch,"scopeRevision":s.scope_revision,
        "clientEventId":n.to_string(),"kind":kind,"args":args});
    ws.send(Message::text(frame.to_string())).await.unwrap();
}
async fn next(ws: &mut Socket) -> LiveV2ServerFrame {
    let msg = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    LiveV2ServerFrame::decode(&msg.into_data()).unwrap()
}
async fn caption(ws: &mut Socket) -> LiveV2Caption {
    loop {
        match next(ws).await.payload {
            LiveV2Payload::Caption(c) => return c,
            LiveV2Payload::Phase(_) => continue,
            p => panic!("unexpected {p:?}"),
        }
    }
}

#[tokio::test]
async fn openai_socket_preserves_v1_isolation_and_cuts_only_the_named_generation() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let started = begin(&base, &service).await;
    assert!(
        service
            .live_voice()
            .get_session(started.session_id.as_str())
            .is_none()
    );
    let mut ws = connect(&base, &service, &started).await.unwrap();
    assert!(matches!(
        next(&mut ws).await.payload,
        LiveV2Payload::Snapshot(_)
    ));
    assert_eq!(connect(&base, &service, &started).await.err(), Some(409));
    let mut wrong = started.clone();
    wrong.epoch = LiveV2Id::new("foreign").unwrap();
    send(&mut ws, &wrong, 1, "stop", json!({})).await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Error(e) if e.code==LiveV2Code::NotAllowed)
    );
    send(
        &mut ws,
        &started,
        2,
        "propose",
        json!({"targetRef":"thread:a","goal":"test"}),
    )
    .await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Error(e) if e.code==LiveV2Code::NotAllowed)
    );
    let delta = |response: &str| json!({"type":"delta","role":"assistant","itemId":"out","responseId":response,"delta":"hello"});
    send(&mut ws, &started, 3, "provider_event", delta("old")).await;
    let first = caption(&mut ws).await;
    assert_eq!(first.op, LiveV2Op::Append);
    assert_eq!(first.client_event_id.unwrap().as_str(), "3");
    send(
        &mut ws,
        &started,
        4,
        "interrupt",
        json!({"outputGeneration":first.output_generation}),
    )
    .await;
    assert_eq!(caption(&mut ws).await.op, LiveV2Op::Interrupt);
    send(&mut ws, &started, 5, "provider_event", delta("old")).await;
    send(
        &mut ws,
        &started,
        6,
        "provider_event",
        json!({"type":"final","role":"user","text":"yes","itemId":"in"}),
    )
    .await;
    assert_eq!(caption(&mut ws).await.role, LiveV2Role::User);
    send(&mut ws, &started, 7, "provider_event", delta("new")).await;
    assert_ne!(
        caption(&mut ws).await.output_generation,
        first.output_generation
    );
    send(&mut ws, &started, 8, "resync", json!({"afterSeq":0})).await;
    let frame = next(&mut ws).await;
    assert!(
        matches!(frame.payload,LiveV2Payload::Snapshot(s) if s.through_seq==frame.seq && s.recent_finals.len()==2)
    );
    send(&mut ws, &started, 9, "stop", json!({})).await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Closed(s) if s.code==LiveV2Code::UserEnd)
    );
    service.shutdown().await;
    server.abort();
}

#[derive(Default)]
struct TestPort {
    bindings: Mutex<Vec<LiveScope>>,
    host: Option<LiveV2Id>,
    ended: Mutex<Vec<LivePrincipal>>,
    calls: AtomicUsize,
    subscribed: Mutex<Option<mpsc::Sender<LiveUpdate>>>,
    entered: Notify,
    disconnected: Notify,
}
#[async_trait]
impl LiveActionPort for TestPort {
    async fn resolve(
        &self,
        p: &LivePrincipal,
        revision: u32,
        target: &LiveV2Id,
    ) -> LiveResult<LiveScope> {
        let scope = LiveScope {
            principal: p.clone(),
            revision,
            selected: target.clone(),
            target: target.clone(),
            host: self
                .host
                .clone()
                .unwrap_or_else(|| LiveV2Id::new("local").unwrap()),
            project: None,
            kind: if target.as_str().starts_with("bot:") {
                LiveV2Scope::Bot
            } else {
                LiveV2Scope::Thread
            },
        };
        self.bindings.lock().unwrap().push(scope.clone());
        Ok(scope)
    }
    async fn authorize(&self, _: &LiveScope, permission: LivePermission) -> LiveResult<()> {
        if matches!(
            permission,
            LivePermission::Subscribe | LivePermission::Propose
        ) {
            Ok(())
        } else {
            Err(LiveV2Code::NotAllowed)
        }
    }
    async fn capabilities(&self, _: &LiveScope) -> LiveResult<LiveV2Features> {
        Ok(LiveV2Features {
            work_scopes: vec![LiveV2Scope::Thread],
            can_type: false,
            can_save_summary: false,
            observations: vec![],
            playback_feedback: true,
        })
    }
    async fn subscribe(&self, _: &LiveScope) -> LiveResult<LiveSubscription> {
        let (tx, rx) = LiveSubscription::channel();
        *self.subscribed.lock().unwrap() = Some(tx);
        Ok(rx)
    }
    async fn disconnect(&self, principal: &LivePrincipal) {
        self.ended.lock().unwrap().push(principal.clone());
        self.disconnected.notify_one();
    }
    async fn propose(
        &self,
        scope: &LiveScope,
        event: &LiveV2Id,
        goal: &LiveV2Input,
    ) -> LiveResult<LiveV2Work> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if goal.as_str() == "slow" {
            self.entered.notify_one();
            tokio::time::sleep_until(tokio::time::Instant::now() + Duration::from_secs(30)).await;
        }
        Ok(LiveV2Work {
            job_id: event.clone(),
            revision: 1,
            state: LiveV2WorkState::Proposed,
            target_ref: scope.target.clone(),
            title: goal.clone(),
            activity: None,
            summary: None,
            links: vec![],
            request_id: None,
            actions: vec![],
            notice_id: None,
            result_code: None,
        })
    }
    async fn read(&self, _: &LiveScope, _: LiveRead) -> LiveResult<LiveV2Work> {
        panic!("unexpected read")
    }
    async fn decide(
        &self,
        _: &LiveScope,
        _: &LiveV2Id,
        _: &LiveV2Id,
        _: bool,
    ) -> LiveResult<LiveV2Work> {
        panic!("denied decision")
    }
    async fn cancel(&self, _: &LiveScope, _: &LiveV2Id, _: &LiveV2Id) -> LiveResult<LiveV2Work> {
        panic!("denied cancel")
    }
}

#[tokio::test]
async fn slow_action_does_not_stall_media_and_each_provider_call_has_one_owner() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    let started = begin(&base, &service).await;
    let mut ws = connect(&base, &service, &started).await.unwrap();
    assert!(matches!(
        next(&mut ws).await.payload,
        LiveV2Payload::Snapshot(_)
    ));
    let tool = |call: &str, goal: &str| json!({"type":"tool_proposal","callId":call,"targetRef":"thread:a","goal":goal});
    send(&mut ws, &started, 1, "provider_event", tool("a", "slow")).await;
    timeout(Duration::from_secs(3), port.entered.notified())
        .await
        .unwrap();
    send(&mut ws, &started, 2, "provider_event", tool("a", "slow")).await;
    send(
        &mut ws,
        &started,
        3,
        "provider_event",
        json!({"type":"delta","role":"user","itemId":"live","delta":"still live"}),
    )
    .await;
    assert_eq!(caption(&mut ws).await.text.unwrap().as_str(), "still live");
    send(&mut ws, &started, 4, "provider_event", tool("b", "fast")).await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Work(w) if w.title.as_str()=="fast")
    );
    assert_eq!(port.calls.load(Ordering::SeqCst), 2);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Work(w) if w.title.as_str()=="slow")
    );
    send(
        &mut ws,
        &started,
        5,
        "decide",
        json!({"requestId":"r","approve":true}),
    )
    .await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Error(e) if e.code==LiveV2Code::NotAllowed)
    );
    send(
        &mut ws,
        &started,
        6,
        "select_scope",
        json!({"targetRef":"thread:b"}),
    )
    .await;
    let changed = next(&mut ws).await;
    assert_eq!(changed.scope_revision, 2);
    {
        let bindings = port.bindings.lock().unwrap();
        assert_eq!(bindings.len(), 2);
        assert_eq!(bindings[0].revision, 1);
        assert_eq!(bindings[0].selected.as_str(), "thread:a");
        assert_eq!(bindings[1].revision, 2);
        assert_eq!(bindings[1].selected.as_str(), "thread:b");
        assert_eq!(bindings[0].principal, bindings[1].principal);
    }
    assert!(matches!(changed.payload,LiveV2Payload::Snapshot(s) if s.jobs.is_empty()));
    send(&mut ws, &started, 7, "provider_event", tool("c", "stale")).await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Error(e) if e.code==LiveV2Code::ScopeChanged)
    );
    port.subscribed.lock().unwrap().take();
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Closed(s) if s.code==LiveV2Code::Revoked)
    );
    timeout(Duration::from_secs(3), port.disconnected.notified())
        .await
        .unwrap();
    assert_eq!(port.calls.load(Ordering::SeqCst), 2);
    service.shutdown().await;
    server.abort();
}

mod local_v2_tests {
    use super::super::ws::local_v2;
    use super::super::*;
    use crate::speech::{
        AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
        SpeechBackendError,
    };
    use goat2_contracts::{LiveV2Code, LiveV2Op};
    use std::sync::Mutex;

    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    enum Pause {
        #[default]
        None,
        Feed,
        Finish,
    }

    #[derive(Default)]
    struct Backend {
        pause: Pause,
        empty_final: bool,
        fed: Mutex<Vec<String>>,
        finished: Mutex<Vec<(String, u64)>>,
        cancelled: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl SpeechBackend for Backend {
        async fn transcribe_chunk(
            &self,
            id: &str,
            _: &SpeechSessionConfig,
            _: &[u8],
            _: &ActiveAccelerator,
        ) -> Result<Option<String>, SpeechBackendError> {
            self.fed.lock().unwrap().push(id.to_owned());
            if self.pause == Pause::Feed {
                return std::future::pending().await;
            }
            Ok(Some("preview".into()))
        }

        async fn finish_session(
            &self,
            id: &str,
            _: &SpeechSessionConfig,
            bytes: u64,
            _: &ActiveAccelerator,
        ) -> Result<String, SpeechBackendError> {
            if self.pause == Pause::Finish {
                return std::future::pending().await;
            }
            self.finished.lock().unwrap().push((id.to_owned(), bytes));
            Ok(if self.empty_final { "" } else { "done" }.into())
        }

        async fn cancel_session(&self, id: &str) {
            self.cancelled.lock().unwrap().push(id.to_owned());
        }
    }

    fn service(backend: Arc<Backend>) -> (tempfile::TempDir, Arc<SpeechService>) {
        let dir = tempfile::tempdir().unwrap();
        let service = SpeechService::with_components(
            dir.path().to_owned(),
            "test".into(),
            backend,
            AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
        );
        (dir, service)
    }

    // 16 kHz PCM16, two voiced 20 ms frames followed by 300 ms of silence.
    const VOICE: usize = 1280;
    const SILENCE: usize = 9600;

    #[tokio::test]
    async fn stop_cancels_an_idle_or_in_flight_slot_without_finishing_it() {
        for pause in [Pause::None, Pause::Feed, Pause::Finish] {
            let backend = Arc::new(Backend {
                pause,
                ..Backend::default()
            });
            let (_dir, service) = service(backend.clone());
            let (tx, pcm) = mpsc::channel(1);
            let (events, mut rx) = mpsc::channel(4);
            let (stop, stopped) = watch::channel(false);
            let mut frame = vec![32; VOICE];
            if pause == Pause::Finish {
                frame.resize(VOICE + SILENCE, 0);
            }
            tx.try_send(frame).unwrap();
            let worker = local_v2(
                service.clone(),
                "test".into(),
                SpeechSessionConfig::default(),
                pcm,
                events,
                stopped,
            );
            tokio::pin!(worker);
            assert!(futures_util::poll!(&mut worker).is_pending());
            assert_eq!(backend.fed.lock().unwrap().len(), 1);
            service.detach_backend();
            stop.send_replace(true);
            assert_eq!(
                futures_util::poll!(&mut worker),
                std::task::Poll::Ready(Ok(()))
            );
            assert_eq!(
                *backend.cancelled.lock().unwrap(),
                *backend.fed.lock().unwrap()
            );
            assert!(backend.finished.lock().unwrap().is_empty());
            assert!(matches!(rx.try_recv(), Ok(LocalEvent::Speech(true))));
            while let Ok(event) = rx.try_recv() {
                assert!(matches!(
                    event,
                    LocalEvent::Speech(false)
                        | LocalEvent::Caption {
                            op: LiveV2Op::Replace,
                            ..
                        }
                ));
            }
            assert_eq!(service.active_session_count(), 0);
        }
    }

    #[tokio::test]
    async fn stop_wakes_a_worker_before_the_first_frame() {
        let backend = Arc::new(Backend::default());
        let (_dir, service) = service(backend.clone());
        let (tx, pcm) = mpsc::channel(1);
        let (events, mut rx) = mpsc::channel(1);
        let (stop, stopped) = watch::channel(false);
        let worker = local_v2(
            service,
            "test".into(),
            SpeechSessionConfig::default(),
            pcm,
            events,
            stopped,
        );
        tokio::pin!(worker);
        assert!(futures_util::poll!(&mut worker).is_pending());
        stop.send_replace(true);
        assert_eq!(
            futures_util::poll!(&mut worker),
            std::task::Poll::Ready(Ok(()))
        );
        assert!(tx.is_closed());
        assert!(rx.try_recv().is_err());
        assert!(backend.fed.lock().unwrap().is_empty());
        assert!(backend.cancelled.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn full_event_queue_fails_closed_and_cancels_the_slot() {
        let backend = Arc::new(Backend::default());
        let (_dir, service) = service(backend.clone());
        let (tx, pcm) = mpsc::channel(1);
        let (events, _rx) = mpsc::channel(1);
        let (_stop, stopped) = watch::channel(false);
        tx.try_send(vec![32; VOICE]).unwrap();
        drop(tx);
        assert_eq!(
            local_v2(
                service,
                "test".into(),
                SpeechSessionConfig::default(),
                pcm,
                events,
                stopped
            )
            .await,
            Err(LiveV2Code::Overloaded)
        );
        assert_eq!(backend.cancelled.lock().unwrap().len(), 1);
        assert!(backend.finished.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn previews_replace_and_only_vad_end_finishes_each_item() {
        for empty_final in [false, true] {
            let backend = Arc::new(Backend {
                empty_final,
                ..Backend::default()
            });
            let (_dir, service) = service(backend.clone());
            let (tx, pcm) = mpsc::channel(2);
            let (events, mut rx) = mpsc::channel(16);
            let (_stop, stopped) = watch::channel(false);
            tx.try_send(vec![32; VOICE]).unwrap();
            tx.try_send([vec![0; SILENCE], vec![32; VOICE], vec![0; SILENCE]].concat())
                .unwrap();
            drop(tx);
            local_v2(
                service,
                "test".into(),
                SpeechSessionConfig::default(),
                pcm,
                events,
                stopped,
            )
            .await
            .unwrap();
            let mut items = Vec::new();
            for _ in 0..2 {
                assert!(matches!(rx.try_recv(), Ok(LocalEvent::Speech(true))));
                let mut preview = None;
                loop {
                    match rx.try_recv().unwrap() {
                        LocalEvent::Caption {
                            item,
                            op: LiveV2Op::Replace,
                            text,
                        } => {
                            assert_eq!(text, "preview");
                            assert_eq!(preview.get_or_insert(item.clone()), &item);
                        }
                        LocalEvent::Speech(false) => break,
                        _ => panic!("unexpected event before speech end"),
                    }
                }
                let LocalEvent::Caption { item, op, text } = rx.try_recv().unwrap() else {
                    panic!("missing terminal caption");
                };
                assert_eq!(preview.as_ref(), Some(&item));
                if empty_final {
                    assert_eq!(op, LiveV2Op::Discard);
                    assert!(text.is_empty());
                } else {
                    assert_eq!(op, LiveV2Op::Final);
                    assert_eq!(text, "done");
                }
                items.push(item);
            }
            assert_ne!(items[0], items[1]);
            assert!(rx.try_recv().is_err());
            let finished = backend.finished.lock().unwrap();
            assert_eq!(finished.len(), 2);
            assert_ne!(finished[0].0, finished[1].0);
            assert!(
                finished
                    .iter()
                    .all(|(_, bytes)| *bytes == (VOICE + SILENCE) as u64)
            );
            assert!(backend.cancelled.lock().unwrap().is_empty());
        }
    }
}

async fn phone_start(service: &Arc<SpeechService>, device: &str) -> axum::response::Response {
    v2::start_http(
        service.clone(),
        v2::Owner::phone(device, "synthetic"),
        axum::body::Body::from(offer().to_string()),
        None,
        std::convert::identity,
    )
    .await
}

#[tokio::test]
async fn admission_is_shared_but_only_the_local_owner_takes_the_capture_lock() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let local = begin(&base, &service).await;
    for i in 1..super::super::LIVE_VOICE_MAX_CONCURRENT_SESSIONS {
        assert_eq!(
            phone_start(&service, &format!("device-{i}")).await.status(),
            StatusCode::CREATED
        );
    }
    let legacy=serde_json::from_value::<LiveVoiceSessionStartRequest>(json!({
        "mode":"thread_live","threadId":"a","transport":"byok_realtime","sdpOffer":"v=0","remoteAudio":true
    })).unwrap();
    assert!(matches!(
        service.live_voice().start_session(&service, legacy).await,
        Err(super::super::LiveVoiceError::CapacityReached)
    ));
    assert_eq!(
        phone_start(&service, "extra").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let mut ws = connect(&base, &service, &local).await.unwrap();
    assert!(matches!(
        next(&mut ws).await.payload,
        LiveV2Payload::Snapshot(_)
    ));
    service.shutdown().await;
    assert_eq!(service.live_voice().active_session_count(), 0);
    server.abort();
}

#[tokio::test]
async fn rejected_offers_do_not_reserve_a_slot_or_select_another_provider() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    for media in [
        json!({"kind":"unknown","offer":"v=0"}),
        json!({"kind":"gemini_pcm","format":"pcm16","sampleRateHz":24000}),
        json!({"kind":"openai_webrtc","offer":"v=0","provider":"gemini"}),
    ] {
        let response = reqwest::Client::new()
            .post(format!("{base}{}", v2::SESSIONS_PATH))
            .bearer_auth(service.ui_token())
            .json(&json!({"targetRef":"thread:a","media":media}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response.json::<LiveV2Status>().await.unwrap().code,
            LiveV2Code::InvalidFrame
        );
        assert_eq!(service.live_voice().active_session_count(), 0);
    }
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn expired_v2_attach_cannot_reopen_the_epoch() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    service
        .live_voice()
        .set_attach_timeout(Duration::from_millis(25));
    let started = begin(&base, &service).await;
    timeout(Duration::from_secs(3), async {
        while service.live_voice().active_session_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(connect(&base, &service, &started).await.err(), Some(404));
    service.shutdown().await;
    server.abort();
}

struct DelayedBroker(Notify);
#[async_trait]
impl super::super::byok::ByokRealtimeBroker for DelayedBroker {
    fn configured_providers(&self) -> Vec<LiveVoiceByokProvider> {
        vec![LiveVoiceByokProvider::Openai]
    }
    async fn negotiate(
        &self,
        _: super::super::byok::ByokSessionRequest,
    ) -> Result<LiveVoiceByokHandshake, super::super::byok::ByokRealtimeError> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn shutdown_cancels_an_inflight_handshake_and_does_not_publish() {
    let (_dir, service, _base, server) = spawn_test_server(false).await;
    let broker = Arc::new(DelayedBroker(Notify::new()));
    service.live_voice().set_byok_broker(broker.clone());
    let other = service.clone();
    let start = tokio::spawn(async move { phone_start(&other, "delayed").await.status() });
    timeout(Duration::from_secs(3), broker.0.notified())
        .await
        .unwrap();
    assert_eq!(service.live_voice().active_session_count(), 1);
    service.shutdown().await;
    assert_eq!(
        timeout(Duration::from_secs(3), start)
            .await
            .unwrap()
            .unwrap(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(service.live_voice().active_session_count(), 0);
    server.abort();
}

#[tokio::test]
async fn binary_playout_discards_queued_cut_audio_and_precedes_new_audio_with_phase() {
    use super::super::events::Recorder;
    use axum::{Router, extract::WebSocketUpgrade, routing::get};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let route = Router::new().route(
        "/",
        get(|upgrade: WebSocketUpgrade| async {
            upgrade.on_upgrade(|socket| async move {
                let rec = Arc::new(Mutex::new(Recorder::new(
                    LiveV2Id::new("call").unwrap(),
                    LiveV2Id::new("epoch").unwrap(),
                )));
                let wire = super::Wire::attach(socket, rec.clone());
                {
                    let mut r = rec.lock().unwrap();
                    let old = r.audio("old").unwrap();
                    wire.audio.try_send((old.clone(), vec![1, 2])).unwrap();
                    assert!(r.interrupt(Some(&old)));
                    assert!(r.audio("old").is_none());
                    let new = r.audio("new").unwrap();
                    wire.audio.try_send((new, vec![3, 4])).unwrap();
                }
                let _ = super::client(&mut Some(wire)).await;
            })
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/"))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut ws).await.payload,
        LiveV2Payload::Snapshot(_)
    ));
    for phase in [
        LiveV2OutputPhase::Playing,
        LiveV2OutputPhase::Cut,
        LiveV2OutputPhase::Playing,
    ] {
        assert!(matches!(next(&mut ws).await.payload,LiveV2Payload::Phase(p) if p.output==phase));
    }
    let data = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(data, Message::Binary(vec![3, 4].into()));
    ws.close(None).await.unwrap();
    server.abort();
}

use super::RealtimeNotification as Notification;

fn sideband_warning() -> Notification {
    Notification::Error {
        thread_id: "ephemeral".into(),
        message: "sideband handshake failed".into(),
    }
}

struct EarlyCodex(Mutex<Option<mpsc::Sender<Notification>>>);
#[async_trait]
impl super::super::CodexRealtimeStarter for EarlyCodex {
    fn is_available(&self) -> bool {
        true
    }
    async fn start(
        &self,
        _: goat2_engine_codex::realtime::CodexRealtimeStartRequest,
    ) -> Result<super::super::StartedCodexSession, goat2_engine_codex::realtime::CodexRealtimeError>
    {
        let (tx, rx) = mpsc::channel(2);
        tx.try_send(sideband_warning()).unwrap();
        tx.try_send(Notification::ItemTranscript {
            thread_id: "ephemeral".into(),
            role: "user".into(),
            item_id: "initial".into(),
            text: "first".into(),
            done: true,
        })
        .unwrap();
        *self.0.lock().unwrap() = Some(tx);
        Ok(super::super::StartedCodexSession {
            sdp_answer: "v=0".into(),
            realtime_session_id: None,
            voices: vec![],
            bridge: None,
            events: Some(rx),
        })
    }
}
#[tokio::test]
async fn codex_before_attach_is_in_the_first_snapshot() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let starter = Arc::new(EarlyCodex(Mutex::new(None)));
    service.live_voice().set_codex_starter(starter.clone());
    let started = reqwest::Client::new()
        .post(format!("{base}{}", v2::SESSIONS_PATH))
        .bearer_auth(service.ui_token())
        .json(&json!({"targetRef":"thread:a","media":{"kind":"codex_webrtc","offer":"v=0"}}))
        .send()
        .await
        .unwrap()
        .json::<LiveV2Started>()
        .await
        .unwrap();
    let tx = starter.0.lock().unwrap().take().unwrap();
    // Both slots are available only after the actor has consumed both events.
    drop(
        timeout(Duration::from_secs(3), tx.reserve_many(2))
            .await
            .unwrap()
            .unwrap(),
    );
    let mut ws = connect(&base, &service, &started).await.unwrap();
    let LiveV2Payload::Snapshot(s) = next(&mut ws).await.payload else {
        panic!("expected snapshot")
    };
    assert_eq!(s.recent_finals.len(), 1);
    assert_eq!(
        s.recent_finals[0].caption.text.as_ref().unwrap().as_str(),
        "first"
    );
    tx.try_send(sideband_warning()).unwrap();
    assert!(matches!(
        next(&mut ws).await.payload,
        LiveV2Payload::Error(s) if s.code == LiveV2Code::ProviderError && s.recoverable
    ));
    send(
        &mut ws,
        &started,
        1,
        "provider_event",
        json!({"type":"speech_start","itemId":"unsupported"}),
    )
    .await;
    assert!(
        matches!(next(&mut ws).await.payload,LiveV2Payload::Error(s) if s.code==LiveV2Code::NotAllowed)
    );
    tx.try_send(Notification::Closed {
        thread_id: "ephemeral".into(),
        reason: None,
    })
    .unwrap();
    assert!(matches!(
        next(&mut ws).await.payload,
        LiveV2Payload::Closed(s) if s.code == LiveV2Code::Disconnected && !s.recoverable
    ));
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn provider_stream_loss_after_warning_ends_the_call() {
    let mut call = test_call(LiveV2Transport::CodexWebrtc, Arc::new(TestPort::default())).await;
    let (tx, rx) = mpsc::channel(1);
    call.media.codex = Some(rx);
    tx.try_send(sideband_warning()).unwrap();
    drop(tx);
    let (_attach, rx) = tokio::sync::oneshot::channel();
    let reason = timeout(
        Duration::from_secs(3),
        call.drive(rx, Duration::from_secs(30), None, None),
    )
    .await
    .unwrap();
    assert_eq!(reason, LiveV2Code::Disconnected);
}

#[tokio::test]
async fn review_openai_final_then_next_speech_preserves_the_finished_reply() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let started = begin(&base, &service).await;
    let mut ws = connect(&base, &service, &started).await.unwrap();
    let _ = next(&mut ws).await;
    send(&mut ws,&started,1,"provider_event",json!({"type":"final","role":"assistant","itemId":"answer","responseId":"one","text":"complete reply"})).await;
    let reply = caption(&mut ws).await;
    assert_eq!(reply.op, LiveV2Op::Final);
    send(
        &mut ws,
        &started,
        2,
        "provider_event",
        json!({"type":"speech_start","itemId":"in"}),
    )
    .await;
    loop {
        let LiveV2Payload::Phase(p) = next(&mut ws).await.payload else {
            panic!("unexpected interruption")
        };
        assert_eq!(p.output, LiveV2OutputPhase::Idle);
        if p.input == LiveV2InputPhase::Speech {
            break;
        }
    }
    send(&mut ws, &started, 3, "resync", json!({"afterSeq":0})).await;
    loop {
        if let LiveV2Payload::Snapshot(s) = next(&mut ws).await.payload {
            assert!(!s.generations[0].cut);
            assert_eq!(s.recent_finals[0].caption.op, LiveV2Op::Final);
            break;
        }
    }
    service.shutdown().await;
    server.abort();
}

async fn test_call(kind: LiveV2Transport, port: Arc<TestPort>) -> super::Call {
    use super::{Recorder, id, unique};
    let principal = LivePrincipal {
        subject: unique().unwrap(),
        connection: unique().unwrap(),
        session: unique().unwrap(),
        epoch: unique().unwrap(),
    };
    let port: super::Port = port;
    let binding = super::resolve(&port, &principal, 1, &id("thread:a").unwrap(), kind)
        .await
        .unwrap();
    super::Call {
        recorder: Arc::new(Mutex::new(Recorder::new(
            principal.session.clone(),
            principal.epoch.clone(),
        ))),
        principal,
        kind,
        features: binding.features.clone(),
        binding: Some(binding),
        port: Some(port),
        revision: 1,
        media: Default::default(),
        actions: Default::default(),
        calls: Default::default(),
        seen: Default::default(),
        pending: Default::default(),
        switching: false,
        wire: None,
    }
}

#[tokio::test]
async fn review_gemini_delayed_tool_never_retargets_across_threads() {
    let port = Arc::new(TestPort::default());
    let mut call = test_call(LiveV2Transport::GeminiPcm, port.clone()).await;
    let transition = call.select_scope(super::id("thread:b").unwrap());
    if transition.is_ok() {
        let done = call.actions.join_next().await.unwrap().unwrap();
        call.complete(done).unwrap();
    }
    let _ = call.gemini(super::gemini::Event::Tool {
        call_id: super::id("late").unwrap(),
        goal: LiveV2Input::new("old context").unwrap(),
    });
    while let Some(done) = call.actions.join_next().await {
        call.complete(done.unwrap()).unwrap();
    }
    assert_eq!(port.calls.load(Ordering::SeqCst), 0);
    assert_eq!(transition, Err(LiveV2Code::ScopeChanged));
}

#[tokio::test]
async fn review_losing_pcm_ends_the_epoch_instead_of_splicing_utterances() {
    use axum::{Router, extract::WebSocketUpgrade, routing::get};
    let mut call = test_call(LiveV2Transport::LocalStt, Arc::new(TestPort::default())).await;
    let (pcm, _stalled_worker) = mpsc::channel(1);
    pcm.try_send(vec![1, 2]).unwrap();
    call.media.pcm = Some(pcm);
    let (attach, rx) = tokio::sync::oneshot::channel();
    let attach = Arc::new(Mutex::new(Some(attach)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let route = Router::new().route(
        "/",
        get(move |upgrade: WebSocketUpgrade| async move {
            upgrade.on_upgrade(move |socket| async move {
                let _ = attach
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(super::Attachment {
                        socket,
                        cancel: None,
                    });
            })
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/"))
        .await
        .unwrap();
    ws.send(Message::Binary(vec![0, 0].into())).await.unwrap();
    ws.close(None).await.unwrap();
    let reason = timeout(
        Duration::from_secs(3),
        call.drive(rx, Duration::from_secs(3), None, None),
    )
    .await
    .unwrap();
    assert_eq!(reason, LiveV2Code::Overloaded);
    server.abort();
}

#[tokio::test]
async fn seam_binds_authenticated_owners_and_releases_the_exact_principal() {
    let (_dir, service, base, server) = spawn_test_server(false).await;
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    let started = begin(&base, &service).await;
    let owner = port.bindings.lock().unwrap()[0].principal.clone();
    assert_eq!(owner.subject.as_str(), "local:owner");
    assert!(owner.connection.as_str().starts_with("conn:"));
    assert_eq!(owner.epoch.as_str(), "1");
    assert_eq!(owner.session, started.session_id);
    assert_eq!(owner.epoch, started.epoch);
    let mut ws = connect(&base, &service, &started).await.unwrap();
    let _ = next(&mut ws).await;
    send(&mut ws, &started, 1, "stop", json!({})).await;
    timeout(Duration::from_secs(3), port.disconnected.notified())
        .await
        .unwrap();
    assert!(
        port.subscribed
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .is_closed()
    );
    let (tx, rx) = tokio::sync::watch::channel(false);
    let request = serde_json::from_value(
        json!({"targetRef":"bot:bot1:thread:t1","media":{"kind":"openai_webrtc","offer":"v=0"}}),
    )
    .unwrap();
    let mobile = v2::start(
        service.clone(),
        v2::Owner::phone("dev1", "noise-a"),
        request,
        Some(rx),
        service.live_action_port(),
    )
    .await
    .unwrap();
    let scope = port.bindings.lock().unwrap()[1].clone();
    assert_eq!(scope.kind, LiveV2Scope::Bot);
    assert_eq!(scope.selected.as_str(), "bot:bot1:thread:t1");
    assert_eq!(scope.principal.subject.as_str(), "phone:dev1");
    assert_eq!(scope.principal.session, mobile.session_id);
    assert_eq!(scope.principal.epoch.as_str(), "2");
    assert_ne!(scope.principal.connection, owner.connection);
    tx.send_replace(true);
    timeout(Duration::from_secs(3), port.disconnected.notified())
        .await
        .unwrap();
    assert_eq!(*port.ended.lock().unwrap(), [owner, scope.principal]);
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn seam_never_resolves_untyped_or_malformed_targets() {
    let (_dir, service, _base, server) = spawn_test_server(false).await;
    let port = Arc::new(TestPort::default());
    assert!(service.attach_live_action_port(port.clone()).is_ok());
    for bad in [
        "raw",
        "thread:",
        "thread: ",
        "bot:b:thread:",
        "bot::thread:t",
        "bot:b:host:h",
        "host:a",
    ] {
        let mut request = offer();
        request["targetRef"] = json!(bad);
        let result = v2::start(
            service.clone(),
            v2::Owner::local(),
            serde_json::from_value(request).unwrap(),
            None,
            service.live_action_port(),
        )
        .await;
        assert_eq!(result.unwrap_err(), LiveV2Code::InvalidFrame);
    }
    assert!(port.bindings.lock().unwrap().is_empty());
    service.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn seam_accepts_peer_hosts_and_denies_unqualified_hosts() {
    for (host, allowed) in [("peer:node1", true), ("peer:", false), ("node1", false)] {
        let port: super::Port = Arc::new(TestPort {
            host: LiveV2Id::new(host),
            ..TestPort::default()
        });
        let principal = LivePrincipal {
            subject: super::id("local:owner").unwrap(),
            connection: super::id("conn:1").unwrap(),
            session: super::unique().unwrap(),
            epoch: super::id("1").unwrap(),
        };
        let result = super::resolve(
            &port,
            &principal,
            1,
            &super::id("bot:bot1").unwrap(),
            LiveV2Transport::OpenaiWebrtc,
        )
        .await;
        if allowed {
            let scope = result.unwrap().scope;
            assert_eq!(scope.kind, LiveV2Scope::Bot);
            assert_eq!(scope.host.as_str(), host);
        } else {
            assert!(matches!(result, Err(LiveV2Code::NotAllowed)));
        }
    }
}

#[tokio::test]
async fn read_only_proposals_require_thread_observation_and_live_read_authority() {
    use super::{Request, id};
    let port = Arc::new(TestPort::default());
    let mut call = test_call(LiveV2Transport::OpenaiWebrtc, port.clone()).await;
    call.features.work_scopes.clear();
    let proposal = || {
        Request::Propose(
            id("thread:a").unwrap(),
            LiveV2Input::new("thread.list").unwrap(),
        )
    };
    for observation in [LiveV2Observation::Browser, LiveV2Observation::Screen] {
        call.features.observations = vec![observation];
        assert_eq!(
            call.action(id("event").unwrap(), None, proposal()),
            Err(LiveV2Code::NotAllowed)
        );
    }
    call.features.observations = vec![LiveV2Observation::Thread];
    for request in [
        Request::Propose(
            id("thread:b").unwrap(),
            LiveV2Input::new("thread.list").unwrap(),
        ),
        Request::Decide(id("r").unwrap(), true),
        Request::Cancel(id("job").unwrap()),
    ] {
        assert_eq!(
            call.action(id("event").unwrap(), None, request),
            Err(LiveV2Code::NotAllowed)
        );
    }
    // TestPort allows Propose but refuses Read.
    call.action(id("read").unwrap(), None, proposal()).unwrap();
    let done = call.actions.join_next().await.unwrap().unwrap();
    assert_eq!(call.complete(done), Err(LiveV2Code::NotAllowed));
    assert_eq!(port.calls.load(Ordering::SeqCst), 0);
}
