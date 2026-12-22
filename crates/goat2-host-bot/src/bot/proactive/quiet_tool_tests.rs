use goat2_contracts::{ProactiveBotSettings, ProactiveLevel, RunId, ThreadId};
use serde_json::{Value, json};

use super::super::engine_tests::{Bench, bench};
use super::*;
use crate::bot::guards::reply_sink::{ExecutionOrigin, mark_run};

fn args(value: Value) -> BotProactiveQuietArgs {
    serde_json::from_value(value).unwrap()
}

fn off() -> BotProactiveQuietArgs {
    args(json!({ "action": "turn_off" }))
}

/// A run of the chat that took these inputs, as the log records them.
fn run(b: &Bench, thread: &ThreadId, id: &str, inputs: &[Value]) -> Caller {
    let mut events = Vec::new();
    let mut ids = Vec::new();
    for (n, extra) in inputs.iter().enumerate() {
        let input = format!("{id}-in{n}");
        let mut accepted = json!({
            "inputId": input, "from": { "kind": "user" }, "mode": "followup", "text": "그만 보내",
            "attachments": [], "clientRequestId": input
        });
        for (key, value) in extra.as_object().unwrap() {
            accepted[key] = value.clone();
        }
        events.push(LogEvent::InputAccepted(
            serde_json::from_value(accepted).unwrap(),
        ));
        ids.push(input);
    }
    events.push(LogEvent::RunStarted(
        serde_json::from_value(json!({
            "runId": id, "inputIds": ids, "generation": 1, "engineRef": null
        }))
        .unwrap(),
    ));
    b.host.store().append(thread, events).unwrap();
    Caller {
        thread_id: thread.clone(),
        run_id: RunId::new(id),
        process_generation: 1,
        kind: ThreadKind::Bot,
    }
}

fn finish(b: &Bench, caller: &Caller) {
    let done = json!({ "runId": caller.run_id, "outcome": "completed" });
    b.host
        .store()
        .append(
            &caller.thread_id,
            vec![LogEvent::RunFinished(serde_json::from_value(done).unwrap())],
        )
        .unwrap();
}

fn reason(result: SurfaceResult) -> String {
    let value = serde_json::to_value(result).unwrap();
    value["error"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("allowed: {value}"))
        .to_owned()
}

#[tokio::test]
async fn proactive_quiet_saves_each_request_and_parks_the_loop() {
    let b = bench("codex").await;
    let on = ProactiveBotSettings::default();
    b.settings(|s| *s = on.clone());
    let saved = || b.host.settings_store().get().proactive_bot;
    let me = run(&b, &b.chat, "run_1", &[json!({})]);
    let call = |value| proactive_quiet(&b.host, &me, args(value));

    let before = now_ms();
    assert!(call(json!({ "action": "pause", "hours": 4 })).await.is_ok());
    let until = saved().paused_until_ms.unwrap();
    assert!((before + 4 * 3_600_000..=now_ms() + 4 * 3_600_000).contains(&until));
    assert!(saved().is_paused_at(now_ms()));

    for (id, kept) in [
        ("acme/web", "acme/web"),
        ("https://github.com/acme/api.git", "acme/api"),
    ] {
        assert!(
            call(json!({ "action": "mute", "source": "repo", "id": id }))
                .await
                .is_ok()
        );
        assert!(saved().muted_repos.iter().any(|r| r == kept), "{id}");
    }
    assert!(
        call(json!({ "action": "mute", "source": "slack", "id": "C123" }))
            .await
            .is_ok()
    );
    assert_eq!(saved().muted_channels, ["slack:C123"]);
    assert!(call(json!({ "action": "briefings_only" })).await.is_ok());
    assert_eq!(saved().proactivity_level, ProactiveLevel::BriefingsOnly);
    assert!(
        call(json!({ "action": "stop_morning_briefings" }))
            .await
            .is_ok()
    );
    assert!(!saved().morning_briefing_enabled && saved().enabled);

    let mut changes = b.host.settings_store().watch();
    changes.borrow_and_update();
    assert!(proactive_quiet(&b.host, &me, off()).await.is_ok());
    assert!(!saved().enabled);
    assert!(
        changes.has_changed().unwrap(),
        "Settings and the loop are told"
    );
    assert_eq!(saved().sources, on.sources);
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_quiet_answers_only_the_persons_own_words_in_the_main_chat() {
    let b = bench("codex").await;
    b.settings(|s| *s = ProactiveBotSettings::default());
    let slack = json!({ "from": {
        "kind": "slack", "connectionId": "c", "teamId": "T1", "channelId": "C1", "userId": "U1",
        "messageTs": "1.1", "replyAddress": {
            "connectionId": "c", "teamId": "T1", "channelId": "C1", "threadTs": "1.1"
        }
    } });
    let cases = [
        ("system", vec![json!({ "from": { "kind": "system" } })]),
        ("agent", vec![json!({ "createdBy": "agent" })]),
        ("peer", vec![json!({ "senderThreadId": "thr_other" })]),
        ("mcp", vec![json!({ "creationSource": "mcp" })]),
        (
            "child",
            vec![json!({ "from": { "kind": "child", "threadId": "thr_w" } })],
        ),
        (
            "mixed",
            vec![json!({}), json!({ "from": { "kind": "system" } })],
        ),
        ("slack", vec![slack]),
        ("empty", vec![]),
    ];
    for (name, inputs) in cases {
        let me = run(&b, &b.chat, name, &inputs);
        let why = reason(proactive_quiet(&b.host, &me, off()).await);
        assert_eq!(why, "not_a_persons_request", "{name}");
        finish(&b, &me);
    }
    let mine = run(&b, &b.chat, "mine", &[json!({})]);
    let stale = Caller {
        run_id: RunId::new("system"),
        ..mine.clone()
    };
    assert_eq!(
        reason(proactive_quiet(&b.host, &stale, off()).await),
        "not_a_persons_request"
    );
    mark_run(&b.host, &mine.run_id, ExecutionOrigin::InternalBoard);
    assert_eq!(
        reason(proactive_quiet(&b.host, &mine, off()).await),
        "not_a_persons_request"
    );

    // Another thread, or the main chat's id with another kind, is not the main bot's own chat.
    let engine = &b.host.store().card(&b.chat).unwrap().engine;
    let created = json!({
        "kind": "bot", "title": "Tab", "botId": "goat", "followUpMode": "steer", "engine": engine
    });
    let tab = b
        .raw
        .raw_store()
        .create_thread_at(
            None,
            serde_json::from_value(created).unwrap(),
            "2026-12-22T00:00:00Z",
        )
        .unwrap()
        .id;
    let in_tab = run(&b, &tab, "tab", &[json!({})]);
    let worker = Caller {
        kind: ThreadKind::Worker,
        ..mine.clone()
    };
    for caller in [in_tab, worker] {
        assert_eq!(
            reason(proactive_quiet(&b.host, &caller, off()).await),
            "not_main_bot"
        );
    }
    assert_eq!(
        b.host.settings_store().get().proactive_bot,
        ProactiveBotSettings::default()
    );
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_quiet_refuses_unclear_or_widening_arguments() {
    let b = bench("codex").await;
    b.settings(|s| *s = ProactiveBotSettings::default());
    let me = run(&b, &b.chat, "run_1", &[json!({})]);
    for bad in [
        json!({ "action": "pause" }),
        json!({ "action": "pause", "hours": 0 }),
        json!({ "action": "pause", "hours": 721 }),
        json!({ "action": "mute", "source": "repo" }),
        json!({ "action": "mute", "source": "repo", "id": "web" }),
        json!({ "action": "mute", "source": "slack", "id": "#general" }),
        json!({ "action": "mute", "source": "project", "id": "nope" }),
        json!({ "action": "turn_off", "hours": 4 }),
    ] {
        let why = reason(proactive_quiet(&b.host, &me, args(bad.clone())).await);
        assert_eq!(why, "invalid_request", "{bad}");
    }
    for louder in [
        json!({ "action": "turn_on" }),
        json!({ "action": "unmute", "source": "repo", "id": "a/b" }),
        json!({ "action": "turn_off", "enabled": true }),
        json!({ "action": "turn_off", "host": "other" }),
    ] {
        assert!(serde_json::from_value::<BotProactiveQuietArgs>(louder).is_err());
    }
    assert_eq!(
        b.host.settings_store().get().proactive_bot,
        ProactiveBotSettings::default()
    );
    b.host.shutdown().await;
}
