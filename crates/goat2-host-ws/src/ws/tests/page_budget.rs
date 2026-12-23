//! `read_page.maxBytes` and the `epoch` of page answers (SN-H3a).

use super::replay_gap::{EVIL_CARD, encoded_bytes, make_sized_item};
use super::*;

async fn ask(ws: &mut Socket, request: Value) -> Value {
    write(ws, request).await;
    read(ws).await
}

fn seqs(frame: &Value) -> Vec<u64> {
    frame["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["seq"].as_u64().unwrap())
        .collect()
}

#[tokio::test]
async fn small_pages_reach_every_line_through_before_and_stay_within_max_bytes() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = json!(host.store.thread_epoch(&id).unwrap());
    let events = (0..40)
        .map(|n| make_sized_item("r", &format!("i{n}"), "x".repeat(500 + (n % 7) * 400)))
        .collect();
    host.store.append(&id, events).unwrap();
    let all = host.store.read_after(&id, 0).unwrap();
    let mut ws = connect(&url).await;

    let (mut before, mut got, mut pages) = (1_000, Vec::new(), 0);
    loop {
        let page = ask(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":before,"limit":500,"maxBytes":8192}),
        )
        .await;
        assert_eq!(page["type"], "page", "{page}");
        assert_eq!(page["epoch"], epoch);
        let lines: Vec<LogLine> = serde_json::from_value(page["lines"].clone()).unwrap();
        let bytes: usize = lines.iter().map(encoded_bytes).sum();
        assert!(bytes <= 8192, "a page of {bytes} bytes");
        before = lines[0].seq;
        assert_eq!(page["hasMore"], before > 1);
        got.splice(0..0, lines);
        pages += 1;
        if page["hasMore"] == false {
            break;
        }
    }
    assert!(pages > 5, "{pages} pages");
    assert_eq!(got, all, "every line once, oldest first");

    // Without maxBytes the answer is the page it always was, plus its epoch.
    let page = ask(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":1000,"limit":500}),
    )
    .await;
    assert_eq!(seqs(&page), (1..=41).collect::<Vec<u64>>());
    assert_eq!(page["epoch"], epoch);
    // The line limit still applies under a byte limit.
    let page = ask(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":1000,"limit":2,"maxBytes":1048576}),
    )
    .await;
    assert_eq!(seqs(&page), [40, 41]);
    assert_eq!(page["hasMore"], true);
}

#[tokio::test]
async fn a_line_over_max_bytes_is_sent_alone_and_an_empty_range_ends() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let events = [20_000, 20_000]
        .into_iter()
        .enumerate()
        .map(|(n, len)| make_sized_item("r", &format!("i{n}"), "x".repeat(len)))
        .collect();
    host.store.append(&id, events).unwrap();
    let mut ws = connect(&url).await;
    for (before, expected, more) in [
        (100, vec![3], true),
        (3, vec![2], true),
        (2, vec![1], false),
    ] {
        // A budget below the host's minimum is raised to it, never refused.
        let page = ask(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":before,"limit":30,"maxBytes":1}),
        )
        .await;
        assert_eq!(seqs(&page), expected);
        assert_eq!(page["hasMore"], more);
    }
    for before in [0, 1] {
        let page = ask(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":before,"limit":30,"maxBytes":4096}),
        )
        .await;
        assert_eq!(page["type"], "page", "{page}");
        assert!(seqs(&page).is_empty());
        assert_eq!(page["hasMore"], false);
    }
}

#[tokio::test]
async fn budgeted_pages_are_sanitized_like_every_other_page() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let events = (0..3)
        .map(|n| make_sized_item("r", &format!("i{n}"), format!("```genui\n{EVIL_CARD}\n```")))
        .collect();
    host.store.append(&id, events).unwrap();
    let mut ws = connect(&url).await;
    let page = |max: Option<u32>| {
        let mut request =
            json!({"type":"read_page","reqId":"p","threadId":"t","before":100,"limit":30});
        if let Some(max) = max {
            request["maxBytes"] = json!(max);
        }
        request
    };
    let plain = ask(&mut ws, page(None)).await;
    let budgeted = ask(&mut ws, page(Some(65_536))).await;
    assert!(!budgeted.to_string().contains("<script>"));
    assert_eq!(budgeted, plain);
}

#[tokio::test]
async fn a_backfill_answer_names_the_epoch_it_read() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = json!(host.store.thread_epoch(&id).unwrap());
    let mut ws = connect(&url).await;
    let answer = ask(
        &mut ws,
        json!({"type":"history_backfill","reqId":"p","threadId":"t","fromSeq":1,"beforeSeq":100,"limit":10}),
    )
    .await;
    assert_eq!(answer["type"], "history_backfill");
    assert_eq!(answer["epoch"], epoch);
}

/// A fork of thread `t` with five lines of its own. The parent holds one run of `items` items of 3 KB that
/// `messages` messages of 20 KB started: every inherited page needs those messages as context. Returns the
/// parent's last seq.
fn fork_with_context(host: &Fake, messages: usize, items: usize) -> u64 {
    let parent = ThreadId::from("t");
    let inputs: Vec<String> = (0..messages).map(|n| format!("in{n}")).collect();
    let accepted = inputs.iter().map(|input| {
        let line: LogLine = serde_json::from_value(json!({
            "type":"input.accepted","v":1,"seq":2,"at":"2026-12-23T00:00:00Z","inputId":input,"mode":"steer",
            "clientRequestId":input,"from":{"kind":"user"},"text":"p".repeat(20_000)
        }))
        .unwrap();
        line.event
    });
    let started: LogLine = serde_json::from_value(json!({
        "type":"run.started","v":1,"seq":3,"at":"2026-12-23T00:00:00Z","runId":"r","inputIds":inputs,
        "engineRef":null,"generation":1
    }))
    .unwrap();
    let mut events: Vec<LogEvent> = accepted.collect();
    events.push(started.event);
    events.extend((0..items).map(|n| make_sized_item("r", &format!("p{n}"), "x".repeat(3_000))));
    host.store.append(&parent, events).unwrap();
    let last = host.store.last_seq(&parent).unwrap();
    let child = ThreadId::from("child");
    let mut created = created();
    created.forked_from = Some(
        serde_json::from_value(json!({
            "threadId":"t","epoch":host.store.thread_epoch(&parent).unwrap(),"seq":last,"runId":null
        }))
        .unwrap(),
    );
    host.store.create(&child, created).unwrap();
    let own = (0..5)
        .map(|n| make_sized_item("c", &format!("c{n}"), "y".repeat(1_500)))
        .collect();
    host.store.append(&child, own).unwrap();
    last
}

/// Everything a client reads of the fork with `max_bytes` a page, following `before` and then the inherited
/// cursor, and the bytes of the largest page. No page may call the history incomplete.
async fn read_fork(url: &str, max_bytes: u32) -> (Vec<u64>, Vec<u64>, usize) {
    let mut ws = connect(url).await;
    let (mut own, mut inherited, mut largest) = (Vec::new(), Vec::new(), 0);
    let mut request = json!({"type":"read_page","reqId":"p","threadId":"child","before":1000,"limit":500,
        "maxBytes":max_bytes,"includeInherited":true});
    for _ in 0..200 {
        let page = ask(&mut ws, request.clone()).await;
        assert_eq!(page["type"], "page", "{page}");
        largest = largest.max(page.to_string().len());
        own.splice(0..0, seqs(&page));
        let history = &page["inheritedHistory"];
        assert_ne!(history["status"], "incomplete", "maxBytes {max_bytes}");
        for segment in history["segments"].as_array().into_iter().flatten() {
            inherited.splice(0..0, seqs(segment));
        }
        if let Some(cursor) = history.get("nextCursor").filter(|c| !c.is_null()) {
            request["inheritedCursor"] = cursor.clone();
        } else if page["hasMore"] == true {
            request["before"] = json!(own.first().copied().unwrap());
        } else {
            return (own, inherited, largest);
        }
    }
    panic!("the fork's history never ended");
}

/// A fork's small pages reach its own lines and then every inherited one. The context of the inherited lines is
/// larger than the page budget: a page grows by what that needs, and by no more.
#[tokio::test]
async fn small_pages_of_a_fork_reach_all_inherited_history_and_stay_small() {
    let (_dir, host, url) = setup().await;
    let last = fork_with_context(&host, 1, 40);
    let (own, inherited, largest) = read_fork(&url, 4096).await;
    assert_eq!(own, (1..=6).collect::<Vec<u64>>());
    assert_eq!(inherited, (1..=last).collect::<Vec<u64>>());
    assert!(largest < 48 * 1024, "a page of {largest} bytes");
}

/// The first page has lines of its own, and what is left of its budget does not hold the inherited context: the
/// history comes with a later page, as it does without maxBytes.
#[tokio::test]
async fn a_page_with_own_lines_never_ends_inherited_history_early() {
    let (_dir, host, url) = setup().await;
    let last = fork_with_context(&host, 25, 4);
    let (own, inherited, _) = read_fork(&url, 400_000).await;
    assert_eq!(own, (1..=6).collect::<Vec<u64>>());
    assert_eq!(inherited, (1..=last).collect::<Vec<u64>>());
}
