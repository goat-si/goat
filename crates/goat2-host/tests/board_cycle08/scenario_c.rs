//! Real socket subscription and cursor replay at a CI-sized scale.
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BoardId, BoardPostInput, BoardTrustPartition, ClientFrame, ThreadId};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
use goat2_host_ports::board::{BoardCaller, BoardEffectiveWakePolicy, BoardService};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

#[cfg(target_os = "linux")]
use super::common::{Scratch, rss_mib};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn next_text(ws: &mut Socket) -> Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let message = ws
                .next()
                .await
                .expect("socket closed")
                .expect("socket error");
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
            }
        }
    })
    .await
    .expect("timed out waiting for socket frame")
}

async fn subscribe(
    ws: &mut Socket,
    board: &BoardId,
    cursor: Option<(u64, &str)>,
) -> (String, Vec<u64>) {
    let mut input = json!({"type":"subscribe_board", "reqId":"sub", "boardId":board});
    if let Some((seq, epoch)) = cursor {
        input["afterSeq"] = json!(seq);
        input["epoch"] = json!(epoch);
    }
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    ws.send(Message::text(serde_json::to_string(&frame).unwrap()))
        .await
        .unwrap();
    let mut received = Vec::new();
    loop {
        let frame = next_text(ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            received.push(frame["update"]["event"]["seq"].as_u64().unwrap());
        }
        if frame["type"] == "command_result" && frame["reqId"] == "sub" {
            assert_eq!(frame["ok"], true, "{frame}");
            let epoch = frame["value"]["boardSubscription"]["summary"]["epoch"]
                .as_str()
                .unwrap()
                .to_owned();
            return (epoch, received);
        }
    }
}

/// One post as the person (the WebSocket person path). Agent members are held to the board's
/// per-member rate limit (20 posts per 5 minutes), so a 1,000 events/s stream can only come from the
/// person or the host; this measures the board's ingest and live fan-out, not an agent's pace.
async fn post(host: &Host, _owner: &ThreadId, board: &BoardId, index: usize) -> u64 {
    let input: BoardPostInput = serde_json::from_value(json!({
        "boardId":board, "kind":"progress", "text":"progress", "clientRequestId":format!("c08-{index}")
    })).unwrap();
    host.board()
        .service()
        .post(&BoardCaller::Person, input)
        .await
        .unwrap()
        .event
        .seq
}

#[tokio::test]
async fn socket_reconnect_recovers_each_post_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let mut opts = HostOptions::new(
        path.to_path_buf(),
        1,
        "ui-token".into(),
        path.to_string_lossy().into_owned(),
    );
    opts.skills_home_dir = Some(path.join("no-home"));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start: ClientFrame = serde_json::from_value(json!({
        "type":"start_thread", "reqId":"owner", "clientRequestId":"owner", "kind":"user", "title":"owner",
        "modelSelection":{"instanceId":"codex", "model":"m"}
    })).unwrap();
    let owner = host.command(start).await.unwrap().thread_id.unwrap();
    let board = BoardId::for_owner(&owner);
    host.board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::BoardOnly,
        )
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, router(Arc::new(host.clone()))).into_future());
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let (epoch, initial) = subscribe(&mut ws, &board, None).await;
    assert!(initial.is_empty());
    let mut posted = Vec::new();
    for index in 0..8 {
        posted.push(post(&host, &owner, &board, index).await);
    }
    let mut observed = Vec::new();
    while observed.len() < posted.len() {
        let frame = next_text(&mut ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            observed.push(frame["update"]["event"]["seq"].as_u64().unwrap());
        }
    }
    assert_eq!(observed, posted);
    ws.close(None).await.unwrap();
    for index in 8..12 {
        posted.push(post(&host, &owner, &board, index).await);
    }
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let (_, mut replay) = subscribe(&mut ws, &board, Some((posted[7], &epoch))).await;
    while replay.len() < 4 {
        let frame = next_text(&mut ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            replay.push(frame["update"]["event"]["seq"].as_u64().unwrap());
        }
    }
    assert_eq!(replay, posted[8..]);
    ws.close(None).await.unwrap();
    server.abort();
    let _ = server.await;
    host.shutdown().await;
}

#[derive(Default)]
#[cfg(target_os = "linux")]
struct CommitTimes(std::sync::Mutex<std::collections::HashMap<u64, std::time::Instant>>);

#[cfg(target_os = "linux")]
impl goat2_host_ports::board::BoardEffects for CommitTimes {
    fn post_committed(&self, _: &BoardId, outcome: &goat2_host_ports::board::PostOutcome) {
        self.0
            .lock()
            .unwrap()
            .insert(outcome.result.event.seq, std::time::Instant::now());
    }
    fn tombstoned(&self, _: &BoardId, _: &goat2_host_ports::board::TombstoneOutcome) {}
}

#[cfg(target_os = "linux")]
async fn collect_events(mut ws: Socket, count: usize) -> (Socket, Vec<(u64, std::time::Instant)>) {
    let mut seen = Vec::with_capacity(count);
    while seen.len() < count {
        let frame = next_text(&mut ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            seen.push((
                frame["update"]["event"]["seq"].as_u64().unwrap(),
                std::time::Instant::now(),
            ));
        }
        if frame["type"] == "ping" {
            let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
            ws.send(Message::text(pong)).await.unwrap();
        }
    }
    (ws, seen)
}

#[cfg(target_os = "linux")]
fn result(metric: &str, value: f64, unit: &str, slo: &str, pass: bool) {
    println!(
        "C08RESULT {}",
        json!({"scenario":"C", "metric":metric, "value":value, "unit":unit, "slo":slo, "pass":pass})
    );
}

/// 10,000 unique progress posts through the real board service and socket. Ingest rate is posts
/// divided by wall time from the first post call to the last post response. For every seq, latency
/// runs from the host's post-commit effect callback (registered ahead of the WS listener) to reading
/// the frame, including the offline interval. The callback occurs after the durable write, so this
/// is a lower bound: it omits the write-to-callback delay. Request-start-to-frame is an upper bound;
/// its percentiles must satisfy the latency SLO. Percentiles are nearest-rank over 10,000 samples.
/// After 5,000 received events the connection closes, 10 commits happen offline, and reconnect
/// recovery runs from connect start until all ten replay frames arrive. RSS is Linux VmRSS, sampled
/// every five seconds during a soak targeting 5 posts/s after 50 warm-up posts, and its MiB/hour
/// is the least-squares slope against actual elapsed seconds. Missed rate ticks are skipped and
/// the achieved posting rate is reported. C08_SOAK_SECS defaults to 600.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "10,000-event stream and ten-minute RSS soak"]
async fn c08_c_full() {
    let scratch = Scratch::open("c");
    let path = scratch.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let mut opts = HostOptions::new(
        path.to_path_buf(),
        1,
        "ui-token".into(),
        path.to_string_lossy().into_owned(),
    );
    opts.skills_home_dir = Some(path.join("no-home"));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start: ClientFrame = serde_json::from_value(json!({"type":"start_thread", "reqId":"owner", "clientRequestId":"owner", "kind":"user", "title":"owner", "modelSelection":{"instanceId":"codex", "model":"m"}})).unwrap();
    let owner = host.command(start).await.unwrap().thread_id.unwrap();
    let board = BoardId::for_owner(&owner);
    host.board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::BoardOnly,
        )
        .await
        .unwrap();
    let commits = Arc::new(CommitTimes::default());
    let listener_id = host.board().effects().register(commits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, router(Arc::new(host.clone()))).into_future());
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let (epoch, initial) = subscribe(&mut ws, &board, None).await;
    assert!(initial.is_empty());
    let first_reader = tokio::spawn(collect_events(ws, 5000));
    let began = std::time::Instant::now();
    let mut posted = Vec::with_capacity(10_000);
    let mut starts = Vec::with_capacity(10_000);
    for index in 0..5000 {
        starts.push(std::time::Instant::now());
        posted.push(post(&host, &owner, &board, index).await);
    }
    let (mut ws, mut seen) = first_reader.await.unwrap();
    ws.close(None).await.unwrap();
    for index in 5000..5010 {
        starts.push(std::time::Instant::now());
        posted.push(post(&host, &owner, &board, index).await);
    }
    let reconnect_start = std::time::Instant::now();
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let (_, initial) = subscribe(&mut ws, &board, Some((posted[4999], &epoch))).await;
    assert!(initial.is_empty());
    let (ws, replay) = collect_events(ws, 10).await;
    let reconnect_ms = reconnect_start.elapsed().as_secs_f64() * 1000.0;
    seen.extend(replay);
    let second_reader = tokio::spawn(collect_events(ws, 4990));
    for index in 5010..10_000 {
        starts.push(std::time::Instant::now());
        posted.push(post(&host, &owner, &board, index).await);
    }
    let ingest_secs = began.elapsed().as_secs_f64();
    let (mut ws, rest) = second_reader.await.unwrap();
    seen.extend(rest);
    let observed: Vec<_> = seen.iter().map(|(seq, _)| *seq).collect();
    let observed_unique: std::collections::BTreeSet<_> = observed.iter().copied().collect();
    let recovered = posted
        .iter()
        .filter(|seq| observed_unique.contains(*seq))
        .count();
    let duplicates = observed.len() - observed_unique.len();
    result(
        "events_recovered",
        recovered as f64,
        "events",
        "=10000",
        recovered == 10_000,
    );
    result(
        "duplicate_frames",
        duplicates as f64,
        "frames",
        "=0",
        duplicates == 0,
    );
    assert!(
        observed == posted,
        "socket events missing, reordered or duplicated; first mismatch at {:?}",
        observed.iter().zip(&posted).position(|(a, b)| a != b)
    );
    let mut latencies: Vec<_> = {
        let stamps = commits.0.lock().unwrap();
        seen.iter()
            .map(|(seq, received)| {
                received
                    .duration_since(*stamps.get(seq).expect("missing commit callback"))
                    .as_secs_f64()
                    * 1000.0
            })
            .collect()
    };
    latencies.sort_by(f64::total_cmp);
    let p95 = latencies[9499];
    let p99 = latencies[9899];
    let mut upper: Vec<_> = seen
        .iter()
        .zip(&starts)
        .map(|((_, received), start)| received.duration_since(*start).as_secs_f64() * 1000.0)
        .collect();
    upper.sort_by(f64::total_cmp);
    let upper_p95 = upper[9499];
    let upper_p99 = upper[9899];
    let throughput = posted.len() as f64 / ingest_secs;
    result(
        "ingest_throughput",
        throughput,
        "events/s",
        ">=1000",
        throughput >= 1000.0,
    );
    result(
        "ws_notification_latency_p95",
        p95,
        "ms",
        "informational",
        true,
    );
    result(
        "ws_notification_latency_p99",
        p99,
        "ms",
        "informational",
        true,
    );
    result(
        "ws_latency_upper_p95",
        upper_p95,
        "ms",
        "<=100",
        upper_p95 <= 100.0,
    );
    result(
        "ws_latency_upper_p99",
        upper_p99,
        "ms",
        "<=250",
        upper_p99 <= 250.0,
    );
    result(
        "reconnect_recovery",
        reconnect_ms,
        "ms",
        "<=2000",
        reconnect_ms <= 2000.0,
    );
    host.board().effects().unregister(listener_id);
    drop(commits);
    drop(posted);
    drop(observed);
    drop(observed_unique);
    drop(seen);
    drop(latencies);
    drop(upper);
    drop(starts);
    let (drained, mut drain_count) = tokio::sync::watch::channel(0usize);
    let drain = tokio::spawn(async move {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
                        drained.send_modify(|n| *n += 1);
                    }
                    // A client answers the host's heartbeat, as the apps do.
                    if frame["type"] == "ping" {
                        let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
                        ws.send(Message::text(pong)).await.unwrap();
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => panic!("soak socket failed: {error}"),
                None => panic!("soak socket closed"),
            }
        }
    });
    for index in 10_000..10_050 {
        post(&host, &owner, &board, index).await;
    }
    tokio::time::timeout(Duration::from_secs(20), async {
        while *drain_count.borrow_and_update() < 50 {
            drain_count
                .changed()
                .await
                .expect("soak socket reader stopped");
        }
    })
    .await
    .expect("warm-up events did not reach the socket");
    let seconds: u64 = match std::env::var("C08_SOAK_SECS") {
        Ok(value) => value.parse().expect("invalid C08_SOAK_SECS"),
        Err(std::env::VarError::NotPresent) => 600,
        Err(error) => panic!("invalid C08_SOAK_SECS: {error}"),
    };
    assert!(seconds >= 5, "C08_SOAK_SECS must be at least five seconds");
    let soak_start = std::time::Instant::now();
    let start_rss = rss_mib();
    let mut samples = vec![(0.0, start_rss)];
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut next_sample = 5.0;
    let mut index = 10_050;
    while soak_start.elapsed() < Duration::from_secs(seconds) {
        tick.tick().await;
        post(&host, &owner, &board, index).await;
        index += 1;
        let elapsed = soak_start.elapsed().as_secs_f64();
        if elapsed >= next_sample {
            samples.push((elapsed, rss_mib()));
            next_sample += 5.0;
        }
    }
    let expected_drain = 50 + index - 10_050;
    tokio::time::timeout(Duration::from_secs(2), async {
        while *drain_count.borrow_and_update() < expected_drain {
            drain_count
                .changed()
                .await
                .expect("soak socket reader stopped");
        }
    })
    .await
    .expect("soak socket failed to catch up");
    let duration = soak_start.elapsed().as_secs_f64();
    let end_rss = rss_mib();
    samples.push((duration, end_rss));
    let n = samples.len() as f64;
    let mean_t = samples.iter().map(|(t, _)| t).sum::<f64>() / n;
    let mean_rss = samples.iter().map(|(_, r)| r).sum::<f64>() / n;
    let numerator = samples
        .iter()
        .map(|(t, r)| (t - mean_t) * (r - mean_rss))
        .sum::<f64>();
    let denominator = samples
        .iter()
        .map(|(t, _)| (t - mean_t).powi(2))
        .sum::<f64>();
    let slope = numerator / denominator * 3600.0;
    let soak_rate = (index - 10_050) as f64 / duration;
    result("rss_start", start_rss, "MiB", "informational", true);
    result("rss_end", end_rss, "MiB", "informational", true);
    result(
        "soak_post_rate",
        soak_rate,
        "posts/s",
        ">=4.9",
        soak_rate >= 4.9,
    );
    result(
        "rss_duration",
        duration,
        "s",
        ">=configured",
        duration >= seconds as f64,
    );
    result("rss_slope", slope, "MiB/hour", "<=5", slope <= 5.0);
    assert!(!drain.is_finished(), "soak socket reader stopped early");
    drain.abort();
    match drain.await {
        Err(error) if error.is_cancelled() => {}
        other => panic!("soak socket reader failed: {other:?}"),
    }
    server.abort();
    let _ = server.await;
    host.shutdown().await;
    assert!(
        throughput >= 1000.0
            && upper_p95 <= 100.0
            && upper_p99 <= 250.0
            && reconnect_ms <= 2000.0
            && soak_rate >= 4.9
            && slope <= 5.0,
        "one or more C SLOs failed"
    );
}
