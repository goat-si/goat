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
        capability_ceiling: None,
        kind,
        title: "t".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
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
        bot_work_kind: None,
        google_workspace_connectors: None,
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
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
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
        context_records: Vec::new(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        input_id: InputId::from(id),
        text: "x".into(),
        mode: InputMode::Followup,
        source,
        attachments: Vec::new(),
        model_override: None,
        quoted_message: None,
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
        request_id: None,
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
fn pr_watch_blocks_auto_settlement_and_merged_pr_settles_without_inactivity_timer() {
    let mut c = card();
    c.created_at = Some(goat2_contracts::IsoDateTime(at(NOW - 10 * DAY_MS)));
    let recent_activity = NOW - 5_000;
    let t = CardTimes {
        last_activity_at: Some(recent_activity),
        ..CardTimes::default()
    };
    let make_pr = |number: u32, state: goat2_contracts::PullRequestState, watching: bool| {
        goat2_contracts::ThreadCardPullRequest {
            host: "github.com".into(),
            repository: "goat-si/goat".into(),
            number: std::num::NonZeroU32::new(number).unwrap(),
            url: format!("https://github.com/goat-si/goat/pull/{number}"),
            state,
            title: format!("PR #{number}"),
            head_branch: "feat/x".into(),
            base_branch: "goat2".into(),
            is_draft: false,
            updated_at: Some(at(NOW - 2_000)),
            merged_at: None,
            closed_at: None,
            linked_at: Some(at(NOW - 9 * DAY_MS)),
            review_decision: None,
            checks_state: None,
            mergeability: None,
            watching,
            watch_holding: watching,
            watch_started_at: watching.then(|| at(NOW - 60_000)),
        }
    };

    // 1. Active PR watch blocks auto-settlement even on an old idle thread.
    let stale_times = CardTimes {
        last_activity_at: Some(NOW - 30 * DAY_MS),
        ..CardTimes::default()
    };
    c.pull_requests = Some(vec![make_pr(
        1,
        goat2_contracts::PullRequestState::Open,
        true,
    )]);
    assert!(
        !rules::is_auto_settlement_candidate(&c, &stale_times, NOW),
        "active PR watch must block auto-settlement"
    );

    // 2. Merged PR settles immediately even when inactivity timer is off (after_ms = None).
    let mut merged = make_pr(2, goat2_contracts::PullRequestState::Merged, false);
    merged.merged_at = Some(at(NOW - 1_000));
    c.pull_requests = Some(vec![merged.clone()]);
    assert_eq!(
        rules::resolve_auto_settlement_at(&c, &t, NOW, None),
        Some(recent_activity),
        "merged PR must settle at last activity even when inactivity timer is disabled"
    );

    // 3. on_merge = false disables merge settlement, while keep_pull_requests = true blocks inactivity settlement.
    assert_eq!(
        rules::resolve_auto_settlement_at_with_policy(
            &c,
            &stale_times,
            NOW,
            rules::AutoSettlePolicy {
                after_ms: Some(7 * DAY_MS),
                on_merge: false,
                keep_pull_requests: true,
            },
        ),
        None
    );

    // 4. keep_pull_requests = true still allows settlement when PR merges and on_merge = true.
    assert_eq!(
        rules::resolve_auto_settlement_at_with_policy(
            &c,
            &t,
            NOW,
            rules::AutoSettlePolicy {
                after_ms: Some(7 * DAY_MS),
                on_merge: true,
                keep_pull_requests: true,
            },
        ),
        Some(recent_activity)
    );

    // 5. Open sibling PR prevents merged PR from settling; post-merge link (linked_at > merged_at) is ignored.
    let open_sibling = make_pr(3, goat2_contracts::PullRequestState::Open, false);
    c.pull_requests = Some(vec![merged.clone(), open_sibling]);
    assert_eq!(rules::resolve_auto_settlement_at(&c, &t, NOW, None), None);

    let mut post_merge_link = merged.clone();
    post_merge_link.linked_at = Some(at(NOW - 500));
    c.pull_requests = Some(vec![post_merge_link]);
    assert_eq!(rules::resolve_auto_settlement_at(&c, &t, NOW, None), None);

    // 6. User message sent after merge prevents merge settlement.
    c.pull_requests = Some(vec![merged]);
    c.latest_user_message_at = Some(goat2_contracts::IsoDateTime(at(NOW - 500)));
    assert_eq!(rules::resolve_auto_settlement_at(&c, &t, NOW, None), None);

    // 7. Closed PR settles when closed_at >= user anchor even if on_merge = false.
    c.latest_user_message_at = None;
    let mut closed = make_pr(4, goat2_contracts::PullRequestState::Closed, false);
    closed.closed_at = Some(at(NOW - 1_000));
    c.pull_requests = Some(vec![closed]);
    assert_eq!(
        rules::resolve_auto_settlement_at_with_policy(
            &c,
            &t,
            NOW,
            rules::AutoSettlePolicy {
                after_ms: None,
                on_merge: false,
                keep_pull_requests: true,
            },
        ),
        Some(recent_activity)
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

#[test]
fn usage_limit_keeps_snooze_unless_real_asks_or_resends_are_open_and_allows_snooze_and_settle() {
    let mut c = card();
    c.status = ThreadStatus::NeedsYou;
    c.needs_you = Some(NeedsYou {
        kind: RequestKind::UsageLimit,
        summary: "Usage limit reached.".into(),
        request_id: None,
    });
    c.open_asks = 0;
    c.open_resends = None;
    snoozed(&mut c, NOW + 60_000, NOW - 1_000);
    assert!(
        rules::is_snoozed(&c, &CardTimes::of(&c), NOW),
        "a standalone usage_limit request must not wake its own snooze"
    );
    let mut with_ask = c.clone();
    with_ask.open_asks = 1;
    assert!(
        !rules::is_snoozed(&with_ask, &CardTimes::of(&with_ask), NOW),
        "an open ask alongside usage_limit wakes the snooze"
    );
    let mut with_resend = c.clone();
    with_resend.open_resends = Some(1);
    assert!(
        !rules::is_snoozed(&with_resend, &CardTimes::of(&with_resend), NOW),
        "an open resend alongside usage_limit wakes the snooze"
    );

    let mut f = Fold::default();
    f.open_requests.push(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: Some(at(NOW - 500)),
        request_id: RequestId::from("usage_limit:1:run_1"),
        run_id: None,
        item_id: None,
        kind: RequestKind::UsageLimit,
        summary: "Usage limit reached.".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: Some(at(NOW + 60_000)),
        secret: None,
        handoff: None,
        code_cell_approval: None,
    });
    assert!(
        decide(
            &OrganizeOp::Snooze {
                snoozed_until: at(NOW + 60_000)
            },
            &c,
            &f,
            &facts(),
            NOW
        )
        .is_ok(),
        "a thread with an open usage_limit request must be snoozable"
    );
    let settle_plan = decide(
        &OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
        &c,
        &f,
        &facts(),
        NOW,
    )
    .expect("settling a usage-limited thread must withdraw the usage_limit request");
    assert_eq!(
        settle_plan.cancel_requests,
        vec![RequestId::from("usage_limit:1:run_1")]
    );
}

#[test]
fn usage_limit_resume_tracker_schedules_backs_off_clears_and_reseeds() {
    use super::timers::UsageLimitResumes;
    let mut tracker = UsageLimitResumes::default();
    let mut c = card().tap_seq(1, 1);
    let req = RequestId::from("usage_limit:1:run_1");
    tracker.update(&c, Some((req.clone(), Some(at(NOW + 5_000)), NOW + 5_000)));
    assert_eq!(tracker.next_due(), Some(NOW + 5_000));
    assert!(tracker.due(NOW + 4_999).is_empty());
    assert_eq!(tracker.due(NOW + 5_000).len(), 1);

    // Active run or archived thread clears the entry.
    let mut running = c.clone().tap_seq(2, 2);
    running.active_run_id = Some(goat2_contracts::RunId::from("run_2"));
    tracker.update(
        &running,
        Some((req.clone(), Some(at(NOW + 5_000)), NOW + 5_000)),
    );
    assert_eq!(tracker.next_due(), None);

    // Back to idle with newer seq re-registers and supports retry backoff + clear_retries.
    c = c.tap_seq(3, 3);
    tracker.update(&c, Some((req.clone(), Some(at(NOW + 1_000)), NOW + 1_000)));
    assert_eq!(tracker.retry_later(&c.id, NOW + 1_000), 1);
    assert_eq!(tracker.next_due(), Some(NOW + 2_000));
    assert!(tracker.due(NOW + 1_500).is_empty());
    tracker.clear_retries();
    assert_eq!(tracker.next_due(), Some(NOW + 1_000));
    assert_eq!(tracker.due(NOW + 1_000).len(), 1);

    // Older card seq never overwrites newer state; reseed drops deleted threads.
    let stale = c.clone().tap_seq(2, 99);
    tracker.update(&stale, None);
    assert_eq!(tracker.next_due(), Some(NOW + 1_000));

    let mut kept = card().tap_seq(1, 1);
    kept.id = ThreadId::from("kept-ul");
    let kept_req = RequestId::from("usage_limit:1:run_kept");
    tracker.reseed(vec![kept.clone()], |card| {
        (card.id == kept.id).then(|| (kept_req.clone(), Some(at(NOW + 9_000)), NOW + 9_000))
    });
    assert_eq!(tracker.next_due(), Some(NOW + 9_000));
    tracker.settled(&kept.id);
    assert_eq!(tracker.next_due(), None);
}

/// goat-si/goat#5084: a usage limit with no known reset is never tracked forever. GOAT's own
/// next look (marked context) is due at its expiry and reads as "reset unknown"; a request an
/// older build wrote without an expiry is due five minutes after it opened (at once when that is
/// unknown); the backoff doubles up to an hour.
#[test]
fn a_usage_limit_without_a_known_reset_is_due_and_reads_as_unknown() {
    use crate::core::actor::usage_limit::{
        USAGE_LIMIT_RESET_UNKNOWN_CONTEXT, usage_limit_due_ms, usage_limit_recheck_ms,
        usage_limit_reset_unknown,
    };
    let request = |expires_at: Option<String>, context: Option<&str>, opened_at: Option<String>| {
        goat2_contracts::RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at,
            request_id: RequestId::from("usage_limit:1:run_1"),
            run_id: None,
            item_id: None,
            kind: RequestKind::UsageLimit,
            summary: "Usage limit reached.".into(),
            context: context.map(str::to_owned),
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }
    };
    let known = request(Some(at(NOW + 5_000)), None, Some(at(NOW)));
    assert_eq!(usage_limit_due_ms(&known, 300_000), Some(NOW + 5_000));
    assert!(!usage_limit_reset_unknown(&known));

    let estimated = request(
        Some(at(NOW + 300_000)),
        Some(USAGE_LIMIT_RESET_UNKNOWN_CONTEXT),
        Some(at(NOW)),
    );
    assert_eq!(usage_limit_due_ms(&estimated, 300_000), Some(NOW + 300_000));
    assert!(usage_limit_reset_unknown(&estimated));

    let legacy = request(None, None, Some(at(NOW)));
    assert_eq!(usage_limit_due_ms(&legacy, 300_000), Some(NOW + 300_000));
    assert!(usage_limit_reset_unknown(&legacy));
    assert_eq!(
        usage_limit_due_ms(&request(None, None, None), 300_000),
        Some(0)
    );
    assert_eq!(
        usage_limit_due_ms(&request(Some("soon".into()), None, None), 300_000),
        None,
        "an unreadable expiry stays untracked"
    );

    let steps: Vec<i64> = (0..6).map(|n| usage_limit_recheck_ms(300_000, n)).collect();
    assert_eq!(
        steps,
        [300_000, 600_000, 1_200_000, 2_400_000, 3_600_000, 3_600_000]
    );
    assert_eq!(usage_limit_recheck_ms(300_000, u32::MAX), 3_600_000);

    // The tracker schedules a request without an expiry at its due time and hands back None.
    let mut tracker = super::timers::UsageLimitResumes::default();
    let c = card().tap_seq(1, 1);
    tracker.update(&c, Some((legacy.request_id.clone(), None, NOW + 300_000)));
    assert!(tracker.due(NOW + 299_999).is_empty());
    let due = tracker.due(NOW + 300_000);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].reset_at, None);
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

mod promote_and_delete_receipt_tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, ModelSelection, RuntimeMode, ThreadChanged,
        ThreadCreated, ThreadEnvMode, ThreadEnvModeKnown, ThreadId, ThreadKind, ThreadStatus,
        ThreadWorkspace, WorktreePreparation,
    };

    use super::super::{
        PromoteMode, PromoteRequest, THREAD_DELETE_RECEIPT_RETENTION_DAYS,
        THREAD_DELETE_RECEIPTS_FILE, parse_ms, read_delete_receipts, validate_promote_card,
        write_delete_receipts,
    };
    use super::rules::DAY_MS;
    use super::{NOW, at, card};

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=GOAT Test",
                "-c",
                "user.email=test@goat.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_repo_with_worktree(dir: &Path, branch: &str) -> (PathBuf, PathBuf) {
        let root = dir.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "GOAT Test"]);
        git(&root, &["config", "user.email", "test@goat.invalid"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("README.md"), "base\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);

        let wt = dir.join("wt");
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                wt.to_str().unwrap(),
                "main",
            ],
        );
        (root, wt)
    }

    async fn open_host(data: &Path, default_cwd: &Path) -> crate::core::Host {
        std::fs::create_dir_all(data).unwrap();
        let (store, _) = crate::store::LaneAStore::open(data).unwrap();
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(
                data.to_path_buf(),
                1,
                "t".into(),
                default_cwd.display().to_string(),
            ),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host
    }

    fn create_worktree_thread(
        host: &crate::core::Host,
        id: &str,
        root: &Path,
        wt: &Path,
        branch: &str,
    ) -> ThreadId {
        let tid = ThreadId::new(id);
        let ws = ThreadWorkspace {
            mode: ThreadEnvMode::from(ThreadEnvModeKnown::Worktree),
            root: root.display().to_string(),
            worktree_path: Some(wt.display().to_string()),
            branch: Some(branch.to_owned()),
            base_ref: Some("main".to_owned()),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            note: None,
            repository: None,
            same_repository: None,
        };
        host.create(
            &tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: format!("Thread {id}"),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(ws),
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "fake".into(),
                    model_selection: ModelSelection {
                        instance_id: "fake".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: wt.display().to_string(),
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
        tid
    }

    fn seed_cell_state(host: &crate::core::Host, id: &ThreadId) {
        let journal = host.inner.screen.cell_journals();
        assert!(matches!(
            journal
                .kv_execute_step(
                    id.as_str(),
                    "lin",
                    0,
                    "goat.store",
                    &serde_json::json!({"key":"k","value":{"kept":true}})
                )
                .unwrap(),
            crate::screen::journal::ReplayDecision::ReplayHit { .. }
        ));
        journal.pin_for_request(id.as_str(), "lin", "approval", None);
    }

    fn cell_value(host: &crate::core::Host, id: &ThreadId) -> serde_json::Value {
        match host
            .inner
            .screen
            .cell_journals()
            .kv_execute_step(
                id.as_str(),
                "fresh",
                0,
                "goat.load",
                &serde_json::json!({"key":"k"}),
            )
            .unwrap()
        {
            crate::screen::journal::ReplayDecision::ReplayHit { result, .. } => result,
            decision => panic!("unexpected KV decision: {decision:?}"),
        }
    }

    #[tokio::test]
    async fn published_delete_failure_unfences_and_keeps_live_kv_and_replay() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_host(&data, &root).await;
        let id = create_worktree_thread(
            &host,
            "thr-failed-delete-cell-state",
            &root,
            &wt,
            "feat/cell",
        );
        seed_cell_state(&host, &id);
        crate::core::Host::fail_next_published_delete(&id);
        let error = host.delete_thread_hard(&id).await.unwrap_err();
        assert!(error.message.contains("injected published delete failure"));
        assert!(host.inner.store.card(&id).is_some());
        assert!(
            !host
                .inner
                .screen
                .cell_journals()
                .fenced_threads()
                .unwrap()
                .contains(&id.as_str().to_owned())
        );
        assert!(
            host.inner
                .screen
                .cell_journals()
                .has_lineage(id.as_str(), "lin")
        );
        assert_eq!(
            cell_value(&host, &id),
            serde_json::json!({"found":true,"value":{"kept":true}})
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn successful_host_delete_purges_kv_and_pinned_replay() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_host(&data, &root).await;
        let id = create_worktree_thread(&host, "thr-purge-cell-state", &root, &wt, "feat/cell");
        seed_cell_state(&host, &id);
        host.delete_thread_hard(&id).await.unwrap();
        assert!(host.inner.store.card(&id).is_none());
        assert!(
            host.inner
                .screen
                .cell_journals()
                .fenced_threads()
                .unwrap()
                .contains(&id.as_str().to_owned())
        );
        let db = rusqlite::Connection::open(data.join("code_cell_journals.sqlite")).unwrap();
        for table in [
            "code_cell_kv",
            "code_cell_steps",
            "code_cell_pins",
            "code_cell_journals",
        ] {
            let count: i64 = db
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE thread_id=?1"),
                    [id.as_str()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn failed_host_purge_and_restore_keep_fence_until_restore_succeeds() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_host(&data, &root).await;
        let id = create_worktree_thread(
            &host,
            "thr-restore-pending-cell-state",
            &root,
            &wt,
            "feat/cell",
        );
        seed_cell_state(&host, &id);
        let db = rusqlite::Connection::open(data.join("code_cell_journals.sqlite")).unwrap();
        db.execute_batch("CREATE TRIGGER test_fail_purge BEFORE DELETE ON code_cell_kv BEGIN SELECT RAISE(ABORT, 'injected purge failure'); END;").unwrap();
        let error = host.delete_thread_with_receipt(&id).await.unwrap_err();
        assert!(error.message.contains("cleanup pending"));
        assert!(host.inner.store.card(&id).is_none());
        let receipt = host
            .list_delete_receipts()
            .unwrap()
            .into_iter()
            .find(|receipt| receipt.thread_id == id)
            .unwrap();
        let error = host
            .restore_deleted_thread(&receipt.receipt_id)
            .await
            .unwrap_err();
        assert!(error.message.contains("cleanup pending"));
        assert!(host.inner.store.card(&id).is_none());
        assert!(
            host.inner
                .screen
                .cell_journals()
                .fenced_threads()
                .unwrap()
                .contains(&id.as_str().to_owned())
        );
        db.execute_batch("DROP TRIGGER test_fail_purge").unwrap();
        let bundle = std::path::Path::new(&receipt.snapshot_dir).join("restore-bundle.json");
        let original = std::fs::read(&bundle).unwrap();
        std::fs::write(&bundle, b"invalid json").unwrap();
        assert!(
            host.restore_deleted_thread(&receipt.receipt_id)
                .await
                .is_err()
        );
        assert!(host.inner.store.card(&id).is_none());
        assert!(
            host.inner
                .screen
                .cell_journals()
                .fenced_threads()
                .unwrap()
                .contains(&id.as_str().to_owned())
        );
        std::fs::write(&bundle, original).unwrap();
        let restored = host
            .restore_deleted_thread(&receipt.receipt_id)
            .await
            .unwrap();
        assert_eq!(restored.id, id);
        assert!(
            !host
                .inner
                .screen
                .cell_journals()
                .fenced_threads()
                .unwrap()
                .contains(&id.as_str().to_owned())
        );
        assert!(
            !host
                .inner
                .screen
                .cell_journals()
                .has_lineage(id.as_str(), "lin")
        );
        assert_eq!(cell_value(&host, &id), serde_json::json!({"found":false}));
        host.shutdown().await;
    }

    #[test]
    fn validate_promote_card_refuses_archived_running_missing_and_option_like_branches() {
        let mut c = card();
        c.workspace = Some(ThreadWorkspace {
            mode: ThreadEnvMode::from(ThreadEnvModeKnown::Worktree),
            root: "/repo".into(),
            worktree_path: Some("/wt".into()),
            branch: Some("feat/one".into()),
            base_ref: Some("main".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            note: None,
            repository: None,
            same_repository: None,
        });

        // Archived refused.
        let mut archived = c.clone();
        archived.archived_at = Some(at(NOW));
        assert!(validate_promote_card(&archived, false, &PromoteRequest::default()).is_err());

        // Active run refused (either actor running flag or card status Running).
        assert!(validate_promote_card(&c, true, &PromoteRequest::default()).is_err());
        let mut running_card = c.clone();
        running_card.status = ThreadStatus::Running;
        assert!(validate_promote_card(&running_card, false, &PromoteRequest::default()).is_err());

        // Missing worktree refused.
        let mut no_wt = c.clone();
        no_wt.workspace = None;
        assert!(validate_promote_card(&no_wt, false, &PromoteRequest::default()).is_err());

        // Option-like target branch refused.
        let opt_req = PromoteRequest {
            target_branch: Some("--force".into()),
            ..Default::default()
        };
        assert!(validate_promote_card(&c, false, &opt_req).is_err());

        // Option-like source branch refused.
        let mut bad_source = c.clone();
        bad_source.workspace.as_mut().unwrap().branch = Some("-bad".into());
        assert!(validate_promote_card(&bad_source, false, &PromoteRequest::default()).is_err());

        // Identical source and target branch refused.
        let same_req = PromoteRequest {
            target_branch: Some("feat/one".into()),
            ..Default::default()
        };
        assert!(validate_promote_card(&c, false, &same_req).is_err());
    }

    #[tokio::test]
    async fn promote_thread_fast_forward_dirty_refusal_and_non_ff_refusal() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, wt) = init_repo_with_worktree(tmp.path(), "feat/promote-ff");
        let host = open_host(&tmp.path().join("data"), &root).await;
        let tid = create_worktree_thread(&host, "thr-ff", &root, &wt, "feat/promote-ff");

        let main_before = git(&root, &["rev-parse", "main"]);
        std::fs::write(wt.join("FEATURE.txt"), "hello feature\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "add feature"]);
        let feat_oid = git(&wt, &["rev-parse", "HEAD"]);

        // Dirty worktree is refused fail-closed.
        std::fs::write(wt.join("UNTRACKED.txt"), "dirty\n").unwrap();
        let dirty_err = host
            .promote_worktree_branch(&tid, PromoteRequest::default())
            .await
            .unwrap_err();
        assert!(
            dirty_err.message.contains("uncommitted changes"),
            "{}",
            dirty_err.message
        );
        assert_eq!(git(&root, &["rev-parse", "main"]), main_before);
        std::fs::remove_file(wt.join("UNTRACKED.txt")).unwrap();

        // Clean fast-forward promote succeeds.
        let outcome = host
            .promote_worktree_branch(&tid, PromoteRequest::default())
            .await
            .unwrap();
        assert_eq!(outcome.thread_id, tid);
        assert_eq!(outcome.source_branch, "feat/promote-ff");
        assert_eq!(outcome.target_branch, "main");
        assert_eq!(outcome.previous_target_oid, main_before);
        assert_eq!(outcome.promoted_oid, feat_oid);
        assert_eq!(outcome.mode, PromoteMode::FastForward);
        assert_eq!(git(&root, &["rev-parse", "main"]), feat_oid);
        assert_eq!(
            std::fs::read_to_string(root.join("FEATURE.txt")).unwrap(),
            "hello feature\n"
        );

        // Diverge main and feat/promote-ff: FastForward must refuse cleanly without dirtying root.
        std::fs::write(root.join("MAIN_ONLY.txt"), "main\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "main advance"]);
        let diverged_main = git(&root, &["rev-parse", "main"]);

        std::fs::write(wt.join("FEAT_ONLY.txt"), "feat\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "feat diverge"]);

        let non_ff_err = host
            .promote_worktree_branch(&tid, PromoteRequest::default())
            .await
            .unwrap_err();
        assert!(
            non_ff_err.message.contains("Fast-forward promote"),
            "{}",
            non_ff_err.message
        );
        assert_eq!(git(&root, &["rev-parse", "main"]), diverged_main);
        assert!(git(&root, &["status", "--porcelain"]).is_empty());

        host.shutdown().await;
    }

    #[tokio::test]
    async fn promote_thread_squash_and_merge_conflict_abort_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, wt) = init_repo_with_worktree(tmp.path(), "feat/squash");
        let host = open_host(&tmp.path().join("data"), &root).await;
        let tid = create_worktree_thread(&host, "thr-squash", &root, &wt, "feat/squash");

        // Two commits on feature branch.
        std::fs::write(wt.join("A.txt"), "a\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "commit a"]);
        std::fs::write(wt.join("B.txt"), "b\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "commit b"]);

        let main_before = git(&root, &["rev-parse", "main"]);
        let outcome = host
            .promote_worktree_branch(
                &tid,
                PromoteRequest {
                    target_branch: Some("main".into()),
                    mode: PromoteMode::Squash,
                    commit_message: Some("Squashed feature commit".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome.mode, PromoteMode::Squash);
        assert_eq!(outcome.previous_target_oid, main_before);
        assert_ne!(outcome.promoted_oid, main_before);
        assert_eq!(
            git(&root, &["log", "-1", "--pretty=%s"]),
            "Squashed feature commit"
        );
        assert_eq!(
            git(
                &root,
                &["rev-list", "--count", &format!("{main_before}..HEAD")]
            ),
            "1"
        );
        assert!(root.join("A.txt").exists() && root.join("B.txt").exists());

        // Create a real merge conflict on README.md and verify MergeNoFf aborts cleanly.
        std::fs::write(root.join("README.md"), "main conflict side\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "main edits readme"]);
        let main_conflict_oid = git(&root, &["rev-parse", "main"]);

        std::fs::write(wt.join("README.md"), "feature conflict side\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "feat edits readme"]);

        let err = host
            .promote_worktree_branch(
                &tid,
                PromoteRequest {
                    target_branch: Some("main".into()),
                    mode: PromoteMode::MergeNoFf,
                    commit_message: None,
                },
            )
            .await
            .unwrap_err();
        assert!(err.message.contains("Merge promote"), "{}", err.message);
        assert_eq!(git(&root, &["rev-parse", "main"]), main_conflict_oid);
        assert!(git(&root, &["status", "--porcelain"]).is_empty());

        host.shutdown().await;
    }

    #[tokio::test]
    async fn soft_delete_receipt_persists_seven_days_restores_intact_and_prunes_expired() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_host(&data, &root).await;

        let tid = create_worktree_thread(&host, "thr-recover", &root, &wt, "feat/recover");
        host.append(
            &tid,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some("Updated Recoverable Title".into()),
                ..Default::default()
            }))],
        )
        .unwrap();

        let receipt = host.delete_thread_with_receipt(&tid).await.unwrap();
        assert_eq!(receipt.thread_id, tid);
        assert_eq!(receipt.title.as_deref(), Some("Updated Recoverable Title"));
        assert_eq!(receipt.branch.as_deref(), Some("feat/recover"));
        assert!(receipt.restored_at.is_none());
        assert!(Path::new(&receipt.snapshot_dir).is_dir());
        assert!(data.join(THREAD_DELETE_RECEIPTS_FILE).is_file());

        // Verify 7-day retention window.
        let deleted_ms = parse_ms(&receipt.deleted_at).unwrap();
        let expires_ms = parse_ms(&receipt.expires_at).unwrap();
        assert_eq!(
            expires_ms - deleted_ms,
            THREAD_DELETE_RECEIPT_RETENTION_DAYS * DAY_MS
        );

        // Thread is gone from live store, but receipt is listed.
        assert!(host.inner.store.card(&tid).is_none());
        assert_eq!(
            host.get_delete_receipt(&receipt.receipt_id).unwrap(),
            Some(receipt.clone())
        );
        assert_eq!(host.list_delete_receipts().unwrap().len(), 1);

        // Restore recovers thread & card intact.
        let restored = host
            .restore_deleted_thread(&receipt.receipt_id)
            .await
            .unwrap();
        assert_eq!(restored.id, tid);
        assert_eq!(restored.title, "Updated Recoverable Title");
        assert_eq!(
            restored
                .workspace
                .as_ref()
                .and_then(|w| w.branch.as_deref()),
            Some("feat/recover")
        );
        assert_eq!(
            host.inner.store.card(&tid).unwrap().title,
            "Updated Recoverable Title"
        );
        let updated_receipt = host
            .get_delete_receipt(&receipt.receipt_id)
            .unwrap()
            .unwrap();
        assert!(updated_receipt.restored_at.is_some());

        // Double restore is refused fail-closed.
        let double_err = host
            .restore_deleted_thread(&receipt.receipt_id)
            .await
            .unwrap_err();
        assert!(
            double_err.message.contains("already been restored"),
            "{}",
            double_err.message
        );

        // Delete a second thread and expire its receipt past 7 days: restore fails closed & prunes snapshot.
        let tid2 = create_worktree_thread(&host, "thr-expire", &root, &wt, "feat/expire");
        let receipt2 = host.delete_thread_with_receipt(&tid2).await.unwrap();
        let snap2 = PathBuf::from(&receipt2.snapshot_dir);
        assert!(snap2.is_dir());

        // Backdate expires_at to 1 second in the past.
        let mut all = read_delete_receipts(&data).unwrap();
        for item in &mut all {
            if item.receipt_id == receipt2.receipt_id {
                item.expires_at = super::super::format_ms(super::super::now_ms() - 1_000);
            }
        }
        write_delete_receipts(&data, &all).unwrap();

        let exp_err = host
            .restore_deleted_thread(&receipt2.receipt_id)
            .await
            .unwrap_err();
        assert!(exp_err.message.contains("expired"), "{}", exp_err.message);
        assert!(
            !snap2.exists(),
            "expired snapshot folder must be pruned on expiry"
        );
        assert!(host.inner.store.card(&tid2).is_none());
        assert!(
            host.get_delete_receipt(&receipt2.receipt_id)
                .unwrap()
                .is_none()
        );

        // Explicit prune with future timestamp removes remaining receipt + snapshot.
        let future_ms = super::super::now_ms() + 8 * DAY_MS;
        let pruned = host.prune_expired_delete_receipts(future_ms).unwrap();
        assert_eq!(pruned, 1);
        assert!(!Path::new(&receipt.snapshot_dir).exists());

        host.shutdown().await;
    }

    #[tokio::test]
    async fn promote_thread_into_non_checked_out_branch_preserves_root_branch_and_rejects_detached_head()
     {
        let tmp = tempfile::tempdir().unwrap();
        let (root, wt) = init_repo_with_worktree(tmp.path(), "feat/non-checked-out");
        let data = tmp.path().join("data");
        let host = open_host(&data, &root).await;
        let tid = create_worktree_thread(&host, "thr-non-root", &root, &wt, "feat/non-checked-out");

        // Switch project root to `develop` (and even leave an uncommitted file there) while promoting into `main`.
        git(&root, &["checkout", "-q", "-b", "develop"]);
        std::fs::write(root.join("DEVELOP_LOCAL.txt"), "wip on develop\n").unwrap();
        assert_eq!(git(&root, &["symbolic-ref", "--short", "HEAD"]), "develop");

        // 1. FastForward into `main` while root is on `develop`.
        let main_before = git(&root, &["rev-parse", "main"]);
        std::fs::write(wt.join("FF_FILE.txt"), "ff content\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "ff commit"]);
        let ff_oid = git(&wt, &["rev-parse", "HEAD"]);

        let ff_outcome = host
            .promote_worktree_branch(
                &tid,
                PromoteRequest {
                    target_branch: Some("main".into()),
                    mode: PromoteMode::FastForward,
                    commit_message: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(ff_outcome.previous_target_oid, main_before);
        assert_eq!(ff_outcome.promoted_oid, ff_oid);
        assert_eq!(git(&root, &["rev-parse", "main"]), ff_oid);
        assert_eq!(
            git(&root, &["symbolic-ref", "--short", "HEAD"]),
            "develop",
            "project root branch must never be switched"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("DEVELOP_LOCAL.txt")).unwrap(),
            "wip on develop\n"
        );

        // 2. MergeNoFf into `main` while root stays on `develop` (uses temporary detached worktree).
        std::fs::write(wt.join("MERGE_FILE.txt"), "merge content\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "merge commit"]);
        let merge_outcome = host
            .promote_worktree_branch(
                &tid,
                PromoteRequest {
                    target_branch: Some("main".into()),
                    mode: PromoteMode::MergeNoFf,
                    commit_message: Some("Merge into main without switching root".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            git(&root, &["rev-parse", "main"]),
            merge_outcome.promoted_oid
        );
        assert_eq!(
            git(&root, &["log", "-1", "--pretty=%s", "main"]),
            "Merge into main without switching root"
        );
        assert_eq!(git(&root, &["symbolic-ref", "--short", "HEAD"]), "develop");

        // 3. Promoting into a target branch checked out in another linked worktree fails closed
        // without moving that worktree's HEAD.
        let other_wt = tmp.path().join("wt-other-target");
        git(
            &root,
            &["worktree", "add", "-q", other_wt.to_str().unwrap(), "main"],
        );
        std::fs::write(wt.join("TARGET_LOCKED.txt"), "blocked\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "blocked by linked target wt"]);
        let other_head_before = git(&other_wt, &["rev-parse", "HEAD"]);
        let locked_target_err = host
            .promote_worktree_branch(
                &tid,
                PromoteRequest {
                    target_branch: Some("main".into()),
                    mode: PromoteMode::FastForward,
                    commit_message: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            locked_target_err
                .message
                .contains("checked out in another worktree"),
            "{}",
            locked_target_err.message
        );
        assert_eq!(git(&other_wt, &["rev-parse", "HEAD"]), other_head_before);
        git(
            &root,
            &["worktree", "remove", "--force", other_wt.to_str().unwrap()],
        );

        // 4. Detached HEAD in workspace.root fails closed.
        std::fs::remove_file(root.join("DEVELOP_LOCAL.txt")).unwrap();
        git(&root, &["checkout", "-q", "--detach", "HEAD"]);
        std::fs::write(wt.join("DETACHED_TEST.txt"), "x\n").unwrap();
        git(&wt, &["add", "."]);
        git(&wt, &["commit", "-q", "-m", "after detach"]);

        let detached_err = host
            .promote_worktree_branch(
                &tid,
                PromoteRequest {
                    target_branch: Some("main".into()),
                    mode: PromoteMode::FastForward,
                    commit_message: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            detached_err.message.contains("detached HEAD"),
            "{}",
            detached_err.message
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn corrupt_delete_receipts_and_snapshot_path_escape_fail_closed_and_sweep_prunes() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_host(&data, &root).await;

        // 1. Corrupt thread-delete-receipts.json fails closed and is never silently wiped.
        let receipts_path = data.join(THREAD_DELETE_RECEIPTS_FILE);
        std::fs::write(&receipts_path, "{corrupt json").unwrap();
        let tid_corrupt = create_worktree_thread(&host, "thr-corrupt", &root, &wt, "feat/corrupt");
        let del_err = host
            .delete_thread_with_receipt(&tid_corrupt)
            .await
            .unwrap_err();
        assert!(
            del_err
                .message
                .contains("could not read soft-delete receipts"),
            "{}",
            del_err.message
        );
        assert_eq!(
            std::fs::read_to_string(&receipts_path).unwrap(),
            "{corrupt json",
            "corrupt receipts file must never be silently overwritten"
        );
        assert!(
            host.inner.store.card(&tid_corrupt).is_some(),
            "thread must not be deleted when receipt store is corrupt"
        );
        assert!(host.list_delete_receipts().is_err());

        // Reset to clean receipts file.
        std::fs::remove_file(&receipts_path).unwrap();

        // 2. Receipt pointing outside <data_dir>/deleted-threads/ is rejected fail-closed by restore_deleted_thread.
        let tid_escape = create_worktree_thread(&host, "thr-escape", &root, &wt, "feat/escape");
        let receipt_escape = host.delete_thread_with_receipt(&tid_escape).await.unwrap();
        let outside_dir = tmp.path().join("outside-snapshot");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::copy(
            Path::new(&receipt_escape.snapshot_dir).join("restore-bundle.json"),
            outside_dir.join("restore-bundle.json"),
        )
        .unwrap();

        let mut all = read_delete_receipts(&data).unwrap();
        for item in &mut all {
            if item.receipt_id == receipt_escape.receipt_id {
                item.snapshot_dir = outside_dir.display().to_string();
            }
        }
        write_delete_receipts(&data, &all).unwrap();

        let escape_err = host
            .restore_deleted_thread(&receipt_escape.receipt_id)
            .await
            .unwrap_err();
        assert!(
            escape_err.message.contains("outside") || escape_err.message.contains("invalid"),
            "{}",
            escape_err.message
        );
        assert!(host.inner.store.card(&tid_escape).is_none());

        // Also reject `..` traversal in snapshot_dir.
        let mut all = read_delete_receipts(&data).unwrap();
        for item in &mut all {
            if item.receipt_id == receipt_escape.receipt_id {
                item.snapshot_dir = data
                    .join("deleted-threads")
                    .join("..")
                    .join("..")
                    .join("outside-snapshot")
                    .display()
                    .to_string();
            }
        }
        write_delete_receipts(&data, &all).unwrap();
        let dotdot_err = host
            .restore_deleted_thread(&receipt_escape.receipt_id)
            .await
            .unwrap_err();
        assert!(
            dotdot_err.message.contains("'..'"),
            "{}",
            dotdot_err.message
        );

        // 3. sweep_auto_settle prunes expired (>7 day) delete receipts and their snapshot dirs.
        std::fs::remove_file(&receipts_path).unwrap();
        let tid_sweep = create_worktree_thread(&host, "thr-sweep", &root, &wt, "feat/sweep");
        let receipt_sweep = host.delete_thread_with_receipt(&tid_sweep).await.unwrap();
        let snap_sweep = PathBuf::from(&receipt_sweep.snapshot_dir);
        assert!(snap_sweep.is_dir());

        let mut all = read_delete_receipts(&data).unwrap();
        for item in &mut all {
            if item.receipt_id == receipt_sweep.receipt_id {
                item.expires_at = super::super::format_ms(super::super::now_ms() - 8 * DAY_MS);
            }
        }
        write_delete_receipts(&data, &all).unwrap();

        let _ = host.sweep_auto_settle().await;
        assert!(
            !snap_sweep.exists(),
            "sweep_auto_settle must prune expired snapshot dir"
        );
        assert!(
            read_delete_receipts(&data).unwrap().is_empty(),
            "sweep_auto_settle must prune expired delete receipts"
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn detach_thread_makes_a_child_top_level_and_stops_reporting_to_its_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        ));
        let mut opts =
            crate::core::HostOptions::new(data.clone(), 1, "t".into(), root.display().to_string());
        opts.max_children = 1;
        let host = crate::core::Host::open(
            opts,
            Arc::new(store),
            fake.clone(),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let mk_engine = || EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: root.display().to_string(),
        };

        let parent_id = ThreadId::new("thr-parent");
        host.create(
            &parent_id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Parent".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: mk_engine(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

        let child_id = ThreadId::new("thr-child");
        host.create(
            &child_id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "Child Worker".into(),
                project_id: None,
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: parent_id.clone(),
                    by_item_id: goat2_contracts::ItemId::new("it-parent-call"),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: mk_engine(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

        // Missing thread is refused.
        let missing_err = host
            .detach_thread(&ThreadId::new("thr-missing"), None)
            .await
            .unwrap_err();
        assert_eq!(missing_err.code, crate::api::Reason::ThreadNotFound);

        // Already top-level thread is refused.
        let top_err = host.detach_thread(&parent_id, None).await.unwrap_err();
        assert_eq!(top_err.code, crate::api::Reason::NotAllowed);
        assert!(top_err.message.contains("top-level"), "{}", top_err.message);

        // An archived child.
        let archived_child = ThreadId::new("thr-child-archived");
        host.create(
            &archived_child,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "Archived Child".into(),
                project_id: None,
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: parent_id.clone(),
                    by_item_id: goat2_contracts::ItemId::new("it-arch"),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: mk_engine(),
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
        host.append(
            &archived_child,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some("2026-12-01T00:00:00Z".into())),
                ..ThreadChanged::default()
            }))],
        )
        .unwrap();
        // Before any detach, parent has 2 total children (child_id + archived_child).
        assert_eq!(host.store().card(&parent_id).unwrap().children.total, 2);
        // An archived child can be detached (its parent may then be deleted) and stays archived.
        let archived = host.detach_thread(&archived_child, None).await.unwrap();
        assert_eq!(archived.parent, None);
        assert!(archived.archived_at.is_some());
        assert_eq!(host.store().card(&parent_id).unwrap().children.total, 1);

        // Detach the idle child thread: detaches parent and upgrades Worker -> User.
        let promoted = host.detach_thread(&child_id, None).await.unwrap();
        assert_eq!(promoted.parent, None);
        assert_eq!(promoted.kind, ThreadKind::User);
        let stored_child = host.store().card(&child_id).unwrap();
        assert_eq!(stored_child.parent, None);
        assert_eq!(stored_child.kind, ThreadKind::User);

        // Former parent's child count dropped immediately and child budget is free.
        assert_eq!(host.store().card(&parent_id).unwrap().children.total, 0);
        assert_eq!(host.busy_children(&parent_id), 0);
        let rt = host.runtime_of(&child_id).unwrap();
        assert_eq!(rt.parent, None);
        assert_eq!(rt.kind, Some(ThreadKind::User));

        // Promoting again refuses because it is now top-level.
        let repeat_err = host.detach_thread(&child_id, None).await.unwrap_err();
        assert_eq!(repeat_err.code, crate::api::Reason::NotAllowed);

        // Running a turn on the promoted thread must NOT report to or wake the former parent.
        let parent_seq_before = host.store().last_seq(&parent_id).unwrap();
        let _ack = crate::core::commands::ask(&host, &child_id, |tx| {
            crate::core::actor::Msg::Input(
                crate::core::actor::NewInput {
                    context_records: Vec::new(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    from: goat2_contracts::InputSource::User,
                    kind: None,
                    source: None,
                    request_hash: None,
                    mode: Some(goat2_contracts::InputMode::Followup),
                    text: "run after promotion".into(),
                    attachments: Vec::new(),
                    client_request_id: "after-promote-1".into(),
                    caller_run: None,
                    target_boundary: None,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                },
                tx,
            )
        })
        .await
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            let done = host
                .store()
                .read_after(&child_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(l.event, LogEvent::RunFinished(_)));
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            host.store()
                .read_after(&child_id, 0)
                .unwrap()
                .iter()
                .any(|l| matches!(l.event, LogEvent::RunFinished(_))),
            "promoted thread turn should finish"
        );
        // Yield briefly to confirm no delayed ChildReported reaches former parent.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            host.store().last_seq(&parent_id).unwrap(),
            parent_seq_before,
            "promoted thread must never report to or wake its former parent"
        );
        assert_eq!(host.busy_children(&parent_id), 0);

        // A result already in the old parent's mailbox when the detach landed (or one a restart
        // settles) is recorded and wakes nobody.
        assert!(host.send(
            &parent_id,
            crate::core::actor::Msg::ChildResult {
                outcome: crate::core::ChildOutcome {
                    child_thread_id: child_id.clone(),
                    child_run_id: None,
                    status: goat2_contracts::ChildResultStatus::Failed,
                    summary: "late".into(),
                    cursor: goat2_contracts::ThreadCursor {
                        epoch: goat2_contracts::Epoch::new("e"),
                        seq: 1,
                    },
                },
                only_if_running: false,
            }
        ));
        let late = || {
            host.store()
                .read_after(&parent_id, parent_seq_before)
                .unwrap()
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !late()
                .iter()
                .any(|l| matches!(&l.event, LogEvent::ChildReported(r) if r.summary == "late"))
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the late result is recorded");
        // The actor answers this after the result, so a wake would be in the log by now.
        let _ = crate::core::commands::ask(&host, &parent_id, |tx| {
            crate::core::actor::Msg::Detach(None, tx)
        })
        .await;
        assert!(
            !late()
                .iter()
                .any(|l| matches!(l.event, LogEvent::InputAccepted(_))),
            "a detached thread's late result must not wake its former parent"
        );

        host.shutdown().await;
    }

    #[tokio::test]
    async fn soft_delete_default_on_delete_thread_and_restore_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_host(&data, &root).await;

        assert!(
            super::super::is_soft_delete_receipts_enabled(),
            "7-day soft-delete receipts must be enabled by default"
        );

        let tid = create_worktree_thread(&host, "thr-default-soft", &root, &wt, "feat/soft");
        host.append(
            &tid,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some("Soft-deleted by default".into()),
                ..ThreadChanged::default()
            }))],
        )
        .unwrap();

        // Standard Host::delete_thread creates a 7-day receipt and snapshot by default.
        host.delete_thread(&tid).await.unwrap();
        assert!(host.store().card(&tid).is_none());

        let receipts = host.list_delete_receipts().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].thread_id, tid);
        assert_eq!(
            receipts[0].title.as_deref(),
            Some("Soft-deleted by default")
        );

        // Restore via Host::restore_deleted_thread brings the thread and its title back.
        let restored = host
            .restore_deleted_thread(&receipts[0].receipt_id)
            .await
            .unwrap();
        assert_eq!(restored.id, tid);
        assert_eq!(restored.title, "Soft-deleted by default");
        assert!(host.store().card(&tid).is_some());

        host.shutdown().await;
    }

    /// #39 / #40 (goat2_win_store_write_gate): on an unsupported volume (or a read-only store) a
    /// restore refuses before it stages anything: no .restore-staging-* folder, no published thread,
    /// and the receipt stays restorable. At 682014fef59 the snapshot was copied into threads/ first.
    #[tokio::test]
    async fn restore_refuses_before_staging_on_an_unsupported_volume() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
        let store = Arc::new(store);
        let host = crate::core::Host::open(
            crate::core::HostOptions::new(
                data.to_path_buf(),
                1,
                "t".into(),
                root.display().to_string(),
            ),
            store.clone(),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let tid = create_worktree_thread(&host, "thr-volume", &root, &wt, "feat/volume");
        host.delete_thread(&tid).await.unwrap();
        let receipt = host.list_delete_receipts().unwrap().remove(0);
        store.set_faults(crate::store::StoreFaults {
            fake_unsupported_volume: true,
            ..Default::default()
        });
        let err = host
            .restore_deleted_thread(&receipt.receipt_id)
            .await
            .unwrap_err();
        assert!(format!("{err:?}").contains("exFAT"), "{err:?}");
        let threads = data.join("threads");
        let staged: Vec<_> = std::fs::read_dir(&threads)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(".restore-staging-") || n == tid.as_str())
            })
            .collect();
        assert!(staged.is_empty(), "staged or published: {staged:?}");
        assert!(host.store().card(&tid).is_none());
        store.set_faults(crate::store::StoreFaults::default());
        let restored = host
            .restore_deleted_thread(&receipt.receipt_id)
            .await
            .unwrap();
        assert_eq!(restored.id, tid);
        host.shutdown().await;
    }

    fn make_pr_summary(
        number: u32,
        state: goat2_contracts::PullRequestState,
        terminal_at: Option<&str>,
    ) -> goat2_contracts::PullRequestSummary {
        goat2_contracts::PullRequestSummary {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(number).unwrap(),
            title: format!("PR #{number}"),
            url: format!("https://github.com/owner/repo/pull/{number}"),
            state: state.clone(),
            is_draft: false,
            head_branch: format!("feat/{number}"),
            base_branch: "main".into(),
            updated_at: terminal_at.map(str::to_owned),
            synced_at: "2026-12-04T00:00:00Z".into(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: None,
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: (state == goat2_contracts::PullRequestState::Merged)
                .then(|| terminal_at.map(str::to_owned))
                .flatten(),
            closed_at: terminal_at.map(str::to_owned),
            watching: None,
        }
    }

    fn open_quiet_host(data: &Path, default_cwd: &Path) -> crate::core::Host {
        std::fs::create_dir_all(data).unwrap();
        let (store, _) = crate::store::LaneAStore::open(data).unwrap();
        crate::core::Host::open(
            crate::core::HostOptions::new(
                data.to_path_buf(),
                1,
                "t".into(),
                default_cwd.display().to_string(),
            ),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(data).unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn closed_pr_settles_with_inactivity_none_and_on_merge_false() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_quiet_host(&data, &root);
        host.inner
            .settings
            .update(|s| {
                s.sidebar_auto_settle_on_merge = false;
            })
            .unwrap();
        let tid = create_worktree_thread(&host, "thr-closed-pr", &root, &wt, "feat/closed");
        let closed_at = chrono::Utc::now()
            .checked_add_signed(chrono::Duration::seconds(5))
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        host.forge().link_thread_pr(
            tid.clone(),
            wt.clone(),
            make_pr_summary(
                10,
                goat2_contracts::PullRequestState::Closed,
                Some(&closed_at),
            ),
        );

        let settled = super::super::timers::sweep(&host, None).await;
        assert_eq!(
            settled, 1,
            "closed PR must settle even when inactivity=None and sidebarAutoSettleOnMerge=false"
        );
        assert!(host.inner.store.card(&tid).unwrap().settled_at.is_some());
        host.shutdown().await;
    }

    /// The card's linked pull requests are newest first and the wire cap drops the oldest: a 33rd link sits at
    /// index 0 and the first link falls off (devlog 2026-12-09-pr-card-modifier-click-external-browser).
    #[tokio::test]
    async fn card_pull_requests_are_newest_first_and_cap_drops_the_oldest() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_quiet_host(&data, &root);
        let tid = create_worktree_thread(&host, "thr-newest-first", &root, &wt, "feat/newest");
        let max = goat2_contracts::limits::CARD_PULL_REQUESTS_MAX as u32;
        for n in 1..=max + 1 {
            host.forge().link_thread_pr(
                tid.clone(),
                wt.clone(),
                make_pr_summary(n, goat2_contracts::PullRequestState::Open, None),
            );
        }

        let served = host.with_fence(host.inner.store.card(&tid).unwrap());
        let numbers: Vec<u32> = served
            .pull_requests
            .as_ref()
            .unwrap()
            .iter()
            .map(|pr| pr.number.get())
            .collect();
        let expected: Vec<u32> = (2..=max + 1).rev().collect();
        assert_eq!(
            numbers, expected,
            "newest link first, oldest dropped by the cap"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn auto_settle_honors_open_sibling_and_watch_beyond_wire_cap_32() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_quiet_host(&data, &root);
        let tid = create_worktree_thread(&host, "thr-cap-32", &root, &wt, "feat/cap32");
        let merged_at = chrono::Utc::now()
            .checked_add_signed(chrono::Duration::seconds(5))
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

        // Link the open sibling (#1) first, then 32 newer merged PRs: the card lists the newest
        // CARD_PULL_REQUESTS_MAX (32), so #1 is the one the wire cap drops.
        host.forge().link_thread_pr(
            tid.clone(),
            wt.clone(),
            make_pr_summary(1, goat2_contracts::PullRequestState::Open, None),
        );
        for n in 2..=33 {
            host.forge().link_thread_pr(
                tid.clone(),
                wt.clone(),
                make_pr_summary(
                    n,
                    goat2_contracts::PullRequestState::Merged,
                    Some(&merged_at),
                ),
            );
        }

        // Wire projection stays capped at 32 and leaves the open #1 out.
        let served = host.with_fence(host.inner.store.card(&tid).unwrap());
        let served_prs = served.pull_requests.as_ref().unwrap();
        assert_eq!(
            served_prs.len(),
            goat2_contracts::limits::CARD_PULL_REQUESTS_MAX
        );
        assert!(served_prs.iter().all(|pr| pr.number.get() != 1));

        // Authoritative settlement must still see open PR #1 and refuse to settle.
        assert_eq!(
            super::super::timers::sweep(&host, None).await,
            0,
            "open sibling #1 beyond wire cap 32 must block merge auto-settlement"
        );
        assert!(host.inner.store.card(&tid).unwrap().settled_at.is_none());

        // Mark #1 merged too, but add an active watch on #1 in pr_watch_cache: still blocked.
        host.forge().link_thread_pr(
            tid.clone(),
            wt.clone(),
            make_pr_summary(
                1,
                goat2_contracts::PullRequestState::Merged,
                Some(&merged_at),
            ),
        );
        let served = host.with_fence(host.inner.store.card(&tid).unwrap());
        assert!(
            served
                .pull_requests
                .as_ref()
                .unwrap()
                .iter()
                .all(|pr| pr.number.get() != 1),
            "updating a visible link keeps its place, so #1 stays beyond the cap"
        );
        host.inner
            .forge
            .lock_pr_watch_cache()
            .expect("pr watch cache")
            .insert(
                tid.clone(),
                vec![crate::core::pr_watch::WatchCardState {
                    host: "github.com".into(),
                    repository: "owner/repo".into(),
                    number: std::num::NonZeroU32::new(1).unwrap(),
                    holding: true,
                    started_at: Some(merged_at.clone()),
                }],
            );
        assert_eq!(
            super::super::timers::sweep(&host, None).await,
            0,
            "active watch on PR #1 beyond wire cap 32 must block settlement"
        );
        assert!(host.inner.store.card(&tid).unwrap().settled_at.is_none());

        // Clearing the watch unblocks merge settlement.
        host.inner
            .forge
            .lock_pr_watch_cache()
            .expect("pr watch cache")
            .remove(&tid);
        assert_eq!(super::super::timers::sweep(&host, None).await, 1);
        assert!(host.inner.store.card(&tid).unwrap().settled_at.is_some());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn auto_settle_serializes_with_pr_watch_lock_and_never_destroys_live_watch() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let root = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let host = open_quiet_host(&data, &root);
        let tid = create_worktree_thread(&host, "thr-race-watch", &root, &wt, "feat/race");
        let merged_at = chrono::Utc::now()
            .checked_add_signed(chrono::Duration::seconds(5))
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        host.forge().link_thread_pr(
            tid.clone(),
            wt.clone(),
            make_pr_summary(
                1,
                goat2_contracts::PullRequestState::Merged,
                Some(&merged_at),
            ),
        );

        // Hold pr_watch_lock as watch registration does while committing a new watch.
        let watch_guard = host.inner.forge.lock_pr_watch().await;
        let sweep_host = host.clone();
        let mut sweep_task =
            tokio::spawn(async move { super::super::timers::sweep(&sweep_host, None).await });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(80), &mut sweep_task)
                .await
                .is_err(),
            "auto-settlement must block on pr_watch_lock rather than settling from a stale snapshot"
        );
        assert!(
            host.inner.store.card(&tid).unwrap().settled_at.is_none(),
            "thread must not settle while pr_watch_lock is held"
        );

        // Simulate watch registration completing while holding pr_watch_lock.
        host.inner
            .forge
            .lock_pr_watch_cache()
            .expect("pr watch cache")
            .insert(
                tid.clone(),
                vec![crate::core::pr_watch::WatchCardState {
                    host: "github.com".into(),
                    repository: "owner/repo".into(),
                    number: std::num::NonZeroU32::new(1).unwrap(),
                    holding: true,
                    started_at: Some(merged_at),
                }],
            );
        drop(watch_guard);

        let settled = tokio::time::timeout(std::time::Duration::from_secs(5), sweep_task)
            .await
            .expect("sweep finished after lock release")
            .unwrap();
        assert_eq!(
            settled, 0,
            "settlement must observe the newly registered watch once pr_watch_lock releases"
        );
        assert!(host.inner.store.card(&tid).unwrap().settled_at.is_none());
        host.shutdown().await;
    }
}

/// S1b: a soft-deleted thread whose log no longer holds `thread.created` (compacted) is restored
/// from a creation line rebuilt from its card, which keeps the card's `botWorkKind`.
#[test]
fn a_creation_line_rebuilt_from_a_card_keeps_its_bot_work_kind() {
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    assert_eq!(
        super::fallback_thread_created_from_card(&card).bot_work_kind,
        None
    );
    card.bot_work_kind = Some(goat2_contracts::BotWorkKind::Coding);
    assert_eq!(
        super::fallback_thread_created_from_card(&card).bot_work_kind,
        Some(goat2_contracts::BotWorkKind::Coding)
    );
}

#[test]
fn display_parent_preserves_absent_root_and_nested_card_states() {
    let mut value = serde_json::to_value(card()).unwrap();
    assert!(value.get("organizedParentThreadId").is_none());
    for parent in [serde_json::Value::Null, serde_json::json!("outer")] {
        value["organizedParentThreadId"] = parent.clone();
        let decoded: ThreadCard = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(decoded)
                .unwrap()
                .get("organizedParentThreadId"),
            Some(&parent)
        );
    }
}

#[tokio::test]
async fn restore_deleted_channel_and_unlinked_bot_threads_never_pollutes_chat_tabs() {
    use goat2_contracts::{
        BotFace, BotRole, EngineConfig, FollowUpMode, ModelSelection, ParentRef,
        ProviderInstanceId, RuntimeMode, ThreadCreated, ThreadKind,
    };

    let tmp = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(tmp.path()).unwrap();
    let mut opts = crate::core::HostOptions::new(
        tmp.path().to_path_buf(),
        1,
        "t".into(),
        tmp.path().display().to_string(),
    );
    opts.soft_delete_receipts = Some(true);
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(tmp.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let selection = ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-5".into(),
        options: None,
    };
    let bot = crate::bot::registry::create_bot(
        &host,
        "Ops".into(),
        "Ops bot".into(),
        BotFace {
            shape: "circle".into(),
            color: "#225588".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        selection.clone(),
        BotRole::Member,
    )
    .unwrap();

    let mk_engine = || EngineConfig {
        additional_workspace_roots: None,
        provider_instance_id: selection.instance_id.clone(),
        model_selection: selection.clone(),
        runtime_mode: RuntimeMode::FullAccess,
        interaction_mode: None,
        cwd: tmp.path().display().to_string(),
    };

    // 1. Linked external channel thread (ThreadKind::Bot + bot_id + parent, NOT a chat tab).
    let channel_id = ThreadId::new("thr_slack_C123_1");
    host.create(
        &channel_id,
        ThreadCreated {
            kind: ThreadKind::Bot,
            title: "Slack #ops".into(),
            project_id: None,
            bot_id: Some(bot.bot_id.clone()),
            parent: Some(ParentRef::escalation_only(
                bot.session_thread_id.clone(),
                goat2_contracts::ItemId::new("channel-parent"),
            )),
            launched_by: None,
            side_chat_of: None,
            workspace: None,
            engine: mk_engine(),
            follow_up_mode: FollowUpMode::Followup,
            capability_ceiling: None,
            forked_from: None,
            engine_ref: None,
            client_request_id: None,
            request_hash: None,
            bot_work_kind: None,
            google_workspace_connectors: None,
        },
    )
    .unwrap();

    // 2. Unlinked external channel thread (ThreadKind::Bot with bot_id: None).
    let unlinked_id = ThreadId::new("thr_slack_unlinked_U999");
    host.create(
        &unlinked_id,
        ThreadCreated {
            kind: ThreadKind::Bot,
            title: "Slack unlinked".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            workspace: None,
            engine: mk_engine(),
            follow_up_mode: FollowUpMode::Followup,
            capability_ceiling: None,
            forked_from: None,
            engine_ref: None,
            client_request_id: None,
            request_hash: None,
            bot_work_kind: None,
            google_workspace_connectors: None,
        },
    )
    .unwrap();

    // 3. Regular non-bot thread for contrast in receipt_targets_bot_thread.
    let regular_id = ThreadId::new("thr_regular_1");
    host.create(
        &regular_id,
        ThreadCreated {
            kind: ThreadKind::User,
            title: "Regular".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            workspace: None,
            engine: mk_engine(),
            follow_up_mode: FollowUpMode::Followup,
            capability_ceiling: None,
            forked_from: None,
            engine_ref: None,
            client_request_id: None,
            request_hash: None,
            bot_work_kind: None,
            google_workspace_connectors: None,
        },
    )
    .unwrap();

    let chan_receipt = host.delete_thread_with_receipt(&channel_id).await.unwrap();
    let unlinked_receipt = host.delete_thread_with_receipt(&unlinked_id).await.unwrap();
    let regular_receipt = host.delete_thread_with_receipt(&regular_id).await.unwrap();

    assert!(host.receipt_targets_bot_thread(&chan_receipt.receipt_id));
    assert!(host.receipt_targets_bot_thread(&unlinked_receipt.receipt_id));
    assert!(!host.receipt_targets_bot_thread(&regular_receipt.receipt_id));

    // Even with a 0-tab cap, restoring a channel thread and an unlinked bot thread succeeds and
    // NEVER inserts either into bot.chat_tabs.
    let restored_chan = host
        .restore_deleted_thread_with_bot_tab_cap(&chan_receipt.receipt_id, 0)
        .await
        .expect("channel thread restores cleanly");
    assert_eq!(restored_chan.id, channel_id);
    let restored_unlinked = host
        .restore_deleted_thread_with_bot_tab_cap(&unlinked_receipt.receipt_id, 0)
        .await
        .expect("unlinked channel thread restores cleanly");
    assert_eq!(restored_unlinked.id, unlinked_id);

    let after = host.bot(&bot.bot_id).unwrap();
    assert!(
        after.chat_tabs.is_empty(),
        "channel threads must never be pushed into bot.chat_tabs"
    );
    assert!(!after.owns_chat(&channel_id));
    assert!(!after.owns_chat(&unlinked_id));
    host.shutdown().await;
}
