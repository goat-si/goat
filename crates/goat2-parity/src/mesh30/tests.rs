//! Unit tests: the world, churn batching, cursor resume against epoch reset, metrics, CPU, gates.

use std::time::{Duration, Instant};

use goat2_contracts::{CardCursor, Epoch, HostFrame, ResetReason, ThreadStatus};
use serde_json::json;

use super::batch::{Batcher, ChurnSchedule};
use super::cpu::{
    Proc, Role, Window, descendants, is_browser, parse_cpu_time, parse_ps_line, role,
};
use super::gate;
use super::metrics::{EventKind, Metrics, WorldReport, rfc3339_ms};
use super::server::{answer_frames, refusal};
use super::world::{AnswerKind, World, WorldConfig};

const NOW: &str = "2026-11-29T12:00:00.000Z";

fn world() -> World {
    World::new(WorldConfig::default(), NOW)
}

#[test]
fn the_world_is_30_machines_and_10000_cards_one_project_each() {
    let w = world();
    assert_eq!(w.cards().len(), 10_000);
    let mut per_project = std::collections::BTreeMap::new();
    for card in w.cards() {
        *per_project
            .entry(card.project_id.clone().unwrap().to_string())
            .or_insert(0) += 1;
        card.check_limits().unwrap();
        assert_eq!(&card.epoch, w.epoch());
    }
    assert_eq!(per_project.len(), 30);
    assert!(per_project.values().all(|n| *n == 333 || *n == 334));
    assert_eq!(per_project.values().sum::<usize>(), 10_000);
    let seqs: Vec<u64> = w.cards().iter().map(|c| c.card_seq).collect();
    assert_eq!(seqs, (1..=10_000).collect::<Vec<_>>());
    assert_eq!(w.card_seq(), 10_000);
    assert_eq!(w.needs_you_cards(), 30);
}

#[test]
fn churn_changes_5_percent_per_period_spread_over_machines_never_needs_you() {
    let mut w = world();
    let per_period: usize = (0..30).map(|m| w.churn_per_tick(m)).sum();
    assert_eq!(per_period, 500, "5% of 10,000 cards per period");
    let before = w.card_seq();
    let mut all = Vec::new();
    for m in 0..30 {
        let changed = w.churn_machine(m, "2026-11-29T12:00:01.000Z");
        let mut distinct = changed.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), changed.len(), "distinct cards per tick");
        for &i in &changed {
            assert_eq!(w.machine_of(i), m, "a machine changes only its own cards");
            let c = w.card(i);
            assert!(c.needs_you.is_none());
            assert_ne!(c.status, ThreadStatus::NeedsYou);
            assert_eq!(c.updated_at, "2026-11-29T12:00:01.000Z");
            assert!(c.title.ends_with(" r1"), "{}", c.title);
            c.check_limits().unwrap();
        }
        all.extend(changed);
    }
    assert_eq!(all.len(), 500);
    assert_eq!(w.card_seq(), before + 500);
    let mut seqs: Vec<u64> = all.iter().map(|&i| w.card(i).card_seq).collect();
    seqs.sort_unstable();
    assert_eq!(seqs, (before + 1..=before + 500).collect::<Vec<_>>());
    assert_eq!(w.needs_you_cards(), 30, "needs-you cards stay as they were");
}

#[test]
fn subscribe_without_cursor_is_full_with_no_reset() {
    let w = world();
    let a = w.subscribe(None);
    assert_eq!(a.kind, AnswerKind::Full);
    assert_eq!(a.cards.len(), 10_000);
    assert_eq!(
        a.cursor,
        CardCursor {
            remotes: Vec::new(),
            epoch: w.epoch().clone(),
            card_seq: 10_000
        }
    );
    let frames = answer_frames("cards-1", &a);
    assert!(
        !frames
            .iter()
            .any(|f| matches!(f, HostFrame::CardsReset { .. }))
    );
    assert!(matches!(
        frames.last(),
        Some(HostFrame::CardsCaughtUp { .. })
    ));
}

#[test]
fn a_cursor_of_this_epoch_resumes_with_only_the_changed_cards() {
    let mut w = world();
    let cursor = w.subscribe(None).cursor;
    let mut changed = w.churn_machine(3, NOW);
    changed.extend(w.churn_machine(3, NOW)); // the same card twice is sent once, latest value
    changed.sort_unstable();
    changed.dedup();
    let a = w.subscribe(Some(&cursor));
    assert_eq!(a.kind, AnswerKind::Resume);
    let mut got: Vec<usize> = {
        let by_id = w.index_by_id();
        a.cards.iter().map(|c| by_id[&c.id]).collect()
    };
    got.sort_unstable();
    assert_eq!(got, changed);
    assert!(a.cards.windows(2).all(|p| p[0].card_seq < p[1].card_seq));
    assert_eq!(a.cursor.card_seq, w.card_seq());
    let frames = answer_frames("cards-2", &a);
    assert!(
        !frames
            .iter()
            .any(|f| matches!(f, HostFrame::CardsReset { .. }))
    );
    // Caught up: nothing to send, still no reset.
    let again = w.subscribe(Some(&a.cursor));
    assert_eq!(again.kind, AnswerKind::Resume);
    assert!(again.cards.is_empty());
}

#[test]
fn only_an_epoch_change_or_a_bad_cursor_resets() {
    let mut w = world();
    let old = w.subscribe(None).cursor;
    let past_end = CardCursor {
        remotes: Vec::new(),
        epoch: w.epoch().clone(),
        card_seq: w.card_seq() + 1,
    };
    assert_eq!(
        w.subscribe(Some(&past_end)).kind,
        AnswerKind::Reset(ResetReason::InvalidCursor)
    );
    let new = w.new_epoch().clone();
    assert_ne!(new, old.epoch);
    assert_eq!(w.epoch_changes(), 1);
    let a = w.subscribe(Some(&old));
    assert_eq!(a.kind, AnswerKind::Reset(ResetReason::EpochChanged));
    assert_eq!(a.cards.len(), 10_000);
    assert!(a.cards.iter().all(|c| c.epoch == new));
    let frames = answer_frames("cards-3", &a);
    assert!(matches!(
        &frames[0],
        HostFrame::CardsReset { reason: ResetReason::EpochChanged, epoch, .. } if *epoch == new
    ));
    assert_eq!(frames.len(), 10_002);
    // The new epoch's cursor resumes again.
    assert_eq!(w.subscribe(Some(&a.cursor)).kind, AnswerKind::Resume);
}

#[test]
fn frames_round_trip_through_goat2_contracts() {
    let mut w = world();
    w.churn_machine(0, NOW);
    let old = w.subscribe(None).cursor;
    w.new_epoch();
    let mut frames = answer_frames("cards-9", &w.subscribe(Some(&old)));
    frames.push(refusal(
        &json!({"type": "subscribe_projects", "subId": "projects-2"}),
    ));
    frames.push(refusal(
        &json!({"type": "mark_read", "reqId": "r1", "clientRequestId": "c1"}),
    ));
    frames.push(refusal(&json!({"type": "read_page", "reqId": "r2"})));
    frames.push(HostFrame::Ping { at: NOW.into() });
    for frame in frames {
        let text = serde_json::to_string(&frame).unwrap();
        let back: HostFrame = serde_json::from_str(&text).unwrap();
        assert_eq!(back, frame);
        assert_eq!(
            serde_json::to_string(&back).unwrap(),
            text,
            "byte-identical"
        );
    }
}

#[test]
fn the_batcher_coalesces_one_window_into_one_push() {
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    let mut b = Batcher::new(ms(16));
    assert_eq!(b.deadline(), None);
    assert_eq!(b.take_due(t0), None);
    b.add(t0, [5, 3]);
    b.add(t0 + ms(10), [3, 9]);
    assert_eq!(
        b.deadline(),
        Some(t0 + ms(16)),
        "the window opens at its first change"
    );
    assert_eq!(b.take_due(t0 + ms(15)), None);
    assert_eq!(b.take_due(t0 + ms(16)), Some(vec![3, 5, 9]));
    assert_eq!(b.deadline(), None);
    b.add(t0 + ms(40), []);
    assert_eq!(b.deadline(), None, "no change, no window");
    b.add(t0 + ms(40), [1]);
    assert_eq!(b.deadline(), Some(t0 + ms(56)));
    b.clear();
    assert_eq!(b.take_due(t0 + ms(100)), None);
}

#[test]
fn machines_report_spread_over_the_period() {
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    let mut s = ChurnSchedule::new(t0, ms(1000), 30);
    assert_eq!(s.take_due(t0), vec![0]);
    assert_eq!(s.next_due(), Some(t0 + ms(1000) / 30));
    let due = s.take_due(t0 + ms(999));
    assert_eq!(due, (1..30).collect::<Vec<_>>());
    assert_eq!(s.next_due(), Some(t0 + ms(1000)));
    // A stall of three periods reports each machine once, not three times.
    let due = s.take_due(t0 + ms(3999));
    assert_eq!(due.len(), 30);
    assert!(s.next_due().unwrap() >= t0 + ms(4000));
    s.restart(t0 + ms(5000));
    assert_eq!(s.next_due(), Some(t0 + ms(5000)));
}

fn world_report() -> WorldReport {
    WorldReport {
        machines: 30,
        cards: 10_000,
        projects: 30,
        needs_you_cards: 30,
        epoch: "e".into(),
        epoch_changes: 0,
        card_seq: 10_000,
    }
}

#[test]
fn metrics_count_each_phase_window_and_each_connection() {
    let mut m = Metrics::default();
    let cursor = CardCursor {
        remotes: Vec::new(),
        epoch: Epoch::new("e"),
        card_seq: 7,
    };
    m.record(5.0, Some(1), EventKind::Connect);
    m.record(
        6.0,
        Some(1),
        EventKind::SubscribeCards {
            sub_id: "cards-1".into(),
            after: None,
            answer: "full".into(),
            reset_reason: None,
        },
    );
    m.record(
        7.0,
        Some(1),
        EventKind::Sent {
            frames: 10_001,
            cards: 10_000,
            resets: 0,
            live: false,
        },
    );
    // Marks arrive out of order; the caller's `at` decides.
    m.mark_phase("drop".into(), 100.0, 101.0);
    m.mark_phase("focus".into(), 50.0, 120.0);
    m.record(
        60.0,
        Some(1),
        EventKind::Sent {
            frames: 17,
            cards: 17,
            resets: 0,
            live: false,
        },
    );
    m.record(
        110.0,
        None,
        EventKind::Control {
            action: "drop".into(),
            closed: 1,
        },
    );
    m.record(
        111.0,
        Some(1),
        EventKind::Close {
            reason: "drop".into(),
        },
    );
    m.record(112.0, Some(2), EventKind::Connect);
    m.record(
        113.0,
        Some(2),
        EventKind::SubscribeCards {
            sub_id: "cards-2".into(),
            after: Some(cursor.clone()),
            answer: "resume".into(),
            reset_reason: None,
        },
    );
    m.record(
        114.0,
        Some(2),
        EventKind::SubscribeThread {
            sub_id: "thread-1".into(),
            thread_id: "t".into(),
            after: None,
        },
    );
    m.record(
        115.0,
        Some(2),
        EventKind::Sent {
            frames: 3,
            cards: 2,
            resets: 0,
            live: false,
        },
    );
    let r = m.report(0.0, 200.0, true, world_report());
    assert_eq!(r.current_phase.as_deref(), Some("drop"));
    assert_eq!(r.unmarked.subscribe_cards, 1);
    assert_eq!(r.unmarked.subscribe_cards_without_cursor, 1);
    assert_eq!(r.unmarked.cards_sent, 10_000);
    assert_eq!(r.phases[0].name, "focus");
    assert_eq!(r.phases[0].until, Some(100.0));
    assert_eq!(r.phases[0].counts.pushes, 1);
    assert_eq!(r.phases[0].counts.subscribe_cards, 0);
    let drop = &r.phases[1].counts;
    assert_eq!(drop.subscribe_cards, 1);
    assert_eq!(drop.subscribe_cards_resume, 1);
    assert_eq!(drop.subscribe_thread, 1);
    assert_eq!((drop.connects, drop.closes), (1, 1));
    assert_eq!(drop.controls, vec!["drop".to_owned()]);
    assert_eq!(r.totals.frames_sent, 10_021);
    assert_eq!(r.connections.len(), 2);
    let c1 = &r.connections[0];
    assert_eq!(c1.close_reason.as_deref(), Some("drop"));
    assert_eq!((c1.pushes, c1.cards_sent), (2, 10_017));
    let c2 = &r.connections[1];
    assert_eq!(c2.phase_at_connect.as_deref(), Some("drop"));
    assert_eq!(c2.subscribe_cards[0].after, Some(cursor));
    assert_eq!(c2.subscribe_thread[0].phase.as_deref(), Some("drop"));
    assert_eq!(r.controls[0].connections_closed, 1);
    // The report reads back as the gate reads it.
    let text = serde_json::to_string(&r).unwrap();
    assert_eq!(
        serde_json::from_str::<super::metrics::MetricsReport>(&text).unwrap(),
        r
    );
}

#[test]
fn metrics_count_every_subscription_and_repeated_thread_subscriptions() {
    let mut m = Metrics::default();
    m.mark_phase("focus".into(), 10.0, 10.0);
    let thread = |sub: &str, thread: &str| EventKind::SubscribeThread {
        sub_id: sub.into(),
        thread_id: thread.into(),
        after: None,
    };
    m.record(11.0, Some(1), EventKind::Connect);
    m.record(12.0, Some(1), thread("s1", "t1"));
    // The same thread again while s1 is open: a re-subscription.
    m.record(13.0, Some(1), thread("s2", "t1"));
    // Another thread, and t1 again after both of its subscriptions closed: not repeats.
    m.record(14.0, Some(1), thread("s3", "t2"));
    m.record(
        15.0,
        Some(1),
        EventKind::Unsubscribe {
            sub_id: "s1".into(),
        },
    );
    m.record(
        16.0,
        Some(1),
        EventKind::Unsubscribe {
            sub_id: "s2".into(),
        },
    );
    m.record(17.0, Some(1), thread("s4", "t1"));
    // The same thread on another connection is that connection's first.
    m.record(18.0, Some(2), EventKind::Connect);
    m.record(19.0, Some(2), thread("s1", "t1"));
    m.record(
        20.0,
        Some(2),
        EventKind::SubscribeOther {
            frame: "subscribe_projects".into(),
            sub_id: Some("p".into()),
        },
    );
    let r = m.report(0.0, 30.0, true, world_report());
    let c = &r.phases[0].counts;
    assert_eq!(
        (
            c.subscribe_thread,
            c.subscribe_thread_repeat,
            c.subscribe_other
        ),
        (5, 1, 1)
    );
    assert_eq!(
        r.connections[1].subscribe_other[0].frame,
        "subscribe_projects"
    );
}

#[test]
fn timestamps_are_rfc3339_utc_with_milliseconds() {
    assert_eq!(rfc3339_ms(0.0), "1970-01-01T00:00:00.000Z");
    assert_eq!(rfc3339_ms(1_795_953_600_123.0), "2026-11-29T12:00:00.123Z");
    assert_eq!(rfc3339_ms(951_782_400_000.0), "2000-02-29T00:00:00.000Z");
}

#[test]
fn cpu_times_and_process_trees_parse() {
    assert_eq!(parse_cpu_time("0:01.23"), Some(1.23));
    assert_eq!(parse_cpu_time("1:02:03"), Some(3723.0));
    assert_eq!(parse_cpu_time("2-00:00:01"), Some(172_801.0));
    assert_eq!(parse_cpu_time("x"), None);
    let p = parse_ps_line(" 42  7   0:02.50 /x/Chromium Helper (Renderer) --type=renderer --a")
        .unwrap();
    assert_eq!((p.pid, p.ppid, p.cpu_secs), (42, 7, 2.5));
    assert!(p.command.ends_with("--type=renderer --a"));
    let proc_ = |pid, ppid| Proc {
        pid,
        ppid,
        cpu_secs: 0.0,
        command: String::new(),
    };
    let procs = [
        proc_(1, 0),
        proc_(10, 1),
        proc_(11, 10),
        proc_(12, 11),
        proc_(20, 1),
    ];
    let under = descendants(&procs, 10);
    assert_eq!(under.len(), 2);
    assert!(under.contains(&11) && under.contains(&12));
}

#[test]
fn a_cpu_window_is_a_rate_over_browser_and_host() {
    let t0 = Instant::now();
    let r = |pid, cpu_secs| Proc {
        pid,
        ppid: 1,
        cpu_secs,
        command: "--type=renderer".into(),
    };
    let mut w = Window::new("hidden", 0.0, t0);
    let (a0, b0, h0) = (r(1, 10.0), r(2, 5.0), r(9, 1.0));
    w.observe(&[
        (&a0, Role::Renderer),
        (&b0, Role::Browser),
        (&h0, Role::Host),
    ]);
    // 2 exited, 3 was born in the window.
    let (a1, c1, h1) = (r(1, 10.2), r(3, 0.1), r(9, 1.2));
    w.observe(&[
        (&a1, Role::Renderer),
        (&c1, Role::Renderer),
        (&h1, Role::Host),
    ]);
    let rep = w.close(0.0, t0 + Duration::from_secs(10));
    assert_eq!((rep.processes.len(), rep.samples), (4, 2));
    assert!(
        (rep.renderer_cpu_percent - 3.0).abs() < 1e-6,
        "{}",
        rep.renderer_cpu_percent
    );
    assert!(
        (rep.host_cpu_percent - 2.0).abs() < 1e-6,
        "{}",
        rep.host_cpu_percent
    );
    assert!((rep.cpu_percent - 5.0).abs() < 1e-6, "{}", rep.cpu_percent);
}

#[test]
fn the_sampler_measures_the_browser_under_playwright_and_the_host() {
    let p = |pid, command: &str| Proc {
        pid,
        ppid: 1,
        cpu_secs: 0.0,
        command: command.into(),
    };
    let under: std::collections::HashSet<u32> = [2, 3, 4, 5].into();
    let main = p(
        2,
        "/x/Chromium --headless --remote-debugging-pipe --no-startup-window",
    );
    let gpu = p(3, "/x/Chromium Helper --type=gpu-process");
    let renderer = p(4, "/x/Chromium Helper (Renderer) --type=renderer");
    let runner = p(5, "node /x/playwright/cli.js test e2e/mesh-30.spec.ts");
    let outside = p(6, "/y/Chrome Helper (Renderer) --type=renderer");
    let host = p(7, "goat2-parity-mesh-host serve");
    assert!(is_browser(&main.command) && !is_browser(&runner.command));
    let roles: Vec<_> = [&main, &gpu, &renderer, &runner, &outside, &host]
        .iter()
        .map(|x| role(x, &under, Some(7)))
        .collect();
    assert_eq!(
        roles,
        [
            Some(Role::BrowserMain),
            Some(Role::Browser),
            Some(Role::Renderer),
            None,
            None,
            Some(Role::Host)
        ]
    );
}

fn passing_inputs() -> (
    super::metrics::MetricsReport,
    serde_json::Value,
    super::cpu::CpuReport,
) {
    use super::metrics::CardChange;
    let mut m = Metrics::default();
    // A world of 10,000 cards (cardSeq 1..=10,000 at boot); every change takes the next cardSeq.
    // Churn starts on; every phase lasts 3 s and runs the workload: 90 machine reports of 14
    // changed cards (30 a second, 420 cards a second; the floor is 80% of 500/s), each batched and
    // written to the app's connection as live churn.
    let mut epoch = Epoch::new("e");
    let mut seq: u64 = 10_000;
    let mut next_card = 0u64;
    let mut changed: Vec<CardChange> = Vec::new();
    let mut conn = 1;
    m.record(
        0.0,
        None,
        EventKind::Control {
            action: "churn on".into(),
            closed: 0,
        },
    );
    m.record(
        0.0,
        None,
        EventKind::Control {
            action: "ready".into(),
            closed: 0,
        },
    );
    m.record(1.0, Some(conn), EventKind::Connect);
    let mut delivered = CardCursor {
        remotes: Vec::new(),
        epoch: epoch.clone(),
        card_seq: seq,
    };
    let mut t = 0.0;
    for name in [
        "boot", "hidden", "return", "focus", "drop", "overflow", "epoch",
    ] {
        t += 3000.0;
        m.mark_phase(name.into(), t, t);
        let now_cursor = |epoch: &Epoch, seq: u64| CardCursor {
            remotes: Vec::new(),
            epoch: epoch.clone(),
            card_seq: seq,
        };
        match name {
            "boot" => {
                m.record(
                    t + 3.0,
                    Some(conn),
                    EventKind::SubscribeCards {
                        sub_id: "c".into(),
                        after: None,
                        answer: "full".into(),
                        reset_reason: None,
                    },
                );
                m.record(
                    t + 3.2,
                    Some(conn),
                    EventKind::Sent {
                        frames: 10_001,
                        cards: 10_000,
                        resets: 0,
                        live: false,
                    },
                );
            }
            "drop" => {
                // The socket goes away; a new connection resumes from the delivered cursor.
                m.record(
                    t + 2.0,
                    None,
                    EventKind::Control {
                        action: name.into(),
                        closed: 1,
                    },
                );
                m.record(
                    t + 2.1,
                    Some(conn),
                    EventKind::Close {
                        reason: "drop".into(),
                    },
                );
                conn = 2;
                m.record(t + 2.2, Some(conn), EventKind::Connect);
                m.record(
                    t + 3.0,
                    Some(conn),
                    EventKind::SubscribeCards {
                        sub_id: "c".into(),
                        after: Some(delivered.clone()),
                        answer: "resume".into(),
                        reset_reason: None,
                    },
                );
                m.record(
                    t + 3.2,
                    Some(conn),
                    EventKind::Sent {
                        frames: 2,
                        cards: 1,
                        resets: 0,
                        live: false,
                    },
                );
            }
            "overflow" => {
                // Caught up in place on the same socket: exactly the cards changed since the
                // delivered cursor, each at its latest cardSeq, in one push.
                m.record(
                    t + 2.0,
                    None,
                    EventKind::Control {
                        action: name.into(),
                        closed: 0,
                    },
                );
                m.record(
                    t + 2.5,
                    Some(conn),
                    EventKind::OverflowRequested {
                        sub_id: "c".into(),
                        trigger: "control".into(),
                    },
                );
                let mut latest = std::collections::BTreeMap::new();
                for c in changed.iter().filter(|c| c.seq > delivered.card_seq) {
                    latest.insert(c.id.clone(), c.seq);
                }
                let cards: Vec<CardChange> = latest
                    .into_iter()
                    .map(|(id, seq)| CardChange { id, seq })
                    .collect();
                let n = cards.len() as u64;
                // The snapshot the catch-up answers from, taken under the world lock.
                m.record(
                    t + 2.8,
                    Some(conn),
                    EventKind::CatchUpSnapshot {
                        sub_id: "c".into(),
                        cursor: now_cursor(&epoch, seq),
                    },
                );
                m.record(
                    t + 3.0,
                    Some(conn),
                    EventKind::Sent {
                        frames: n + 1,
                        cards: n,
                        resets: 0,
                        live: false,
                    },
                );
                m.record(
                    t + 3.0,
                    Some(conn),
                    EventKind::CatchUp {
                        sub_id: "c".into(),
                        after: Some(delivered.clone()),
                        cursor: now_cursor(&epoch, seq),
                        cards,
                        frames: n + 1,
                        reset_reason: None,
                        trigger: "control".into(),
                    },
                );
            }
            "epoch" => {
                // A new epoch renumbers every card; the next subscribe gets cards_reset.
                epoch = Epoch::new("e2");
                seq = 10_000;
                changed.clear();
                m.record(
                    t + 2.0,
                    None,
                    EventKind::Control {
                        action: name.into(),
                        closed: 1,
                    },
                );
                m.record(
                    t + 2.1,
                    Some(conn),
                    EventKind::Close {
                        reason: "epoch".into(),
                    },
                );
                conn = 3;
                m.record(t + 2.2, Some(conn), EventKind::Connect);
                m.record(
                    t + 3.0,
                    Some(conn),
                    EventKind::SubscribeCards {
                        sub_id: "c".into(),
                        after: Some(delivered.clone()),
                        answer: "reset".into(),
                        reset_reason: Some(ResetReason::EpochChanged),
                    },
                );
                m.record(
                    t + 3.2,
                    Some(conn),
                    EventKind::Sent {
                        frames: 10_002,
                        cards: 10_000,
                        resets: 1,
                        live: false,
                    },
                );
            }
            _ => {}
        }
        if matches!(name, "boot" | "drop" | "overflow" | "epoch") {
            // The answer's cards_caught_up reached the client (a later resume starts from it).
            delivered = now_cursor(&epoch, seq);
            m.record(
                t + 3.5,
                Some(conn),
                EventKind::CaughtUpDelivered {
                    sub_id: "c".into(),
                    cursor: delivered.clone(),
                },
            );
        }
        for k in 0..90 {
            let at = t + 10.0 + f64::from(k) * 33.0;
            let changes: Vec<CardChange> = (0..14)
                .map(|_| {
                    seq += 1;
                    next_card = (next_card + 1) % 10_000;
                    CardChange {
                        id: format!("card-{next_card:05}"),
                        seq,
                    }
                })
                .collect();
            changed.extend(changes.iter().cloned());
            m.record(at, None, EventKind::ChurnTick { changes });
            m.record(
                at + 5.0,
                None,
                EventKind::BatchPublished {
                    cards: 14,
                    window_ms: 16.0,
                },
            );
            m.record(
                at + 6.0,
                Some(conn),
                EventKind::Sent {
                    frames: 14,
                    cards: 14,
                    resets: 0,
                    live: true,
                },
            );
        }
    }
    // Configuration only: every count and the current state come from the events.
    m.churn = super::metrics::ChurnReport {
        every_ms: 1000,
        batch_ms: 16,
        cards_per_period: 500,
        ..Default::default()
    };
    let report = m.report(0.0, 24_000.0, true, world_report());
    // Each entry carries the at it marked the host's phase with (boot 3,000 ms, then every 3 s).
    let order = [
        "boot", "hidden", "return", "focus", "drop", "overflow", "epoch",
    ];
    let phase = |name: &str, first: Option<f64>| {
        let at = 3000.0 * (order.iter().position(|n| *n == name).unwrap() + 1) as f64;
        let mut p = json!({"name": name, "at": at, "longtasks": [{"start": 1.0, "duration": 12.0}], "notificationBanners": 0});
        if let Some(ms) = first {
            p["firstInteractionMs"] = json!(ms);
        }
        if matches!(name, "return" | "focus") {
            p["firstTaskMs"] = json!(6.0);
        }
        if name == "hidden" {
            p["visibilityState"] = json!("hidden");
        }
        if name == "epoch" {
            p["resetRenderMs"] = json!(31.0);
            p["cardsAfterReset"] = json!(10_000);
        }
        if matches!(name, "drop" | "overflow") {
            p["notificationReevalMs"] = json!(3.0);
        }
        p
    };
    let spec = json!({"phases": [
        phase("boot", None), phase("hidden", None), phase("return", Some(9.0)),
        phase("focus", Some(4.0)), phase("drop", None), phase("overflow", Some(11.0)), phase("epoch", None)
    ]});
    let proc_ = |pid, role| super::cpu::ProcessCpu {
        pid,
        role,
        cpu_seconds: 0.015,
        command: "x".into(),
    };
    // The hidden phase runs 6,000-9,000 ms; the sampler opens and closes on its next samples.
    let cpu = super::cpu::CpuReport {
        phase: "hidden".into(),
        root_pid: 1,
        host_pid: Some(9),
        windows: vec![super::cpu::WindowReport {
            phase: "hidden".into(),
            started_at: 6_100.0,
            ended_at: 9_100.0,
            seconds: 3.0,
            samples: 12,
            cpu_percent: 1.5,
            renderer_cpu_percent: 0.5,
            browser_cpu_percent: 0.5,
            host_cpu_percent: 0.5,
            processes: vec![
                proc_(2, Role::BrowserMain),
                proc_(3, Role::Renderer),
                proc_(9, Role::Host),
            ],
        }],
        host: None,
        samples: 80,
        complete: true,
    };
    (report, spec, cpu)
}

#[test]
fn the_gates_pass_a_clean_run() {
    let (m, s, c) = passing_inputs();
    let e = gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0));
    assert!(
        e.pass,
        "{:#?}",
        e.gates.iter().filter(|g| !g.pass).collect::<Vec<_>>()
    );
    let md = gate::markdown(&e, Some(&m), &[("spec", "x".into())]);
    assert!(md.contains("**PASS**"));
}

fn failing(e: &gate::Evaluation) -> Vec<String> {
    e.gates
        .iter()
        .filter(|g| !g.pass)
        .map(|g| g.name.clone())
        .collect()
}

#[test]
fn each_gate_fails_on_its_own_breach() {
    let failed_gates =
        |m: &super::metrics::MetricsReport, s: &serde_json::Value, c: &super::cpu::CpuReport| {
            failing(&gate::evaluate_verified(Some(m), Some(s), Some(c), Some(0)))
        };
    let cpu_gate = gate::cpu_gate_name();
    // A cards resubscribe on focus.
    let (mut m, s, c) = passing_inputs();
    let focus = m.phases.iter_mut().find(|p| p.name == "focus").unwrap();
    focus.counts.subscribe_cards = 1;
    assert_eq!(
        failed_gates(&m, &s, &c),
        ["no stream re-subscription in focus"]
    );
    // A reconnect without a cursor, and a reset outside the epoch phase.
    let (mut m, s, c) = passing_inputs();
    let drop = m.phases.iter_mut().find(|p| p.name == "drop").unwrap();
    drop.counts.subscribe_cards_without_cursor = 1;
    drop.counts.cards_reset = 1;
    assert_eq!(
        failed_gates(&m, &s, &c),
        [
            "drop: reconnect resumes by cursor, no cards_reset",
            "cards_reset only after POST /epoch"
        ]
    );
    // A long task, a banner and a slow first interaction.
    let (m, mut s, c) = passing_inputs();
    s["phases"][1]["longtasks"] = json!([{"duration": 50.0}]);
    s["phases"][4]["notificationBanners"] = json!(2);
    s["phases"][3]["firstInteractionMs"] = json!(16.5);
    assert_eq!(
        failed_gates(&m, &s, &c),
        [
            "longtasks >= 50 ms in hidden",
            "first interaction <= 16 ms in focus",
            "notification banners in drop",
        ]
    );
    // Hidden CPU over budget: 0.081 CPU-seconds for each browser process over 3 s is 5.4%.
    let (m, s, mut c) = passing_inputs();
    let w = &mut c.windows[0];
    for p in &mut w.processes {
        p.cpu_seconds = if p.role == Role::Host { 0.0 } else { 0.081 };
    }
    (
        w.cpu_percent,
        w.renderer_cpu_percent,
        w.browser_cpu_percent,
        w.host_cpu_percent,
    ) = (5.4, 2.7, 2.7, 0.0);
    assert_eq!(failed_gates(&m, &s, &c), std::slice::from_ref(&cpu_gate));
    // Missing inputs never pass.
    let e = gate::evaluate(None, None, None, Some(1));
    assert!(!e.pass);
    assert_eq!(
        failing(&e),
        [
            "Playwright spec exit".to_owned(),
            "spec result".to_owned(),
            "spec phases match the host's phase marks".to_owned(),
            "host metrics".to_owned(),
            cpu_gate.clone()
        ]
    );
    // No Playwright exit given.
    let (m, s, c) = passing_inputs();
    assert_eq!(
        failing(&gate::evaluate_verified(Some(&m), Some(&s), Some(&c), None)),
        ["Playwright spec exit"]
    );
    // A reconnect phase in which the client never reconnected.
    let (mut m, s, c) = passing_inputs();
    let drop = m.phases.iter_mut().find(|p| p.name == "drop").unwrap();
    drop.counts.subscribe_cards = 0;
    drop.counts.subscribe_cards_resume = 0;
    assert_eq!(
        failed_gates(&m, &s, &c),
        ["drop: reconnect resumes by cursor, no cards_reset"]
    );
}

/// Overflow (PRD perf.md #6, owner 2026-11-29): caught up in place, never disconnected, never reset.
#[test]
fn an_overflow_must_be_caught_up_in_place_without_cards_reset() {
    let failed_gates = |m: &super::metrics::MetricsReport| {
        let (_, s, c) = passing_inputs();
        failing(&gate::evaluate_verified(
            Some(m),
            Some(&s),
            Some(&c),
            Some(0),
        ))
    };
    let gate_name = "overflow: caught up in place from the cursor, no cards_reset, no disconnect";
    let with = |f: &dyn Fn(&mut super::metrics::Counts)| {
        let (mut m, _, _) = passing_inputs();
        f(&mut m
            .phases
            .iter_mut()
            .find(|p| p.name == "overflow")
            .unwrap()
            .counts);
        m
    };
    // No catch-up at all.
    assert_eq!(failed_gates(&with(&|c| c.catch_ups = 0)), [gate_name]);
    // A catch-up answered with cards_reset.
    assert_eq!(
        failed_gates(&with(&|c| {
            c.catch_up_resets = 1;
            c.cards_reset = 1;
        })),
        [gate_name, "cards_reset only after POST /epoch"]
    );
    // The old behaviour: close, reconnect and resubscribe by cursor.
    assert_eq!(
        failed_gates(&with(&|c| {
            c.closes = 1;
            c.connects = 1;
            c.subscribe_cards = 1;
            c.subscribe_cards_resume = 1;
        })),
        ["no stream re-subscription in overflow", gate_name]
    );
    // More cards than exist in one catch-up.
    assert_eq!(
        failed_gates(&with(&|c| c.catch_up_largest = 10_001)),
        [gate_name]
    );
    // POST /overflow never called.
    assert_eq!(failed_gates(&with(&|c| c.controls.clear())), [gate_name]);
}

/// Each input the review of ed57623 showed passing now fails, on the gate it belongs to.
#[test]
fn inputs_that_passed_the_first_gate_now_fail() {
    let failed_gates =
        |m: &super::metrics::MetricsReport, s: &serde_json::Value, c: &super::cpu::CpuReport| {
            failing(&gate::evaluate_verified(Some(m), Some(s), Some(c), Some(0)))
        };
    let cpu_gate = gate::cpu_gate_name();
    // 1. Long-task entries without a numeric duration.
    for bad in [
        json!({"duration": "120"}),
        json!({"start": 1}),
        json!({"duration": -1.0}),
    ] {
        let (m, mut s, c) = passing_inputs();
        s["phases"][2]["longtasks"] = json!([bad]);
        assert_eq!(failed_gates(&m, &s, &c), ["spec phase return"], "{bad}");
    }
    // 2. Any other stream subscription, or a thread subscribed again, in hidden/return/focus.
    let (mut m, s, c) = passing_inputs();
    let hidden = m.phases.iter_mut().find(|p| p.name == "hidden").unwrap();
    hidden.counts.subscribe_other = 1;
    let ret = m.phases.iter_mut().find(|p| p.name == "return").unwrap();
    ret.counts.subscribe_thread = 2;
    ret.counts.subscribe_thread_repeat = 1;
    assert_eq!(
        failed_gates(&m, &s, &c),
        [
            "no stream re-subscription in hidden",
            "no stream re-subscription in return"
        ]
    );
    // 3. firstInteractionMs missing on return or negative on focus; the notification
    //    re-evaluation missing, too slow or not a number on a reconnect.
    let (m, mut s, c) = passing_inputs();
    s["phases"][2]
        .as_object_mut()
        .unwrap()
        .remove("firstInteractionMs");
    s["phases"][3]["firstInteractionMs"] = json!(-4.0);
    s["phases"][4]
        .as_object_mut()
        .unwrap()
        .remove("notificationReevalMs");
    // Optional on overflow (no reconnect there), but gated where it is reported.
    s["phases"][5]["notificationReevalMs"] = json!(16.5);
    assert_eq!(
        failed_gates(&m, &s, &c),
        [
            "first interaction <= 16 ms in return",
            "first interaction <= 16 ms in focus",
            "notification re-evaluation <= 16 ms in drop",
            "spec phase overflow",
        ]
    );
    let (m, mut s, c) = passing_inputs();
    s["phases"][4]["notificationReevalMs"] = json!("3");
    assert_eq!(
        failed_gates(&m, &s, &c),
        ["notification re-evaluation <= 16 ms in drop"]
    );
    // 4. A hidden phase the page never saw hidden; a CPU window too short or too thin.
    let (m, mut s, c) = passing_inputs();
    s["phases"][1]["visibilityState"] = json!("visible");
    assert_eq!(
        failed_gates(&m, &s, &c),
        ["hidden: the page saw visibilityState hidden"]
    );
    let (m, s, mut c) = passing_inputs();
    c.windows[0].seconds = 0.0;
    c.windows[0].cpu_percent = 0.0;
    assert_eq!(failed_gates(&m, &s, &c), std::slice::from_ref(&cpu_gate));
    let (m, s, mut c) = passing_inputs();
    c.windows[0].samples = 2;
    assert_eq!(failed_gates(&m, &s, &c), std::slice::from_ref(&cpu_gate));
    // ... or one that missed the browser main process or the host.
    for gone in [Role::BrowserMain, Role::Host] {
        let (m, s, mut c) = passing_inputs();
        c.windows[0].processes.retain(|p| p.role != gone);
        assert_eq!(
            failed_gates(&m, &s, &c),
            std::slice::from_ref(&cpu_gate),
            "{gone:?}"
        );
    }
    // 6. A reconnect phase whose control was never called.
    let (mut m, s, c) = passing_inputs();
    let drop = m.phases.iter_mut().find(|p| p.name == "drop").unwrap();
    drop.counts.controls.clear();
    assert_eq!(
        failed_gates(&m, &s, &c),
        ["drop: reconnect resumes by cursor, no cards_reset"]
    );
    // 7. Events the host dropped.
    let (mut m, s, c) = passing_inputs();
    m.events_dropped = 3;
    assert_eq!(failed_gates(&m, &s, &c), ["host metrics complete"]);
    // 8. A sampler that did not finish.
    let (m, s, mut c) = passing_inputs();
    c.complete = false;
    assert_eq!(failed_gates(&m, &s, &c), [cpu_gate]);
}

#[test]
fn an_overflow_counts_as_answered_only_by_a_delivered_catch_up() {
    let mut m = Metrics::default();
    m.mark_phase("overflow".into(), 10.0, 10.0);
    let request = |sub: &str| EventKind::OverflowRequested {
        sub_id: sub.into(),
        trigger: "control".into(),
    };
    let delivered = |sub: &str| EventKind::CatchUp {
        sub_id: sub.into(),
        after: None,
        cursor: CardCursor {
            remotes: Vec::new(),
            epoch: Epoch::new("e"),
            card_seq: 3,
        },
        cards: (1..=3)
            .map(|seq| super::metrics::CardChange {
                id: format!("t{seq}"),
                seq,
            })
            .collect(),
        frames: 4,
        reset_reason: None,
        trigger: "control".into(),
    };
    m.record(11.0, Some(1), request("a"));
    m.record(11.0, Some(1), request("b"));
    m.record(11.0, Some(2), request("a"));
    // a on connection 1 is answered; b's catch-up push was discarded (never written); a
    // catch-up of a on connection 1 does not answer a on connection 2.
    m.record(12.0, Some(1), delivered("a"));
    m.record(
        12.0,
        Some(1),
        EventKind::Discarded {
            frames: 4,
            cards: 3,
        },
    );
    let r = m.report(0.0, 20.0, true, world_report());
    let c = &r.phases[0].counts;
    assert_eq!(
        (c.overflow_requests, c.overflow_unanswered, c.catch_ups),
        (3, 2, 1)
    );
}

/// Each input the review of 9574d4c showed passing now fails.
#[test]
fn inputs_that_passed_review_9574d4c_now_fail() {
    let run =
        |m: &super::metrics::MetricsReport, s: &serde_json::Value, c: &super::cpu::CpuReport| {
            failing(&gate::evaluate_verified(Some(m), Some(s), Some(c), Some(0)))
        };
    let overflow_gate =
        "overflow: caught up in place from the cursor, no cards_reset, no disconnect";
    let epoch_gate = "epoch: cards_reset with every card on the next subscribe";
    // An overflow requested but never answered by a written catch-up.
    let (mut m, s, c) = passing_inputs();
    let o = &mut m
        .phases
        .iter_mut()
        .find(|p| p.name == "overflow")
        .unwrap()
        .counts;
    o.catch_ups = 0;
    o.catch_up_cards = 0;
    o.catch_up_largest = 0;
    o.overflow_unanswered = 1;
    assert_eq!(run(&m, &s, &c), [overflow_gate]);
    // A catch-up delivered, but another overflow of the phase left unanswered.
    let (mut m, s, c) = passing_inputs();
    let o = &mut m
        .phases
        .iter_mut()
        .find(|p| p.name == "overflow")
        .unwrap()
        .counts;
    o.overflow_requests = 2;
    o.overflow_unanswered = 1;
    assert_eq!(run(&m, &s, &c), [overflow_gate]);
    // No overflow request at all.
    let (mut m, s, c) = passing_inputs();
    let o = &mut m
        .phases
        .iter_mut()
        .find(|p| p.name == "overflow")
        .unwrap()
        .counts;
    o.overflow_requests = 0;
    assert_eq!(run(&m, &s, &c), [overflow_gate]);
    // An epoch reset that never carried the 10,000 cards.
    let (mut m, s, c) = passing_inputs();
    let e = &mut m
        .phases
        .iter_mut()
        .find(|p| p.name == "epoch")
        .unwrap()
        .counts;
    e.reset_push_largest = 0;
    assert_eq!(run(&m, &s, &c), [epoch_gate]);
    // The renderer's side of the reset: missing, too slow, or not every card shown.
    let (m, mut s, c) = passing_inputs();
    s["phases"][6]
        .as_object_mut()
        .unwrap()
        .remove("resetRenderMs");
    assert_eq!(run(&m, &s, &c), ["cards_reset render <= 50 ms in epoch"]);
    let (m, mut s, c) = passing_inputs();
    s["phases"][6]["resetRenderMs"] = json!(60.0);
    assert_eq!(run(&m, &s, &c), ["cards_reset render <= 50 ms in epoch"]);
    for shown in [json!(9_999), json!(null), json!("10000")] {
        let (m, mut s, c) = passing_inputs();
        s["phases"][6]["cardsAfterReset"] = shown.clone();
        assert_eq!(
            run(&m, &s, &c),
            ["epoch: the app showed every card after the reset"],
            "{shown}"
        );
    }
    // A CPU report that names no host, or a window whose only browser process is a helper.
    let cpu_gate = gate::cpu_gate_name();
    let (m, s, mut c) = passing_inputs();
    c.host_pid = None;
    c.windows[0].processes.retain(|p| p.role != Role::Host);
    assert_eq!(run(&m, &s, &c), std::slice::from_ref(&cpu_gate));
    let (m, s, mut c) = passing_inputs();
    for p in &mut c.windows[0].processes {
        if p.role == Role::BrowserMain {
            p.role = Role::Browser;
        }
    }
    assert_eq!(run(&m, &s, &c), [cpu_gate]);
}

/// One way to break the workload, named.
type Breach<'a> = (&'a str, &'a dyn Fn(&mut super::metrics::MetricsReport));
/// One way to break a CPU window, named.
type CpuBreach<'a> = (&'a str, &'a dyn Fn(&mut super::cpu::WindowReport));

/// Each input the review of d7aa710 showed passing now fails.
#[test]
fn inputs_that_passed_review_d7aa710_now_fail() {
    let run = |m: &super::metrics::MetricsReport, c: &super::cpu::CpuReport| {
        let (_, s, _) = passing_inputs();
        failing(&gate::evaluate_verified(
            Some(m),
            Some(&s),
            Some(c),
            Some(0),
        ))
    };
    let workload = "workload: 30 machines, 10,000 cards, 5% churn per second";
    // The reviewer's probe: one machine, one card, not ready, churn off, a one-card reset.
    let (mut m, _, c) = passing_inputs();
    m.world.machines = 1;
    m.world.cards = 1;
    m.ready = false;
    m.churn.on = false;
    m.churn.cards_per_period = 0;
    m.churn.cards_changed = 0;
    let e = &mut m
        .phases
        .iter_mut()
        .find(|p| p.name == "epoch")
        .unwrap()
        .counts;
    e.reset_push_largest = 1;
    let failed = run(&m, &c);
    assert!(failed.contains(&workload.to_owned()), "{failed:?}");
    assert!(
        failed.contains(&"epoch: cards_reset with every card on the next subscribe".to_owned()),
        "{failed:?}"
    );
    // Each part of the workload on its own.
    let breaches: [Breach; 7] = [
        ("not ready", &|m| m.ready = false),
        ("29 machines", &|m| m.world.machines = 29),
        ("9,999 cards", &|m| m.world.cards = 9_999),
        ("4% churn", &|m| m.churn.cards_per_period = 400),
        ("batch 60 ms", &|m| m.churn.batch_ms = 60),
        ("churn that never ran", &|m| m.churn.cards_changed = 100),
        ("no live churn written while hidden", &|m| {
            m.phases
                .iter_mut()
                .find(|p| p.name == "hidden")
                .unwrap()
                .delivered_by_connection
                .clear()
        }),
    ];
    for (what, breach) in breaches {
        let (mut m, _, c) = passing_inputs();
        breach(&mut m);
        assert_eq!(run(&m, &c), [workload], "{what}");
    }
    let (mut m, _, c) = passing_inputs();
    m.phases
        .iter_mut()
        .find(|p| p.name == "focus")
        .unwrap()
        .counts
        .controls
        .push("churn off".into());
    assert_eq!(run(&m, &c), [workload], "churn turned off while focusing");
    // The reviewer's CPU probe: hostPid 9, but only pid 999 sampled as the host.
    let cpu_gate = gate::cpu_gate_name();
    let (m, _, mut c) = passing_inputs();
    for p in &mut c.windows[0].processes {
        if p.role == Role::Host {
            p.pid = 999;
        }
    }
    assert_eq!(run(&m, &c), std::slice::from_ref(&cpu_gate));
    // The named host sampled, plus another process marked host.
    let (m, _, mut c) = passing_inputs();
    c.windows[0].processes.push(super::cpu::ProcessCpu {
        pid: 998,
        role: Role::Host,
        cpu_seconds: 0.0,
        command: "x".into(),
    });
    assert_eq!(run(&m, &c), [cpu_gate]);
}

/// Each input the review of a54c01e showed passing now fails.
#[test]
fn inputs_that_passed_review_a54c01e_now_fail() {
    let run = |m: &super::metrics::MetricsReport, c: &super::cpu::CpuReport| {
        let (_, s, _) = passing_inputs();
        failing(&gate::evaluate_verified(
            Some(m),
            Some(&s),
            Some(c),
            Some(0),
        ))
    };
    let workload = "workload: 30 machines, 10,000 cards, 5% churn per second";
    // The reviewer's workload probe: churn off, no batches, a historical change count, one card
    // written per streaming phase.
    let (mut m, _, c) = passing_inputs();
    m.churn.on = false;
    m.churn.batches = 0;
    m.churn.batched_cards = 0;
    m.churn.largest_batch = 0;
    m.churn.cards_changed = 4272;
    for p in &mut m.phases {
        p.counts.batches = 0;
        p.counts.batched_cards = 0;
        p.counts.churn_ticks = 0;
        p.counts.churn_cards = 0;
        p.counts.live_cards = 1;
    }
    assert_eq!(run(&m, &c), [workload]);
    // Consistent totals, but one measured window without its own churn, batches, a running
    // churn at its start, or live churn written.
    let window: [Breach; 4] = [
        ("no changes while hidden", &|m| {
            let p = m.phases.iter_mut().find(|p| p.name == "hidden").unwrap();
            m.churn.cards_changed -= p.counts.churn_cards;
            m.churn.ticks -= p.counts.churn_ticks;
            p.counts.churn_cards = 0;
            p.counts.churn_ticks = 0;
        }),
        ("no batches while focusing", &|m| {
            let p = m.phases.iter_mut().find(|p| p.name == "focus").unwrap();
            m.churn.batched_cards -= p.counts.batched_cards;
            m.churn.batches -= p.counts.batches;
            p.counts.batched_cards = 0;
            p.counts.batches = 0;
        }),
        ("churn off when return began", &|m| {
            m.phases
                .iter_mut()
                .find(|p| p.name == "return")
                .unwrap()
                .churn_on_at_start = false
        }),
        ("no live churn written in overflow", &|m| {
            m.phases
                .iter_mut()
                .find(|p| p.name == "overflow")
                .unwrap()
                .delivered_by_connection
                .clear()
        }),
    ];
    for (what, breach) in window {
        let (mut m, _, c) = passing_inputs();
        breach(&mut m);
        assert_eq!(run(&m, &c), [workload], "{what}");
    }
    // The reviewer's CPU probe: a 1 ms window claiming 20 s, and 300 CPU-seconds reported as 0%.
    let cpu_gate = gate::cpu_gate_name();
    let (m, _, mut c) = passing_inputs();
    let w = &mut c.windows[0];
    (w.started_at, w.ended_at, w.seconds, w.cpu_percent) = (0.0, 1.0, 20.0, 0.0);
    for p in &mut w.processes {
        p.cpu_seconds = 100.0;
    }
    assert_eq!(run(&m, &c), std::slice::from_ref(&cpu_gate));
    // Each inconsistency on its own: percentages that are not what the process times give, a
    // duration that is not what the timestamps give, a window outside the host's hidden phase.
    let cpu_breaches: [CpuBreach; 4] = [
        ("total not from process times", &|w| w.cpu_percent = 0.1),
        ("host share not from process times", &|w| {
            w.host_cpu_percent = 0.0
        }),
        ("seconds not from timestamps", &|w| w.seconds = 20.0),
        ("window outside the hidden phase", &|w| {
            w.started_at += 3_000.0;
            w.ended_at += 3_000.0;
        }),
    ];
    for (what, breach) in cpu_breaches {
        let (m, _, mut c) = passing_inputs();
        breach(&mut c.windows[0]);
        assert_eq!(run(&m, &c), std::slice::from_ref(&cpu_gate), "{what}");
    }
    // A CPU report with no host metrics to place its windows in.
    let (_, s, c) = passing_inputs();
    let e = gate::evaluate_verified(None, Some(&s), Some(&c), Some(0));
    assert!(failing(&e).contains(&cpu_gate), "{:?}", failing(&e));
}

/// Each input the review of f818c75 showed passing now fails.
#[test]
fn inputs_that_passed_review_f818c75_now_fail() {
    let cpu_gate = gate::cpu_gate_name();
    // A report whose totals contradict its phases (the reviewer's probe), through the full gate.
    let (mut m, s, c) = passing_inputs();
    m.totals.cards_reset = 999;
    let e = gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0));
    assert!(
        failing(&e).contains(&"host metrics match their event log".to_owned()),
        "{:?}",
        failing(&e)
    );
    // Any other summary that is not what the log gives: a phase count, a connection, an event
    // removed, a mark moved.
    let tamper: [Breach; 4] = [
        ("phase count", &|m| m.phases[1].counts.live_cards += 1),
        ("control list", &|m| m.controls.truncate(1)),
        ("event removed", &|m| {
            m.events.pop();
        }),
        ("mark moved", &|m| m.marks[1].at += 1.0),
    ];
    for (what, breach) in tamper {
        let (mut m, s, c) = passing_inputs();
        breach(&mut m);
        let e = gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0));
        assert!(
            failing(&e).contains(&"host metrics match their event log".to_owned()),
            "{what}: {:?}",
            failing(&e)
        );
    }
    // A second hidden phase the host measured, consistent with its log, covered only by a copy
    // of the first CPU window and absent from the spec (the reviewer's probe).
    let (m, s, mut c) = passing_inputs();
    let mut marks = m.marks.clone();
    marks.push(super::metrics::PhaseMark {
        name: "hidden".into(),
        at: 24_000.0,
        received_at: 24_000.0,
    });
    let mut events = m.events.clone();
    for k in 0..3 {
        let at = 24_010.0 + f64::from(k) * 1000.0;
        events.push(super::metrics::Event {
            at,
            conn: None,
            kind: EventKind::ChurnTick {
                changes: (0..750u64)
                    .map(|i| super::metrics::CardChange {
                        id: format!("x{k}-{i}"),
                        seq: 30_000 + k as u64 * 750 + i,
                    })
                    .collect(),
            },
        });
        events.push(super::metrics::Event {
            at: at + 5.0,
            conn: None,
            kind: EventKind::BatchPublished {
                cards: 750,
                window_ms: 16.0,
            },
        });
    }
    events.push(super::metrics::Event {
        at: 24_001.0,
        conn: Some(1),
        kind: EventKind::Sent {
            frames: 5,
            cards: 5,
            resets: 0,
            live: true,
        },
    });
    let two_hidden = Metrics::from_log(events, marks, 0, m.churn.clone()).report(
        0.0,
        27_000.0,
        true,
        world_report(),
    );
    assert!(
        gate::rebuild(&two_hidden).is_ok(),
        "the probe is consistent with its log"
    );
    c.windows.push(c.windows[0].clone());
    let failed = failing(&gate::evaluate(
        Some(&two_hidden),
        Some(&s),
        Some(&c),
        Some(0),
    ));
    assert!(failed.contains(&cpu_gate), "{failed:?}");
    assert!(
        failed.contains(&"spec phases match the host's phase marks".to_owned()),
        "{failed:?}"
    );
    // A spec entry without its at, or with an at the host never marked.
    for at in [json!(null), json!(6_001.0)] {
        let (m, mut s, c) = passing_inputs();
        s["phases"][1]["at"] = at.clone();
        let failed = failing(&gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0)));
        assert_eq!(failed, ["spec phases match the host's phase marks"], "{at}");
    }
}

/// Each input the review of 15b7acc found (or could construct) passing now fails.
#[test]
fn inputs_that_passed_review_15b7acc_now_fail() {
    let (m, s, c) = passing_inputs();
    assert_eq!(
        (m.churn.ticks, m.churn.largest_batch, m.churn.batches),
        (630, 14, 630),
        "the churn counts come from the events"
    );
    assert!(gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0)).pass);
    // Any churn number the log gives, changed in the report: refused by the rebuild.
    let churn: [Breach; 5] = [
        ("largest batch", &|m| m.churn.largest_batch = 9_999),
        ("ticks", &|m| m.churn.ticks += 1),
        ("batched cards", &|m| m.churn.batched_cards -= 1),
        ("observed batch window", &|m| {
            m.churn.batch_window_median_ms = 40.0
        }),
        ("churn state", &|m| m.churn.on = false),
    ];
    for (what, breach) in churn {
        let (mut m, s, c) = passing_inputs();
        breach(&mut m);
        let failed = failing(&gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0)));
        assert!(
            failed.contains(&"host metrics match their event log".to_owned()),
            "{what}: {failed:?}"
        );
    }
    // A configured batch window the log does not show (configuration is not in the log).
    let (mut m, s, c) = passing_inputs();
    m.churn.batch_ms = 50;
    assert_eq!(
        failing(&gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0))),
        ["workload: 30 machines, 10,000 cards, 5% churn per second"]
    );
}

/// The CLI refuses a report whose summaries contradict its log, end to end through files.
#[test]
fn the_gate_cli_refuses_a_tampered_report() {
    let dir = std::env::temp_dir().join(format!("goat2-parity-mesh30-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut m, s, c) = passing_inputs();
    let path = |name: &str| dir.join(name).display().to_string();
    std::fs::write(path("spec.json"), serde_json::to_string(&s).unwrap()).unwrap();
    std::fs::write(path("cpu.json"), serde_json::to_string(&c).unwrap()).unwrap();
    let run = |metrics: &str| {
        let args = [
            "gate",
            "--out",
            &path("out"),
            "--metrics",
            metrics,
            "--spec",
            &path("spec.json"),
            "--cpu",
            &path("cpu.json"),
            "--spec-exit",
            "0",
        ]
        .map(str::to_owned);
        super::main_with_args(&args).unwrap()
    };
    std::fs::write(path("clean.json"), serde_json::to_string(&m).unwrap()).unwrap();
    assert_eq!(
        run(&path("clean.json")),
        0,
        "the clean report passes through the CLI"
    );
    m.churn.largest_batch = 9_999;
    std::fs::write(path("tampered.json"), serde_json::to_string(&m).unwrap()).unwrap();
    assert_eq!(run(&path("tampered.json")), 1);
    let result = std::fs::read_to_string(dir.join("out").join("RESULT.md")).unwrap();
    assert!(
        result.contains("| host metrics match their event log | FAIL |"),
        "{result}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What lane D's own audit of the gate's inputs found still taken on trust before f3033e8.
#[test]
fn the_report_times_readiness_and_machine_count_come_from_the_log() {
    let failed = |m: &super::metrics::MetricsReport| {
        let (_, s, c) = passing_inputs();
        failing(&gate::evaluate(Some(m), Some(&s), Some(&c), Some(0)))
    };
    let log_gate = "host metrics match their event log".to_owned();
    // A "now" before the last event (it would shorten the last phase), a start after the first
    // event, a mark after "now".
    let times: [Breach; 3] = [
        ("now before the last event", &|m| m.now = 20_000.0),
        ("started after the first event", &|m| m.started_at = 1.0),
        ("mark after now", &|m| m.marks[6].at = 30_000.0),
    ];
    for (what, breach) in times {
        let (mut m, _, _) = passing_inputs();
        breach(&mut m);
        assert!(failed(&m).contains(&log_gate), "{what}: {:?}", failed(&m));
    }
    // Ready only as a flag, not in the log.
    let (mut m, _, _) = passing_inputs();
    let at = m
        .events
        .iter()
        .position(|e| matches!(&e.kind, EventKind::Control { action, .. } if action == "ready"));
    m.events.remove(at.unwrap());
    let rebuilt = gate::rebuild(
        &Metrics::from_log(m.events.clone(), m.marks.clone(), 0, m.churn.clone()).report(
            m.started_at,
            m.now,
            true,
            world_report(),
        ),
    )
    .unwrap();
    assert_eq!(
        failed(&rebuilt),
        ["workload: 30 machines, 10,000 cards, 5% churn per second"]
    );
    // Fewer machine reports than 30 machines give (the same changes in a third of the reports).
    let (m, _, _) = passing_inputs();
    let mut events: Vec<_> = m
        .events
        .iter()
        .filter(|e| !matches!(e.kind, EventKind::ChurnTick { .. }))
        .cloned()
        .collect();
    let ticks: Vec<_> = m
        .events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::ChurnTick { .. }))
        .collect();
    for three in ticks.chunks(3) {
        let changes = three
            .iter()
            .flat_map(|e| match &e.kind {
                EventKind::ChurnTick { changes } => changes.clone(),
                _ => Vec::new(),
            })
            .collect();
        events.push(super::metrics::Event {
            at: three[0].at,
            conn: None,
            kind: EventKind::ChurnTick { changes },
        });
    }
    events.sort_by(|a, b| a.at.total_cmp(&b.at));
    let few = Metrics::from_log(events, m.marks.clone(), 0, m.churn.clone()).report(
        m.started_at,
        m.now,
        true,
        world_report(),
    );
    assert_eq!(
        failed(&few),
        ["workload: 30 machines, 10,000 cards, 5% churn per second"]
    );
}

/// The review of 4e33965: a reported duration longer than the timestamps lowered the percentage.
#[test]
fn the_cpu_gate_divides_by_the_window_timestamps() {
    let cpu_gate = gate::cpu_gate_name();
    let run = |c: &super::cpu::CpuReport| {
        let (m, s, _) = passing_inputs();
        failing(&gate::evaluate(Some(&m), Some(&s), Some(c), Some(0)))
    };
    // 0.1875 browser CPU-seconds over the 3.0 s the timestamps span is 6.25%; claiming 3.75 s
    // (and percentages that agree with 3.75 s) would make it 5.0%.
    let over = |seconds: f64, scale: f64| {
        let (_, _, mut c) = passing_inputs();
        let w = &mut c.windows[0];
        for p in &mut w.processes {
            p.cpu_seconds = if p.role == Role::Host { 0.0 } else { 0.09375 };
        }
        w.seconds = seconds;
        (
            w.cpu_percent,
            w.renderer_cpu_percent,
            w.browser_cpu_percent,
            w.host_cpu_percent,
        ) = (6.25 * scale, 3.125 * scale, 3.125 * scale, 0.0);
        c
    };
    assert_eq!(
        run(&over(3.75, 0.8)),
        std::slice::from_ref(&cpu_gate),
        "the reviewer's probe"
    );
    assert_eq!(
        run(&over(3.0, 1.0)),
        std::slice::from_ref(&cpu_gate),
        "6.25% is over budget"
    );
    // A reported duration off by more than 50 ms is refused even when under budget.
    let (_, _, mut c) = passing_inputs();
    c.windows[0].seconds = 3.1;
    assert_eq!(run(&c), [cpu_gate]);
    // The clean window passes.
    let (m, s, c) = passing_inputs();
    assert!(gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0)).pass);
}

/// Lane F's spec (goat2 2b469419404) also times the page's first task after the window shows or
/// the focus burst starts: a 37-46 ms return freeze the key press missed. Required on return and
/// focus, at most 16 ms; optional elsewhere but gated where reported.
#[test]
fn the_first_task_after_return_and_focus_is_gated() {
    let run = |s: &serde_json::Value| {
        let (m, _, c) = passing_inputs();
        failing(&gate::evaluate(Some(&m), Some(s), Some(&c), Some(0)))
    };
    // A slow first task on return fails even with a fast key press.
    let (_, mut s, _) = passing_inputs();
    s["phases"][2]["firstTaskMs"] = json!(37.0);
    assert_eq!(run(&s), ["first task <= 16 ms in return"]);
    // Missing on focus, negative on return.
    let (_, mut s, _) = passing_inputs();
    s["phases"][3]
        .as_object_mut()
        .unwrap()
        .remove("firstTaskMs");
    s["phases"][2]["firstTaskMs"] = json!(-1.0);
    assert_eq!(
        run(&s),
        [
            "first task <= 16 ms in return",
            "first task <= 16 ms in focus"
        ]
    );
    // Reported in another phase over budget.
    let (_, mut s, _) = passing_inputs();
    s["phases"][4]["firstTaskMs"] = json!(20.0);
    assert_eq!(run(&s), ["spec phase drop"]);
    // Exactly 16 ms passes.
    let (_, mut s, _) = passing_inputs();
    s["phases"][2]["firstTaskMs"] = json!(16.0);
    assert!(run(&s).is_empty());
    // Review of e4669b0: an explicit null where the field is optional is malformed, not absent.
    let (_, mut s, _) = passing_inputs();
    s["phases"][4]["firstTaskMs"] = json!(null);
    assert_eq!(run(&s), ["spec phase drop"]);
    // ...and a delay reported in boot (a phase the gate otherwise leaves alone) is checked too.
    for bad in [json!(20.0), json!("3"), json!(null), json!(-1.0)] {
        let (_, mut s, _) = passing_inputs();
        s["phases"][0]["firstTaskMs"] = bad.clone();
        assert_eq!(
            run(&s),
            ["delays reported outside the gated phases"],
            "boot firstTaskMs {bad}"
        );
    }
    let (_, mut s, _) = passing_inputs();
    s["phases"][0]["notificationReevalMs"] = json!(4.0);
    assert!(run(&s).is_empty(), "a valid delay in boot passes");
}

/// Lane F's first real run: the fake host's own CPU (about 2%) pushed the total over 5%. Phase 1
/// gates the browser's processes only; the fake host is still sampled and named, not gated.
#[test]
fn the_cpu_gate_counts_the_browser_and_not_the_fake_host() {
    let cpu_gate = gate::cpu_gate_name();
    let with = |browser: f64, host: f64| {
        let (m, s, mut c) = passing_inputs();
        let w = &mut c.windows[0];
        for p in &mut w.processes {
            p.cpu_seconds = if p.role == Role::Host { host } else { browser };
        }
        // Two browser processes and the host over the 3.0 s window.
        let pct = |x: f64| x / 3.0 * 100.0;
        (
            w.cpu_percent,
            w.renderer_cpu_percent,
            w.browser_cpu_percent,
            w.host_cpu_percent,
        ) = (
            pct(2.0 * browser + host),
            pct(browser),
            pct(browser),
            pct(host),
        );
        failing(&gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0)))
    };
    // Browser 4.0%, fake host 3.0%: 7.0% in all, and it passes.
    assert!(with(0.06, 0.09).is_empty());
    // Browser 5.4% with an idle host fails.
    assert_eq!(with(0.081, 0.0), std::slice::from_ref(&cpu_gate));
    // A host process that is not sampled still fails, whatever the shares.
    let (m, s, mut c) = passing_inputs();
    c.windows[0].processes.retain(|p| p.role != Role::Host);
    c.windows[0].host_cpu_percent = 0.0;
    c.windows[0].cpu_percent = 1.0;
    assert_eq!(
        failing(&gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0))),
        [cpu_gate]
    );
}

/// Rebuild a report from events changed by f (the same host report code, so it is consistent).
fn relogged(f: &dyn Fn(&mut Vec<super::metrics::Event>)) -> super::metrics::MetricsReport {
    let (m, _, _) = passing_inputs();
    let mut events = m.events.clone();
    f(&mut events);
    events.sort_by(|a, b| a.at.total_cmp(&b.at));
    Metrics::from_log(events, m.marks.clone(), 0, m.churn.clone()).report(
        m.started_at,
        m.now,
        true,
        world_report(),
    )
}

/// The review of 4469619: churn published but not delivered to the measured client.
#[test]
fn the_churn_must_reach_every_subscribed_connection() {
    let workload = "workload: 30 machines, 10,000 cards, 5% churn per second".to_owned();
    let run = |m: &super::metrics::MetricsReport| {
        let (_, s, c) = passing_inputs();
        assert!(
            gate::rebuild(m).is_ok(),
            "the probe is consistent with its log"
        );
        failing(&gate::evaluate(Some(m), Some(&s), Some(&c), Some(0)))
    };
    // The reviewer's probe: the hidden window keeps its churn and batches, but the client gets
    // one live push of 14 cards instead of 90.
    let starved = relogged(&|events| {
        let mut kept = false;
        events.retain(|e| {
            let in_hidden = (6_000.0..9_000.0).contains(&e.at);
            let live = matches!(e.kind, EventKind::Sent { live: true, .. });
            if in_hidden && live {
                let keep = !kept;
                kept = true;
                keep
            } else {
                true
            }
        });
    });
    assert_eq!(run(&starved), std::slice::from_ref(&workload));
    // A second connection that subscribed at boot and is never sent any churn.
    let second = relogged(&|events| {
        events.push(super::metrics::Event {
            at: 2.0,
            conn: Some(9),
            kind: EventKind::Connect,
        });
        events.push(super::metrics::Event {
            at: 3_004.0,
            conn: Some(9),
            kind: EventKind::SubscribeCards {
                sub_id: "c2".into(),
                after: None,
                answer: "full".into(),
                reset_reason: None,
            },
        });
    });
    assert_eq!(run(&second), std::slice::from_ref(&workload));
    // No connection subscribed through the windows at all.
    let nobody = relogged(&|events| {
        events.retain(|e| !matches!(e.kind, EventKind::Connect));
    });
    assert!(run(&nobody).contains(&workload), "{:?}", run(&nobody));
}

/// The public gate is the rebuild followed by the rule gates: for the clean report and for
/// consistent event-level variants, evaluate gives evaluate_verified's gates on the rebuilt
/// report plus a passing "host metrics match their event log".
#[test]
fn evaluate_is_the_rebuild_then_the_rule_gates() {
    let (m, s, c) = passing_inputs();
    let variants = [
        m.clone(),
        relogged(&|events| events.retain(|e| !matches!(e.kind, EventKind::CatchUp { .. }))),
        relogged(&|events| {
            events.retain(|e| {
                !(e.at >= 12_000.0
                    && e.at < 15_000.0
                    && matches!(e.kind, EventKind::ChurnTick { .. }))
            })
        }),
    ];
    for v in variants {
        let public = gate::evaluate(Some(&v), Some(&s), Some(&c), Some(0));
        let rebuilt = gate::rebuild(&v).unwrap();
        let rules = gate::evaluate_verified(Some(&rebuilt), Some(&s), Some(&c), Some(0));
        let mut without_log_gate = public.gates.clone();
        let log_gate = without_log_gate.remove(1);
        assert_eq!(log_gate.name, "host metrics match their event log");
        assert!(log_gate.pass);
        assert_eq!(without_log_gate, rules.gates);
        assert_eq!(public.pass, rules.pass);
    }
}

/// The review of 1f07284: a catch-up must resume from the cursor the client was last given.
#[test]
fn a_catch_up_must_resume_from_the_delivered_cursor() {
    let overflow =
        "overflow: caught up in place from the cursor, no cards_reset, no disconnect".to_owned();
    let run = |m: &super::metrics::MetricsReport| {
        let (_, s, c) = passing_inputs();
        assert!(
            gate::rebuild(m).is_ok(),
            "the probe is consistent with its log"
        );
        failing(&gate::evaluate(Some(m), Some(&s), Some(&c), Some(0)))
    };
    let shift = |f: &dyn Fn(&mut Option<CardCursor>)| {
        relogged(&|events| {
            for e in events.iter_mut() {
                if let EventKind::CatchUp { after, .. } = &mut e.kind {
                    f(after);
                }
            }
        })
    };
    // The reviewer's probe: the catch-up starts one card past what the client got.
    let ahead = shift(&|after| after.as_mut().unwrap().card_seq += 1);
    assert_eq!(ahead.totals.catch_up_cursor_mismatches, 1);
    assert_eq!(run(&ahead), std::slice::from_ref(&overflow));
    // Starting from nothing although a cursor was delivered (it would resend everything).
    assert_eq!(
        run(&shift(&|after| *after = None)),
        std::slice::from_ref(&overflow)
    );
    // The clean log: the catch-up starts exactly at the delivered cursor.
    let (m, _, _) = passing_inputs();
    assert_eq!(m.totals.catch_up_cursor_mismatches, 0);
}

/// The review of 46a4224: a drop must really reconnect and resume from the delivered cursor, and
/// a catch-up must send exactly the changed cards, once each, at their latest cardSeq, in one push.
#[test]
fn drops_reconnect_and_catch_ups_are_exact() {
    let (_, s, c) = passing_inputs();
    let run = |m: &super::metrics::MetricsReport| {
        assert!(
            gate::rebuild(m).is_ok(),
            "the probe is consistent with its log"
        );
        failing(&gate::evaluate(Some(m), Some(&s), Some(&c), Some(0)))
    };
    let drop_gate = "drop: reconnect resumes by cursor, no cards_reset".to_owned();
    let overflow_gate =
        "overflow: caught up in place from the cursor, no cards_reset, no disconnect".to_owned();
    // The clean run: the drop closed connection 1 and connection 2 resumed from its cursor.
    let (m, _, _) = passing_inputs();
    assert!(gate::evaluate(Some(&m), Some(&s), Some(&c), Some(0)).pass);
    assert_eq!(
        (
            m.totals.catch_up_content_mismatches,
            m.totals.catch_up_unbatched
        ),
        (0, 0)
    );
    // The reviewer's probe: the drop-phase resubscribe on the original connection, no close and
    // no new connection.
    let no_drop = relogged(&|events| {
        events.retain(|e| {
            !(matches!(e.kind, EventKind::Close { .. } | EventKind::Connect) && e.conn == Some(2)
                || matches!(&e.kind, EventKind::Close { reason } if reason == "drop"))
        });
        for e in events.iter_mut() {
            if e.conn == Some(2) {
                e.conn = Some(1);
            }
        }
    });
    assert!(run(&no_drop).contains(&drop_gate), "{:?}", run(&no_drop));
    // A real reconnect that resumes from an older cursor than the one delivered.
    let stale = relogged(&|events| {
        for e in events.iter_mut() {
            if let (Some(2), EventKind::SubscribeCards { after: Some(a), .. }) =
                (e.conn, &mut e.kind)
            {
                a.card_seq -= 1;
            }
        }
    });
    assert!(run(&stale).contains(&drop_gate), "{:?}", run(&stale));
    // Catch-ups that do not send exactly what they owe, or not in one push of their own.
    let catch_up = |f: &dyn Fn(&mut Vec<super::metrics::CardChange>, &mut u64)| {
        relogged(&|events| {
            let mut sent_index = None;
            for (i, e) in events.iter_mut().enumerate() {
                if let EventKind::CatchUp { cards, frames, .. } = &mut e.kind {
                    f(cards, frames);
                    sent_index = Some((i - 1, cards.len() as u64, *frames));
                }
            }
            // Keep the push before it consistent, so only the catch-up's content is wrong.
            if let Some((i, n, frames)) = sent_index
                && let EventKind::Sent {
                    frames: f, cards, ..
                } = &mut events[i].kind
            {
                (*f, *cards) = (frames, n);
            }
        })
    };
    let probes: [(&str, super::metrics::MetricsReport); 4] = [
        (
            "a changed card missing",
            catch_up(&|cards, frames| {
                cards.pop();
                *frames -= 1;
            }),
        ),
        (
            "a card sent twice",
            catch_up(&|cards, frames| {
                cards.push(cards[0].clone());
                *frames += 1;
            }),
        ),
        (
            "a card at a stale cardSeq",
            catch_up(&|cards, _| cards[0].seq -= 1),
        ),
        (
            "an unchanged card added",
            catch_up(&|cards, frames| {
                cards.push(super::metrics::CardChange {
                    id: "card-99999".into(),
                    seq: 1,
                });
                *frames += 1;
            }),
        ),
    ];
    for (what, m) in &probes {
        assert!(m.totals.catch_up_content_mismatches > 0, "{what}");
        assert_eq!(run(m), std::slice::from_ref(&overflow_gate), "{what}");
    }
    // Not one push: the catch-up's own push missing, or its frames split over two pushes.
    let unbatched = relogged(&|events| {
        let i = events
            .iter()
            .position(|e| matches!(e.kind, EventKind::CatchUp { .. }))
            .unwrap();
        events.remove(i - 1);
    });
    assert!(unbatched.totals.catch_up_unbatched > 0);
    assert_eq!(run(&unbatched), std::slice::from_ref(&overflow_gate));
    let split = catch_up(&|_, frames| *frames += 1);
    assert!(split.totals.catch_up_unbatched > 0);
    assert_eq!(run(&split), [overflow_gate]);
}

/// The confirmation of 8ec8165: a catch-up whose cursor lags behind changes already logged must
/// fail (it would skip them), however its cards and push agree with that lagging cursor.
#[test]
fn a_catch_up_cannot_answer_from_a_lagging_cursor() {
    let (_, s, c) = passing_inputs();
    let overflow =
        "overflow: caught up in place from the cursor, no cards_reset, no disconnect".to_owned();
    let run = |m: &super::metrics::MetricsReport| {
        assert!(
            gate::rebuild(m).is_ok(),
            "the probe is consistent with its log"
        );
        failing(&gate::evaluate(Some(m), Some(&s), Some(&c), Some(0)))
    };
    // The catch-up claims it is current at the delivered cursor and sends nothing: one frame
    // (cards_caught_up), its push consistent with that.
    let lagging = |snapshot_too: bool| {
        relogged(&|events| {
            let mut sent_at = None;
            for (i, e) in events.iter_mut().enumerate() {
                match &mut e.kind {
                    EventKind::CatchUpSnapshot { cursor, .. } if snapshot_too => {
                        cursor.card_seq -= 14 * 90;
                    }
                    EventKind::CatchUp {
                        after,
                        cursor,
                        cards,
                        frames,
                        ..
                    } => {
                        *cursor = after.clone().unwrap();
                        cards.clear();
                        *frames = 1;
                        sent_at = Some(i - 1);
                    }
                    _ => {}
                }
            }
            if let Some(i) = sent_at
                && let EventKind::Sent { frames, cards, .. } = &mut events[i].kind
            {
                (*frames, *cards) = (1, 0);
            }
        })
    };
    for snapshot_too in [false, true] {
        let m = lagging(snapshot_too);
        assert!(m.totals.catch_up_content_mismatches > 0, "{snapshot_too}");
        assert_eq!(run(&m), std::slice::from_ref(&overflow), "{snapshot_too}");
    }
    // A catch-up with no snapshot logged for it.
    let unsnapped =
        relogged(&|events| events.retain(|e| !matches!(e.kind, EventKind::CatchUpSnapshot { .. })));
    assert_eq!(run(&unsnapped), [overflow]);
}
