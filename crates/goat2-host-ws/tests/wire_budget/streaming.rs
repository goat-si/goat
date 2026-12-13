//! B4 Streaming (#17-21): live text through the real thread feed and its `Streams` coalescer (the
//! shipped 25 ms / 4 KiB window, the command-output tail). The client subscribes on a running clock
//! (the replay reads the store off the runtime, where a paused clock would race ahead); then the
//! clock is paused and each event happens at its scheduled virtual time, the runtime running every
//! ready task before the clock moves. The frames are the same on every run: a discrete-event run of
//! the real writer, not a model.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ContentStreamKind, LogEvent, ThreadId};
use goat2_host_ports::api::ThreadLive;
use goat2_host_store::ThreadStore;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::data;
use crate::gate::{self, Row, lossless};
use crate::host::{self, BudgetHost, Frame, Socket, bytes, send, texts, wire_bytes};

const THREAD: &str = "live";

#[derive(Clone)]
enum Ev {
    /// A running item appears (`item_started`) and its stream goes live.
    Start(&'static str, ContentStreamKind, Value),
    /// One delta of an item's text.
    Delta(&'static str, String),
    /// The item ends: its stream stops, then its completed line is written.
    Done(&'static str, LogEvent),
    /// A finished line (run.started, run.finished).
    Line(LogEvent),
}

/// A schedule of events at virtual milliseconds.
#[derive(Default)]
struct Script {
    events: Vec<(u64, Ev)>,
    /// Each streamed item's whole text.
    texts: BTreeMap<&'static str, String>,
}

impl Script {
    fn at(&mut self, ms: u64, ev: Ev) -> &mut Self {
        self.events.push((ms, ev));
        self
    }
    /// `text` in pieces of `piece` bytes, one every `every` ms from `from`; answers the time of the last.
    fn stream(
        &mut self,
        item: &'static str,
        text: &str,
        piece: usize,
        from: u64,
        every: u64,
    ) -> u64 {
        let mut at = from;
        for (n, chunk) in text.as_bytes().chunks(piece).enumerate() {
            at = from + n as u64 * every;
            self.events.push((
                at,
                Ev::Delta(item, String::from_utf8(chunk.to_vec()).expect("ascii")),
            ));
        }
        self.texts.entry(item).or_default().push_str(text);
        at
    }
}

/// A current-thread runtime, whose clock [tokio::time::pause] can stop once the client is subscribed.
fn paused_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

/// The next frame without a deadline (a deadline would fire early on a paused clock).
async fn read(ws: &mut Socket) -> Option<Frame> {
    host::next(ws, false).await
}

/// A thread with one finished turn, the host and a client subscribed to it (as the client
/// subscribes), read past `thread_caught_up`.
/// A paused clock may move to the next heartbeat while the replay reads the store off the runtime:
/// a ping is answered, as the client answers it, and handed back apart from the measured frames.
async fn answer_ping(ws: &mut Socket, frame: &Frame) -> Option<usize> {
    if frame.value["type"] == "ping" {
        Some(send(ws, json!({"type": "pong", "at": frame.value["at"]})).await)
    } else {
        None
    }
}

async fn subscribed(
    options: goat2_host_ws::ws::WsOptions,
) -> (
    tempfile::TempDir,
    Arc<BudgetHost>,
    Socket,
    tokio::task::JoinHandle<()>,
    Vec<Frame>,
    usize,
) {
    let (dir, store) = host::store();
    let host = Arc::new(BudgetHost::new(store));
    let id = ThreadId::from(THREAD);
    host.store
        .create(&id, data::created("Stream the build", None))
        .expect("create");
    host.store
        .append(&id, data::short_turn(THREAD, 1))
        .expect("append");
    let (url, server) = host::serve(host.clone(), options).await;
    let mut ws = host::connect_zstd(&url).await;
    send(
        &mut ws,
        json!({"type": "subscribe_thread", "subId": "thread", "threadId": THREAD, "after": null,
        "includeInherited": true, "acceptBatches": true, "foldSettledTurns": true}),
    )
    .await;
    let (mut pings, mut pongs) = (Vec::new(), 0);
    loop {
        let frame = read(&mut ws).await.expect("replay");
        if let Some(up) = answer_ping(&mut ws, &frame).await {
            pongs += up;
            pings.push(frame);
        } else if frame.value["type"] == "thread_caught_up" {
            return (dir, host, ws, server, pings, pongs);
        }
    }
}

/// Runs `script` against a subscribed client; answers the frames from the first event to the
/// thread_event of `end` (the run's run.finished line).
fn run_script(
    script: Script,
    end: &'static str,
) -> (Vec<Frame>, BTreeMap<&'static str, String>, Duration) {
    paused_runtime().block_on(async move {
        let (_dir, host, mut ws, server, _, _) = subscribed(host::options()).await;
        tokio::time::pause();
        let collector = tokio::spawn(async move {
            let mut frames = Vec::new();
            loop {
                let frame = read(&mut ws).await.expect("the socket ended mid-stream");
                assert_ne!(frame.value["type"], "error", "{}", frame.text);
                // A heartbeat is not part of a stream's bytes (#21 measures it).
                if answer_ping(&mut ws, &frame).await.is_some() {
                    continue;
                }
                let done = frame.value["type"] == "thread_event"
                    && frame.value["line"]["type"] == "run.finished"
                    && frame.value["line"]["runId"] == end;
                frames.push(frame);
                if done {
                    return frames;
                }
            }
        });
        let id = ThreadId::from(THREAD);
        let (mut streams, mut units) = (BTreeMap::new(), BTreeMap::new());
        let start = Instant::now();
        let mut events = script.events.clone();
        events.sort_by_key(|(at, _)| *at);
        for (at, ev) in events {
            tokio::time::sleep_until(start + Duration::from_millis(at)).await;
            match ev {
                Ev::Start(item, kind, body) => {
                    let stream = streams.len() as u64 + 1;
                    streams.insert(item, (stream, kind));
                    host.live_streams.lock().unwrap().insert(stream);
                    host.running.lock().unwrap().insert(item.to_owned());
                    let running = data::running_item(THREAD, end, item, body);
                    let _ = host.live.send(ThreadLive::ItemStarted(Arc::new(running)));
                }
                Ev::Delta(item, text) => {
                    let (stream, kind) = streams[item];
                    let offset = units.entry(item).or_insert(0u64);
                    let _ = host.live.send(ThreadLive::Text {
                        item_id: item.into(),
                        stream,
                        offset: *offset,
                        stream_kind: kind,
                        text: text.clone(),
                    });
                    *offset += text.encode_utf16().count() as u64;
                }
                Ev::Done(item, completed) => {
                    let (stream, _) = streams[item];
                    host.live_streams.lock().unwrap().remove(&stream);
                    host.running.lock().unwrap().remove(item);
                    let _ = host.live.send(ThreadLive::TextDone {
                        item_id: item.into(),
                    });
                    for line in host
                        .store
                        .append(&id, vec![completed])
                        .expect("append")
                        .lines
                    {
                        let _ = host.live.send(ThreadLive::Line(Arc::new(line)));
                    }
                }
                Ev::Line(event) => {
                    for line in host.store.append(&id, vec![event]).expect("append").lines {
                        let _ = host.live.send(ThreadLive::Line(Arc::new(line)));
                    }
                }
            }
        }
        let frames = collector.await.expect("collector");
        // Virtual time stays within the script: nothing ran the clock ahead (a runaway would change
        // the coalescer's windows).
        let elapsed = start.elapsed();
        server.abort();
        (frames, script.texts, elapsed)
    })
}

/// Each streamed item's appends (offsets, replace) rebuild the tail of its whole text without a
/// gap, and its completed line, when it carries the text inline, holds all of it.
fn stream_integrity(
    frames: &[Frame],
    texts: &BTreeMap<&'static str, String>,
) -> Result<String, String> {
    let mut got: BTreeMap<String, (u64, String)> = BTreeMap::new();
    // Items whose first append was a replace (a tail): only those may start past offset 0.
    let mut tails = std::collections::BTreeSet::new();
    for f in frames.iter().filter(|f| f.value["type"] == "text_append") {
        let v = &f.value;
        let (item, offset, text) = (
            v["itemId"].as_str().unwrap_or_default().to_owned(),
            v["offset"].as_u64().unwrap_or(0),
            v["text"].as_str().unwrap_or_default(),
        );
        if !got.contains_key(&item) && v["replace"] == true {
            tails.insert(item.clone());
        }
        let entry = got.entry(item.clone()).or_insert((offset, String::new()));
        if v["replace"] == true {
            *entry = (offset, text.to_owned());
        } else if entry.0 + entry.1.len() as u64 != offset {
            return Err(format!(
                "{item}: append at {offset} leaves a gap after {}",
                entry.0 + entry.1.len() as u64
            ));
        } else {
            entry.1.push_str(text);
        }
    }
    let mut checked = 0;
    for (item, whole) in texts {
        let Some((base, text)) = got.get(*item) else {
            return Err(format!("{item}: no text_append"));
        };
        if *base != 0 && !tails.contains(*item) {
            return Err(format!(
                "{item}: the first append starts at {base}, not 0 (the stream's start was dropped)"
            ));
        }
        if whole.get(*base as usize..) != Some(text.as_str()) {
            return Err(format!(
                "{item}: the appends from {base} ({} B) are not the stream's tail ({} B)",
                text.len(),
                whole.len()
            ));
        }
        let line = frames
            .iter()
            .find(|f| f.value["type"] == "thread_event" && f.value["line"]["item"]["id"] == *item);
        if let Some(inline) = line.and_then(|f| f.value["line"]["item"]["text"].as_str())
            && inline != whole
        {
            return Err(format!(
                "{item}: the completed line's text differs from the stream"
            ));
        }
        checked += whole.len();
    }
    lossless(
        true,
        &format!(
            "{} streamed items ({checked} B) rebuilt from offsets",
            texts.len()
        ),
        String::new,
    )
}

/// The rebuild check, failed when virtual time ran past the script's last event by more than a second.
fn within(
    integrity: Result<String, String>,
    elapsed: Duration,
    last_ms: u64,
) -> Result<String, String> {
    let limit = Duration::from_millis(last_ms + 1000);
    integrity.and_then(|ok| {
        if elapsed <= limit {
            Ok(ok)
        } else {
            Err(format!(
                "virtual time ran to {elapsed:?}, past the script's {last_ms} ms"
            ))
        }
    })
}

fn row(
    id: u32,
    name: &'static str,
    path: &'static str,
    frames: &[Frame],
    integrity: Result<String, String>,
) -> Row {
    Row {
        id,
        name,
        bucket: "B4",
        ring: "B",
        wire: wire_bytes(frames),
        decoded: bytes(frames),
        frames: frames.len(),
        projected: gate::projected_ws(&texts(frames)),
        integrity,
        path,
    }
}

fn answer(id: &'static str, text: &str) -> LogEvent {
    data::item(
        THREAD,
        "run_s",
        id,
        json!({"type": "assistant_message", "messageId": id, "streaming": false, "phase": "final_answer", "text": text}),
    )
}

pub fn rows(rows: &mut Vec<Row>) {
    let prose = "The replay keeps whole turns, so a phone that opens a long thread gets the latest work at once; older turns fold into digests it can expand. ";

    // #17: one mixed turn: reasoning, a command with output, the answer.
    let mut s = Script::default();
    s.at(0, Ev::Line(data::run_started("run_s", "in_0001")));
    s.at(
        5,
        Ev::Start(
            "r1",
            ContentStreamKind::ReasoningText,
            json!({"type": "reasoning", "text": "", "streaming": true}),
        ),
    );
    let reasoning = prose.repeat(3);
    let t = s.stream("r1", &reasoning, 20, 10, 10);
    s.at(
        t + 5,
        Ev::Done(
            "r1",
            data::item(
                THREAD,
                "run_s",
                "r1",
                json!({"type": "reasoning", "streaming": false, "text": reasoning}),
            ),
        ),
    );
    s.at(
        t + 10,
        Ev::Start(
            "c1",
            ContentStreamKind::CommandOutput,
            json!({"type": "command_execution", "input": "cargo test -p goat2-host-ws"}),
        ),
    );
    let output: String = (0..60)
        .map(|n| format!("test ws::tests::case_{n:03} ... ok\n"))
        .collect();
    let t = s.stream("c1", &output, 600, t + 20, 150);
    s.at(t + 5, Ev::Done("c1", data::item(THREAD, "run_s", "c1", json!({"type": "command_execution", "input": "cargo test -p goat2-host-ws", "output": output, "exitCode": 0}))));
    s.at(
        t + 10,
        Ev::Start(
            "a1",
            ContentStreamKind::AssistantText,
            json!({"type": "assistant_message", "messageId": "a1", "text": "", "streaming": true}),
        ),
    );
    let reply = prose.repeat(8);
    let t = s.stream("a1", &reply, 8, t + 20, 10);
    s.at(t + 5, Ev::Done("a1", answer("a1", &reply)));
    s.at(t + 10, Ev::Line(data::run_finished("run_s")));
    let last = s.events.iter().map(|(at, _)| *at).max().unwrap_or(0);
    let (frames, texts, elapsed) = run_script(s, "run_s");
    let integrity = within(stream_integrity(&frames, &texts), elapsed, last);
    rows.push(row(17, "turn-streaming-chunks", "a live turn: reasoning (20 B every 10 ms), 60 lines of command output, the answer (8 B every 10 ms)", &frames, integrity));

    // #18: 600 five-byte deltas, one every 10 ms.
    let mut s = Script::default();
    s.at(0, Ev::Line(data::run_started("run_s", "in_0001")));
    s.at(
        5,
        Ev::Start(
            "a1",
            ContentStreamKind::AssistantText,
            json!({"type": "assistant_message", "messageId": "a1", "text": "", "streaming": true}),
        ),
    );
    let words: String = (0..600).map(|n| format!("w{:03} ", n % 1000)).collect();
    let t = s.stream("a1", &words, 5, 10, 10);
    s.at(t + 5, Ev::Done("a1", answer("a1", &words)));
    s.at(t + 10, Ev::Line(data::run_finished("run_s")));
    let last = s.events.iter().map(|(at, _)| *at).max().unwrap_or(0);
    let (frames, texts, elapsed) = run_script(s, "run_s");
    let integrity = within(stream_integrity(&frames, &texts), elapsed, last);
    rows.push(row(
        18,
        "live-text-delta-600x5B",
        "600 five-byte assistant deltas at 10 ms through the shipped 25 ms / 4 KiB coalescer",
        &frames,
        integrity,
    ));

    // #19: 28 000 characters of reasoning, 20 per delta every 10 ms.
    let mut s = Script::default();
    s.at(0, Ev::Line(data::run_started("run_s", "in_0001")));
    s.at(
        5,
        Ev::Start(
            "r1",
            ContentStreamKind::ReasoningText,
            json!({"type": "reasoning", "text": "", "streaming": true}),
        ),
    );
    let long: String = prose.repeat(28_000 / prose.len() + 1)[..28_000].to_owned();
    let t = s.stream("r1", &long, 20, 10, 10);
    s.at(
        t + 5,
        Ev::Done(
            "r1",
            data::item(
                THREAD,
                "run_s",
                "r1",
                json!({"type": "reasoning", "streaming": false, "text": long}),
            ),
        ),
    );
    s.at(t + 10, Ev::Line(data::run_finished("run_s")));
    let last = s.events.iter().map(|(at, _)| *at).max().unwrap_or(0);
    let (frames, texts, elapsed) = run_script(s, "run_s");
    let integrity = within(stream_integrity(&frames, &texts), elapsed, last);
    rows.push(row(
        19,
        "reasoning-stream-28k-chars",
        "28 000 reasoning characters, 20 per delta every 10 ms, then the completed line",
        &frames,
        integrity,
    ));

    // #20: a 28 000-line build log streamed as command output (100 lines every 20 ms).
    let mut s = Script::default();
    s.at(0, Ev::Line(data::run_started("run_s", "in_0001")));
    s.at(
        5,
        Ev::Start(
            "c1",
            ContentStreamKind::CommandOutput,
            json!({"type": "command_execution", "input": "cargo build --workspace"}),
        ),
    );
    let log: String = (0..28_000)
        .map(|n| format!("   Compiling crate-{n:05} v0.1.0 (/work/crates/crate-{n:05})\n"))
        .collect();
    let per = log.len() / 280 + 1;
    let t = s.stream("c1", &log, per, 10, 20);
    s.at(t + 5, Ev::Done("c1", data::item(THREAD, "run_s", "c1", json!({"type": "command_execution", "input": "cargo build --workspace", "output": log, "exitCode": 0}))));
    s.at(t + 10, Ev::Line(data::run_finished("run_s")));
    let last = s.events.iter().map(|(at, _)| *at).max().unwrap_or(0);
    let (frames, texts, elapsed) = run_script(s, "run_s");
    let integrity = within(stream_integrity(&frames, &texts), elapsed, last);
    rows.push(row(20, "28k-line-command-transcript", "28 000 build-log lines as live command output to a client that keeps up (every append; the 64 Ki-unit tail replace is for a client COMMAND_OUTPUT_BEHIND_UTF16 behind), then the sealed completed line", &frames, integrity));

    rows.push(idle());
}

/// #21: a thread open and idle for 30 s: the heartbeat at the shipped interval and its answers.
fn idle() -> Row {
    paused_runtime().block_on(async {
        let options = goat2_host_ws::ws::WsOptions { ping_interval: Duration::from_secs(goat2_contracts::limits::PING_INTERVAL_SECS), ..host::options() };
        // Every heartbeat from connect to 30.5 s, whether it came during the replay or after it.
        let (_dir, _host, mut ws, server, mut frames, mut up) = subscribed(options).await;
        tokio::time::pause();
        // The heartbeat timer started at connect, just before this: one interval (plus slack) from
        // the paused clock covers exactly its first ping, however long the setup took.
        let deadline = Instant::now() + Duration::from_secs(goat2_contracts::limits::PING_INTERVAL_SECS) + Duration::from_millis(500);
        while let Ok(Some(frame)) = tokio::time::timeout_at(deadline, read(&mut ws)).await {
            up += answer_ping(&mut ws, &frame).await.unwrap_or(0);
            frames.push(frame);
        }
        server.abort();
        let only_pings = frames.iter().all(|f| {
            f.value["type"] == "ping" && f.value.as_object().is_some_and(|o| o.len() == 2 && o["at"].as_str().is_some_and(|a| a.len() == 24))
        });
        let down_wire = wire_bytes(&frames);
        let down_decoded = bytes(&frames);
        Row {
            id: 21,
            name: "idle-30s-thread-open",
            bucket: "B4",
            ring: "B",
            wire: down_wire + up,
            decoded: down_decoded + up,
            frames: frames.len() * 2,
            projected: down_wire + up,
            integrity: lossless(only_pings && !frames.is_empty(), &format!("{} heartbeat(s) answered, nothing else sent", frames.len()), || format!("{} frames, only pings: {only_pings}", frames.len())),
            path: "a subscribed thread idle for 30 s at the shipped 30 s heartbeat: pings down, pongs up",
        }
    })
}
