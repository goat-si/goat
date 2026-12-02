use super::*;

/// Warnings logged on this thread while the guard lives (a tokio test runs the host's tasks
/// on its own thread).
///
/// tracing-core caches each callsite's interest process-wide. While one dispatcher is
/// registered it takes a shortcut: a callsite first hit on another thread (another test, no
/// subscriber there) asks only that thread's default, caches `never`, and this capture then
/// never sees the event (tracing-core 0.1.36 `callsite.rs`, `Dispatchers::rebuilder` /
/// `has_just_one`). [interest_keeper] keeps a second dispatcher registered, so every rebuild
/// asks all live dispatchers, this capture included.
#[derive(Clone, Default)]
struct WarnLog(Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for WarnLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl WarnLog {
    fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        interest_keeper();
        let log = Self::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// A dispatcher that is registered for the whole test process and enabled for nothing (see
/// [WarnLog]): with it, tracing-core never takes its one-dispatcher shortcut, and a callsite
/// is cached `never` only when every live dispatcher says never.
fn interest_keeper() {
    static KEEPER: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
    KEEPER.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new()));
}

/// The over-cap warning of a command answer (reqId "big") reaches the capture with its type,
/// size and ids, never its content; asserted on this thread's counter first.
fn assert_an_over_cap_answer_is_logged_without_its_content(log: &WarnLog) {
    let warnings = OVER_CAP_WARNINGS.with(std::cell::Cell::get);
    let bytes = limits::HOST_FRAME_MAX_BYTES + 1;
    let id_bytes = bytes - stop_answer_overhead("big");
    let value = CommandValue {
        thread_id: Some(ThreadId::new(format!(
            "{ANSWER_MARK}{}",
            "x".repeat(id_bytes - ANSWER_MARK.len())
        ))),
        ..Default::default()
    };
    let text = serde_json::to_string(&HostFrame::command_ok("big", value)).unwrap();
    assert_eq!(text.len(), bytes);
    let sent: Value = serde_json::from_str(&within_frame_cap(text)).unwrap();
    assert_eq!(sent["error"]["reason"], "payload_too_large", "{sent}");
    assert_eq!(
        OVER_CAP_WARNINGS.with(std::cell::Cell::get),
        warnings + 1,
        "the refusal logs one warning"
    );
    let log = log.text();
    assert!(
        log.contains("frame_type=command_result")
            && log.contains(&format!("bytes={bytes}"))
            && log.contains("req_id=Some(\"big\")"),
        "{log}"
    );
    assert!(
        !log.contains(ANSWER_MARK) && !log.contains("xxxxxxxx"),
        "the log holds frame content: {}",
        &log[..log.len().min(500)]
    );
}

#[test]
fn subagent_detail_frame_at_and_over_the_backstop() {
    let fixture = include_str!(
        "../../../../goat2-contracts/tests/fixtures/host_frame/command_result_subagent_activity.json"
    );
    let mut frame: HostFrame = serde_json::from_str(fixture).unwrap();
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let item = value.turn_item.as_mut().unwrap();
    let goat2_contracts::TurnItemBody::Subagent {
        prompt, progress, ..
    } = &mut item.body
    else {
        panic!()
    };
    *prompt = String::new();
    *progress = Some(String::new());
    let base = serde_json::to_string(&frame).unwrap().len();
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let goat2_contracts::TurnItemBody::Subagent { prompt, .. } =
        &mut value.turn_item.as_mut().unwrap().body
    else {
        panic!()
    };
    *prompt = "x".repeat(limits::HOST_FRAME_MAX_BYTES - base);
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES);
    assert_eq!(within_frame_cap(text.clone()), text);
    let HostFrame::CommandResult {
        value: Some(ref mut value),
        ..
    } = frame
    else {
        panic!()
    };
    let goat2_contracts::TurnItemBody::Subagent { progress, .. } =
        &mut value.turn_item.as_mut().unwrap().body
    else {
        panic!()
    };
    progress.as_mut().unwrap().push('x');
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES + 1);
    let refused: Value = serde_json::from_str(&within_frame_cap(text)).unwrap();
    assert_eq!(refused["error"]["reason"], "payload_too_large");
    assert!(refused.get("value").is_none());
}

/// The fixed refusal of a subscription's frame over the host frame cap (C5-28).
pub(super) fn over_cap_error(sub: &str) -> Value {
    json!({"type":"error","subId":sub,"code":"payload_too_large","message":FRAME_TOO_LARGE})
}

/// Bytes of a stop_thread answer to `req` around its thread id (the fake host's
/// [Fake::answer_bytes] sets the id's length).
fn stop_answer_overhead(req: &str) -> usize {
    let value = CommandValue {
        thread_id: Some(ThreadId::new("")),
        ..Default::default()
    };
    serde_json::to_string(&HostFrame::command_ok(req, value))
        .unwrap()
        .len()
}

/// Frames for `sub` until the answer to a stop_thread sent now, after giving the host time to
/// send anything it would.
async fn frames_for_before_a_command(ws: &mut Socket, sub: &str, req: &str) -> Vec<Value> {
    tokio::time::sleep(Duration::from_millis(100)).await;
    write(
        ws,
        json!({"type":"stop_thread","reqId":req,"clientRequestId":req,"threadId":"t"}),
    )
    .await;
    let mut frames = Vec::new();
    loop {
        let v = read(ws).await;
        if v["type"] == "command_result" && v["reqId"] == req {
            return frames;
        }
        if v["subId"] == sub {
            frames.push(v);
        }
    }
}

/// C5-28 rules 2 and 3: a subscription frame over the host frame cap (here one card) is never
/// sent, cut or whole; the subscription gets payload_too_large for its subId and its next
/// frame goes out. Default options: the queue cap equals the frame cap, so the refusal must
/// come before the queue's overflow drop, and the over-cap update is not in the store, so a
/// recovery from the cursor would never tell the client (review r1 P1).
#[tokio::test]
async fn a_subscription_frame_over_the_cap_is_refused_and_the_subscription_goes_on() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
    read_until(&mut ws, |v| v["type"] == "cards_caught_up").await;
    let mut huge = retitle(&host, "t", "first");
    huge.title = "x".repeat(limits::HOST_FRAME_MAX_BYTES);
    host.cards
        .send(CardUpdate::Changed(Arc::new(huge)))
        .unwrap();
    let wanted = |v: &Value| v["type"] == "error" || v["type"] == "card_changed";
    assert_eq!(read_until_slow(&mut ws, wanted).await, over_cap_error("c"));
    let next = retitle(&host, "t", "second");
    host.cards
        .send(CardUpdate::Changed(Arc::new(next)))
        .unwrap();
    let frame = read_until_slow(&mut ws, wanted).await;
    assert_eq!(
        (&frame["type"], &frame["subId"], &frame["card"]["title"]),
        (&json!("card_changed"), &json!("c"), &json!("second"))
    );
}

/// C5-28: a command answer over the cap becomes command_result resource_exhausted /
/// payload_too_large for the same reqId, and the connection goes on.
#[tokio::test]
async fn a_command_answer_over_the_cap_gets_payload_too_large() {
    let (_dir, host, url) = setup().await;
    let bytes = limits::HOST_FRAME_MAX_BYTES + 1;
    host.answer_bytes.store(
        bytes - stop_answer_overhead("big"),
        std::sync::atomic::Ordering::SeqCst,
    );
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"big","clientRequestId":"big","threadId":"t"}),
    )
    .await;
    assert_eq!(
        read_until_slow(&mut ws, |v| v["reqId"] == "big").await,
        json!({"type":"command_result","reqId":"big","ok":false,"error":{
            "code":"resource_exhausted","reason":"payload_too_large",
            "message":ANSWER_TOO_LARGE,"retryable":false}})
    );
    host.answer_bytes
        .store(0, std::sync::atomic::Ordering::SeqCst);
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"small","clientRequestId":"small","threadId":"t"}),
    )
    .await;
    let small = read_until(&mut ws, |v| v["reqId"] == "small").await;
    assert_eq!(small["ok"], true, "{small}");
}

/// C5-28: the refusal's warning names the frame type, its size and its ids, never the
/// content. A direct call on this thread, so the capture does not depend on which task logs.
#[test]
fn an_over_cap_frame_is_logged_without_its_content() {
    let (log, _guard) = WarnLog::capture();
    assert_an_over_cap_answer_is_logged_without_its_content(&log);
}

/// The flake behind the test above (lane G, goat2 03e13d051347): the capture is the only
/// dispatcher and another thread, with no subscriber, hits the warning's callsite first.
/// Without [interest_keeper] tracing caches `never` for it and the capture stays empty.
/// Deterministic only in a process where nothing hit the callsite yet:
/// `cargo test -p goat2-host --lib -- --exact ws::tests::the_over_cap_warning_is_captured_after_another_thread_registers_it`.
#[test]
fn the_over_cap_warning_is_captured_after_another_thread_registers_it() {
    let (log, _guard) = WarnLog::capture();
    std::thread::spawn(|| {
        over_cap_refusal(Some("command_result"), 0, None, Some("elsewhere".into()));
    })
    .join()
    .unwrap();
    assert_an_over_cap_answer_is_logged_without_its_content(&log);
}

/// C5-28: a frame exactly at the cap goes out whole.
#[tokio::test]
async fn a_frame_exactly_at_the_cap_goes_out() {
    let (_dir, host, url) = setup().await;
    let id_bytes = limits::HOST_FRAME_MAX_BYTES - stop_answer_overhead("at");
    host.answer_bytes
        .store(id_bytes, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"stop_thread","reqId":"at","clientRequestId":"at","threadId":"t"}),
    )
    .await;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the answer within 10 s")
            .unwrap()
            .unwrap();
        let text = msg.to_text().unwrap();
        let v: Value = serde_json::from_str(text).unwrap();
        if v["reqId"] == "at" {
            assert_eq!(text.len(), limits::HOST_FRAME_MAX_BYTES);
            assert_eq!(v["ok"], true);
            assert_eq!(v["value"]["threadId"].as_str().unwrap().len(), id_bytes);
            break;
        }
    }
}

/// C5-28: a request answered by its own frame (read_page's page) whose first line alone is
/// over the cap is never cut: the request gets an error with its reqId (payload_too_large),
/// which settles the client's waiter, and the connection goes on.
#[tokio::test]
async fn a_read_page_answer_over_the_cap_is_an_error_with_its_req_id() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let mut line = host.store.read_after(&id, 0).unwrap().remove(0);
    line.event = LogEvent::ThreadChanged(Box::new(ThreadChanged {
        title: Some("x".repeat(limits::HOST_FRAME_MAX_BYTES)),
        ..Default::default()
    }));
    *host.store_override.lock().unwrap() = Some(Arc::new(Racing {
        inner: host.store.clone(),
        trigger: u64::MAX,
        then: std::sync::Mutex::new(None),
        epochs: std::sync::Mutex::new(Vec::new()),
        page: std::sync::Mutex::new(Some((vec![line], false))),
    }));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":100,"limit":10}),
    )
    .await;
    assert_eq!(
        read_until_slow(&mut ws, |v| v["reqId"] == "p").await,
        json!({"type":"error","reqId":"p","code":"payload_too_large","message":ANSWER_TOO_LARGE})
    );
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p2","threadId":"t","before":100,"limit":10}),
    )
    .await;
    let page = read_until(&mut ws, |v| v["reqId"] == "p2").await;
    assert_eq!(page["type"], "page", "{page}");
    assert_eq!(page["lines"].as_array().unwrap().len(), 1, "{page}");
}

/// C5-28 rule 4 with C5-20: an inbox part over the cap is never sent and never skipped. The
/// parts before it go out, then the payload_too_large error for the subId, then nothing more
/// on that subId: its task has ended (it holds no inbox receiver any more), so no later part
/// and no later list can come; a new subscription gets the list.
#[tokio::test]
async fn an_inbox_part_over_the_cap_ends_the_snapshot_and_the_subscription() {
    let (_dir, host, url) = setup().await;
    host.serves_inbox
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in","acceptParts":true}),
    )
    .await;
    assert!(inbox_ids(&read(&mut ws).await).is_empty());
    let pad = "q".repeat(limits::HOST_FRAME_MAX_BYTES);
    let _ = host.inbox.send_replace(Ok(Arc::new(
        vec![
            decision("before", "a"),
            decision("over_cap", &pad),
            decision("after", "b"),
        ]
        .into(),
    )));
    let part0 = read_until_slow(&mut ws, |v| v["subId"] == "in").await;
    assert_eq!(part0["type"], "inbox", "{part0}");
    assert_eq!(part0["part"]["index"], 0, "{part0}");
    assert_eq!(part0["part"]["last"], false, "{part0}");
    assert_eq!(inbox_ids(&part0), ["before"]);
    assert_eq!(
        read_until_slow(&mut ws, |v| v["subId"] == "in").await,
        over_cap_error("in")
    );
    // The subscription's task ended: it dropped its receiver (bounded wait, 10 s).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while host.inbox.receiver_count() > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the inbox subscription still runs after its refusal"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = host
        .inbox
        .send_replace(Ok(Arc::new(vec![decision("later", "")].into())));
    let rest = frames_for_before_a_command(&mut ws, "in", "q").await;
    assert!(rest.is_empty(), "frames after the refusal: {rest:?}");
    write(
        &mut ws,
        json!({"type":"subscribe_inbox","subId":"in2","acceptParts":true}),
    )
    .await;
    let again = read_until(&mut ws, |v| v["subId"] == "in2").await;
    assert_eq!(inbox_ids(&again), ["later"]);
}
