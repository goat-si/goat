//! Rules and decisions against v1 cases (ThreadSettlementService.ts, Orchestrator.ts thread
//! commands, client-runtime threadSettled.ts at `916b5ccc1b2`).

use goat2_contracts::{
    ChildCounts, EngineConfig, Epoch, Fold, FollowUpMode, InputId, InputMode, InputSource,
    ModelSelection, NeedsYou, QueuedInput, RequestId, RequestKind, RequestOpened, RuntimeMode,
    SettledOverride, ThreadCard, ThreadCreated, ThreadId, ThreadKind, ThreadStatus,
};

use super::rules::{self, CardTimes, DAY_MS, format_ms};
use super::{ActorFacts, OrganizeOp, decide};

const NOW: i64 = 1_800_000_000_000;

fn at(ms: i64) -> String {
    format_ms(ms)
}

fn thread(kind: ThreadKind) -> (ThreadCard, Fold) {
    let created = ThreadCreated {
        kind,
        title: "t".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        engine: EngineConfig {
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
    };
    goat2_thread_store::fold::initial(
        &ThreadId::from("t1"),
        &created,
        &Epoch::from("e"),
        1,
        &at(NOW - 1_000),
    )
}

fn card() -> ThreadCard {
    thread(ThreadKind::User).0
}

fn request(kind: RequestKind) -> RequestOpened {
    RequestOpened {
        computer_use_app: None,
        request_id: RequestId::from(format!("{kind:?}").as_str()),
        run_id: None,
        item_id: None,
        kind,
        summary: "?".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        opened_at: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    }
}

fn queued(id: &str, source: InputSource) -> QueuedInput {
    QueuedInput {
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::from(id),
        text: "x".into(),
        mode: InputMode::Followup,
        source,
        attachments: Vec::new(),
    }
}

fn snoozed(card: &mut ThreadCard, until: i64, since: i64) {
    card.snoozed_until = Some(at(until));
    card.snoozed_at = Some(at(since));
}

fn needs(card: &mut ThreadCard, kind: RequestKind) {
    card.needs_you = Some(NeedsYou {
        kind,
        summary: "?".into(),
    });
    card.status = ThreadStatus::NeedsYou;
}

#[test]
fn snooze_holds_until_its_time() {
    let mut c = card();
    let t = CardTimes::default();
    assert!(!rules::is_snoozed(&c, &t, NOW));
    snoozed(&mut c, NOW + 60_000, NOW - 1_000);
    assert!(rules::is_snoozed(&c, &t, NOW));
    // v1 :195: at or after the wake time the thread is awake; the snooze stays stored.
    assert!(!rules::is_snoozed(&c, &t, NOW + 60_000));
    c.snoozed_until = Some("not a time".into());
    assert!(!rules::is_snoozed(&c, &t, NOW));
}

#[test]
fn an_approval_wakes_a_snoozed_thread_early_and_it_sleeps_again_after() {
    let mut c = card();
    snoozed(&mut c, NOW + 60_000, NOW - 1_000);
    for kind in [
        RequestKind::Approval,
        RequestKind::Signin,
        RequestKind::Decision,
        RequestKind::Resend,
    ] {
        let mut woke = c.clone();
        needs(&mut woke, kind.clone());
        assert!(
            !rules::is_snoozed(&woke, &CardTimes::default(), NOW),
            "{kind:?}"
        );
        assert!(!super::effective_snoozed(&woke, NOW), "{kind:?}");
    }
    // Answered: the stored snooze holds again.
    assert!(super::effective_snoozed(&c, NOW));
}

#[test]
fn a_question_wakes_only_when_asked_after_the_snooze() {
    let mut c = card();
    snoozed(&mut c, NOW + 60_000, NOW - 1_000);
    needs(&mut c, RequestKind::Question);
    let asked = |ms| CardTimes {
        needs_you_at: Some(ms),
        ..CardTimes::default()
    };
    // threadSettled.ts:98-106: snoozing an open question means "ask me later".
    assert!(rules::is_snoozed(&c, &asked(NOW - 2_000), NOW));
    assert!(rules::is_snoozed(&c, &asked(NOW - 1_000), NOW));
    assert!(!rules::is_snoozed(&c, &asked(NOW - 500), NOW));
    // Missing timestamps keep the request visible.
    assert!(!rules::is_snoozed(&c, &CardTimes::default(), NOW));
}

#[test]
fn a_failure_wakes_only_when_it_finished_after_the_snooze() {
    let mut c = card();
    snoozed(&mut c, NOW + 60_000, NOW - 1_000);
    c.status = ThreadStatus::Failed;
    let finished = |ms| CardTimes {
        last_run_finished_at: Some(ms),
        ..CardTimes::default()
    };
    assert!(rules::is_snoozed(&c, &finished(NOW - 2_000), NOW));
    assert!(!rules::is_snoozed(&c, &finished(NOW - 500), NOW));
    // v1 :208-211: an unknown finish time does not wake; a missing snoozedAt does.
    assert!(rules::is_snoozed(&c, &CardTimes::default(), NOW));
    c.snoozed_at = None;
    assert!(!rules::is_snoozed(&c, &CardTimes::default(), NOW));
}

#[test]
fn auto_settle_candidates_follow_v1() {
    let t = CardTimes::default();
    let base = card();
    assert!(rules::is_auto_settlement_candidate(&base, &t, NOW));
    let mut cases: Vec<(&str, ThreadCard)> = Vec::new();
    let mut c = base.clone();
    c.archived_at = Some(at(NOW));
    cases.push(("archived", c));
    let mut c = base.clone();
    c.settled_override = Some(SettledOverride::Active);
    cases.push(("override", c));
    let mut c = base.clone();
    c.pinned_at = Some(at(NOW));
    cases.push(("pinned", c));
    let mut c = base.clone();
    c.auto_settle_disabled_at = Some(at(NOW));
    cases.push(("auto-settle off", c));
    let mut c = base.clone();
    needs(&mut c, RequestKind::Question);
    cases.push(("request", c));
    for status in [ThreadStatus::Running, ThreadStatus::Queued] {
        let mut c = base.clone();
        c.status = status;
        cases.push(("busy", c));
    }
    let mut c = base.clone();
    c.children = ChildCounts {
        running: 1,
        total: 1,
        ..Default::default()
    };
    cases.push(("running child", c));
    let mut c = base.clone();
    snoozed(&mut c, NOW + 1, NOW - 1);
    cases.push(("snoozed", c));
    cases.push(("bot", thread(ThreadKind::Bot).0));
    for (what, c) in cases {
        assert!(!rules::is_auto_settlement_candidate(&c, &t, NOW), "{what}");
    }
    let mut failed = base;
    failed.status = ThreadStatus::Failed;
    assert!(rules::is_auto_settlement_candidate(&failed, &t, NOW));
}

#[test]
fn inactivity_settles_at_the_last_activity_or_wake() {
    let t = CardTimes::default();
    let after = Some(7 * DAY_MS);
    let mut c = card();
    c.updated_at = at(NOW - 8 * DAY_MS);
    assert_eq!(
        rules::resolve_auto_settlement_at(&c, &t, NOW, after),
        Some(NOW - 8 * DAY_MS)
    );
    assert_eq!(rules::resolve_auto_settlement_at(&c, &t, NOW, None), None);
    c.updated_at = at(NOW - 6 * DAY_MS);
    assert_eq!(rules::resolve_auto_settlement_at(&c, &t, NOW, after), None);
    // A snooze that ran out restarts the clock at its wake (v1 :263-267).
    c.updated_at = at(NOW - 20 * DAY_MS);
    snoozed(&mut c, NOW - 2 * DAY_MS, NOW - 20 * DAY_MS);
    assert_eq!(rules::resolve_auto_settlement_at(&c, &t, NOW, after), None);
    let woke = CardTimes {
        last_snooze_wake_at: Some(NOW - 3 * DAY_MS),
        last_activity_at: Some(NOW - 30 * DAY_MS),
        ..CardTimes::default()
    };
    c.snoozed_until = None;
    assert_eq!(
        rules::resolve_auto_settlement_at(&c, &woke, NOW, after),
        None
    );
}

#[test]
fn settlement_admission_matches_v1_wording_and_order() {
    let q = request(RequestKind::Question);
    let a = request(RequestKind::Approval);
    let user = queued("u", InputSource::User);
    // A child's result and an engine continuation are automatic; a parent's thread.send
    // (source System) is an explicit message like a person's.
    let auto = queued(
        "c",
        InputSource::Child {
            thread_id: ThreadId::from("child"),
        },
    );
    let continuation = queued("k", InputSource::System);
    let parent = queued("p", InputSource::System);
    let continuations = vec![continuation.input_id.clone()];
    let blocker = |r: &[RequestOpened], running, p: &[QueuedInput]| {
        rules::settlement_admission(r, running, p, &continuations, &[]).blocker
    };
    assert_eq!(
        blocker(std::slice::from_ref(&a), true, std::slice::from_ref(&user)),
        Some("is waiting on an approval or question. Answer it before settling.")
    );
    assert_eq!(
        blocker(std::slice::from_ref(&q), true, std::slice::from_ref(&user)),
        Some("is still running. Stop it before settling.")
    );
    assert_eq!(
        blocker(&[], false, &[user.clone(), auto.clone()]),
        Some("has a queued message. Send it or remove it from the queue before settling.")
    );
    assert_eq!(
        blocker(&[], false, std::slice::from_ref(&parent)),
        Some("has a queued message. Send it or remove it from the queue before settling.")
    );
    let ok = rules::settlement_admission(
        std::slice::from_ref(&q),
        false,
        &[auto.clone(), continuation.clone()],
        &continuations,
        &[],
    );
    assert_eq!(ok.blocker, None);
    assert_eq!(ok.cancel_requests, vec![q.request_id]);
    assert_eq!(ok.cancel_inputs, vec![auto.input_id, continuation.input_id]);
}

fn facts() -> ActorFacts {
    ActorFacts::default()
}

#[test]
fn settle_clears_pin_and_snooze_and_keeps_an_earlier_settle_time() {
    let (mut c, f) = thread(ThreadKind::User);
    c.pinned_at = Some(at(NOW - 5));
    c.pin_order_key = Some("a0".into());
    snoozed(&mut c, NOW + 60_000, NOW - 10);
    let plan = decide(
        &OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
        &c,
        &f,
        &facts(),
        NOW,
    )
    .unwrap();
    let change = plan.change.unwrap();
    assert_eq!(
        change.settled_override,
        Some(Some(SettledOverride::Settled))
    );
    assert_eq!(change.settled_at, Some(Some(at(NOW))));
    assert_eq!(change.pinned_at, Some(None));
    assert_eq!(change.pin_order_key, Some(None));
    assert_eq!(change.snoozed_until, Some(None));
    assert_eq!(change.snoozed_at, Some(None));
    // Settling a settled thread changes nothing (v1 keeps settledAt and updatedAt).
    let mut settled = thread(ThreadKind::User).0;
    settled.settled_override = Some(SettledOverride::Settled);
    settled.settled_at = Some(at(NOW - 100));
    let again = decide(
        &OrganizeOp::Settle {
            settled_at: Some(at(NOW - 50)),
            expected_latest_run_id: None,
        },
        &settled,
        &f,
        &facts(),
        NOW,
    )
    .unwrap();
    assert_eq!(again.change, None);
}

#[test]
fn actions_are_refused_as_v1_refuses_them() {
    let (c, f) = thread(ThreadKind::User);
    let msg = |op: OrganizeOp, c: &ThreadCard, f: &Fold, facts: &ActorFacts| {
        decide(&op, c, f, facts, NOW).unwrap_err().message
    };
    let mut archived = c.clone();
    archived.archived_at = Some(at(NOW));
    for op in [
        OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
        OrganizeOp::Unsettle,
        OrganizeOp::Snooze {
            snoozed_until: at(NOW + 1_000),
        },
        OrganizeOp::Unsnooze,
        OrganizeOp::SetAutoSettle { enabled: false },
    ] {
        assert_eq!(msg(op, &archived, &f, &facts()), "Thread t1 is archived.");
    }
    assert_eq!(
        msg(
            OrganizeOp::Snooze {
                snoozed_until: at(NOW)
            },
            &c,
            &f,
            &facts()
        ),
        format!(
            "Thread t1 snooze wake time {} is not in the future.",
            at(NOW)
        )
    );
    let mut with_approval = f.clone();
    with_approval
        .open_requests
        .push(request(RequestKind::Approval));
    assert_eq!(
        msg(
            OrganizeOp::Snooze {
                snoozed_until: at(NOW + 1_000)
            },
            &c,
            &with_approval,
            &facts()
        ),
        "Thread t1 has a pending approval and cannot be snoozed."
    );
    let queued_user = ActorFacts {
        running: false,
        pending: vec![queued("u", InputSource::User)],
        automatic: Vec::new(),
        latest_run_id: None,
        engine_requests: Vec::new(),
    };
    assert_eq!(
        msg(
            OrganizeOp::Snooze {
                snoozed_until: at(NOW + 1_000)
            },
            &c,
            &f,
            &queued_user
        ),
        "Thread t1 has a queued run and cannot be snoozed."
    );
    let running = ActorFacts {
        running: true,
        pending: Vec::new(),
        automatic: Vec::new(),
        latest_run_id: None,
        engine_requests: Vec::new(),
    };
    assert_eq!(
        msg(
            OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
            &c,
            &f,
            &running
        ),
        "Thread t1 is still running. Stop it before settling."
    );
    // A snooze while running is allowed (v1 has no running check for snooze).
    assert!(
        decide(
            &OrganizeOp::Snooze {
                snoozed_until: at(NOW + 1_000)
            },
            &c,
            &f,
            &running,
            NOW
        )
        .is_ok()
    );
}

#[test]
fn auto_settle_yields_to_changes_a_person_and_eligibility() {
    use super::decide_auto_settle as auto;
    let mut c = card();
    let snapshot = crate::store::card_cursor(&c);
    let change = auto(&c, &snapshot, NOW - 10, NOW).unwrap();
    assert_eq!(change.settled_at, Some(Some(at(NOW - 10))));
    assert_eq!(
        change.settled_override,
        Some(Some(SettledOverride::Settled))
    );
    // Any later line, even in the same millisecond, makes the snapshot stale.
    c.applied_seq += 1;
    assert_eq!(
        auto(&c, &snapshot, NOW - 10, NOW).unwrap_err().message,
        "Thread t1 changed before automatic settlement."
    );
    // A thread deleted and made again under the same id at the same seq is another thread.
    let mut remade = card();
    remade.epoch = Epoch::from("e2");
    assert_eq!(remade.applied_seq, snapshot.seq);
    assert!(auto(&remade, &snapshot, NOW - 10, NOW).is_err());
    // A person's choice wins.
    let mut active = card();
    active.settled_override = Some(SettledOverride::Active);
    assert!(auto(&active, &crate::store::card_cursor(&active), NOW - 10, NOW).is_err());
    // Not a candidate: nothing is withdrawn or written. An open question stays open.
    let mut asking = card();
    needs(&mut asking, RequestKind::Question);
    let mut bot = thread(ThreadKind::Bot).0;
    bot.updated_at = at(NOW - 1);
    let mut off = card();
    off.auto_settle_disabled_at = Some(at(NOW - 5));
    for (what, c) in [("question", asking), ("bot", bot), ("switched off", off)] {
        assert_eq!(
            auto(&c, &crate::store::card_cursor(&c), NOW - 10, NOW)
                .unwrap_err()
                .message,
            "Thread t1 is not a candidate for automatic settlement.",
            "{what}"
        );
    }
}

#[test]
fn unsettle_snooze_unsnooze_and_auto_settle_switch_write_only_changes() {
    let (mut c, f) = thread(ThreadKind::User);
    c.settled_override = Some(SettledOverride::Settled);
    c.settled_at = Some(at(NOW - 100));
    let change = decide(&OrganizeOp::Unsettle, &c, &f, &facts(), NOW)
        .unwrap()
        .change
        .unwrap();
    assert_eq!(change.settled_override, Some(Some(SettledOverride::Active)));
    assert_eq!(change.settled_at, Some(None));
    assert_eq!(change.unsettled_at, Some(Some(at(NOW))));
    c.settled_override = Some(SettledOverride::Active);
    c.settled_at = None;
    c.unsettled_at = Some(at(NOW - 1));
    assert_eq!(
        decide(&OrganizeOp::Unsettle, &c, &f, &facts(), NOW)
            .unwrap()
            .change,
        None
    );

    let change = decide(
        &OrganizeOp::Snooze {
            snoozed_until: "2030-01-15T09:00:00+09:00".into(),
        },
        &c,
        &f,
        &facts(),
        NOW,
    )
    .unwrap()
    .change
    .unwrap();
    assert_eq!(
        change.snoozed_until,
        Some(Some("2030-01-15T00:00:00.000Z".into()))
    );
    assert_eq!(change.snoozed_at, Some(Some(at(NOW))));
    assert_eq!(
        decide(&OrganizeOp::Unsnooze, &c, &f, &facts(), NOW)
            .unwrap()
            .change,
        None
    );

    let off = decide(
        &OrganizeOp::SetAutoSettle { enabled: false },
        &c,
        &f,
        &facts(),
        NOW,
    )
    .unwrap()
    .change
    .unwrap();
    assert_eq!(off.auto_settle_disabled_at, Some(Some(at(NOW))));
    c.auto_settle_disabled_at = Some(at(NOW - 5));
    assert_eq!(
        decide(
            &OrganizeOp::SetAutoSettle { enabled: false },
            &c,
            &f,
            &facts(),
            NOW
        )
        .unwrap()
        .change,
        None
    );
    let on = decide(
        &OrganizeOp::SetAutoSettle { enabled: true },
        &c,
        &f,
        &facts(),
        NOW,
    )
    .unwrap()
    .change
    .unwrap();
    assert_eq!(on.auto_settle_disabled_at, Some(None));
}
#[test]
fn an_accepted_message_unsettles_and_a_person_s_one_unsnoozes() {
    use super::on_input_accepted as accept;
    let plain = card();
    assert_eq!(accept(&plain, false, NOW), None);
    let mut settled = card();
    settled.settled_override = Some(SettledOverride::Settled);
    settled.settled_at = Some(at(NOW - 100));
    let change = accept(&settled, true, NOW).unwrap();
    assert_eq!(change.settled_override, Some(None));
    assert_eq!(change.settled_at, Some(None));
    assert_eq!(change.unsettled_at, Some(Some(at(NOW))));
    let mut active = card();
    active.settled_override = Some(SettledOverride::Active);
    active.unsettled_at = Some(at(NOW - 50));
    let change = accept(&active, false, NOW).unwrap();
    assert_eq!(change.settled_override, Some(None));
    assert_eq!(
        change.unsettled_at, None,
        "v1 keeps unsettledAt after an active override"
    );
    let mut snoozed = card();
    snoozed.snoozed_until = Some(at(NOW + 1_000));
    snoozed.snoozed_at = Some(at(NOW - 1));
    // A child's result or an engine continuation keeps the snooze (v1 automatic wakes).
    assert_eq!(accept(&snoozed, true, NOW), None);
    let change = accept(&snoozed, false, NOW).unwrap();
    assert_eq!(change.snoozed_until, Some(None));
    assert_eq!(change.snoozed_at, Some(None));
}
#[test]
fn pinning_brings_a_settled_thread_back_and_ends_its_snooze() {
    use super::pin_change as pin;
    let plain = card();
    let change = pin(&plain, Some("a0".into()), NOW).unwrap();
    assert_eq!(change.pinned_at, Some(Some(at(NOW))));
    assert_eq!(change.pin_order_key, Some(Some("a0".into())));
    assert_eq!(change.settled_override, None);
    // Already pinned, nothing else to change: no write (keeps its time and key).
    let mut pinned = card();
    pinned.pinned_at = Some(at(NOW - 5));
    assert_eq!(pin(&pinned, Some("b0".into()), NOW), None);
    // Already pinned but settled and snoozed (v1 promotes): only those change.
    let mut both = pinned.clone();
    both.settled_override = Some(SettledOverride::Settled);
    both.settled_at = Some(at(NOW - 100));
    snoozed(&mut both, NOW + 1_000, NOW - 10);
    let change = pin(&both, Some("b0".into()), NOW).unwrap();
    assert_eq!(change.pinned_at, None);
    assert_eq!(change.pin_order_key, None);
    assert_eq!(change.settled_override, Some(Some(SettledOverride::Active)));
    assert_eq!(change.settled_at, Some(None));
    assert_eq!(change.unsettled_at, Some(Some(at(NOW))));
    assert_eq!(change.snoozed_until, Some(None));
    assert_eq!(change.snoozed_at, Some(None));
}
#[test]
fn a_queued_parent_message_blocks_a_snooze_and_a_child_result_does_not() {
    let (c, f) = thread(ThreadKind::User);
    let snooze = OrganizeOp::Snooze {
        snoozed_until: at(NOW + 1_000),
    };
    let parent = ActorFacts {
        running: false,
        pending: vec![queued("p", InputSource::System)],
        automatic: Vec::new(),
        latest_run_id: None,
        engine_requests: Vec::new(),
    };
    assert_eq!(
        decide(&snooze, &c, &f, &parent, NOW).unwrap_err().message,
        "Thread t1 has a queued run and cannot be snoozed."
    );
    let continuation = ActorFacts {
        automatic: vec![InputId::from("p")],
        ..parent.clone()
    };
    assert!(decide(&snooze, &c, &f, &continuation, NOW).is_ok());
    let child = ActorFacts {
        running: false,
        pending: vec![queued(
            "c",
            InputSource::Child {
                thread_id: ThreadId::from("child"),
            },
        )],
        automatic: Vec::new(),
        latest_run_id: None,
        engine_requests: Vec::new(),
    };
    assert!(decide(&snooze, &c, &f, &child, NOW).is_ok());
}
#[test]
fn a_second_open_question_keeps_the_thread_visible() {
    let mut c = card();
    snoozed(&mut c, NOW + 60_000, NOW - 1_000);
    needs(&mut c, RequestKind::Question);
    let oldest_before = CardTimes {
        needs_you_at: Some(NOW - 2_000),
        ..CardTimes::default()
    };
    c.open_asks = 1;
    assert!(rules::is_snoozed(&c, &oldest_before, NOW));
    // needsYouAt is the oldest open ask: with two open, the newest may be after the snooze.
    c.open_asks = 2;
    assert!(!rules::is_snoozed(&c, &oldest_before, NOW));
}

#[test]
fn a_settle_naming_its_run_is_stale_while_anything_is_queued() {
    // v1 queues each message as a run (ThreadSettlementAdmission.ts:9-12, 27): a queued child
    // result (say on a held queue) or a person's queued message is newer than the named run.
    let (c, f) = thread(ThreadKind::User);
    let run = goat2_contracts::RunId::from("run_1");
    let named = OrganizeOp::Settle {
        settled_at: None,
        expected_latest_run_id: Some(run.clone()),
    };
    let child = ActorFacts {
        running: false,
        pending: vec![queued(
            "c",
            InputSource::Child {
                thread_id: ThreadId::from("child"),
            },
        )],
        automatic: Vec::new(),
        latest_run_id: Some(run.clone()),
        engine_requests: Vec::new(),
    };
    let stale = decide(&named, &c, &f, &child, NOW).unwrap_err();
    assert_eq!(stale.code.as_str(), "stale_run");
    assert_eq!(
        stale.message,
        "The thread received another run before settlement."
    );
    let person = ActorFacts {
        pending: vec![queued("u", InputSource::User)],
        ..child.clone()
    };
    assert_eq!(
        decide(&named, &c, &f, &person, NOW)
            .unwrap_err()
            .code
            .as_str(),
        "stale_run"
    );
    // Nothing queued: the named run is the latest and the settle goes through.
    let idle = ActorFacts {
        pending: Vec::new(),
        ..child.clone()
    };
    assert!(decide(&named, &c, &f, &idle, NOW).is_ok());
    // Without a named run, v1 drops the automatic input and settles.
    let unnamed = OrganizeOp::Settle {
        settled_at: None,
        expected_latest_run_id: None,
    };
    let plan = decide(&unnamed, &c, &f, &child, NOW).unwrap();
    assert_eq!(plan.cancel_inputs, vec![InputId::from("c")]);
}

#[test]
fn the_wake_tracker_keeps_the_newest_card_of_each_thread() {
    use super::timers::Wakes;
    let mut c = card();
    snoozed(&mut c, NOW + 1_000, NOW - 1_000);
    c.card_seq = 5;
    c.applied_seq = 10;
    let mut w = Wakes::default();
    w.update(std::sync::Arc::new(c.clone()));
    assert_eq!(w.next_due(), Some(NOW + 1_000));
    assert!(w.due(NOW).is_empty());
    assert_eq!(w.due(NOW + 1_000).len(), 1);
    // An older card (lower cardSeq) arriving late never replaces the newer one.
    let mut older = c.clone();
    older.card_seq = 4;
    older.snoozed_until = None;
    w.update(std::sync::Arc::new(older));
    assert_eq!(w.next_due(), Some(NOW + 1_000));
    // Same cardSeq, higher appliedSeq (a write that changed no card field) is newer.
    let mut unsnoozed = c.clone();
    unsnoozed.applied_seq = 11;
    unsnoozed.snoozed_until = None;
    w.update(std::sync::Arc::new(unsnoozed));
    assert_eq!(w.next_due(), None);
    // A removal older than the newest card is ignored; a newer one clears the thread.
    w.update(std::sync::Arc::new(c.clone().tap_seq(6, 12)));
    w.remove(&c.id, 5);
    assert_eq!(w.next_due(), Some(NOW + 1_000));
    w.remove(&c.id, 7);
    assert_eq!(w.next_due(), None);
    // An archived thread keeps its snooze (v1 archive does): no wake.
    let mut archived = c.clone().tap_seq(8, 13);
    archived.archived_at = Some(at(NOW - 10));
    w.update(std::sync::Arc::new(archived));
    assert!(w.due(NOW + 1_000).is_empty());
}

/// After a lost race the tracker takes the store's newer card (a write that only moved
/// `appliedSeq` is never broadcast); the card it lost with is forgotten; a gone thread goes. A
/// reseed after missed cards drops threads deleted in the gap.
#[test]
fn the_wake_tracker_decides_again_after_a_lost_race_and_a_reseed_drops_deleted_threads() {
    use super::timers::Wakes;
    let mut c = card();
    snoozed(&mut c, NOW + 1_000, NOW - 1_000);
    c = c.tap_seq(5, 10);
    let mut w = Wakes::default();
    w.update(std::sync::Arc::new(c.clone()));
    w.redecide(&c.id, Some(c.clone().tap_seq(5, 11)));
    assert_eq!(
        w.due(NOW + 1_000)[0].applied_seq,
        11,
        "the store's newer card"
    );
    w.redecide(&c.id, Some(c.clone().tap_seq(5, 11)));
    assert!(w.due(NOW + 1_000).is_empty(), "the card it lost with");
    w.update(std::sync::Arc::new(c.clone().tap_seq(6, 12)));
    w.redecide(&c.id, None);
    assert_eq!(w.next_due(), None, "a gone thread");

    let mut kept = card();
    kept.id = ThreadId::from("kept");
    snoozed(&mut kept, NOW + 2_000, NOW - 1_000);
    w.update(std::sync::Arc::new(c.clone().tap_seq(7, 13)));
    w.update(std::sync::Arc::new(kept.clone()));
    assert_eq!(w.next_due(), Some(NOW + 1_000));
    w.reseed(vec![kept]);
    assert_eq!(
        w.next_due(),
        Some(NOW + 2_000),
        "the deleted thread's snooze is gone"
    );
}

trait TapSeq {
    fn tap_seq(self, card_seq: u64, applied_seq: u64) -> Self;
}
impl TapSeq for ThreadCard {
    fn tap_seq(mut self, card_seq: u64, applied_seq: u64) -> Self {
        self.card_seq = card_seq;
        self.applied_seq = applied_seq;
        self
    }
}
