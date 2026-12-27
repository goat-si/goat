// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

#[test]
fn a_revoke_supersedes_earlier_always_allow_and_a_later_one_grants_again() {
    let t = ThreadId::new("t");
    let app = "com.apple.TextEdit";
    let ask = |run: &str| request_id(&t, &RunId::new(run), app);
    let named = |id: RequestId, run: Option<&str>, summary: String, cua_app: Option<&str>| {
        let mut e = opened(id, run.unwrap_or("x"), RequestOrigin::Engine);
        if let LogEvent::RequestOpened(o) = &mut e {
            o.run_id = run.map(RunId::new);
            o.summary = summary;
            o.computer_use_app = cua_app.map(|a| ComputerUseApp { app: a.to_owned() });
        }
        e
    };
    let grant = |run: &str| {
        vec![
            named(
                ask(run),
                Some(run),
                format!("{ASK_PREFIX}{app}?"),
                Some(app),
            ),
            resolved(ask(run), RequestOutcome::AcceptForSession),
        ]
    };
    let revoke = |n: u32| {
        let id = attempt_id(&revoke_request_base(&t, app), n);
        vec![
            named(
                id.clone(),
                None,
                format!("{REVOKED_PREFIX}{app}"),
                Some(app),
            ),
            resolved(id, RequestOutcome::Withdrawn),
        ]
    };
    let check = |events: Vec<LogEvent>| {
        (
            always_allowed_in(events.iter(), &t, app),
            always_allowed_apps_in(events.iter(), &t),
        )
    };
    assert_eq!(check(grant("r1")), (true, vec![app.to_owned()]));
    assert_eq!(check([grant("r1"), revoke(0)].concat()), (false, vec![]));
    assert_eq!(
        check([grant("r1"), revoke(0), grant("r2")].concat()),
        (true, vec![app.to_owned()])
    );
    assert_eq!(
        check([grant("r1"), revoke(0), grant("r2"), revoke(1)].concat()),
        (false, vec![])
    );
    // A revoke whose summary was clamped still revokes because scans use computer_use_app.
    let mut clamped_revoke = revoke(0);
    if let LogEvent::RequestOpened(o) = &mut clamped_revoke[0] {
        o.summary = "clamped".into();
    }
    assert_eq!(
        check([grant("r1"), clamped_revoke].concat()),
        (false, vec![])
    );
    // A revoke not resolved Withdrawn does not revoke.
    let mut non_withdrawn = revoke(0);
    if let LogEvent::RequestResolved(r) = &mut non_withdrawn[1] {
        r.outcome = RequestOutcome::Cancel;
    }
    assert_eq!(
        check([grant("r1"), non_withdrawn].concat()),
        (true, vec![app.to_owned()])
    );
    // A revoke opened by an agent, under a run, or of another thread counts for nothing.
    let mut agent = revoke(0);
    if let LogEvent::RequestOpened(o) = &mut agent[0] {
        o.origin = Some(RequestOrigin::Agent);
    }
    assert!(check([grant("r1"), agent].concat()).0);
    let mut in_run = revoke(0);
    if let LogEvent::RequestOpened(o) = &mut in_run[0] {
        o.run_id = Some(RunId::new("r1"));
    }
    assert!(check([grant("r1"), in_run].concat()).0);
    let other = ThreadId::new("t2");
    let id = revoke_request_base(&other, app);
    let foreign = vec![
        named(
            id.clone(),
            None,
            format!("{REVOKED_PREFIX}{app}"),
            Some(app),
        ),
        resolved(id, RequestOutcome::Withdrawn),
    ];
    assert!(check([grant("r1"), foreign].concat()).0);
    // A computer_use_app naming another app than the id's, or absent computer_use_app, is ignored.
    let forged = [
        named(
            ask("r3"),
            Some("r3"),
            format!("{ASK_PREFIX}com.apple.Notes?"),
            Some("com.apple.Notes"),
        ),
        resolved(ask("r3"), RequestOutcome::AcceptForSession),
    ];
    assert_eq!(
        always_allowed_apps_in(forged.iter(), &t),
        Vec::<String>::new()
    );
    let missing_identity = vec![
        named(ask("r4"), Some("r4"), format!("{ASK_PREFIX}{app}?"), None),
        resolved(ask("r4"), RequestOutcome::AcceptForSession),
    ];
    assert_eq!(check(missing_identity), (false, vec![]));
    // Excluded apps can never be reported as always-allowed even from a hand-edited log.
    let excluded_app = "com.1password.1password";
    let excluded_id = request_id(&t, &RunId::new("r5"), excluded_app);
    let excluded_events = [
        named(
            excluded_id.clone(),
            Some("r5"),
            format!("{ASK_PREFIX}{excluded_app}?"),
            Some(excluded_app),
        ),
        resolved(excluded_id, RequestOutcome::AcceptForSession),
    ];
    assert!(!always_allowed_in(excluded_events.iter(), &t, excluded_app));
    assert!(always_allowed_apps_in(excluded_events.iter(), &t).is_empty());
}

#[test]
fn request_state_in_invalidates_allow_on_revoke_but_preserves_deny() {
    let t = ThreadId::new("t");
    let r = RunId::new("r1");
    let app = "com.apple.Keynote";
    let base = request_id(&t, &r, app);
    let rev_base = revoke_request_base(&t, app);
    let ask0 = opened_app(base.clone(), Some(r.as_str()), RequestOrigin::Engine, app);
    let rev0 = opened_app(rev_base.clone(), None, RequestOrigin::Engine, app);
    // AlwaysAllow then Withdrawn revoke -> ClosedAt(0) so answer() is None and ask() opens _1.
    let events = [
        ask0.clone(),
        resolved(base.clone(), RequestOutcome::AcceptForSession),
        rev0.clone(),
        resolved(rev_base.clone(), RequestOutcome::Withdrawn),
    ];
    assert_eq!(
        request_state_in(events.iter(), &base, Some(&rev_base), true),
        RequestState::ClosedAt(0)
    );
    // Deny then Withdrawn revoke -> stays Decided(Deny).
    let deny_events = [
        ask0,
        resolved(base.clone(), RequestOutcome::Decline),
        rev0,
        resolved(rev_base.clone(), RequestOutcome::Withdrawn),
    ];
    assert_eq!(
        request_state_in(deny_events.iter(), &base, Some(&rev_base), true),
        RequestState::Decided(AppAnswer::Deny)
    );
}

#[test]
fn mixed_batch_and_merge_back_inputs_are_not_person_started() {
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{
        EngineConfig, FollowUpMode, InputAccepted, InputId, InputKind, InputMode,
        ModelSelection, RunStarted, RuntimeMode, ThreadCreated,
    };
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let t = ThreadId::new("t");
    let run = RunId::new("r1");
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "t".into(),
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
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
 google_workspace_connectors: None,

    };
    store.create(&t, created).unwrap();
    let card = store.card(&t).unwrap();
    let mk_input = |id: &str, from: InputSource, kind: Option<InputKind>| {
        LogEvent::InputAccepted(InputAccepted {
            context_records: Vec::new(),
            input_id: InputId::new(id),
            from,
            mode: InputMode::Collect,
            text: "hi".into(),
            attachments: Vec::new(),
            client_request_id: id.into(),
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            kind,
            source: None,
            request_hash: None,
            starts_run: true,
            model_override: None,
            quoted_message: None, trigger: None,
        })
    };
    let started = |ids: &[&str]| {
        LogEvent::RunStarted(RunStarted {
            run_id: run.clone(),
            input_ids: ids.iter().map(|s| InputId::new(*s)).collect(),
            generation: 1,
            engine_ref: None,
        })
    };
    // Mixed user + system batch -> false (fails closed).
    let mixed = [
        mk_input("u1", InputSource::User, None),
        mk_input("s1", InputSource::System, None),
        started(&["u1", "s1"]),
    ];
    assert!(!person_started_in(&card, mixed.iter(), &run));
    // Empty input_ids -> false.
    assert!(!person_started_in(&card, [started(&[])].iter(), &run));
    // InputKind::MergeBack even with User source -> false.
    let merge_kind = [
        mk_input("m1", InputSource::User, Some(InputKind::MergeBack)),
        started(&["m1"]),
    ];
    assert!(!person_started_in(&card, merge_kind.iter(), &run));
    // Two pure user inputs -> true.
    let pure_user = [
        mk_input("u1", InputSource::User, None),
        mk_input("u2", InputSource::User, None),
        started(&["u1", "u2"]),
    ];
    assert!(person_started_in(&card, pure_user.iter(), &run));
}

fn opened_app(id: RequestId, run: Option<&str>, origin: RequestOrigin, app: &str) -> LogEvent {
    let mut e = opened(id, run.unwrap_or("x"), origin);
    if let LogEvent::RequestOpened(o) = &mut e {
        o.run_id = run.map(RunId::new);
        o.summary = clamp_summary(match run {
            Some(_) => format!("{ASK_PREFIX}{app}?"),
            None => format!("{REVOKED_PREFIX}{app}"),
        });
        o.computer_use_app = Some(ComputerUseApp {
            app: app.to_owned(),
        });
    }
    e
}

fn opened(id: RequestId, run: &str, origin: RequestOrigin) -> LogEvent {
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id: id,
        run_id: Some(RunId::new(run)),
        item_id: None,
        kind: RequestKind::Approval,
        summary: "s".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(origin),
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

fn resolved(id: RequestId, outcome: RequestOutcome) -> LogEvent {
    LogEvent::RequestResolved(goat2_contracts::RequestResolved {
        request_id: id,
        outcome,
        option_id: None,
        text: None,
        answers: None,
    })
}

/// 5f review P2: the log scan behind a persisted Always allow.
#[test]
fn only_a_persons_always_allow_on_this_threads_request_for_the_app_counts() {
    let t = ThreadId::new("t");
    let app = "com.apple.TextEdit";
    let id =
        |thread: &ThreadId, run: &str, app: &str| request_id(thread, &RunId::new(run), app);
    let check = |events: Vec<LogEvent>| always_allowed_in(events.iter(), &t, app);
    // The person's AcceptForSession in an earlier run, also on a later attempt.
    assert!(check(vec![
        opened_app(id(&t, "r1", app), Some("r1"), RequestOrigin::Engine, app),
        resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
    ]));
    let second = RequestId::new(format!("{}_1", id(&t, "r1", app)));
    assert!(check(vec![
        opened_app(second.clone(), Some("r1"), RequestOrigin::Engine, app),
        resolved(second, RequestOutcome::AcceptForSession),
    ]));
    // Any other outcome decides nothing lasting.
    for outcome in [
        RequestOutcome::Accept,
        RequestOutcome::Decline,
        RequestOutcome::Cancel,
        RequestOutcome::Withdrawn,
        RequestOutcome::AcceptAlways,
    ] {
        assert!(
            !check(vec![
                opened_app(id(&t, "r1", app), Some("r1"), RequestOrigin::Engine, app),
                resolved(id(&t, "r1", app), outcome.clone()),
            ]),
            "{outcome:?}"
        );
    }
    // An agent-origin request with the same id, another app's, another thread's.
    assert!(!check(vec![
        opened_app(id(&t, "r1", app), Some("r1"), RequestOrigin::Agent, app),
        resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
    ]));
    assert!(!check(vec![
        opened_app(
            id(&t, "r1", "com.apple.Notes"),
            Some("r1"),
            RequestOrigin::Engine,
            "com.apple.Notes",
        ),
        resolved(
            id(&t, "r1", "com.apple.Notes"),
            RequestOutcome::AcceptForSession
        ),
    ]));
    let other = ThreadId::new("t2");
    assert!(!check(vec![
        opened_app(
            id(&other, "r1", app),
            Some("r1"),
            RequestOrigin::Engine,
            app,
        ),
        resolved(id(&other, "r1", app), RequestOutcome::AcceptForSession),
    ]));
    // A resolution with no matching engine request, and a request opened under another run.
    assert!(!check(vec![resolved(
        id(&t, "r1", app),
        RequestOutcome::AcceptForSession
    )]));
    assert!(!check(vec![
        opened_app(id(&t, "r1", app), Some("r2"), RequestOrigin::Engine, app),
        resolved(id(&t, "r1", app), RequestOutcome::AcceptForSession),
    ]));
}

#[test]
fn the_open_permission_request_is_its_latest_attempt() {
    let t = ThreadId::new("t");
    let r = RunId::new("r");
    let base = permission_request_id(&t, &r);
    let later = RequestId::new(format!("{base}_2"));
    let other = permission_request_id(&t, &RunId::new("r2"));
    let unrelated = RequestId::new("ask_1");
    assert_eq!(open_permission_request([&base], &t, &r), Some(base.clone()));
    assert_eq!(
        open_permission_request([&other, &later, &unrelated], &t, &r),
        Some(later)
    );
    assert_eq!(open_permission_request([&other, &unrelated], &t, &r), None);
    let forged = RequestId::new(format!("{base}_x"));
    assert_eq!(open_permission_request([&forged], &t, &r), None);
}

#[test]
fn one_permission_request_per_thread_and_run() {
    let t = ThreadId::new("t");
    let r = RunId::new("r");
    let id = permission_request_id(&t, &r);
    assert!(is_desk_request(&id));
    assert_eq!(id, permission_request_id(&t, &r));
    assert_ne!(id, permission_request_id(&t, &RunId::new("r2")));
    assert_ne!(id, permission_request_id(&ThreadId::new("t2"), &r));
    assert_ne!(id, request_id(&t, &r, "cua.permissions"));
}

#[test]
fn one_resume_request_per_thread_run_and_pause() {
    let t = ThreadId::new("t");
    let r = RunId::new("r");
    let id = resume_request_id(&t, &r, 1_000);
    assert!(is_desk_request(&id), "closed with its run like an approval");
    assert_eq!(id, resume_request_id(&t, &r, 1_000));
    assert_ne!(id, resume_request_id(&t, &r, 2_000));
    assert_ne!(id, resume_request_id(&t, &RunId::new("r2"), 1_000));
    assert_ne!(id, request_id(&t, &r, "1000"));
}

#[test]
fn one_request_per_thread_run_and_app() {
    let t = ThreadId::new("t");
    let r = RunId::new("r");
    assert_eq!(
        request_id(&t, &r, "com.apple.TextEdit"),
        request_id(&t, &r, "com.apple.TextEdit")
    );
    assert_ne!(
        request_id(&t, &r, "com.apple.TextEdit"),
        request_id(&t, &RunId::new("r2"), "com.apple.TextEdit")
    );
    assert_ne!(
        request_id(&t, &r, "com.apple.TextEdit"),
        request_id(&t, &r, "com.apple.Keynote")
    );
}

#[test]
fn attempts_follow_the_first_request() {
    let base = request_id(&ThreadId::new("t"), &RunId::new("r"), "Keynote");
    assert_eq!(attempt_id(&base, 0), base);
    assert_eq!(attempt_id(&base, 2).as_str(), format!("{base}_2"));
}

#[test]
fn only_a_persons_three_approval_outcomes_decide() {
    assert_eq!(
        answer_of(&RequestOutcome::Accept),
        Some(AppAnswer::AllowOnce)
    );
    assert_eq!(
        answer_of(&RequestOutcome::AcceptForSession),
        Some(AppAnswer::AlwaysAllow)
    );
    assert_eq!(answer_of(&RequestOutcome::Decline), Some(AppAnswer::Deny));
    for other in [
        RequestOutcome::Cancel,
        RequestOutcome::Withdrawn,
        RequestOutcome::Expired,
        RequestOutcome::Decided,
        RequestOutcome::AcceptAlways,
    ] {
        assert_eq!(answer_of(&other), None, "{other:?}");
    }
}

#[test]
fn the_request_is_one_only_a_person_answers() {
    assert!(crate::bot::decisions::human_required(
        &RequestKind::Approval
    ));
}

#[test]
fn run_inputs_authorized_in_validates_person_ancestor_steers_and_fails_closed() {
    use goat2_contracts::{
        DeliveredAs, DeliveryOutcome, InputAccepted, InputDelivered, InputId, InputKind,
        InputMode, InputSteering, RunStarted,
    };
    use std::collections::HashSet;

    let run = RunId::new("r-auth");
    let root = ThreadId::new("thr-root");
    let mid = ThreadId::new("thr-mid");
    let other = ThreadId::new("thr-other");
    let ancestors: HashSet<ThreadId> = [root.clone(), mid.clone()].into_iter().collect();
    let empty_ancestors: HashSet<ThreadId> = HashSet::new();

    let mk_input = |id: &str,
                    from: InputSource,
                    created_by: Option<Actor>,
                    sender: Option<ThreadId>,
                    src: Option<CreationSource>,
                    kind: Option<InputKind>| {
        LogEvent::InputAccepted(InputAccepted {
            input_id: InputId::new(id),
            from,
            created_by,
            sender_thread_id: sender,
            creation_source: src,
            mode: InputMode::Followup,
            text: "x".into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            client_request_id: id.into(),
            kind,
            source: None,
            request_hash: None,
            starts_run: false,
            model_override: None,
            quoted_message: None, trigger: None,
        })
    };
    let started = |ids: &[&str]| {
        LogEvent::RunStarted(RunStarted {
            run_id: run.clone(),
            input_ids: ids.iter().map(|s| InputId::new(*s)).collect(),
            generation: 1,
            engine_ref: None,
        })
    };

    // 1. thread.launch initial input (from: User, Agent, Mcp, sender = root) passes when root is ancestor.
    let launch_events = [
        mk_input(
            "l1",
            InputSource::User,
            Some(Actor::Agent),
            Some(root.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        started(&["l1"]),
    ];
    assert!(run_inputs_authorized_in(
        launch_events.iter(),
        &run,
        &ancestors
    ));
    assert!(!run_inputs_authorized_in(
        launch_events.iter(),
        &run,
        &empty_ancestors
    ));

    // 2. task.create / thread.send input (from: System, Agent, Mcp, sender = mid) passes when mid is ancestor.
    let task_events = [
        mk_input(
            "t1",
            InputSource::System,
            Some(Actor::Agent),
            Some(mid.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        started(&["t1"]),
    ];
    assert!(run_inputs_authorized_in(
        task_events.iter(),
        &run,
        &ancestors
    ));

    // 3. Non-ancestor sender fails closed.
    let non_ancestor = [
        mk_input(
            "o1",
            InputSource::System,
            Some(Actor::Agent),
            Some(other.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        started(&["o1"]),
    ];
    assert!(!run_inputs_authorized_in(
        non_ancestor.iter(),
        &run,
        &ancestors
    ));

    // 4. Verified ancestor steer keeps authorization; untrusted in-flight or accepted steer fails closed!
    let trusted_steer = [
        mk_input(
            "t1",
            InputSource::System,
            Some(Actor::Agent),
            Some(mid.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        started(&["t1"]),
        mk_input(
            "s-ok",
            InputSource::System,
            Some(Actor::Agent),
            Some(root.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        LogEvent::InputSteering(InputSteering {
            input_id: InputId::new("s-ok"),
            run_id: run.clone(),
        }),
        LogEvent::InputDelivered(InputDelivered {
            input_id: InputId::new("s-ok"),
            run_id: run.clone(),
            delivered_as: DeliveredAs::Steer,
            outcome: DeliveryOutcome::Accepted,
        }),
    ];
    assert!(run_inputs_authorized_in(
        trusted_steer.iter(),
        &run,
        &ancestors
    ));

    let untrusted_inflight_steer = [
        mk_input(
            "t1",
            InputSource::System,
            Some(Actor::Agent),
            Some(mid.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        started(&["t1"]),
        mk_input(
            "s-bad",
            InputSource::System,
            Some(Actor::Agent),
            Some(other.clone()),
            Some(CreationSource::Mcp),
            None,
        ),
        LogEvent::InputSteering(InputSteering {
            input_id: InputId::new("s-bad"),
            run_id: run.clone(),
        }),
    ];
    assert!(!run_inputs_authorized_in(
        untrusted_inflight_steer.iter(),
        &run,
        &ancestors
    ));

    // 5. Declined untrusted steer never entered the run, so it does not poison it.
    let mut declined_steer = untrusted_inflight_steer.to_vec();
    declined_steer.push(LogEvent::InputDelivered(InputDelivered {
        input_id: InputId::new("s-bad"),
        run_id: run.clone(),
        delivered_as: DeliveredAs::Steer,
        outcome: DeliveryOutcome::Declined,
    }));
    assert!(run_inputs_authorized_in(
        declined_steer.iter(),
        &run,
        &ancestors
    ));

    // 6. Accepted untrusted steer permanently disqualifies the run.
    let mut accepted_bad_steer = untrusted_inflight_steer.to_vec();
    accepted_bad_steer.push(LogEvent::InputDelivered(InputDelivered {
        input_id: InputId::new("s-bad"),
        run_id: run.clone(),
        delivered_as: DeliveredAs::Steer,
        outcome: DeliveryOutcome::Accepted,
    }));
    assert!(!run_inputs_authorized_in(
        accepted_bad_steer.iter(),
        &run,
        &ancestors
    ));
}
