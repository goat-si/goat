//! A call says so when the Codex turn behind the voice fails (#7453). The frames are what
//! codex app-server 0.180.0 wrote for a dead endpoint, HTTP 401, a usage limit and HTTP 500.
use super::*;
use goat2_engine_codex::{
    realtime::{CodexRealtimeBridge, CodexRealtimeError, CodexRealtimeStartRequest},
    transport::Connection,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// A codex app-server in memory: frames go in through one channel, spoken notices come out of the other.
struct AppServer {
    frames: Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
    spoken: mpsc::UnboundedSender<String>,
}

#[async_trait]
impl super::super::super::CodexRealtimeStarter for AppServer {
    fn is_available(&self) -> bool {
        true
    }
    async fn start(
        &self,
        request: CodexRealtimeStartRequest,
    ) -> Result<super::super::super::StartedCodexSession, CodexRealtimeError> {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let (read, write) = tokio::io::split(client);
        let (conn, inbound) = Connection::start(write, read, None);
        let mut frames = self.frames.lock().unwrap().take().unwrap();
        let spoken = self.spoken.clone();
        tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut lines = BufReader::new(read).lines();
            loop {
                let mut out = Vec::new();
                tokio::select! {
                    line = lines.next_line() => {
                        let Ok(Some(line)) = line else { return };
                        let frame: Value = serde_json::from_str(&line).unwrap();
                        if frame["id"].is_null() {
                            continue;
                        }
                        let result = match frame["method"].as_str().unwrap() {
                            "thread/start" => json!({"thread":{"id":"t"}}),
                            "thread/realtime/listVoices" => json!({"voices":{}}),
                            "thread/realtime/start" => {
                                out.push(json!({"method":"thread/realtime/sdp","params":{"threadId":"t","sdp":SDP}}));
                                json!({})
                            }
                            "thread/realtime/appendSpeech" => {
                                let _ = spoken.send(frame["params"]["text"].as_str().unwrap().into());
                                json!({})
                            }
                            _ => json!({}),
                        };
                        out.insert(0, json!({"id":frame["id"],"result":result}));
                    }
                    Some(frame) = frames.recv() => out.push(frame),
                }
                for frame in out {
                    if write
                        .write_all(format!("{frame}\n").as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
        });
        let started = CodexRealtimeBridge::start_on_connection(conn, inbound, request).await?;
        Ok(super::super::super::StartedCodexSession {
            sdp_answer: started.sdp_answer,
            realtime_session_id: started.realtime_session_id,
            voices: started.voices,
            bridge: Some(started.bridge),
            events: Some(started.events),
        })
    }
}

fn error(turn: &str, message: &str, info: Value, will_retry: bool) -> Value {
    json!({"method":"error","params":{"threadId":"t","turnId":turn,"willRetry":will_retry,
        "error":{"message":message,"codexErrorInfo":info,"additionalDetails":null,"misalignment":null}}})
}
fn retrying(turn: &str, message: &str, status: Value) -> Value {
    let info = json!({"responseStreamDisconnected":{"httpStatusCode":status}});
    error(turn, message, info, true)
}
fn completed(turn: &str, status: &str, info: Value) -> Value {
    let error =
        (!info.is_null()).then(|| json!({"message":"private detail","codexErrorInfo":info}));
    json!({"method":"turn/completed","params":{"threadId":"t",
        "turn":{"id":turn,"items":[],"status":status,"error":error}}})
}

struct Bench {
    codex: mpsc::UnboundedSender<Value>,
    spoken: mpsc::UnboundedReceiver<String>,
    ws: Socket,
    started: LiveV2Started,
    service: Arc<SpeechService>,
    server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}
impl Bench {
    async fn start(locale: &str) -> Self {
        let (_dir, service, base, server) = spawn_test_server(false).await;
        let (codex, frames) = mpsc::unbounded_channel();
        let (said, spoken) = mpsc::unbounded_channel();
        service.live_voice().set_codex_starter(Arc::new(AppServer {
            frames: Mutex::new(Some(frames)),
            spoken: said,
        }));
        let started = reqwest::Client::new()
            .post(format!("{base}{}", v2::SESSIONS_PATH))
            .bearer_auth(service.ui_token())
            .json(&json!({"targetRef":"bot:b","locale":locale,
                "media":{"kind":"codex_webrtc","offer":SDP}}))
            .send()
            .await
            .unwrap()
            .json::<LiveV2Started>()
            .await
            .unwrap();
        let mut ws = connect(&base, &service, &started).await.unwrap();
        assert!(matches!(
            next(&mut ws).await.payload,
            LiveV2Payload::Snapshot(_)
        ));
        Self {
            codex,
            spoken,
            ws,
            started,
            service,
            server,
            _dir,
        }
    }
    async fn card(&mut self) -> LiveV2Work {
        match next(&mut self.ws).await.payload {
            LiveV2Payload::Work(work) => work,
            other => panic!("expected a work card, received {other:?}"),
        }
    }
    async fn said(&mut self) -> String {
        timeout(Duration::from_secs(3), self.spoken.recv())
            .await
            .expect("the voice says it")
            .unwrap()
    }
    /// The next thing on the page is a caption: nothing else was shown, and the call goes on.
    async fn goes_on(&mut self) {
        self.codex
            .send(json!({"method":"thread/realtime/transcript/done",
                "params":{"threadId":"t","role":"user","text":"still here"}}))
            .unwrap();
        assert_eq!(
            caption(&mut self.ws).await.text.unwrap().as_str(),
            "still here"
        );
    }
    async fn stop(self) {
        self.service.shutdown().await;
        self.server.abort();
    }
}

const LOST: &str = "Codex can't reach its model. Retrying.";

/// Each expected card is shown for one job and spoken once, and the call goes on.
async fn shows_and_says(frames: Vec<Value>, expected: &[(LiveV2WorkState, &str)]) {
    let mut bench = Bench::start("en-US").await;
    for frame in frames {
        bench.codex.send(frame).unwrap();
    }
    let mut job = None;
    for (state, title) in expected {
        let card = bench.card().await;
        assert_eq!((card.state, card.title.as_str()), (*state, *title));
        assert_eq!(card.target_ref.as_str(), "bot:b");
        // Codex's own text can name an address or an account, so it stays on this machine.
        assert_eq!(card.summary, None);
        assert_eq!(job.get_or_insert(card.job_id.clone()), &card.job_id);
        assert_eq!(bench.said().await, *title);
    }
    bench.goes_on().await;
    assert!(bench.spoken.try_recv().is_err(), "said once");
    bench.stop().await;
}

/// Codex retries a dead endpoint without a limit, so the retry is all the page ever gets.
#[tokio::test]
async fn a_dead_endpoint_is_shown_and_spoken_while_codex_retries() {
    let lost = || retrying("a", "Reconnecting... waiting for network", Value::Null);
    shows_and_says(vec![lost(), lost()], &[(LiveV2WorkState::Running, LOST)]).await;
}

#[tokio::test]
async fn a_refused_sign_in_is_shown_and_spoken() {
    let refused = json!({"httpConnectionFailed":{"httpStatusCode":401}});
    shows_and_says(
        vec![
            retrying("a", "Reconnecting... 1/5", json!(401)),
            retrying("a", "Reconnecting... 2/5", json!(401)),
            error("a", "unexpected status 401", refused.clone(), false),
            completed("a", "failed", refused),
        ],
        &[
            (
                LiveV2WorkState::Running,
                "Codex's sign-in was refused. Retrying.",
            ),
            (
                LiveV2WorkState::Failed,
                "Codex's sign-in was refused. The work failed.",
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_usage_limit_is_shown_and_spoken() {
    let limit = json!("usageLimitExceeded");
    shows_and_says(
        vec![
            error("a", "You've hit your usage limit.", limit.clone(), false),
            completed("a", "failed", limit),
        ],
        &[(
            LiveV2WorkState::Failed,
            "Codex hit its usage limit. The work failed.",
        )],
    )
    .await;
}

#[tokio::test]
async fn a_server_error_is_shown_and_spoken() {
    let down = json!("internalServerError");
    shows_and_says(
        vec![
            retrying("a", "Reconnecting... 1/5", Value::Null),
            error("a", "high demand", down.clone(), false),
            completed("a", "failed", down),
        ],
        &[
            (LiveV2WorkState::Running, LOST),
            (
                LiveV2WorkState::Failed,
                "Codex ran into a problem. The work failed.",
            ),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_turn_that_recovers_settles_its_card_and_a_good_turn_shows_nothing() {
    let mut bench = Bench::start("ko_KR").await;
    bench
        .codex
        .send(completed("quiet", "completed", Value::Null))
        .unwrap();
    bench
        .codex
        .send(completed("cut", "interrupted", Value::Null))
        .unwrap();
    // Another thread of the same process is not this call's work.
    let mut foreign = completed("a", "failed", json!("other"));
    foreign["params"]["threadId"] = json!("elsewhere");
    bench.codex.send(foreign).unwrap();
    bench.goes_on().await;

    bench
        .codex
        .send(retrying("a", "Reconnecting... 1/5", Value::Null))
        .unwrap();
    let shown = bench.card().await;
    assert_eq!(
        shown.title.as_str(),
        "Codex가 모델에 연결하지 못하고 있어요. 다시 시도하는 중이에요."
    );
    assert_eq!(bench.said().await, shown.title.as_str());
    bench
        .codex
        .send(completed("a", "completed", Value::Null))
        .unwrap();
    let settled = bench.card().await;
    assert_eq!(settled.job_id, shown.job_id);
    assert_eq!(settled.state, LiveV2WorkState::Succeeded);

    bench
        .codex
        .send(retrying("b", "Reconnecting... 1/5", Value::Null))
        .unwrap();
    let second = bench.card().await;
    assert_ne!(second.job_id, shown.job_id);
    bench.said().await;
    bench
        .codex
        .send(completed("b", "interrupted", Value::Null))
        .unwrap();
    assert_eq!(bench.card().await.state, LiveV2WorkState::Cancelled);
    assert!(
        bench.spoken.try_recv().is_err(),
        "good news is not announced"
    );

    // A page that comes back still sees what happened.
    let started = bench.started.clone();
    send(&mut bench.ws, &started, 1, "resync", json!({"afterSeq":0})).await;
    let LiveV2Payload::Snapshot(snapshot) = next(&mut bench.ws).await.payload else {
        panic!("expected a snapshot")
    };
    assert_eq!(snapshot.jobs.len(), 2);
    bench.stop().await;
}

/// Both cards settle, whichever turn Codex finishes first.
#[tokio::test]
async fn two_turns_in_trouble_settle_their_own_cards() {
    let mut bench = Bench::start("en-US").await;
    let mut jobs = Vec::new();
    for turn in ["a", "b"] {
        let lost = retrying(turn, "Reconnecting... 1/5", Value::Null);
        bench.codex.send(lost).unwrap();
        jobs.push(bench.card().await.job_id);
        bench.said().await;
    }
    for (turn, job) in ["a", "b"].into_iter().zip(jobs) {
        let done = completed(turn, "completed", Value::Null);
        bench.codex.send(done).unwrap();
        let card = bench.card().await;
        assert_eq!((card.job_id, card.state), (job, LiveV2WorkState::Succeeded));
    }
    bench.stop().await;
}

/// Pages with Live v2 switched off still call over v1, where an error event would end the call.
#[tokio::test]
async fn a_v1_call_tells_it_in_the_transcript_and_stays_open() {
    let (_dir, service, _base, server) = spawn_test_server(false).await;
    let (codex, frames) = mpsc::unbounded_channel();
    let (said, _spoken) = mpsc::unbounded_channel();
    service.live_voice().set_codex_starter(Arc::new(AppServer {
        frames: Mutex::new(Some(frames)),
        spoken: said,
    }));
    let request = serde_json::from_value(json!({"mode":"bot_live",
        "transport":"codex_webrtc_v3_byos","botId":"b","sdpOffer":SDP,"locale":"ko-KR"}));
    let started = service
        .live_voice()
        .start_session(&service, request.unwrap())
        .await
        .unwrap();
    let mut events = service
        .live_voice()
        .get_session(&started.session_id)
        .unwrap()
        .subscribe();
    let limit = json!("usageLimitExceeded");
    codex.send(completed("a", "failed", limit)).unwrap();
    let event = timeout(Duration::from_secs(3), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(&event, LiveVoiceServerEvent::TranscriptDone { role, text, .. }
            if role == "assistant" && text == "Codex 사용 한도에 도달했어요. 작업에 실패했어요."),
        "{event:?}"
    );
    assert!(
        service
            .live_voice()
            .get_session(&started.session_id)
            .is_some()
    );
    service.shutdown().await;
    server.abort();
}
