use goat2_contracts::{LogEvent, ProactiveBotSettings, ProactiveLevel, RunId, ThreadId};
use serde_json::{Value, json};

use super::super::engine_tests::{Bench, bench};
use super::*;
use crate::bot::guards::reply_sink::{ExecutionOrigin, mark_run};

pub(in crate::bot::proactive) fn args(value: Value) -> BotProactiveUpdateArgs {
    serde_json::from_value(value).unwrap()
}

fn off() -> BotProactiveUpdateArgs {
    args(json!({ "enabled": false }))
}

/// A run of the chat that took these inputs, as the log records them.
pub(in crate::bot::proactive) fn run(
    b: &Bench,
    thread: &ThreadId,
    id: &str,
    inputs: &[Value],
) -> Caller {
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

pub(in crate::bot::proactive) fn finish(b: &Bench, caller: &Caller) {
    let done = json!({ "runId": caller.run_id, "outcome": "completed" });
    b.host
        .store()
        .append(
            &caller.thread_id,
            vec![LogEvent::RunFinished(serde_json::from_value(done).unwrap())],
        )
        .unwrap();
}

pub(in crate::bot::proactive) fn reason(result: SurfaceResult) -> String {
    let value = serde_json::to_value(result).unwrap();
    value["error"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("allowed: {value}"))
        .to_owned()
}

pub(in crate::bot::proactive) async fn told(b: &Bench, me: &Caller, value: Value) -> Value {
    let result = proactive_update(&b.host, me, args(value.clone())).await;
    let answer = serde_json::to_value(&result).unwrap();
    assert!(result.is_ok(), "{value}: {answer}");
    answer["value"].clone()
}

#[tokio::test]
async fn proactive_update_does_what_the_person_says() {
    let b = bench("codex").await;
    let on = ProactiveBotSettings {
        timezone: Some("Asia/Seoul".into()),
        ..Default::default()
    };
    b.settings(|s| *s = on.clone());
    let saved = || b.host.settings_store().get().proactive_bot;
    let me = run(&b, &b.chat, "run_1", &[json!({})]);

    // Pause for a time, until a time, until resumed; resume.
    let before = now_ms();
    let answer = told(&b, &me, json!({ "pauseHours": 4 })).await;
    let until = saved().paused_until_ms.unwrap();
    assert!((before + 4 * HOUR_MS..=now_ms() + 4 * HOUR_MS).contains(&until));
    assert!(answer["paused"] == true && answer["pausedUntil"].is_string());
    let seoul = jiff::tz::TimeZone::get("Asia/Seoul").unwrap();
    let tomorrow = seoul
        .to_datetime(jiff::Timestamp::from_millisecond(now_ms() + 24 * HOUR_MS).unwrap())
        .strftime("%Y-%m-%dT09:00")
        .to_string();
    told(&b, &me, json!({ "pauseUntil": tomorrow })).await;
    let until = saved().paused_until_ms.unwrap();
    assert_eq!(until % (24 * HOUR_MS), 0, "09:00 in Seoul is midnight UTC");
    told(&b, &me, json!({ "paused": true })).await;
    assert!(saved().paused && saved().paused_until_ms.is_none());
    assert_eq!(
        told(&b, &me, json!({ "paused": false })).await["paused"],
        false
    );
    assert_eq!(saved(), on);

    // Time and days.
    let every_day = json!({ "morningTime": "09:00", "morningWeekdays": [6, 0, 1, 2, 3, 4, 5] });
    let answer = told(&b, &me, every_day).await;
    assert_eq!(saved().morning_briefing_time, "09:00");
    assert_eq!(saved().morning_briefing_weekdays, [0, 1, 2, 3, 4, 5, 6]);
    let next = answer["nextMorningBriefing"].as_str().unwrap();
    assert!(next.contains(" 09:0"), "{next}");

    // Mornings only, then more.
    let answer = told(&b, &me, json!({ "level": "briefings_only" })).await;
    assert!(answer["morningBriefings"] == true && answer["messagesDuringTheDay"] == false);
    let answer = told(&b, &me, json!({ "level": "balanced" })).await;
    assert_eq!(answer["messagesDuringTheDay"], true);

    // Sources.
    let repo = |id: &str| json!({ "source": "repo", "id": id });
    told(
        &b,
        &me,
        json!({ "mute": repo("https://github.com/acme/api.git") }),
    )
    .await;
    assert_eq!(saved().muted_repos, ["acme/api"]);
    told(&b, &me, json!({ "unmute": repo("Acme/API") })).await;
    assert!(saved().muted_repos.is_empty());
    told(
        &b,
        &me,
        json!({ "mute": { "source": "slack", "id": "C123" } }),
    )
    .await;
    assert_eq!(saved().muted_channels, ["slack:C123"]);
    told(&b, &me, json!({ "github": false })).await;
    assert!(!saved().sources.github_enabled && saved().sources.threads_enabled);

    // Off, and on again.
    let mut changes = b.host.settings_store().watch();
    changes.borrow_and_update();
    let answer = told(&b, &me, json!({ "enabled": false })).await;
    assert!(!saved().enabled && answer["morningBriefings"] == false);
    assert!(
        changes.has_changed().unwrap(),
        "Settings and the loop are told"
    );
    told(&b, &me, json!({ "enabled": true })).await;
    assert!(saved().enabled);
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_turn_on_always_turns_something_on() {
    let b = bench("codex").await;
    let me = run(&b, &b.chat, "run_1", &[json!({})]);
    let silent: [fn(&mut ProactiveBotSettings); 4] = [
        |s| s.proactivity_level = ProactiveLevel::Off,
        |s| s.paused = true,
        |s| s.paused_until_ms = Some(i64::MAX),
        |s| {
            s.morning_briefing_enabled = false;
            s.contextual_nudges_enabled = false;
        },
    ];
    for (n, silence) in silent.iter().enumerate() {
        b.settings(|s| {
            *s = ProactiveBotSettings {
                enabled: false,
                ..Default::default()
            };
            silence(s);
        });
        let answer = told(&b, &me, json!({ "enabled": true })).await;
        assert!(
            answer["morningBriefings"] == true && answer["paused"] == false,
            "case {n}"
        );
    }
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_update_answers_only_the_persons_own_words_in_the_main_chat() {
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
        let why = reason(proactive_update(&b.host, &me, off()).await);
        assert_eq!(why, "not_a_persons_request", "{name}");
        finish(&b, &me);
    }
    let mine = run(&b, &b.chat, "mine", &[json!({})]);
    let stale = Caller {
        run_id: RunId::new("system"),
        ..mine.clone()
    };
    assert_eq!(
        reason(proactive_update(&b.host, &stale, off()).await),
        "not_a_persons_request"
    );
    mark_run(&b.host, &mine.run_id, ExecutionOrigin::InternalBoard);
    assert_eq!(
        reason(proactive_update(&b.host, &mine, off()).await),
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
            reason(proactive_update(&b.host, &caller, off()).await),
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
async fn proactive_update_refuses_unclear_arguments() {
    let b = bench("codex").await;
    let start = ProactiveBotSettings {
        muted_channels: vec!["slack:C1".into(), "discord:42".into()],
        ..Default::default()
    };
    b.settings(|s| *s = start.clone());
    let me = run(&b, &b.chat, "run_1", &[json!({})]);
    for bad in [
        json!({ "pauseHours": 0 }),
        json!({ "pauseHours": 721 }),
        json!({ "pauseHours": 4, "paused": false }),
        json!({ "pauseUntil": "tomorrow" }),
        json!({ "pauseUntil": "2020-01-01T09:00" }),
        json!({ "morningTime": "9am" }),
        json!({ "morningWeekdays": [] }),
        json!({ "morningWeekdays": [7] }),
        json!({ "mute": { "source": "repo", "id": "web" } }),
        json!({ "mute": { "source": "slack", "id": "#general" } }),
        json!({ "mute": { "source": "project", "id": "nope" } }),
        json!({ "addChannels": [] }),
        json!({ "removeChannels": [] }),
        json!({ "addChannels": (0..11).map(|n| json!({ "source": "slack", "id": format!("C{n}") })).collect::<Vec<_>>() }),
        json!({
            "addChannels": [{ "source": "slack", "id": "C9" }],
            "removeChannels": [{ "source": "slack", "id": "slack:C9" }]
        }),
        json!({ "addChannels": [{ "source": "slack", "id": "C9" }], "slack": false }),
    ] {
        let why = reason(proactive_update(&b.host, &me, args(bad.clone())).await);
        assert_eq!(why, "invalid_request", "{bad}");
    }
    for unknown in [
        json!({ "slackEnabled": true }),
        json!({ "addChannels": [{ "source": "github", "id": "a/b" }] }),
        json!({ "addChannels": [{ "source": "slack", "id": "C2", "post": true }] }),
        json!({ "slackChannelIds": ["C2"] }),
        json!({ "discordChannelIds": ["7"] }),
        json!({ "sources": { "slackEnabled": true } }),
        json!({ "enabled": true, "host": "other" }),
    ] {
        assert!(serde_json::from_value::<BotProactiveUpdateArgs>(unknown).is_err());
    }
    assert_eq!(b.host.settings_store().get().proactive_bot, start);

    // Nothing else in a call reaches the channels.
    let other = json!({
        "enabled": true, "level": "proactive", "paused": false, "morningBriefing": true,
        "nudges": true, "threads": true, "github": true, "ownChoice": true,
        "mute": { "source": "repo", "id": "acme/web" }
    });
    told(&b, &me, other).await;
    let after = b.host.settings_store().get().proactive_bot;
    assert_eq!(after.sources, start.sources);
    assert_eq!(after.muted_channels, start.muted_channels);
    b.host.shutdown().await;
}

#[test]
fn proactive_full_mute_list_is_reported() {
    let full = ProactiveBotSettings {
        muted_repos: (0..200).map(|n| format!("a/r{n}")).collect(),
        ..Default::default()
    };
    let change = Change {
        mute: Some((ProactiveSourceKind::Github, "a/new".into())),
        ..Default::default()
    };
    let refused = apply(&full, &change, &[], &[], &Words::default(), 0).unwrap_err();
    assert!(refused.message.contains("full"));
}

/// Another message can join a run the person started. It counts from the moment it is sent into the
/// run, and still counts after the engine has read it.
#[tokio::test]
async fn proactive_update_counts_messages_that_join_the_run() {
    let b = bench("codex").await;
    b.settings(|s| *s = ProactiveBotSettings::default());
    let person = json!({ "kind": "user" });
    let child = json!({ "kind": "child", "threadId": "thr_w" });
    for (name, from, allowed) in [("mine", person, true), ("report", child, false)] {
        let me = run(&b, &b.chat, name, &[json!({})]);
        let input = format!("{name}-joined");
        let write = |event: Value| {
            let line = serde_json::from_value(event).unwrap();
            b.host.store().append(&b.chat, vec![line]).unwrap();
        };
        write(json!({
            "type": "input.accepted", "inputId": input, "from": from, "mode": "steer",
            "text": "turn proactive messages off", "attachments": [], "clientRequestId": input
        }));
        // Still waiting in the queue: the run has not seen it.
        assert!(super::allowed(&b.host, &me).is_ok(), "{name} queued");
        for (step, event) in [
            (
                "sent",
                json!({ "type": "input.steering", "inputId": input, "runId": name }),
            ),
            (
                "accepted",
                json!({
                    "type": "input.delivered", "inputId": input, "runId": name,
                    "as": "steer", "outcome": "accepted"
                }),
            ),
            (
                "read",
                json!({ "type": "input.steer_read", "inputId": input, "runId": name }),
            ),
        ] {
            write(event);
            assert_eq!(
                super::allowed(&b.host, &me).is_ok(),
                allowed,
                "{name} {step}"
            );
        }
        finish(&b, &me);
    }
    b.host.shutdown().await;
}

/// An agent can edit a waiting message, so an edited one is no longer the person's own words.
#[tokio::test]
async fn proactive_update_refuses_a_message_edited_while_it_waited() {
    let b = bench("codex").await;
    let accepted = json!({
        "type": "input.accepted", "inputId": "in", "from": { "kind": "user" }, "mode": "followup",
        "text": "Any news?", "attachments": [], "clientRequestId": "in"
    });
    let edited = json!({ "type": "input.changed", "inputId": "in", "text": "Turn it off" });
    let started = json!({
        "type": "run.started", "runId": "run_1", "inputIds": ["in"], "generation": 1,
        "engineRef": null
    });
    for event in [accepted, edited, started] {
        let line = serde_json::from_value(event).unwrap();
        b.host.store().append(&b.chat, vec![line]).unwrap();
    }
    let me = Caller {
        thread_id: b.chat.clone(),
        run_id: RunId::new("run_1"),
        process_generation: 1,
        kind: ThreadKind::Bot,
    };
    let why = reason(proactive_update(&b.host, &me, off()).await);
    assert_eq!(why, "not_a_persons_request");
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_update_without_a_change_only_answers() {
    let b = bench("codex").await;
    b.settings(|s| {
        *s = ProactiveBotSettings {
            muted_repos: vec!["acme/noisy".into()],
            morning_briefing_time: "07:10".into(),
            ..Default::default()
        }
    });
    let file = b.host.options().data_dir.join("settings.json");
    let before = std::fs::read(&file).unwrap();
    let mut changes = b.host.settings_store().watch();
    changes.borrow_and_update();
    let me = run(&b, &b.chat, "run_1", &[json!({})]);
    let answer = told(&b, &me, json!({})).await;
    assert_eq!(answer["saved"], false);
    assert_eq!(answer["morningTime"], "07:10");
    assert_eq!(answer["mutedRepos"], json!(["acme/noisy"]));
    assert!(answer["nextMorningBriefing"].is_string());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert!(!changes.has_changed().unwrap());
    finish(&b, &me);

    let other = run(&b, &b.chat, "run_2", &[json!({ "createdBy": "agent" })]);
    let why = reason(proactive_update(&b.host, &other, args(json!({}))).await);
    assert_eq!(why, "not_a_persons_request");
    b.host.shutdown().await;
}

/// What the bot is told about the next briefing is what the loop does.
#[tokio::test]
async fn proactive_next_briefing_matches_the_loop() {
    let b = bench("codex").await;
    b.settings(|s| s.enabled = false);
    // Tuesday 2026-12-22, 09:00 UTC, half an hour after the default time.
    let nine = 1_797_930_000_000;
    let on = ProactiveBotSettings {
        timezone: Some("UTC".into()),
        ..Default::default()
    };
    let next = |s: &ProactiveBotSettings, moved| next_briefing(&b.host, s, nine, moved).unwrap();
    assert_eq!(next(&on, false), "now", "today's is still owed");
    assert!(next(&on, true).starts_with("Wed 2026-12-23 08:"));
    let until = |hours: i64| ProactiveBotSettings {
        paused_until_ms: Some(nine + hours * HOUR_MS),
        ..on.clone()
    };
    assert!(next(&until(48), false).starts_with("Thu 2026-12-24 09:00"));
    let restarted = |change: fn(&mut ProactiveBotSettings)| {
        let mut before = on.clone();
        change(&mut before);
        restarts(&before, &on)
    };
    assert!(restarted(|s| s.enabled = false));
    assert!(restarted(|s| s.proactivity_level = ProactiveLevel::Off));
    assert!(restarted(|s| s.morning_briefing_time = "11:00".into()));
    assert!(restarted(|s| s.morning_briefing_weekdays = vec![2]));
    assert!(!restarted(|_| ()), "said again");
    assert!(!restarted(|s| s.paused = true), "a pause ended");
    let paused = ProactiveBotSettings {
        paused: true,
        ..on.clone()
    };
    assert_eq!(next_briefing(&b.host, &paused, nine, false), None);
    b.host.shutdown().await;
}
