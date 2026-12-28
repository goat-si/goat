//! `thread_live_work` over the socket: after the replay, on a change, and after dropped frames.

use super::*;
use goat2_contracts::ThreadLiveWork;

fn work(revision: u64, tasks: &[&str]) -> Arc<ThreadLiveWork> {
    let items: Vec<_> = tasks
        .iter()
        .map(|id| {
            json!({"taskId": id, "kind": "subagent", "driver": "claudeAgent", "status": "running",
                "runId": "r1", "startedAt": "2026-12-27T00:00:00Z",
                "updatedAt": "2026-12-27T00:00:00Z"})
        })
        .collect();
    let work = json!({"revision": revision, "items": items, "total": tasks.len()});
    Arc::new(serde_json::from_value(work).unwrap())
}

async fn next(ws: &mut Socket) -> (u64, Vec<String>) {
    let frame = read_until(ws, |frame| frame["type"] == "thread_live_work").await;
    assert_eq!(
        (&frame["subId"], &frame["threadId"]),
        (&json!("s"), &json!("t"))
    );
    let tasks = frame["work"]["items"].as_array().unwrap().iter();
    (
        frame["work"]["revision"].as_u64().unwrap(),
        tasks
            .map(|i| i["taskId"].as_str().unwrap().to_owned())
            .collect(),
    )
}

fn publish(host: &Fake, work: Arc<ThreadLiveWork>) {
    *host.live_work.lock().unwrap() = (!work.items.is_empty()).then(|| work.clone());
    host.lines.send(ThreadLive::LiveWork(work)).unwrap();
}

#[tokio::test]
async fn a_new_subscriber_gets_the_running_work_and_then_every_change_once() {
    let (_dir, host, url) = setup().await;
    *host.live_work.lock().unwrap() = Some(work(5, &["a", "b"]));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
    )
    .await;
    read_until(&mut ws, |frame| frame["type"] == "thread_caught_up").await;
    assert_eq!(next(&mut ws).await, (5, vec!["a".into(), "b".into()]));
    // Broadcast before the snapshot was read: the client already has it.
    host.lines
        .send(ThreadLive::LiveWork(work(4, &["a"])))
        .unwrap();
    host.lines
        .send(ThreadLive::LiveWork(work(5, &["a", "b"])))
        .unwrap();
    publish(&host, work(6, &["b"]));
    assert_eq!(next(&mut ws).await, (6, vec!["b".into()]));
    publish(&host, work(7, &[]));
    assert_eq!(next(&mut ws).await, (7, vec![]));
}

#[tokio::test]
async fn a_client_that_missed_the_end_of_the_work_is_told_after_the_resume() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    publish(&host, work(1, &["a"]));
    assert_eq!(next(&mut ws).await, (1, vec!["a".into()]));
    // Nothing runs any more, and the frame that said so is lost with a lagged feed. The sends do not
    // yield, so the feed cannot read between them.
    *host.live_work.lock().unwrap() = None;
    for _ in 0..300 {
        let item_id = goat2_contracts::ItemId::new("none");
        host.lines.send(ThreadLive::TextDone { item_id }).unwrap();
    }
    assert_eq!(next(&mut ws).await, (1, vec![]));
}

#[tokio::test]
async fn a_peer_never_gets_the_frame() {
    let (_dir, host, _url) = setup().await;
    *host.live_work.lock().unwrap() = Some(work(1, &["a"]));
    let (raw, mut sent) = tokio::sync::mpsc::unbounded_channel();
    let options = WsOptions::default();
    let (_resync, resync) = tokio::sync::mpsc::unbounded_channel();
    let feed = tokio::spawn(super::super::thread(
        host.clone(),
        Tx::new(raw, options.queue_cap_bytes),
        "s".into(),
        "t".into(),
        None,
        TailBudget::from_subscribe(None, None, None),
        false,
        false,
        resync,
        Coalesce {
            every: options.coalesce,
            bytes: options.coalesce_bytes,
        },
        super::super::prompt_suggestion::Reader::Peer { suggestions: true },
    ));
    let mut kinds = Vec::new();
    let mut take = async |until: &str| {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(10), sent.recv());
            let frame: Value =
                serde_json::from_str(&frame.await.unwrap().unwrap().into_text()).unwrap();
            kinds.push(frame["type"].as_str().unwrap().to_owned());
            if kinds.last().is_some_and(|kind| kind == until) {
                return;
            }
        }
    };
    take("text_append").await;
    host.lines
        .send(ThreadLive::LiveWork(work(2, &["a"])))
        .unwrap();
    let item = running_item("after");
    *host.running.lock().unwrap() = vec![item.clone()];
    host.lines.send(ThreadLive::ItemStarted(item)).unwrap();
    take("item_started").await;
    assert!(
        !kinds.iter().any(|kind| kind == "thread_live_work"),
        "{kinds:?}"
    );
    feed.abort();
}
