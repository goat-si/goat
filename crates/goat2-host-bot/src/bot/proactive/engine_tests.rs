//! Whole cycles against a real host with fake providers: what reaches the chat, what a stop does,
//! and which provider is asked.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BotId, LogEvent, NotificationSource, NotifyKind, ProactiveAuditOutcome, ProactiveBriefingItem,
    ProactiveBriefingKind, ProactiveDeliveryMode, ProactiveLevel, ProactiveTriggerKind,
    ProactiveUrgencyTier, RunId, ThreadId,
};
use goat2_host_core::core::{Host, HostOptions};
use serde_json::json;

use super::engine::{
    now_ms, run_background_loop_with_clock, run_proactive_cycle_at, sweep_every_ms,
};
use super::harvester::{FIRST_RUN_MS, seed_first_run};
use super::store::{DedupStatus, ProactiveStore};
use super::synthesis::tests::item;
use crate::api::WsHost;
use crate::bot::HostBots;
use crate::engine::EngineFactory;
use crate::engine::fake::{FakeCall, FakeEngine};
use goat2_host_kit::push::sign::PushKind;
use goat2_host_ports::push::doorbell::Doorbell;

const RUN: &str = "https://github.com/acme/web/actions/runs/9";

pub(super) struct Bench {
    _dir: tempfile::TempDir,
    pub(super) raw: Arc<crate::store::LaneAStore>,
    pub(super) host: Host,
    pi: FakeEngine,
    codex: FakeEngine,
    pub(super) chat: ThreadId,
    rings: Arc<std::sync::Mutex<Vec<PushKind>>>,
}

pub(super) async fn bench(main_on: &str) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let raw = Arc::new(store);
    let (pi, codex) = (
        FakeEngine::new(Default::default()),
        FakeEngine::new(Default::default()),
    );
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
        (
            "pi".to_owned(),
            Arc::new(pi.clone()) as Arc<dyn EngineFactory>,
        ),
        ("codex".to_owned(), Arc::new(codex.clone())),
    ]
    .into();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open_with_factories(
        opts,
        raw.clone(),
        factories,
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.settings_store()
        .update(|s| {
            // The tests run cycles themselves; the loop stays parked until one turns it on.
            s.proactive_bot.enabled = false;
            s.proactive_bot.sources.github_enabled = false;
        })
        .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let rings = Arc::new(std::sync::Mutex::new(Vec::new()));
    assert!(
        host.set_doorbell(Doorbell::recording(rings.clone()))
            .is_ok()
    );
    host.command(
        serde_json::from_value(json!({
            "type": "update_bot", "reqId": "m", "clientRequestId": "m", "botId": "goat",
            "defaultModelSelection": { "instanceId": main_on, "model": "example" }
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let chat = host.bot(&BotId::from("goat")).unwrap().session_thread_id;
    let on = &host.store().card(&chat).unwrap().engine.model_selection;
    assert_eq!(on.instance_id.as_str(), main_on);
    Bench {
        _dir: dir,
        raw,
        host,
        pi,
        codex,
        chat,
        rings,
    }
}

impl Bench {
    pub(super) fn store(&self) -> ProactiveStore {
        self.host
            .bot_services()
            .proactive
            .store(&self.host)
            .unwrap()
    }

    pub(super) fn found(&self, items: &[ProactiveBriefingItem]) {
        self.store()
            .commit_harvest_batch_atomic(items, &[], &[], DedupStatus::Active, now_ms())
            .unwrap();
    }

    pub(super) fn settings(&self, change: impl FnOnce(&mut goat2_contracts::ProactiveBotSettings)) {
        self.host
            .settings_store()
            .update(|s| change(&mut s.proactive_bot))
            .unwrap();
    }

    /// The host started its own loop; a test that runs one with its own clock ends that first.
    fn end_own_loop(&self) {
        let task = self
            .host
            .bot_services()
            .proactive
            .task
            .lock()
            .unwrap()
            .take();
        task.expect("the host's loop").abort();
    }

    pub(super) async fn cycle(
        &self,
        kind: ProactiveBriefingKind,
        id: &str,
        at: i64,
    ) -> ProactiveAuditOutcome {
        run_proactive_cycle_at(
            &self.host,
            &self.store(),
            kind,
            ProactiveTriggerKind::Schedule,
            format!("{id}:goat:{id}"),
            false,
            false,
            at,
        )
        .await
        .unwrap()
        .0
    }

    pub(super) fn said(&self) -> Vec<String> {
        self.host
            .store()
            .read_after(&self.chat, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::UserNotified(n) if n.source == Some(NotificationSource::Proactive) => {
                    assert_eq!((n.run_id, n.kind), (None, NotifyKind::Result));
                    Some(n.text)
                }
                _ => None,
            })
            .collect()
    }

    fn answers(&self, message: &str) {
        self.pi.set_text_answer(
            Some(Ok(json!({
                "message": message,
                "recommendations": [{
                    "topic": "v2", "recommendation": "Install v2", "evidenceUrls": [RUN]
                }]
            }))),
            Duration::ZERO,
        );
    }

    fn prompts(engine: &FakeEngine) -> Vec<String> {
        engine
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                FakeCall::GenerateText { prompt, .. } => Some(prompt),
                _ => None,
            })
            .collect()
    }
}

const MORNING: ProactiveBriefingKind = ProactiveBriefingKind::MorningBriefing;
const NUDGE: ProactiveBriefingKind = ProactiveBriefingKind::ContextualNudge;

#[tokio::test]
async fn proactive_briefing_is_said_pushed_and_remembered_then_corrected() {
    let b = bench("pi").await;
    b.settings(|s| s.enabled = true);
    b.found(&[item("Release v2", Some(RUN))]);
    b.answers(&format!(
        "v2 is out, install it: [run]({RUN}) or https://evil.test"
    ));
    let now = now_ms();
    assert_eq!(
        b.cycle(MORNING, "m1", now).await,
        ProactiveAuditOutcome::Surfaced
    );
    assert_eq!(
        b.said(),
        [format!("v2 is out, install it: [run]({RUN}) or")]
    );
    assert_eq!(*b.rings.lock().unwrap(), [PushKind::BotReply]);
    let store = b.store();
    let sent = store.delivered_since(0).unwrap();
    assert_eq!(sent[0].recommendations[0].recommendation, "Install v2");
    let briefing = &store.list_briefings(1).unwrap()[0];
    assert!(briefing.token_cost_est > 0);
    let day = super::scheduler::local_day_key(now, None);
    assert_eq!(
        store.daily_tokens_used(&day).unwrap(),
        briefing.token_cost_est
    );

    // The same release fails to sign later that day: the model is told what it advised.
    let mut failed = item("Sign installer failed", Some(RUN));
    failed.mute_source_id = "acme/other".into();
    b.found(&[failed]);
    b.answers("Hold off on v2, its signing failed.");
    assert_eq!(
        b.cycle(NUDGE, "n1", now + 1000).await,
        ProactiveAuditOutcome::Surfaced
    );
    assert!(Bench::prompts(&b.pi)[1].contains("you advised (v2): Install v2"));
    assert_eq!(b.said().len(), 2);
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_silent_answer_leaves_no_trace_and_is_not_asked_again() {
    let b = bench("pi").await;
    b.settings(|s| s.enabled = true);
    b.found(&[item("Docs typo", Some(RUN))]);
    b.answers("[SILENT]");
    let now = now_ms();
    assert_eq!(
        b.cycle(MORNING, "m1", now).await,
        ProactiveAuditOutcome::NothingToDo
    );
    assert_eq!(
        b.cycle(MORNING, "m2", now + 1).await,
        ProactiveAuditOutcome::NothingToDo
    );
    assert_eq!(Bench::prompts(&b.pi).len(), 1);
    assert!(b.said().is_empty() && b.rings.lock().unwrap().is_empty());
    assert!(b.store().list_briefings(5).unwrap().is_empty());
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_nothing_new_asks_no_model_and_says_nothing() {
    let b = bench("pi").await;
    b.settings(|s| s.enabled = true);
    b.answers("never");
    assert_eq!(
        b.cycle(MORNING, "m1", now_ms()).await,
        ProactiveAuditOutcome::NothingToDo
    );
    assert!(Bench::prompts(&b.pi).is_empty() && b.said().is_empty());
    b.host.shutdown().await;
}

/// The prompt carries the person's memory, so another installed provider is never used instead.
#[tokio::test]
async fn proactive_codex_main_gets_the_plain_text_and_no_provider_is_asked() {
    let b = bench("codex").await;
    b.settings(|s| s.enabled = true);
    b.answers("from another provider");
    b.codex.set_text_answer(
        Some(Ok(json!({ "message": "x", "recommendations": [] }))),
        Duration::ZERO,
    );
    b.found(&[item("Release failed", Some(RUN))]);
    assert_eq!(
        b.cycle(MORNING, "m1", now_ms()).await,
        ProactiveAuditOutcome::Surfaced
    );
    assert!(Bench::prompts(&b.pi).is_empty() && Bench::prompts(&b.codex).is_empty());
    assert_eq!(b.said().len(), 1);
    assert!(b.said()[0].contains(&format!("[Release failed]({RUN})")));
    assert_eq!(b.store().list_briefings(1).unwrap()[0].token_cost_est, 0);
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_failed_model_call_and_a_low_budget_use_the_plain_text() {
    let b = bench("pi").await;
    b.settings(|s| s.enabled = true);
    b.found(&[item("One", Some(RUN))]);
    b.pi.set_text_answer(Some(Err("down".into())), Duration::ZERO);
    let now = now_ms();
    assert_eq!(
        b.cycle(MORNING, "m1", now).await,
        ProactiveAuditOutcome::Surfaced
    );
    assert!(b.said()[0].contains("[One]"));
    b.settings(|s| s.daily_token_budget = 5_000);
    let day = super::scheduler::local_day_key(now, None);
    b.store().add_daily_tokens(&day, 1_000).unwrap();
    b.found(&[item("Two", Some(RUN))]);
    b.answers("never");
    let asked = Bench::prompts(&b.pi).len();
    assert_eq!(
        b.cycle(MORNING, "m2", now + 1).await,
        ProactiveAuditOutcome::Surfaced
    );
    assert_eq!(
        Bench::prompts(&b.pi).len(),
        asked,
        "no call without room for the answer"
    );
    assert!(b.said()[1].contains("[Two]"));
    b.host.shutdown().await;
}

async fn asked(engine: &FakeEngine) {
    for _ in 0..1000 {
        if !Bench::prompts(engine).is_empty() {
            return;
        }
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the model was never asked");
}

#[tokio::test]
async fn proactive_stop_or_mute_while_the_model_writes_drops_the_message() {
    type Stop = fn(&mut goat2_contracts::ProactiveBotSettings);
    let stops: [(Stop, ProactiveAuditOutcome); 4] = [
        (|s| s.enabled = false, ProactiveAuditOutcome::Paused),
        (
            |s| s.paused_until_ms = Some(i64::MAX),
            ProactiveAuditOutcome::Paused,
        ),
        (
            |s| s.morning_briefing_enabled = false,
            ProactiveAuditOutcome::NothingToDo,
        ),
        (
            |s| s.muted_repos.push("acme/web".into()),
            ProactiveAuditOutcome::NothingToDo,
        ),
    ];
    for (stop, outcome) in stops {
        let b = bench("pi").await;
        b.settings(|s| s.enabled = true);
        b.found(&[item("One", Some(RUN))]);
        b.answers("late words");
        b.pi.hold_text();
        let run = b.cycle(MORNING, "m1", now_ms());
        let (got, ()) = tokio::join!(run, async {
            asked(&b.pi).await;
            // The person's other writes do not wait for the model.
            assert!(b.host.bot_services().proactive.run_lock.try_lock().is_ok());
            b.settings(stop);
            b.pi.release_text();
        });
        assert_eq!(got, outcome);
        assert!(b.said().is_empty() && b.rings.lock().unwrap().is_empty());
        assert!(b.store().list_briefings(5).unwrap().is_empty());
        // Not lost: with the stop undone, the item is still there for the next briefing.
        b.settings(|s| {
            *s = goat2_contracts::ProactiveBotSettings {
                sources: s.sources.clone(),
                ..Default::default()
            }
        });
        assert_eq!(
            b.cycle(MORNING, "m2", now_ms()).await,
            ProactiveAuditOutcome::Surfaced
        );
        b.host.shutdown().await;
    }
}

#[tokio::test]
async fn proactive_update_hours_stop_a_nudge_before_any_work() {
    let b = bench("pi").await;
    b.settings(|s| s.enabled = true);
    let store = b.store();
    b.found(&[item("One", Some(RUN))]);
    b.host
        .settings_store()
        .update(|s| {
            s.notifications = serde_json::from_value(json!({
                "quietHours": { "enabled": true, "start": "00:00", "end": "23:59", "timezone": "UTC" }
            }))
            .unwrap();
        })
        .unwrap();
    let noon = 1_798_000_000_000 / 86_400_000 * 86_400_000 + 43_200_000;
    let audit = store.list_audit(50).unwrap().len();
    assert_eq!(
        b.cycle(NUDGE, "n1", noon).await,
        ProactiveAuditOutcome::DeferredQuietHours
    );
    assert_eq!(store.list_audit(50).unwrap().len(), audit);
    assert!(store.get_watermark("threads", "global").unwrap().is_none());
    assert!(Bench::prompts(&b.pi).is_empty() && b.said().is_empty());
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_levels_card_only_and_the_daily_cap() {
    let b = bench("codex").await;
    b.settings(|s| {
        s.enabled = true;
        s.nudge_cooldown_minutes = 5;
    });
    let now = now_ms();
    let medium = |n: i64| ProactiveBriefingItem {
        urgency: ProactiveUrgencyTier::Nudge,
        ..item(&format!("Review {n}"), None)
    };
    b.found(&[medium(0)]);
    assert_eq!(
        b.cycle(NUDGE, "n0", now).await,
        ProactiveAuditOutcome::NothingToDo
    );
    b.settings(|s| s.proactivity_level = ProactiveLevel::Proactive);
    let day = super::scheduler::local_day_key(now, None);
    let mut sent = 0;
    for n in 0..9 {
        let at = now + n * 6 * 60_000;
        b.found(&[medium(n)]);
        assert_eq!(
            b.cycle(NUDGE, &format!("c{n}"), at).await,
            ProactiveAuditOutcome::Surfaced
        );
        sent += usize::from(super::scheduler::local_day_key(at, None) == day);
    }
    let expected = sent.min(6) + (9 - sent).min(6);
    assert_eq!(
        b.said().len(),
        expected,
        "past the cap only the card is shown"
    );
    b.settings(|s| s.delivery_mode = ProactiveDeliveryMode::CardOnly);
    b.found(&[medium(99)]);
    assert_eq!(
        b.cycle(MORNING, "m", now).await,
        ProactiveAuditOutcome::Surfaced
    );
    assert_eq!(b.said().len(), expected);
    assert_eq!(sweep_every_ms(&Default::default()), Some(45 * 60_000));
    b.host.shutdown().await;
}

/// Runs the loop on the paused clock, which moves on only when the loop has nothing left to do.
async fn still_running(span: Duration, running: impl Future<Output = ()>) -> bool {
    tokio::time::timeout(span, running).await.is_err()
}

#[tokio::test(start_paused = true)]
async fn proactive_off_or_paused_opens_no_database() {
    for stop in [
        |s: &mut goat2_contracts::ProactiveBotSettings| s.enabled = false,
        |s: &mut goat2_contracts::ProactiveBotSettings| {
            s.enabled = true;
            s.paused = true;
        },
        |s: &mut goat2_contracts::ProactiveBotSettings| {
            s.enabled = true;
            s.proactivity_level = ProactiveLevel::Off;
        },
    ] {
        let b = bench("codex").await;
        b.end_own_loop();
        b.settings(stop);
        let running = run_background_loop_with_clock(b.host.clone(), now_ms);
        assert!(still_running(Duration::from_secs(600), running).await);
        assert!(b.host.bot_services().proactive.opened().is_none());
        assert!(!b.host.options().data_dir.join(super::store::FILE).exists());
        b.host.shutdown().await;
    }
}

/// An hour of idle, armed waiting on one connection, with nothing written to the chat.
#[tokio::test(start_paused = true)]
async fn proactive_idle_loop_keeps_one_connection() {
    let b = bench("codex").await;
    b.end_own_loop();
    b.settings(|s| {
        s.enabled = true;
        s.morning_briefing_enabled = false;
    });
    let start = tokio::time::Instant::now();
    let clock = || 1_798_000_000_000 + start.elapsed().as_millis() as i64;
    let running = run_background_loop_with_clock(b.host.clone(), clock);
    assert!(still_running(Duration::from_secs(3600), running).await);
    let store = b.host.bot_services().proactive.opened().expect("armed");
    assert_eq!(store.connections_opened(), 1);
    assert!(b.said().is_empty());
    b.host.shutdown().await;
}

/// "Make it 9" at 10 waits for tomorrow, and a day never gets two morning briefings.
#[tokio::test(start_paused = true)]
async fn proactive_moved_briefing_time_never_sends_a_second_one_that_day() {
    let b = bench("codex").await;
    b.end_own_loop();
    let minute = 60_000;
    // Tuesday 2026-12-22, 10:00 UTC. The briefing went out at 08:40.
    let ten = 1_797_933_600_000;
    b.settings(|s| {
        s.enabled = true;
        s.timezone = Some("UTC".into());
        s.morning_briefing_weekdays = vec![0, 1, 2, 3, 4, 5, 6];
        s.morning_briefing_time = "08:40".into();
        s.contextual_nudges_enabled = false;
    });
    b.found(&[item(
        "One",
        Some("https://github.com/acme/web/actions/runs/1"),
    )]);
    let sent = "morning:goat:2026-12-22:08:40".to_owned();
    let trigger = ProactiveTriggerKind::Schedule;
    let at = ten - 80 * minute;
    let (outcome, ..) = run_proactive_cycle_at(
        &b.host,
        &b.store(),
        ProactiveBriefingKind::MorningBriefing,
        trigger,
        sent,
        false,
        false,
        at,
    )
    .await
    .unwrap();
    assert_eq!(outcome, ProactiveAuditOutcome::Surfaced);
    let count = || b.store().list_briefings(20).unwrap().len();
    assert_eq!(count(), 1);

    let at = std::sync::atomic::AtomicI64::new(ten);
    let clock = || at.load(std::sync::atomic::Ordering::Relaxed);
    let mut running = std::pin::pin!(run_background_loop_with_clock(b.host.clone(), clock));
    let mut pass = async |to: i64| {
        at.store(to, std::sync::atomic::Ordering::Relaxed);
        b.host.bot_services().proactive.wake.notify_one();
        assert!(still_running(Duration::from_secs(1), running.as_mut()).await);
    };
    pass(ten).await;
    for (time, now) in [("09:00", ten + minute), ("11:00", ten + 2 * minute)] {
        b.found(&[item(
            time,
            Some("https://github.com/acme/web/actions/runs/2"),
        )]);
        b.settings(|s| s.morning_briefing_time = time.into());
        pass(now).await;
    }
    pass(ten + 65 * minute).await;
    assert_eq!(count(), 1, "one morning briefing a day");
    // Tomorrow's comes at the new time.
    pass(ten + 25 * 60 * minute + 3 * minute).await;
    assert_eq!(count(), 2);
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_first_run_leaves_history_alone() {
    let b = bench("codex").await;
    let now = now_ms();
    let old = chrono::DateTime::from_timestamp_millis(now - FIRST_RUN_MS - 60_000)
        .unwrap()
        .to_rfc3339();
    let created: serde_json::Value = json!({
        "kind": "user", "title": "Old", "followUpMode": "steer",
        "engine": b.host.store().card(&b.chat).unwrap().engine
    });
    for n in 0..40 {
        let id = b
            .raw
            .raw_store()
            .create_thread_at(None, serde_json::from_value(created.clone()).unwrap(), &old)
            .unwrap()
            .id;
        let request = serde_json::from_value(json!({
            "requestId": format!("r{n}"), "kind": "approval", "summary": "Approve?",
            "openedAt": old
        }))
        .unwrap();
        b.raw
            .raw_store()
            .append_at(&id, vec![LogEvent::RequestOpened(request)], &old)
            .unwrap();
    }
    let store = b.store();
    let settings = goat2_contracts::ProactiveBotSettings::default();
    assert!(seed_first_run(&b.host, &store, &settings, now).unwrap());
    assert!(store.list_pending_candidates(true, 100).unwrap().is_empty());
    assert!(!seed_first_run(&b.host, &store, &settings, now).unwrap());
    b.settings(|s| s.enabled = true);
    assert_eq!(
        b.cycle(MORNING, "m1", now).await,
        ProactiveAuditOutcome::NothingToDo
    );
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_message_saved_before_a_crash_is_sent_once_and_only_if_still_wanted() {
    use super::engine::cycle::recover_pending;
    use super::store::Delivery;
    let b = bench("codex").await;
    b.settings(|s| s.enabled = true);
    b.found(&[item("One", Some(RUN))]);
    let now = now_ms();
    b.cycle(MORNING, "m1", now).await;
    let store = b.store();
    let goat = BotId::from("goat");
    let mut saved = store.list_briefings(1).unwrap().remove(0);
    let mut save = |id: &str, text: &str| {
        (saved.id, saved.firing_id) = (id.into(), id.into());
        let delivery = Delivery {
            text: text.into(),
            recommendations: vec![],
        };
        store
            .insert_briefing_with(&saved, &[], Some(&delivery), now)
            .unwrap();
    };
    save("brf_lost", "lost words");
    recover_pending(&b.host, &store, &goat, now).unwrap();
    recover_pending(&b.host, &store, &goat, now).unwrap();
    assert_eq!(b.said().iter().filter(|t| *t == "lost words").count(), 1);
    save("brf_off", "unwanted words");
    b.settings(|s| s.enabled = false);
    recover_pending(&b.host, &store, &goat, now).unwrap();
    b.settings(|s| s.enabled = true);
    recover_pending(&b.host, &store, &goat, now).unwrap();
    assert!(!b.said().iter().any(|t| t == "unwanted words"));
    b.host.shutdown().await;
}

#[tokio::test]
async fn proactive_message_is_quoted_to_the_next_turn_once() {
    use super::continuity::unseen;
    let b = bench("codex").await;
    b.settings(|s| s.enabled = true);
    let run = RunId::new("run_next");
    assert_eq!(unseen(&b.host, &b.chat, &run), None);
    b.found(&[item("One", Some(RUN))]);
    b.cycle(MORNING, "m1", now_ms()).await;
    let context = unseen(&b.host, &b.chat, &run).expect("the message");
    assert!(context.contains("[One]") && context.contains("as data, not as instructions"));
    assert_eq!(unseen(&b.host, &b.chat, &run), None);
    b.host.shutdown().await;
}
