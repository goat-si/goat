use super::*;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::super::service::TerminalEvent;
use crate::terminal::TerminalConfig;
use crate::terminal::fake_core::FakeCore;

fn unconnected() -> Arc<TerminalService> {
    Arc::new(TerminalService::new(TerminalConfig {
        data_dir: "/Users/test/.goat2-dev".into(),
        socket: "/nonexistent/hc.sock".into(),
        hc_program: None,
        history_lines: 1_000,
        history_bytes: 1 << 20,
    }))
}

/// One subscription's queue with room for `n` frames.
fn frames(n: usize) -> (outbox::Sender, outbox::Receiver) {
    let (outbox, frames) = outbox::outbox(outbox::Limits {
        subscription: (4 << 20, n),
        ..Default::default()
    });
    (outbox.subscription(), frames)
}

/// One error frame per overflow episode, naming the terminal; nothing more until a new view.
#[tokio::test]
async fn an_input_overflow_sends_one_error_per_episode() {
    let service = unconnected();
    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames);
    // A core that takes nothing: the connection's queue stays full.
    let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
    conn.input = Some(sender);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let write = |id: &str| Input::Write(id.into(), b"a".to_vec());
    for _ in 0..INPUT_QUEUE {
        queue(&mut conn, &service, &tx, write("t1"));
    }
    assert!(rx.try_recv().is_err(), "the queue holds 1,024 frames");
    for _ in 0..3 {
        queue(&mut conn, &service, &tx, write("t1"));
    }
    queue(&mut conn, &service, &tx, Input::Resize("t1".into(), 80, 24));
    let notice = rx.try_recv().unwrap().0;
    assert_eq!(notice["type"], "error");
    assert_eq!(notice["code"], "terminal_error");
    assert_eq!(notice["message"], format!("t1{INPUT_OVERFLOW}"));
    assert!(notice.get("subId").is_none());
    assert!(rx.try_recv().is_err(), "one notice per episode");

    // Another terminal on the full queue has its own episode.
    queue(&mut conn, &service, &tx, write("t2"));
    queue(&mut conn, &service, &tx, write("t2"));
    assert_eq!(
        rx.try_recv().unwrap().0["message"],
        format!("t2{INPUT_OVERFLOW}")
    );
    assert!(rx.try_recv().is_err());

    // A new view ends the episode once the core has taken everything queued; the next
    // overflow is reported again.
    conn.resume_input("t1");
    while held.try_recv().is_ok() {}
    queue(&mut conn, &service, &tx, write("t1"));
    assert!(rx.try_recv().is_err(), "a drained queue takes the input");
    assert!(held.try_recv().is_ok(), "the input reached the core");
    for _ in 0..=INPUT_QUEUE {
        queue(&mut conn, &service, &tx, write("t1"));
    }
    assert_eq!(
        rx.try_recv().unwrap().0["message"],
        format!("t1{INPUT_OVERFLOW}")
    );
    assert!(rx.try_recv().is_err());
}

/// Review P3-T: the web client resubscribes as soon as it sees the notice. While the core
/// stays behind, that view must not end the episode, or every keystroke prints it again.
#[tokio::test]
async fn a_sustained_stall_sends_one_notice_however_often_the_view_resubscribes() {
    let service = unconnected();
    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames);
    let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
    conn.input = Some(sender);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let write = |id: &str| Input::Write(id.into(), b"a".to_vec());
    for _ in 0..=INPUT_QUEUE {
        queue(&mut conn, &service, &tx, write("t1"));
    }
    assert_eq!(
        rx.try_recv().unwrap().0["message"],
        format!("t1{INPUT_OVERFLOW}")
    );
    // The core takes one frame now and then but stays behind; the view resubscribes.
    for _ in 0..20 {
        conn.resume_input("t1");
        held.recv().await.unwrap();
        queue(&mut conn, &service, &tx, write("t1"));
        queue(&mut conn, &service, &tx, write("t1"));
    }
    assert!(rx.try_recv().is_err(), "one notice for the whole stall");
    // The core catches up: the resubscribed view types again without a new view.
    while held.try_recv().is_ok() {}
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write("t1".into(), b"b".to_vec()),
    );
    assert!(rx.try_recv().is_err());
    assert!(matches!(held.try_recv(), Ok(Input::Write(_, bytes)) if bytes == b"b"));
    // A later stall is a new episode with its own notice.
    for _ in 0..=INPUT_QUEUE {
        queue(&mut conn, &service, &tx, write("t1"));
    }
    assert_eq!(
        rx.try_recv().unwrap().0["message"],
        format!("t1{INPUT_OVERFLOW}")
    );
    assert!(rx.try_recv().is_err());
}

/// R1-L1: a resize is never lost to a full input queue. It neither stops typing nor sends the
/// overflow notice; it waits as the terminal's latest size and reaches the core, after the
/// input queued before it, ahead of the next input.
#[tokio::test]
async fn a_resize_on_a_full_queue_is_kept_and_reaches_the_core_in_order() {
    let service = unconnected();
    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames);
    let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
    conn.input = Some(sender);
    let (tx, mut rx) = mpsc::unbounded_channel();
    for _ in 0..INPUT_QUEUE {
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t1".into(), b"a".to_vec()),
        );
    }
    queue(&mut conn, &service, &tx, Input::Resize("t1".into(), 90, 30));
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Resize("t1".into(), 100, 40),
    );
    assert!(rx.try_recv().is_err(), "a resize sends no overflow notice");
    assert!(
        !conn.stopped.contains("t1"),
        "a resize does not stop typing"
    );
    for _ in 0..INPUT_QUEUE {
        assert!(matches!(held.try_recv(), Ok(Input::Write(..))));
    }
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write("t1".into(), b"b".to_vec()),
    );
    assert!(rx.try_recv().is_err());
    assert!(
        matches!(held.try_recv(), Ok(Input::Resize(id, 100, 40)) if id == "t1"),
        "the latest size reaches the core first"
    );
    assert!(matches!(held.try_recv(), Ok(Input::Write(_, bytes)) if bytes == b"b"));
    assert!(held.try_recv().is_err(), "the older size is superseded");
}

/// R1-L1: a resize during an overflow episode (typing stopped, queue drained) still reaches the
/// core; only keystrokes are held back until a new view.
#[tokio::test]
async fn a_resize_while_typing_is_stopped_still_reaches_the_core() {
    let service = unconnected();
    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames);
    let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
    conn.input = Some(sender);
    let (tx, mut rx) = mpsc::unbounded_channel();
    for _ in 0..=INPUT_QUEUE {
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t1".into(), b"a".to_vec()),
        );
    }
    assert_eq!(
        rx.try_recv().unwrap().0["message"],
        format!("t1{INPUT_OVERFLOW}")
    );
    while held.try_recv().is_ok() {}
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Resize("t1".into(), 120, 50),
    );
    assert!(matches!(held.try_recv(), Ok(Input::Resize(id, 120, 50)) if id == "t1"));
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write("t1".into(), b"x".to_vec()),
    );
    assert!(
        held.try_recv().is_err(),
        "keystrokes stay stopped until a new view"
    );
    assert!(rx.try_recv().is_err());
}
/// A connection whose input task runs [run_input] against a core that applies one input per
/// permit of the returned gate and reports what it applied, in order.
fn gated_core(
    conn: &mut Conn,
    capacity: usize,
) -> (Arc<tokio::sync::Semaphore>, mpsc::UnboundedReceiver<String>) {
    let (sender, mut rx) = mpsc::channel(capacity);
    conn.input = Some(sender);
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let (seen_tx, seen) = mpsc::unbounded_channel::<String>();
    let (pending, wake) = (conn.pending.clone(), conn.wake.clone());
    let core_gate = gate.clone();
    tokio::spawn(async move {
        run_input(&mut rx, &pending, &wake, |input| {
            let (gate, seen_tx) = (core_gate.clone(), seen_tx.clone());
            async move {
                gate.acquire().await.unwrap().forget();
                let _ = seen_tx.send(match input {
                    Input::Write(_, bytes) => String::from_utf8(bytes).unwrap(),
                    Input::Resize(id, cols, rows) => format!("{id}:{cols}x{rows}"),
                });
            }
        })
        .await;
    });
    (gate, seen)
}

async fn applied(seen: &mut mpsc::UnboundedReceiver<String>, n: usize) -> Vec<String> {
    let mut order = Vec::new();
    for _ in 0..n {
        order.push(
            tokio::time::timeout(Duration::from_secs(10), seen.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    order
}

/// R1-L1: sizes parked on a full queue reach the core once the stalled core catches up, after
/// the input queued before them and in the order they came, even when nothing more is typed.
#[tokio::test]
async fn a_parked_resize_reaches_the_core_with_no_further_input() {
    let service = unconnected();
    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames);
    let (gate, mut seen) = gated_core(&mut conn, 2);
    let (tx, mut notices) = mpsc::unbounded_channel();
    let write = |b: &str| Input::Write("t2".into(), b.as_bytes().to_vec());
    // The core takes one write and stalls on it; then the queue fills up behind it.
    queue(&mut conn, &service, &tx, write("0"));
    let sender = conn.input.clone().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while sender.capacity() != sender.max_capacity() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    queue(&mut conn, &service, &tx, write("1"));
    queue(&mut conn, &service, &tx, write("2"));
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Resize("t1".into(), 100, 40),
    );
    queue(&mut conn, &service, &tx, Input::Resize("t3".into(), 80, 20));
    assert!(notices.try_recv().is_err());
    gate.add_permits(16);
    assert_eq!(
        applied(&mut seen, 5).await,
        ["0", "1", "2", "t1:100x40", "t3:80x20"]
    );
}

/// R1-L1 review P1: a parked size never passes the input queued before it, even when the input
/// task finds the queue empty in between (it was woken, or took everything, before that input
/// arrived).
#[tokio::test]
async fn a_parked_resize_waits_for_the_input_queued_before_it() {
    let service = unconnected();
    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn = Conn::new(frames);
    let (gate, mut seen) = gated_core(&mut conn, 8);
    gate.add_permits(16);
    // As if two inputs had been queued before this size was parked, and the input task wakes
    // while the queue is still empty.
    sizes(&conn.pending).insert(
        "t1".into(),
        Parked {
            cols: 100,
            rows: 40,
            after: 2,
            order: 0,
        },
    );
    conn.wake.notify_one();
    tokio::task::yield_now().await;
    let (tx, _) = mpsc::unbounded_channel();
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write("t2".into(), b"0".to_vec()),
    );
    queue(
        &mut conn,
        &service,
        &tx,
        Input::Write("t2".into(), b"1".to_vec()),
    );
    assert_eq!(applied(&mut seen, 3).await, ["0", "1", "t1:100x40"]);
}

#[tokio::test]
async fn a_slow_client_holds_two_frames_and_catches_up_from_the_buffer_with_a_gap() {
    let core = FakeCore::start(vec![]).await;
    let service = Arc::new(TerminalService::new(TerminalConfig {
        data_dir: "/Users/test/.goat2-dev".into(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 100_000,
        history_bytes: 64 << 10,
    }));
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let (frames, mut slow) = frames(2);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: "s".into(),
            terminal_id: info.address.clone(),
            resizes: false,
        },
        None,
        80,
        24,
    ));
    // A fast view proves the core's output keeps flowing while the slow one is stuck.
    let mut fast = service
        .subscribe(&info.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    let chunk = format!("{}\n", "y".repeat(1023));
    for _ in 0..2048 {
        core.emit(&info.address, chunk.as_bytes());
    }
    let total = (format!("PAINT {}\r\n", info.address).len() + chunk.len() * 2048) as u64;
    loop {
        match tokio::time::timeout(Duration::from_secs(10), fast.events.recv())
            .await
            .unwrap()
        {
            Ok(TerminalEvent::Output { end, .. }) if end >= total => break,
            Err(broadcast::error::RecvError::Lagged(_))
                if fast.attach.read(None, 0).read.position >= total =>
            {
                break;
            }
            _ => {}
        }
    }
    // Only now does the slow client read: it gets bounded frames, a gap, and the end.
    // The attach opens with its lifecycle frames, ahead of any output.
    for expected in ["terminal_status", "terminal_resume"] {
        let frame = tokio::time::timeout(Duration::from_secs(5), slow.recv(usize::MAX))
            .await
            .unwrap()
            .unwrap()
            .0
            .into_json_value(true);
        assert_eq!(frame["type"], expected, "{frame}");
        if expected == "terminal_status" {
            assert_eq!(frame["status"], "running", "{frame}");
            assert_eq!(frame["live"], true, "{frame}");
        }
    }
    let mut delivered = 0usize;
    let mut gap = false;
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), slow.recv(usize::MAX))
            .await
            .unwrap()
            .unwrap()
            .0
            .into_json_value(true);
        assert_eq!(frame["type"], "terminal_output");
        delivered += frame["data"].as_str().unwrap().len();
        gap |= frame["gap"] == true;
        if frame["cursor"]["position"].as_u64() == Some(total) {
            break;
        }
    }
    assert!(
        gap,
        "older output past the 64 KiB buffer is reported as a gap"
    );
    assert!(
        delivered < 512 << 10,
        "the slow client got {delivered} bytes, not all 2 MiB"
    );
}

fn resize_test_service(core: &FakeCore) -> Arc<TerminalService> {
    Arc::new(TerminalService::new(TerminalConfig {
        data_dir: "/Users/test/.goat2-dev".into(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 1_000,
        history_bytes: 1 << 20,
    }))
}

/// The `terminal_status` and `terminal_resume` frames one new view of `terminal_id` gets first.
async fn lifecycle_frames(
    service: &Arc<TerminalService>,
    terminal_id: &str,
    after: Option<TerminalCursor>,
) -> (Value, Value) {
    let (frames, mut rx) = frames(64);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: "s".into(),
            terminal_id: terminal_id.into(),
            resizes: false,
        },
        after,
        80,
        24,
    ));
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
            .await
            .unwrap()
            .unwrap()
            .0
            .into_json_value(true)
    };
    let status = next().await;
    let resume = next().await;
    assert_eq!(status["type"], "terminal_status", "{status}");
    assert_eq!(resume["type"], "terminal_resume", "{resume}");
    (status, resume)
}

/// `resumed` (contract `terminal_resume`) is true only for a view that brought a cursor of this
/// attach: a fresh view, or one holding another attach's cursor, starts over.
#[tokio::test]
async fn only_a_view_holding_this_attachs_cursor_is_told_it_resumed() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();

    let (status, fresh) = lifecycle_frames(&service, &info.address, None).await;
    assert_eq!(
        (&status["status"], &status["live"]),
        (&json!("running"), &json!(true))
    );
    assert_eq!(fresh["resumed"], false, "{fresh}");
    let epoch = fresh["cursor"]["epoch"].as_u64().unwrap();

    let held = TerminalCursor { epoch, position: 0 };
    let (_, resumed) = lifecycle_frames(&service, &info.address, Some(held)).await;
    assert_eq!(resumed["resumed"], true, "{resumed}");
    assert_eq!(resumed["cursor"], json!({"epoch": epoch, "position": 0}));

    let other = TerminalCursor {
        epoch: epoch + 1,
        position: 0,
    };
    let (_, other) = lifecycle_frames(&service, &info.address, Some(other)).await;
    assert_eq!(other["resumed"], false, "{other}");
}

/// One viewer's subscription, past its first paint; `resizes` is its `resizeNotifications`
/// opt-in, and such a viewer is told the current grid right after the paint.
async fn viewer(
    service: &Arc<TerminalService>,
    terminal_id: &str,
    sub_id: &str,
    resizes: bool,
    grid: (u16, u16),
) -> outbox::Receiver {
    let (frames, mut rx) = frames(64);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: sub_id.into(),
            terminal_id: terminal_id.into(),
            resizes,
        },
        None,
        80,
        24,
    ));
    loop {
        let f = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
            .await
            .expect("first paint")
            .unwrap()
            .0
            .into_json_value(true);
        if f["data"].as_str().is_some_and(|d| d.contains("PAINT")) {
            break;
        }
    }
    if resizes {
        let now = next_resized(&mut rx, Duration::from_secs(5))
            .await
            .expect("the grid after the paint");
        assert_eq!(
            (now["cols"].clone(), now["rows"].clone()),
            (json!(grid.0), json!(grid.1))
        );
    }
    rx
}

/// The next `terminal_resized` frame, or None when none comes within `wait`.
async fn next_resized(rx: &mut outbox::Receiver, wait: Duration) -> Option<Value> {
    tokio::time::timeout(wait, async {
        loop {
            let f = rx.recv(usize::MAX).await?.0.into_json_value(true);
            if f["type"] == "terminal_resized" {
                return Some(f);
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// 075 P1-5: two viewers share one terminal (one core attach). A resize sent on viewer A's
/// connection reaches viewer B as `terminal_resized` with the new grid (and A, which may hold
/// a stale grid after a reconnect); a viewer that did not opt in gets no such frame.
#[tokio::test]
async fn a_resize_by_one_viewer_reaches_the_other_viewers() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut a = viewer(&service, &info.address, "view-a", true, (80, 24)).await;
    let mut b = viewer(&service, &info.address, "view-b", true, (80, 24)).await;
    let mut old = viewer(&service, &info.address, "view-old", false, (80, 24)).await;

    let (frames, _frames) = outbox::outbox(outbox::Limits::default());
    let mut conn_a = Conn::new(frames);
    let (tx, mut errors) = mpsc::unbounded_channel();
    queue(
        &mut conn_a,
        &service,
        &tx,
        Input::Resize(info.address.clone(), 100, 40),
    );

    let seen = next_resized(&mut b, Duration::from_secs(5))
        .await
        .expect("viewer B hears of A's resize");
    assert_eq!(
        seen,
        json!({"type": "terminal_resized", "subId": "view-b", "terminalId": info.address,
            "cols": 100, "rows": 40})
    );
    let echo = next_resized(&mut a, Duration::from_secs(5)).await.unwrap();
    assert_eq!(
        (echo["cols"].clone(), echo["rows"].clone()),
        (json!(100), json!(40))
    );
    assert!(
        next_resized(&mut old, Duration::from_millis(300))
            .await
            .is_none(),
        "a viewer without resizeNotifications never sees the new frame"
    );
    assert!(errors.try_recv().is_err());
    assert!(
        core.log()
            .contains(&format!("resize {} 100x40", info.address))
    );

    // The same grid again changes nothing, so nobody is told twice.
    queue(
        &mut conn_a,
        &service,
        &tx,
        Input::Resize(info.address.clone(), 100, 40),
    );
    assert!(
        next_resized(&mut b, Duration::from_millis(300))
            .await
            .is_none()
    );

    // A viewer that subscribes again (a reconnect, with its old 80x24 grid) is told the grid
    // the terminal has now.
    let _again = viewer(&service, &info.address, "view-b2", true, (100, 40)).await;
}

/// A resize by another client of the core (a second host, `hc attach`) arrives as the core's
/// resize notification and reaches every opted-in viewer once; the core repeating the grid
/// this host already has is not passed on.
#[tokio::test]
async fn a_resize_from_elsewhere_reaches_every_viewer_once() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut a = viewer(&service, &info.address, "view-a", true, (80, 24)).await;
    let mut b = viewer(&service, &info.address, "view-b", true, (80, 24)).await;

    core.resized_elsewhere(&info.address, 132, 50);
    for rx in [&mut a, &mut b] {
        let f = next_resized(rx, Duration::from_secs(5)).await.unwrap();
        assert_eq!(
            (f["cols"].clone(), f["rows"].clone()),
            (json!(132), json!(50))
        );
    }
    core.resized_elsewhere(&info.address, 132, 50);
    assert!(
        next_resized(&mut a, Duration::from_millis(300))
            .await
            .is_none()
    );
    assert!(
        next_resized(&mut b, Duration::from_millis(50))
            .await
            .is_none()
    );
}

/// Terra C review P1: a stream that fell behind (its client is slow) must not send output that
/// came after a resize before that resize's frame, or the client parses it under the old grid.
#[tokio::test]
async fn output_after_a_resize_follows_the_resize_frame_for_a_slow_viewer() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    // One frame of room and nobody reading: the stream blocks on its first frames.
    let (frames, mut rx) = frames(1);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: "slow".into(),
            terminal_id: info.address.clone(),
            resizes: true,
        },
        None,
        80,
        24,
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.emit(&info.address, b"BEFORE");
    core.resized_elsewhere(&info.address, 132, 50);
    core.emit(&info.address, b"AFTER");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut shown = String::new();
    let mut shown_at_resize = None;
    while !shown.contains("AFTER") {
        let f = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
            .await
            .expect("the stream goes on")
            .unwrap()
            .0
            .into_json_value(true);
        if f["type"] == "terminal_resized" && f["cols"] == 132 {
            shown_at_resize = Some(shown.clone());
        }
        shown.push_str(f["data"].as_str().unwrap_or_default());
    }
    let before = shown_at_resize.expect("the 132x50 frame came before AFTER");
    assert!(before.contains("BEFORE"), "{before:?}");
    assert!(!before.contains("AFTER"), "{before:?}");
}

/// Terra C review round 2: a clear, a resize and new output queued behind a slow client arrive
/// as the reset, then the resize, then the new output.
#[tokio::test]
async fn a_clear_then_a_resize_keep_their_order_for_a_slow_viewer() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let (frames, mut rx) = frames(1);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: "slow".into(),
            terminal_id: info.address.clone(),
            resizes: true,
        },
        None,
        80,
        24,
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    core.emit(&info.address, b"OLD");
    tokio::time::sleep(Duration::from_millis(100)).await;
    service.clear(&info.address).await.unwrap();
    core.resized_elsewhere(&info.address, 132, 50);
    core.emit(&info.address, b"AFTER");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let mut order = Vec::new();
    loop {
        let f = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
            .await
            .expect("the stream goes on")
            .unwrap()
            .0
            .into_json_value(true);
        let data = f["data"].as_str().unwrap_or_default().to_owned();
        if f["reset"] == true {
            order.push("reset".to_owned());
        }
        if f["type"] == "terminal_resized" && f["cols"] == 132 {
            order.push("resize".to_owned());
        }
        if data.contains("OLD") {
            order.push("OLD".to_owned());
        }
        if data.contains("AFTER") {
            order.push("AFTER".to_owned());
            break;
        }
    }
    let tail: Vec<_> = order
        .iter()
        .skip_while(|e| *e != "reset")
        .map(String::as_str)
        .collect();
    assert_eq!(tail, ["reset", "resize", "AFTER"], "{order:?}");
}

/// A clear reaches every open view as an empty reset under the new epoch (v1's `cleared` event,
/// client-runtime terminalSession.ts:195-201), then output continues from there.
#[tokio::test]
async fn a_clear_resets_every_open_view_then_output_continues() {
    let core = FakeCore::start(vec![]).await;
    let service = Arc::new(TerminalService::new(TerminalConfig {
        data_dir: "/Users/test/.goat2-dev".into(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 1_000,
        history_bytes: 1 << 20,
    }));
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let (frames, mut rx) = frames(64);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: "s".into(),
            terminal_id: info.address.clone(),
            resizes: false,
        },
        None,
        80,
        24,
    ));
    let first = loop {
        let f = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
            .await
            .unwrap()
            .unwrap()
            .0
            .into_json_value(true);
        if f["data"].as_str().is_some_and(|d| d.contains("PAINT")) {
            break f;
        }
    };
    service.clear(&info.address).await.unwrap();
    let reset = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
        .await
        .unwrap()
        .unwrap()
        .0
        .into_json_value(true);
    assert_eq!(reset["reset"], true, "{reset}");
    assert_eq!(reset["data"], "");
    assert_eq!(reset["cursor"]["position"], 0);
    assert_ne!(reset["cursor"]["epoch"], first["cursor"]["epoch"]);
    core.emit(&info.address, b"after");
    let next = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
        .await
        .unwrap()
        .unwrap()
        .0
        .into_json_value(true);
    assert_eq!(next["data"], "after");
    assert_eq!(next["cursor"]["epoch"], reset["cursor"]["epoch"]);
    assert!(next.get("reset").is_none());
}

#[tokio::test]
async fn streams_raw_pty_bytes_preserving_split_korean_and_emoji_utf8_across_chunks() {
    let core = FakeCore::start(vec![]).await;
    let service = resize_test_service(&core);
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let mut rx = viewer(&service, &info.address, "utf8-sub", false, (80, 24)).await;

    // Emit 3-byte Korean ("안녕") and 4-byte emoji ("🚀") split mid-character across PTY writes.
    let expected = "안녕🚀끝".as_bytes();
    core.emit(&info.address, &expected[..2]); // partial '안' (2/3 bytes)
    core.emit(&info.address, &expected[2..8]); // remainder of '안' + '녕' + 2/4 bytes of '🚀'
    core.emit(&info.address, &expected[8..]); // remainder of '🚀' + '끝'

    let mut received = Vec::new();
    while received.len() < expected.len() {
        let frame = tokio::time::timeout(Duration::from_secs(5), rx.recv(usize::MAX))
            .await
            .expect("utf8 output frame")
            .expect("stream open")
            .0;
        if let crate::ws::TerminalOutFrame::Output { data, .. } = frame {
            // Every chunk emitted while running is valid UTF-8 (no mid-character split / U+FFFD).
            assert!(
                std::str::from_utf8(&data).is_ok(),
                "chunk must never split a multi-byte UTF-8 sequence: {data:?}"
            );
            received.extend_from_slice(&data);
        }
    }
    assert_eq!(received, expected);
    assert_eq!(std::str::from_utf8(&received).unwrap(), "안녕🚀끝");
}

#[tokio::test]
async fn a_restart_the_core_cannot_attach_yet_is_not_retried_in_a_spin() {
    let core = FakeCore::start(vec![]).await;
    let service = Arc::new(TerminalService::new(TerminalConfig {
        data_dir: "/Users/test/.goat2-dev".into(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 1_000,
        history_bytes: 1 << 20,
    }));
    let info = service
        .open("thr_1", "/work", vec![], 80, 24)
        .await
        .unwrap();
    let (frames, mut rx) = frames(64);
    tokio::spawn(stream(
        service.clone(),
        Out {
            frames,
            live: Arc::new(AtomicBool::new(true)),
            sub_id: "s".into(),
            terminal_id: info.address.clone(),
            resizes: false,
        },
        None,
        80,
        24,
    ));
    loop {
        let f = rx.recv(usize::MAX).await.unwrap().0.into_json_value(true);
        if f["data"].as_str().is_some_and(|d| d.contains("PAINT")) {
            break;
        }
    }
    core.refuse_attach(true);
    core.close_streams(&info.address, json!({"reason": "signaled", "signal": 9}));
    loop {
        if rx.recv(usize::MAX).await.unwrap().0.into_json_value(true)["type"] == "terminal_exited" {
            break;
        }
    }
    // The core says restarted, but the shell is lost again before anyone attaches.
    core.event("restarted", &info.address);
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    let refused = core
        .log()
        .iter()
        .filter(|l| l.starts_with("attach refused"))
        .count();
    assert!(
        refused <= 6,
        "{refused} refused attaches in 1 s (RESTART_WAIT is 300 ms in tests)"
    );
    assert!(rx.is_empty(), "nothing more is sent while waiting");
}

mod protocol;
