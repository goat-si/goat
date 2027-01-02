//! The mesh-30 fake host as a process: boot frames over a real WebSocket, churn batches, resume
//! by cursor after a drop, an overflow caught up in place on the same socket, cards_reset only
//! after POST /epoch, the metrics.

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use goat2_contracts::{CardCursor, ClientFrame, HostFrame, ResetReason};
use goat2_parity::mesh30::http;
use goat2_parity::mesh30::metrics::MetricsReport;
use goat2_parity::mesh30::server::ReadyLine;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

struct Host {
    child: Child,
    ready: ReadyLine,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(args: &[&str]) -> Host {
    let mut child = Command::new(env!("CARGO_BIN_EXE_goat2-parity-mesh-host"))
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ready: ReadyLine = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
    Host { child, ready }
}

fn connect(host: &Host) -> Ws {
    let (ws, _) =
        tungstenite::connect(format!("{}?token={}", host.ready.ws_url, host.ready.token)).unwrap();
    if let MaybeTlsStream::Plain(s) = ws.get_ref() {
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    }
    ws
}

fn send(ws: &mut Ws, frame: &ClientFrame) {
    ws.send(Message::text(serde_json::to_string(frame).unwrap()))
        .unwrap();
}

/// The next host frame, checked to round-trip byte for byte through goat2-contracts.
fn next(ws: &mut Ws) -> HostFrame {
    loop {
        match ws.read().unwrap() {
            Message::Text(text) => {
                let frame: HostFrame = serde_json::from_str(text.as_str())
                    .unwrap_or_else(|e| panic!("{e}: {}", text.as_str()));
                assert_eq!(serde_json::to_string(&frame).unwrap(), text.as_str());
                return frame;
            }
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

/// Frames up to and including cards_caught_up: (saw cards_reset, cards, cursor).
fn until_caught_up(ws: &mut Ws, sub: &str) -> (Option<ResetReason>, usize, CardCursor) {
    let mut reset = None;
    let mut cards = 0;
    loop {
        match next(ws) {
            HostFrame::CardsReset { sub_id, reason, .. } if sub_id == sub => reset = Some(reason),
            HostFrame::CardChanged { sub_id, .. } if sub_id == sub => cards += 1,
            HostFrame::CardsCaughtUp {
                remotes_truncated: _,
                sub_id,
                cursor,
                ..
            } if sub_id == sub => {
                return (reset, cards, cursor);
            }
            HostFrame::CardChanged { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

fn subscribe(ws: &mut Ws, sub: &str, after: Option<CardCursor>) {
    send(
        ws,
        &ClientFrame::SubscribeCards {
            include_remote: None,
            sub_id: sub.into(),
            after,
            options: None,
            project_page: None,
            event_log_id: None,
        },
    );
}

fn post(host: &Host, path: &str, body: &str) -> serde_json::Value {
    let (status, text) = http::post(&format!("{}{path}", host.ready.control_url), body).unwrap();
    assert_eq!(status, 200, "{path}: {text}");
    serde_json::from_str(&text).unwrap()
}

fn metrics(host: &Host) -> MetricsReport {
    let (status, text) = http::get(&format!("{}/metrics", host.ready.control_url)).unwrap();
    assert_eq!(status, 200);
    serde_json::from_str(&text).unwrap()
}

/// Live card_changed frames for `d`, with the highest cardSeq seen.
fn live_for(ws: &mut Ws, d: Duration) -> (usize, u64) {
    let end = Instant::now() + d;
    let (mut n, mut top) = (0, 0);
    while Instant::now() < end {
        if let HostFrame::CardChanged { card, .. } = next(ws) {
            n += 1;
            top = top.max(card.card_seq);
        }
    }
    (n, top)
}

#[test]
fn boot_churn_resume_after_drop_and_overflow_and_reset_only_after_epoch() {
    let host = start(&["--churn-every-ms", "300", "--batch-ms", "16"]);
    assert!(host.ready.ready);
    assert_eq!((host.ready.machines, host.ready.cards), (30, 10_000));
    let (status, body) = http::get(&format!("{}/ready", host.ready.control_url)).unwrap();
    assert_eq!(status, 200, "{body}");

    // A wrong token is refused before the upgrade.
    let bad = tungstenite::connect(format!("{}?token=wrong", host.ready.ws_url));
    assert!(matches!(bad, Err(tungstenite::Error::Http(r)) if r.status() == 401));

    post(&host, "/phase", r#"{"name":"boot"}"#);
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-1", None);
    let (reset, cards, cursor) = until_caught_up(&mut ws, "cards-1");
    assert_eq!(
        reset, None,
        "a cold start gets every card and no cards_reset"
    );
    assert_eq!(cards, 10_000);
    assert_eq!(&cursor.epoch.to_string(), &host.ready.epoch);

    // Churn arrives as live card_changed frames newer than the cursor.
    let (live, top) = live_for(&mut ws, Duration::from_millis(700));
    assert!(live >= 200, "about 5% of the cards per 300 ms, got {live}");
    assert!(top > cursor.card_seq);

    // Features the fake host does not serve are refused, never faked.
    send(
        &mut ws,
        &ClientFrame::SubscribeThread {
            sub_id: "thread-1".into(),
            thread_id: "mesh30-m01-t0002".into(),
            machine: None,
            after: None,
            compact_window: None,
            max_turns: None,
            max_bytes: None,
            accept_batches: None,
            include_inherited: None,
            fold_settled_turns: None,
            allow_replay_gap: None,
            event_log_id: None,
        },
    );
    send(
        &mut ws,
        &serde_json::from_value(
            serde_json::json!({"type": "subscribe_projects", "subId": "projects-2"}),
        )
        .unwrap(),
    );
    send(
        &mut ws,
        &serde_json::from_value(serde_json::json!({"type": "mark_read", "reqId": "r1", "clientRequestId": "c1", "threadId": "mesh30-m01-t0002", "seq": 1}))
            .unwrap(),
    );
    let mut refusals = Vec::new();
    while refusals.len() < 3 {
        match next(&mut ws) {
            HostFrame::Error { sub_id, code, .. } => refusals.push((sub_id.unwrap(), code)),
            HostFrame::CommandResult {
                req_id, ok, error, ..
            } => {
                assert!(!ok);
                refusals.push((req_id, error.unwrap().reason));
            }
            HostFrame::CardChanged { .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    refusals.sort();
    assert_eq!(
        refusals,
        [
            ("projects-2".to_owned(), "not_available".to_owned()),
            ("r1".to_owned(), "not_available".to_owned()),
            ("thread-1".to_owned(), "not_available".to_owned()),
        ]
    );

    // A network drop: no close frame; the client resumes from its cursor with no cards_reset.
    post(&host, "/phase", r#"{"name":"drop"}"#);
    let dropped = post(&host, "/drop", "");
    assert_eq!(dropped["closed"], 1);
    loop {
        match ws.read() {
            Ok(Message::Text(_)) => {}
            Ok(Message::Close(frame)) => panic!("a drop sends no close frame: {frame:?}"),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-2", Some(cursor.clone()));
    let (reset, resumed, cursor2) = until_caught_up(&mut ws, "cards-2");
    assert_eq!(reset, None, "a reconnect resumes by cursor");
    assert!(
        resumed > 0 && resumed < 10_000,
        "only cards changed since: {resumed}"
    );
    assert!(cursor2.card_seq > cursor.card_seq);
    assert_eq!(cursor2.epoch, cursor.epoch);

    // A send-queue overflow keeps the socket: the subscription is caught up in place from the
    // last cursor it delivered (cursor2), with no cards_reset (PRD perf.md #6, owner 2026-11-29).
    post(&host, "/phase", r#"{"name":"overflow"}"#);
    let overflow = post(&host, "/overflow", "");
    assert_eq!(overflow["connections"], 1);
    let (reset, _, cursor3) = until_caught_up(&mut ws, "cards-2");
    assert_eq!(reset, None);
    assert_eq!(cursor3.epoch, cursor2.epoch);
    assert!(cursor3.card_seq > cursor2.card_seq);
    let (live_after, _) = live_for(&mut ws, Duration::from_millis(400));
    assert!(live_after > 0, "live batches continue after the catch-up");

    // A real epoch change: the next subscribe gets cards_reset and every card.
    post(&host, "/phase", r#"{"name":"epoch"}"#);
    let epoch = post(&host, "/epoch", "");
    while ws.read().is_ok() {}
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-4", Some(cursor3));
    let (reset, cards, cursor4) = until_caught_up(&mut ws, "cards-4");
    assert_eq!(reset, Some(ResetReason::EpochChanged));
    assert_eq!(cards, 10_000);
    assert_eq!(cursor4.epoch.to_string(), epoch["epoch"].as_str().unwrap());

    // Churn off: no more machine reports.
    post(&host, "/churn", r#"{"on":false}"#);
    std::thread::sleep(Duration::from_millis(100));
    let ticks = metrics(&host).churn.ticks;
    std::thread::sleep(Duration::from_millis(400));
    let m = metrics(&host);
    assert_eq!(m.churn.ticks, ticks);
    assert!(!m.churn.on);

    let phase = |name: &str| &m.phases.iter().find(|p| p.name == name).unwrap().counts;
    let boot = phase("boot");
    assert_eq!(
        (boot.subscribe_cards, boot.subscribe_cards_without_cursor),
        (1, 1)
    );
    assert_eq!(boot.subscribe_thread, 1);
    assert_eq!(boot.cards_reset, 0);
    assert!(boot.cards_sent >= 10_000 + live as u64);
    let d = phase("drop");
    assert_eq!(
        (d.subscribe_cards, d.subscribe_cards_resume, d.cards_reset),
        (1, 1, 0)
    );
    assert_eq!((d.connects, d.closes), (1, 1));
    assert_eq!(d.controls, ["drop".to_owned()]);
    let o = phase("overflow");
    assert_eq!(
        (o.subscribe_cards, o.connects, o.closes, o.cards_reset),
        (0, 0, 0, 0)
    );
    assert_eq!((o.catch_ups, o.catch_up_resets), (1, 0));
    assert_eq!((o.overflow_requests, o.overflow_unanswered), (1, 0));
    assert_eq!(
        m.totals.catch_up_cursor_mismatches, 0,
        "the catch-up resumed from the delivered cursor"
    );
    assert_eq!(
        (
            m.totals.catch_up_content_mismatches,
            m.totals.catch_up_unbatched
        ),
        (0, 0),
        "the catch-up sent exactly the changed cards, in one push"
    );
    assert!(o.catch_up_cards > 0 && o.catch_up_cards < 10_000);
    assert_eq!(o.controls, ["overflow".to_owned()]);
    let catch_up = &m.connections[1].catch_ups[0];
    assert_eq!(catch_up.after.as_ref(), Some(&cursor2));
    assert_eq!(catch_up.trigger, "control");
    let e = phase("epoch");
    assert_eq!((e.subscribe_cards_reset, e.cards_reset), (1, 1));
    assert_eq!(e.reset_push_largest, 10_000);
    assert_eq!(e.controls, ["epoch".to_owned(), "churn off".to_owned()]);
    assert_eq!(m.totals.cards_reset, 1);
    assert_eq!(m.connections.len(), 3);
    let reasons: Vec<_> = m
        .connections
        .iter()
        .map(|c| c.close_reason.clone())
        .collect();
    assert_eq!(reasons, [Some("drop".into()), Some("epoch".into()), None]);
    assert_eq!(m.connections[1].subscribe_cards[0].after, Some(cursor));
    assert!(m.churn.batches > 0 && m.churn.largest_batch > 0);
    assert_eq!(m.world.epoch_changes, 1);
    // The real host's report is exactly what its own event log gives (the gate rebuilds it).
    assert_eq!(goat2_parity::mesh30::gate::rebuild(&m).as_ref(), Ok(&m));
    drop(ws);
}

/// A client that stops reading: its queued live frames pass the cap, are dropped unsent, and the
/// subscription is caught up in place once it reads again, on the same socket, with no
/// cards_reset.
#[test]
fn a_slow_client_over_the_queue_cap_is_caught_up_in_place() {
    let host = start(&[
        "--churn-every-ms",
        "50",
        "--batch-ms",
        "16",
        "--queue-cap-bytes",
        "1048576",
    ]);
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-1", None);
    let (reset, cards, cursor) = until_caught_up(&mut ws, "cards-1");
    assert_eq!((reset, cards), (None, 10_000));
    // About 10,000 changed cards (several MB) a second while the client reads nothing: more than
    // the socket buffers and the 1 MiB cap hold, while one batch stays far below the cap.
    std::thread::sleep(Duration::from_secs(4));
    let (reset, _, cursor2) = until_caught_up(&mut ws, "cards-1");
    assert_eq!(reset, None, "an overflow is caught up without cards_reset");
    assert_eq!(cursor2.epoch, cursor.epoch);
    let (live, _) = live_for(&mut ws, Duration::from_millis(300));
    assert!(live > 0);
    // The catch-up after the stall carries nearly every card, and live frames queued behind it
    // may pass the cap again: a reading client must end with every overflow answered.
    let mut m = metrics(&host);
    for _ in 0..20 {
        if m.totals.overflow_unanswered == 0 {
            break;
        }
        live_for(&mut ws, Duration::from_millis(250));
        m = metrics(&host);
    }
    let c = &m.connections[0];
    assert!(c.closed_at.is_none(), "the socket stays open");
    assert!(!c.catch_ups.is_empty());
    assert!(
        c.catch_ups
            .iter()
            .all(|u| u.reset_reason.is_none() && u.cards <= 10_000 && u.trigger == "queue cap"),
        "{:?}",
        c.catch_ups
    );
    assert_eq!(c.subscribe_cards.len(), 1, "no resubscribe");
    assert!(
        m.totals.frames_discarded > 0,
        "the queued frames were dropped"
    );
    assert!(m.totals.overflow_requests >= 1);
    assert_eq!(
        m.totals.catch_up_cursor_mismatches, 0,
        "every catch-up resumed from the cursor the client was given"
    );
    assert_eq!(
        (
            m.totals.catch_up_content_mismatches,
            m.totals.catch_up_unbatched
        ),
        (0, 0),
        "every catch-up sent exactly the changed cards, in one push"
    );
    assert_eq!(
        m.totals.overflow_unanswered, 0,
        "every overflow got a written catch-up"
    );
    assert_eq!(m.totals.cards_reset, 0);
    drop(ws);
}

#[test]
fn batches_are_one_push_per_window() {
    let host = start(&["--churn-every-ms", "200", "--batch-ms", "50"]);
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-1", None);
    until_caught_up(&mut ws, "cards-1");
    live_for(&mut ws, Duration::from_millis(1000));
    let m = metrics(&host);
    // 30 machines report every 200 ms (one every ~6.7 ms), so a 50 ms window holds several.
    assert!(m.churn.ticks >= 100, "{:?}", m.churn);
    assert!(
        m.churn.batches * 3 <= m.churn.ticks,
        "windows coalesce machine reports: {:?}",
        m.churn
    );
    let conn = &m.connections[0];
    // One push for the snapshot, then at most one per published batch.
    assert!(conn.pushes <= 1 + m.churn.batches, "{conn:?} {:?}", m.churn);
    drop(ws);
}

/// Measures the host's own CPU and the frame rate at the default settings with one client
/// reading as fast as it can. Run: cargo test -p goat2-parity --test mesh30 -- --ignored --nocapture
#[test]
#[ignore]
fn measure_default_settings() {
    let host = start(&[]);
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-1", None);
    until_caught_up(&mut ws, "cards-1");
    let cpu = |pid: u32| -> f64 {
        let out = Command::new("ps")
            .args(["-o", "time=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        goat2_parity::mesh30::cpu::parse_cpu_time(String::from_utf8_lossy(&out.stdout).trim())
            .unwrap()
    };
    let pid = host.child.id();
    let (c0, t0) = (cpu(pid), Instant::now());
    let m0 = metrics(&host);
    let secs = std::env::var("MESH30_MEASURE_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);
    let (frames, _) = live_for(&mut ws, Duration::from_secs(secs));
    let (c1, elapsed) = (cpu(pid), t0.elapsed().as_secs_f64());
    let m1 = metrics(&host);
    let conn0 = &m0.connections[0];
    let conn1 = &m1.connections[0];
    println!(
        "mesh-30 defaults over {elapsed:.1} s: host CPU {:.2}% of one core; {:.1} pushes/s, {:.1} card frames/s to the client ({frames} read); {:.1} machine reports/s; largest batch {} cards",
        (c1 - c0) / elapsed * 100.0,
        (conn1.pushes - conn0.pushes) as f64 / elapsed,
        (conn1.frames_sent - conn0.frames_sent) as f64 / elapsed,
        (m1.churn.ticks - m0.churn.ticks) as f64 / elapsed,
        m1.churn.largest_batch
    );
    drop(ws);
}

/// Frames an unsubscribed subscription already had queued behind a blocked writer are dropped
/// unsent, and the subscription goes quiet (no late delivery after unsubscribe).
#[test]
fn unsubscribe_drops_the_frames_it_had_queued() {
    // A cap far above what a 3 s stall queues, so the queue builds without an overflow.
    let host = start(&[
        "--churn-every-ms",
        "50",
        "--batch-ms",
        "16",
        "--queue-cap-bytes",
        "1073741824",
    ]);
    let mut ws = connect(&host);
    subscribe(&mut ws, "cards-1", None);
    let (reset, cards, _) = until_caught_up(&mut ws, "cards-1");
    assert_eq!((reset, cards), (None, 10_000));
    // Stop reading: the socket buffers fill and the host's writer blocks with frames queued.
    std::thread::sleep(Duration::from_secs(3));
    send(
        &mut ws,
        &ClientFrame::Unsubscribe {
            sub_id: "cards-1".into(),
        },
    );
    // Read until the host has been quiet for a second, then expect silence.
    if let MaybeTlsStream::Plain(s) = ws.get_mut() {
        s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    }
    let mut drained = 0;
    loop {
        match ws.read() {
            Ok(Message::Text(_)) => drained += 1,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(e) => panic!("{e}"),
        }
    }
    let m = metrics(&host);
    assert!(
        m.totals.frames_discarded > 0,
        "queued frames were dropped unsent (drained {drained})"
    );
    assert!(
        m.connections[0].catch_ups.is_empty(),
        "no overflow involved"
    );
    assert!(m.connections[0].closed_at.is_none());
    drop(ws);
}

#[tokio::test(flavor = "multi_thread")]
async fn ticket_preflight_mint_upgrade_and_replay() {
    use std::io::{Read, Write};
    use tungstenite::client::IntoClientRequest;
    let host = goat2_parity::mesh30::server::start(Default::default())
        .await
        .unwrap();
    let addr = host.ws_addr;
    let token = host.ready.token.clone();
    tokio::task::spawn_blocking(move || {
        let request = |method: &str, headers: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            write!(s, "{method} /auth/ws-ticket HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{headers}Content-Length: 0\r\n\r\n").unwrap();
            let mut response = String::new();
            s.read_to_string(&mut response).unwrap();
            response
        };
        let origin = "http://localhost:5733";
        let preflight = request("OPTIONS", &format!("Origin: {origin}\r\nAccess-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: authorization\r\n"));
        assert!(preflight.starts_with("HTTP/1.1 204"), "{preflight}");
        assert!(preflight.to_ascii_lowercase().contains("access-control-allow-headers: authorization"));
        assert!(request("OPTIONS", "Origin: null\r\n").starts_with("HTTP/1.1 403"));
        assert!(request("POST", &format!("Origin: http://evil.example\r\nAuthorization: Bearer {token}\r\n")).starts_with("HTTP/1.1 403"));
        assert!(request("POST", &format!("Origin: {origin}\r\nAuthorization: Bearer wrong\r\n")).starts_with("HTTP/1.1 401"));
        let wrong_origin_ticket = request("POST", &format!("Origin: {origin}\r\nAuthorization: Bearer {token}\r\n"));
        let wrong_body = wrong_origin_ticket.split_once("\r\n\r\n").unwrap().1;
        let wrong_value: serde_json::Value = serde_json::from_str(wrong_body).unwrap();
        let wrong_url = format!("ws://{addr}/ws?ticket={}", wrong_value["ticket"].as_str().unwrap());
        let mut wrong_request = wrong_url.into_client_request().unwrap();
        wrong_request.headers_mut().insert("Origin", "http://127.0.0.1:5733".parse().unwrap());
        assert!(matches!(tungstenite::connect(wrong_request), Err(tungstenite::Error::Http(r)) if r.status() == 401));
        let minted = request("POST", &format!("Origin: {origin}\r\nAuthorization: Bearer {token}\r\n"));
        assert!(minted.starts_with("HTTP/1.1 200"));
        let body = minted.split_once("\r\n\r\n").unwrap().1;
        let value: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(value["expiresInSecs"], 30);
        assert!(value["expiresAtMs"].as_u64().unwrap() > 0);
        let ticket = value["ticket"].as_str().unwrap();
        let url = format!("ws://{addr}/ws?ticket={ticket}");
        let mut ws_request = url.clone().into_client_request().unwrap();
        ws_request.headers_mut().insert("Origin", origin.parse().unwrap());
        let (socket, _) = tungstenite::connect(ws_request).unwrap();
        drop(socket);
        let mut replay = url.into_client_request().unwrap();
        replay.headers_mut().insert("Origin", origin.parse().unwrap());
        assert!(matches!(tungstenite::connect(replay), Err(tungstenite::Error::Http(r)) if r.status() == 401));
    }).await.unwrap();
}
