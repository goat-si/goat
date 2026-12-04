//! PRD Part 2 bot done criteria 1, 2, 4, 5 and 8 on the real Codex, through the real server
//! (the same commands the UI sends). Criterion 3 (the 20 s / 55 s host lines) needs a session
//! that stays silent on purpose and is pinned by the fake-engine tests in bot_runtime.rs.
//! Needs a signed-in codex; run with
//! cargo test -p goat2-host --test real_bot -- --ignored --nocapture
//! GOAT2_E2E_CODEX_MODEL sets the bot's model (default: the bot's own default, resolved
//! against the Codex catalog); GOAT2_E2E_C1_SECS the criterion 1 limit (default 10).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotRole, ClientFrame, CommandValue, LogEvent, LogLine, NotifyKind, RequestKind, ThreadId,
};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::core::Host;
use goat2_host::server::Running;
use serde_json::{Value, json};

fn config(dir: &Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Codex,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    }
}

async fn start(dir: &Path) -> Running {
    goat2_host::server::start_with_engine(config(dir), None)
        .await
        .unwrap()
}

async fn command(host: &Host, frame: Value) -> CommandValue {
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    host.command(frame)
        .await
        .unwrap_or_else(|e| panic!("{e:?}"))
}

async fn say(host: &Host, thread: &ThreadId, key: &str, text: &str) {
    command(
        host,
        json!({"type": "send_input", "reqId": key, "clientRequestId": key, "threadId": thread, "text": text, "mode": "followup"}),
    )
    .await;
}

fn lines(host: &Host, thread: &ThreadId) -> Vec<LogLine> {
    host.store().read_after(thread, 0).unwrap_or_default()
}

fn last_seq(host: &Host, thread: &ThreadId) -> u64 {
    host.store().last_seq(thread).unwrap_or(0)
}

/// The bot's lines to the person after seq "after": (kind, text).
fn notified(host: &Host, thread: &ThreadId, after: u64) -> Vec<(NotifyKind, String)> {
    lines(host, thread)
        .into_iter()
        .filter(|l| l.seq > after)
        .filter_map(|l| match l.event {
            LogEvent::UserNotified(n) => Some((n.kind, n.text)),
            _ => None,
        })
        .collect()
}

fn has(host: &Host, thread: &ThreadId, after: u64, f: impl Fn(&LogEvent) -> bool) -> bool {
    lines(host, thread)
        .iter()
        .any(|l| l.seq > after && f(&l.event))
}

async fn wait(what: &str, limit: Duration, f: impl Fn() -> bool) -> Duration {
    let start = Instant::now();
    while !f() {
        if start.elapsed() >= limit {
            if let Some(dump) = DUMP.with(|d| d.borrow().clone()) {
                dump();
            }
            panic!("timed out after {limit:?}: {what}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let took = start.elapsed();
    eprintln!("[real_bot] {what}: {took:.1?}");
    took
}

thread_local! {
    /// Printed when a wait times out: the bot thread's log since the step began.
    static DUMP: std::cell::RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

fn dump_from(host: &Host, thread: &ThreadId, after: u64) {
    let host = host.clone();
    let thread = thread.clone();
    DUMP.with(|d| {
        *d.borrow_mut() = Some(std::rc::Rc::new(move || {
            for l in lines(&host, &thread).iter().filter(|l| l.seq > after) {
                let short: String = serde_json::to_string(&l.event)
                    .unwrap_or_default()
                    .chars()
                    .take(400)
                    .collect();
                eprintln!("[real_bot] log {}: {short}", l.seq);
            }
        }));
    });
}

fn idle(host: &Host, thread: &ThreadId) -> bool {
    host.store()
        .fold(thread)
        .is_some_and(|f| f.active_run_id.is_none() && f.queued_inputs.is_empty())
}

fn main_bot(host: &Host) -> (goat2_contracts::BotId, ThreadId) {
    let b = host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .expect("the main bot");
    (b.bot_id, b.session_thread_id)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs the real codex CLI; needs a signed-in codex"]
async fn real_codex_bot_done_criteria() {
    let dir = tempfile::tempdir().unwrap();
    let running = start(dir.path()).await;
    let host = running.host.clone();
    let (bot_id, bot) = main_bot(&host);
    if let Ok(model) = std::env::var("GOAT2_E2E_CODEX_MODEL") {
        command(
            &host,
            json!({
                "type": "update_bot", "reqId": "m", "clientRequestId": "m", "botId": bot_id,
                "defaultModelSelection": {"instanceId": "codex", "model": model},
            }),
        )
        .await;
    }
    let minute = Duration::from_secs(60);

    // 1. "안녕": one answer bubble within 10 s, reading and talking only.
    let before = last_seq(&host, &bot);
    let sent = Instant::now();
    say(&host, &bot, "c1", "안녕").await;
    wait("1: first line to the person", minute, || {
        !notified(&host, &bot, before).is_empty()
    })
    .await;
    let first_line = sent.elapsed();
    wait("1: bot idle", 2 * minute, || idle(&host, &bot)).await;
    let said = notified(&host, &bot, before);
    eprintln!("[real_bot] 1: {said:?} after {first_line:.1?}");
    assert_eq!(said.len(), 1, "one bubble: {said:?}");
    assert_eq!(said[0].0, NotifyKind::Result);
    assert!(!has(&host, &bot, before, |e| matches!(
        e,
        LogEvent::ChildStarted(_)
    )));
    let c1_limit: u64 = std::env::var("GOAT2_E2E_C1_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);
    assert!(
        first_line <= Duration::from_secs(c1_limit),
        "1: the answer took {first_line:.1?} (limit {c1_limit} s)"
    );

    // 8a. A note the person wrote is in the next session's first turn.
    let listed = command(
        &host,
        json!({
            "type": "list_bot_notes", "reqId": "n1", "clientRequestId": "n1", "botId": bot_id,
        }),
    )
    .await;
    let revision = listed.notes.and_then(|n| n.revision);
    command(
        &host,
        json!({
            "type": "write_bot_notes", "reqId": "n2", "clientRequestId": "n2", "botId": bot_id,
            "text": "- 2026-11-30: The person's favourite colour is teal.\n",
            "expectedRevision": revision,
        }),
    )
    .await;
    let before = last_seq(&host, &bot);
    say(
        &host,
        &bot,
        "c8a",
        "What is my favourite colour? Answer in one word, without reading anything.",
    )
    .await;
    wait("8: answer from the notes", 2 * minute, || {
        notified(&host, &bot, before)
            .iter()
            .any(|(k, _)| *k == NotifyKind::Result)
    })
    .await;
    let said = notified(&host, &bot, before);
    eprintln!("[real_bot] 8a: {said:?}");
    assert!(
        said.iter().any(|(_, t)| t.to_lowercase().contains("teal")),
        "the injected note answers: {said:?}"
    );
    wait("8a: bot idle", 2 * minute, || idle(&host, &bot)).await;

    // 8b. The bot writes its notes over MCP.
    let before = last_seq(&host, &bot);
    say(
        &host,
        &bot,
        "c8b",
        "Remember this for later: I prefer tabs over spaces.",
    )
    .await;
    let notes = goat2_host::bot::notes::notes_path(dir.path(), bot_id.as_str());
    wait("8: the bot saved a note", 3 * minute, || {
        goat2_host::bot::notes::read_tail(&notes)
            .ok()
            .flatten()
            .is_some_and(|t| t.to_lowercase().contains("tabs"))
    })
    .await;
    wait("8b: bot idle", 3 * minute, || idle(&host, &bot)).await;
    eprintln!("[real_bot] 8b: {:?}", notified(&host, &bot, before));

    // 2. Real work: one-line ack first, a worker thread, then the result.
    let repo = dir.path().join("calc");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("calc.py"), "def add(a, b):\n    return a - b\n").unwrap();
    std::fs::write(
        repo.join("test_calc.py"),
        "import unittest\nfrom calc import add\n\n\nclass T(unittest.TestCase):\n    def test_add(self):\n        self.assertEqual(add(2, 3), 5)\n\n\nif __name__ == '__main__':\n    unittest.main()\n",
    )
    .unwrap();
    let before = last_seq(&host, &bot);
    dump_from(&host, &bot, before);
    let task = format!(
        "Fix the failing test in the repository at {}. Check it with python3 -m unittest there. Do it in a background worker thread so we can keep talking, and tell me the result when it is done.",
        repo.display()
    );
    say(&host, &bot, "c2", &task).await;
    wait("2: ack", 2 * minute, || {
        !notified(&host, &bot, before).is_empty()
    })
    .await;
    for l in lines(&host, &bot).iter().filter(|l| l.seq > before) {
        if let LogEvent::ItemCompleted(i) = &l.event {
            eprintln!(
                "[real_bot] 2 item: {}",
                serde_json::to_string(&i.item)
                    .unwrap_or_default()
                    .chars()
                    .take(300)
                    .collect::<String>()
            );
        }
    }
    assert_eq!(
        notified(&host, &bot, before)[0].0,
        NotifyKind::Ack,
        "the first line is the ack: {:?}",
        notified(&host, &bot, before)
    );
    wait("2: worker thread started", 3 * minute, || {
        has(&host, &bot, before, |e| {
            matches!(e, LogEvent::ChildStarted(_))
        })
    })
    .await;
    wait("2: worker reported", 10 * minute, || {
        has(&host, &bot, before, |e| {
            matches!(e, LogEvent::ChildReported(_))
        })
    })
    .await;
    // The result the person waits for comes after the worker's report wakes the bot.
    let reported = lines(&host, &bot)
        .iter()
        .filter(|l| l.seq > before)
        .find(|l| matches!(l.event, LogEvent::ChildReported(_)))
        .map(|l| l.seq)
        .unwrap();
    wait("2: result after the worker", 3 * minute, || {
        notified(&host, &bot, reported)
            .iter()
            .any(|(k, _)| *k == NotifyKind::Result)
    })
    .await;
    eprintln!("[real_bot] 2: {:?}", notified(&host, &bot, before));
    let tests = std::process::Command::new("python3")
        .args(["-m", "unittest"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(tests.status.success(), "the tests pass after the work");
    wait("2: bot idle", 3 * minute, || idle(&host, &bot)).await;

    // 4. A new message during a bot turn is answered at once (steered in); the first one still
    // gets its result.
    let before = last_seq(&host, &bot);
    dump_from(&host, &bot, before);
    say(&host, &bot, "c4a", "Without any tools, write a 40-line poem about mountain goats and send it to me as your result.").await;
    wait("4: first turn running", minute, || {
        host.store()
            .card(&bot)
            .is_some_and(|c| c.active_run_id.is_some())
    })
    .await;
    let asked = Instant::now();
    say(
        &host,
        &bot,
        "c4b",
        "Quick question first: what is 2 + 2? Reply with just the number.",
    )
    .await;
    wait("4: answer to the second message", 3 * minute, || {
        notified(&host, &bot, before)
            .iter()
            .any(|(k, t)| *k == NotifyKind::Result && t.contains('4') && t.len() < 200)
    })
    .await;
    eprintln!("[real_bot] 4: second answer after {:.1?}", asked.elapsed());
    let steered = has(&host, &bot, before, |e| {
        matches!(e, LogEvent::InputSteering(_))
    });
    eprintln!("[real_bot] 4: steered = {steered}");
    wait("4: the poem's result too", 5 * minute, || {
        notified(&host, &bot, before)
            .iter()
            .filter(|(k, _)| *k == NotifyKind::Result)
            .count()
            >= 2
    })
    .await;
    assert!(steered, "the second message went into the running turn");
    wait("4: bot idle", 3 * minute, || idle(&host, &bot)).await;

    // 5. A multi-question ask docks, counts, survives a restart and resumes the bot.
    let before = last_seq(&host, &bot);
    say(&host, &bot, "c5", "Before anything else, use goat_ask to ask me two questions in one card: 'Which language?' with options Rust and Go, and 'Which license?' with options MIT and Apache-2.0. Then end your turn and wait for my answer. When it arrives, tell me in one line what I picked.").await;
    wait("5: question open", 3 * minute, || {
        has(
            &host,
            &bot,
            before,
            |e| matches!(e, LogEvent::RequestOpened(r) if r.kind == RequestKind::Question),
        )
    })
    .await;
    let card = host.store().card(&bot).unwrap();
    assert_eq!(card.open_asks, 1, "the rail count rose by one");
    let counted = goat2_host::bot::decisions::inbox(&host)
        .unwrap()
        .items
        .into_iter()
        .filter(|i| i.counted)
        .count();
    assert_eq!(counted, 1, "the inbox counts it");
    wait("5: bot idle with the question open", 3 * minute, || {
        idle(&host, &bot)
    })
    .await;
    // Nothing may keep the old host alive across the restart (the dump holds a clone).
    DUMP.with(|d| *d.borrow_mut() = None);
    running.shutdown().await;
    drop(host);
    let running = start(dir.path()).await;
    let host = running.host.clone();
    let item = goat2_host::bot::decisions::inbox(&host)
        .unwrap()
        .items
        .into_iter()
        .find(|i| i.dock.as_ref().is_some_and(|d| d.thread_id == bot))
        .expect("the card survives a restart");
    assert!(item.counted, "still counted after the restart");
    let pending = item.pending.expect("a question card");
    let questions = pending.questions;
    eprintln!(
        "[real_bot] 5: {} question(s) after restart",
        questions.len()
    );
    assert!(questions.len() >= 2, "{questions:?}");
    let mut answers = serde_json::Map::new();
    for q in &questions {
        let pick = q
            .options
            .iter()
            .find(|o| o.label.contains("Rust") || o.label.contains("MIT"))
            .or(q.options.first())
            .map(|o| o.label.clone())
            .unwrap_or_default();
        answers.insert(q.id.clone(), json!(pick));
    }
    let before = last_seq(&host, &bot);
    command(
        &host,
        json!({
            "type": "resolve_request", "reqId": "q", "clientRequestId": "q", "threadId": bot,
        "requestId": pending.request_id, "outcome": "answered", "answers": answers,
        }),
    )
    .await;
    wait("5: the bot continues with the answer", 3 * minute, || {
        notified(&host, &bot, before)
            .iter()
            .any(|(k, _)| *k == NotifyKind::Result)
    })
    .await;
    eprintln!("[real_bot] 5: {:?}", notified(&host, &bot, before));
    running.shutdown().await;
}
