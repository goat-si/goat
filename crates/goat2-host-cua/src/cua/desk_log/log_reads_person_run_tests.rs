use super::*;

#[test]
fn parse_child_wake_run_id_supports_local_report_and_question_and_rejects_remote() {
    let child = ThreadId::new("thr_child_1");
    let hash = "a".repeat(64);
    assert_eq!(
        parse_child_wake_run_id("child:thr_child_1:run_1", &child),
        Some(RunId::new("run_1"))
    );
    assert_eq!(
        parse_child_wake_run_id("child:thr_child_1:restart", &child),
        None
    );
    assert_eq!(
        parse_child_wake_run_id("local-complete:corr_1:run_2", &child),
        Some(RunId::new("run_2"))
    );
    assert_eq!(
        parse_child_wake_run_id("local-preparation:corr_1:run_3", &child),
        Some(RunId::new("run_3"))
    );
    assert_eq!(
        parse_child_wake_run_id("local-report:corr_1:run:run_4:seq:1", &child),
        Some(RunId::new("run_4"))
    );
    assert_eq!(
        parse_child_wake_run_id("local-report:corr_1:run:run_5:key:seq:2", &child),
        Some(RunId::new("run_5"))
    );
    assert_eq!(
        parse_child_wake_run_id("local-report:corr_1:run:run_6:key:a:seq:9", &child),
        Some(RunId::new("run_6"))
    );
    assert_eq!(
        parse_child_wake_run_id(&format!("local-question:corr_1:run_7:{hash}"), &child),
        Some(RunId::new("run_7"))
    );
    assert_eq!(
        parse_child_wake_run_id(&format!("local-question:corr_1:{hash}"), &child),
        None
    );
    assert_eq!(
        parse_legacy_local_question_hash(&format!("local-question:corr_1:{hash}")),
        Some(hash.clone())
    );
    // Remote and malformed keys must fail closed (None).
    assert_eq!(
        parse_child_wake_run_id("remote-report:corr_1:run:run_x:seq:1", &child),
        None
    );
    assert_eq!(
        parse_child_wake_run_id("remote-complete:corr_1:run_x", &child),
        None
    );
    assert_eq!(
        parse_child_wake_run_id("local-report:corr_1:seq:1", &child),
        None
    );
    assert_eq!(
        parse_child_wake_run_id("local-report:corr_1:run:bad:run:key:k", &child),
        None
    );
    assert_eq!(
        parse_child_wake_run_id("local-question:corr_1:run_7:not_a_sha256", &child),
        None
    );
    assert_eq!(
        parse_legacy_local_question_hash(&format!("local-question:corr_1:run_7:{hash}")),
        None
    );
}

fn accepted(id: &str, from: serde_json::Value, key: &str, extra: serde_json::Value) -> LogEvent {
    let mut v = serde_json::json!({
        "inputId": id,
        "from": from,
        "mode": "followup",
        "text": "t",
        "clientRequestId": key,
    });
    if let (Some(obj), Some(more)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in more {
            obj.insert(k.clone(), val.clone());
        }
    }
    LogEvent::InputAccepted(serde_json::from_value(v).unwrap())
}

fn person(id: &str) -> LogEvent {
    accepted(
        id,
        serde_json::json!({"kind": "user"}),
        &format!("c-{id}"),
        serde_json::json!({}),
    )
}

fn remote_report(id: &str) -> LogEvent {
    accepted(
        id,
        serde_json::json!({"kind": "child", "threadId": "thr_remote_peer"}),
        "remote-report:corr_live:seq:1",
        serde_json::json!({}),
    )
}

fn pr_watch(id: &str) -> LogEvent {
    accepted(
        id,
        serde_json::json!({"kind": "system"}),
        "pr-watch:progress:batch_1",
        serde_json::json!({}),
    )
}

fn scheduled(id: &str) -> LogEvent {
    accepted(
        id,
        serde_json::json!({"kind": "system"}),
        "firing_1",
        serde_json::json!({}),
    )
}

fn started(run: &str, inputs: &[&str]) -> LogEvent {
    LogEvent::RunStarted(goat2_contracts::RunStarted {
        run_id: RunId::new(run),
        input_ids: inputs
            .iter()
            .map(|i| goat2_contracts::InputId::new(*i))
            .collect(),
        generation: 1,
        engine_ref: None,
    })
}

fn steered(run: &str, input: &str) -> LogEvent {
    LogEvent::InputDelivered(goat2_contracts::InputDelivered {
        input_id: goat2_contracts::InputId::new(input),
        run_id: RunId::new(run),
        delivered_as: goat2_contracts::DeliveredAs::Steer,
        outcome: goat2_contracts::DeliveryOutcome::Accepted,
    })
}

fn authorized(events: &[LogEvent], allow_child_wakes: bool) -> RunInputProvenance {
    inspect_run_inputs_in(
        events.iter(),
        &RunId::new("run_1"),
        &std::collections::HashSet::new(),
        allow_child_wakes,
    )
}

/// Live coordinator bug: a person's message and a remote report / PR watch update that
/// arrives seconds later land in the same run (batched start or steer). The wake is data the
/// host relays; it must not strip the person's run of its FullAccess provenance.
#[test]
fn person_run_with_concurrent_host_wakes_stays_authorized() {
    let no_deps = RunInputProvenance::Authorized {
        agent_deps: Vec::new(),
        child_wake_deps: Vec::new(),
    };
    for allow_child_wakes in [false, true] {
        // Remote report and PR watch update steered into the person's run.
        let events = [
            person("in_p"),
            started("run_1", &["in_p"]),
            remote_report("in_r"),
            steered("run_1", "in_r"),
            pr_watch("in_w"),
            steered("run_1", "in_w"),
        ];
        assert_eq!(authorized(&events, allow_child_wakes), no_deps);
        // Both batched into the run's start with the person's message.
        let events = [
            person("in_p"),
            remote_report("in_r"),
            pr_watch("in_w"),
            started("run_1", &["in_p", "in_r", "in_w"]),
        ];
        assert_eq!(authorized(&events, allow_child_wakes), no_deps);
    }
}

/// The boundary stays: a run with no person input fails closed on remote data, and a person
/// run still fails closed on inputs that are not host wakes (a scheduled firing, Slack).
#[test]
fn wake_only_runs_and_non_wake_untrusted_inputs_still_fail_closed() {
    for allow_child_wakes in [false, true] {
        let events = [remote_report("in_r"), started("run_1", &["in_r"])];
        let result = authorized(&events, allow_child_wakes);
        if allow_child_wakes {
            // Classified as a child wake whose owner the caller must verify (it fails there).
            assert!(matches!(
                result,
                RunInputProvenance::Authorized { ref child_wake_deps, .. } if child_wake_deps.len() == 1
            ));
        } else {
            assert_eq!(result, RunInputProvenance::Unauthorized);
        }
        let events = [pr_watch("in_w"), started("run_1", &["in_w"])];
        assert_eq!(
            authorized(&events, allow_child_wakes),
            RunInputProvenance::Unauthorized
        );
        let events = [
            person("in_p"),
            started("run_1", &["in_p"]),
            scheduled("in_s"),
            steered("run_1", "in_s"),
        ];
        assert_eq!(
            authorized(&events, allow_child_wakes),
            RunInputProvenance::Unauthorized
        );
        let slack = accepted(
            "in_k",
            serde_json::json!({
                "kind": "slack", "connectionId": "c", "teamId": "t", "channelId": "ch",
                "userId": "u", "messageTs": "1", "replyAddress": {"kind": "channel", "channelId": "ch"}
            }),
            "slack:c:1",
            serde_json::json!({}),
        );
        let events = [person("in_p"), slack, started("run_1", &["in_p", "in_k"])];
        assert_eq!(
            authorized(&events, allow_child_wakes),
            RunInputProvenance::Unauthorized
        );
        // An agent-created input that imitates a wake key is not a host wake.
        let forged = accepted(
            "in_f",
            serde_json::json!({"kind": "system"}),
            "pr-watch:progress:forged",
            serde_json::json!({"createdBy": "agent", "creationSource": "mcp"}),
        );
        let events = [person("in_p"), forged, started("run_1", &["in_p", "in_f"])];
        assert_eq!(
            authorized(&events, allow_child_wakes),
            RunInputProvenance::Unauthorized
        );
    }
}

fn ancestor_send(id: &str, sender: &str) -> LogEvent {
    accepted(
        id,
        serde_json::json!({"kind": "system"}),
        &format!("mcp-send-{id}"),
        serde_json::json!({
            "createdBy": "agent",
            "creationSource": "mcp",
            "senderThreadId": sender
        }),
    )
}

fn ancestors(ids: &[&str]) -> std::collections::HashSet<ThreadId> {
    ids.iter().map(|id| ThreadId::new(*id)).collect()
}

#[test]
fn person_run_with_ancestor_agent_inputs_needs_no_sender_run_verification() {
    let allowed = ancestors(&["thr_coord"]);
    let no_deps = RunInputProvenance::Authorized {
        agent_deps: Vec::new(),
        child_wake_deps: Vec::new(),
    };
    for allow_child_wakes in [false, true] {
        // The coordinator's follow-up batched with the person's message into one run start.
        let events = [
            person("in_p"),
            ancestor_send("in_a", "thr_coord"),
            started("run_1", &["in_a", "in_p"]),
        ];
        assert_eq!(
            inspect_run_inputs_in(
                events.iter(),
                &RunId::new("run_1"),
                &allowed,
                allow_child_wakes
            ),
            no_deps
        );
        // A launched run the person then steered into.
        let events = [
            ancestor_send("in_a", "thr_coord"),
            started("run_1", &["in_a"]),
            person("in_p"),
            steered("run_1", "in_p"),
        ];
        assert_eq!(
            inspect_run_inputs_in(
                events.iter(),
                &RunId::new("run_1"),
                &allowed,
                allow_child_wakes
            ),
            no_deps
        );
    }
}

#[test]
fn agent_only_runs_and_non_ancestor_senders_keep_their_checks() {
    let allowed = ancestors(&["thr_coord"]);
    // No person: the ancestor's input stays a dependency the caller verifies recursively.
    let events = [
        ancestor_send("in_a", "thr_coord"),
        started("run_1", &["in_a"]),
    ];
    assert!(matches!(
        inspect_run_inputs_in(events.iter(), &RunId::new("run_1"), &allowed, true),
        RunInputProvenance::Authorized { ref agent_deps, .. } if agent_deps.len() == 1
    ));
    // A person's run with an input from a thread that is not an ancestor fails closed.
    let events = [
        person("in_p"),
        started("run_1", &["in_p"]),
        ancestor_send("in_x", "thr_sibling"),
        steered("run_1", "in_x"),
    ];
    assert_eq!(
        inspect_run_inputs_in(events.iter(), &RunId::new("run_1"), &allowed, true),
        RunInputProvenance::Unauthorized
    );
    // A top-level thread has no ancestors: any agent input fails closed, person or not.
    let events = [
        person("in_p"),
        ancestor_send("in_a", "thr_coord"),
        started("run_1", &["in_p", "in_a"]),
    ];
    assert_eq!(
        inspect_run_inputs_in(
            events.iter(),
            &RunId::new("run_1"),
            &std::collections::HashSet::new(),
            true
        ),
        RunInputProvenance::Unauthorized
    );
}

#[test]
fn late_person_steer_neither_authorizes_nor_poisons_while_late_untrusted_input_still_poisons() {
    let late: std::collections::HashSet<goat2_contracts::InputId> = ["in_p", "in_x"]
        .iter()
        .map(|i| goat2_contracts::InputId::new(*i))
        .collect();
    let run = RunId::new("run_1");
    let none: std::collections::HashSet<ThreadId> = std::collections::HashSet::new();
    let on_time = std::collections::HashSet::new();
    // A wake-only run the person steered into after the dispatch: the wake stays a dependency.
    let events = [
        remote_report("in_r"),
        started("run_1", &["in_r"]),
        person("in_p"),
        steered("run_1", "in_p"),
    ];
    assert!(matches!(
        inspect_run_inputs_before(events.iter(), &run, &none, true, &late),
        RunInputProvenance::Authorized { ref child_wake_deps, .. } if child_wake_deps.len() == 1
    ));
    assert_eq!(
        inspect_run_inputs_before(events.iter(), &run, &none, false, &late),
        RunInputProvenance::Unauthorized
    );
    // The same steer before the dispatch makes it the person's run.
    assert_eq!(
        inspect_run_inputs_before(events.iter(), &run, &none, true, &on_time),
        RunInputProvenance::Authorized {
            agent_deps: Vec::new(),
            child_wake_deps: Vec::new(),
        }
    );
    // A late untrusted steer (a scheduled firing) still fails the person's run closed.
    let events = [
        person("in_q"),
        started("run_1", &["in_q"]),
        scheduled("in_x"),
        steered("run_1", "in_x"),
    ];
    assert_eq!(
        inspect_run_inputs_before(events.iter(), &run, &none, true, &late),
        RunInputProvenance::Unauthorized
    );
}

#[test]
fn person_steer_counts_only_once_the_engine_accepted_it() {
    let allowed = ancestors(&["thr_coord"]);
    let run = RunId::new("run_1");
    let steering = LogEvent::InputSteering(goat2_contracts::InputSteering {
        input_id: goat2_contracts::InputId::new("in_p"),
        run_id: run.clone(),
    });
    let outcome = |outcome| {
        LogEvent::InputDelivered(goat2_contracts::InputDelivered {
            input_id: goat2_contracts::InputId::new("in_p"),
            run_id: RunId::new("run_1"),
            delivered_as: goat2_contracts::DeliveredAs::Steer,
            outcome,
        })
    };
    let base = [
        ancestor_send("in_a", "thr_coord"),
        started("run_1", &["in_a"]),
        person("in_p"),
        steering,
    ];
    let one_dep = |result: RunInputProvenance| matches!(result, RunInputProvenance::Authorized { ref agent_deps, .. } if agent_deps.len() == 1);
    // In flight: the launcher's input still needs its sender run verified.
    assert!(one_dep(inspect_run_inputs_in(
        base.iter(),
        &run,
        &allowed,
        true
    )));
    for unsettled in [
        goat2_contracts::DeliveryOutcome::KnownUnknown,
        goat2_contracts::DeliveryOutcome::Declined,
    ] {
        let events: Vec<LogEvent> = base.iter().cloned().chain([outcome(unsettled)]).collect();
        assert!(one_dep(inspect_run_inputs_in(
            events.iter(),
            &run,
            &allowed,
            true
        )));
    }
    // Accepted, then cancelled by the engine (requeued): the latest outcome decides.
    let events: Vec<LogEvent> = base
        .iter()
        .cloned()
        .chain([
            outcome(goat2_contracts::DeliveryOutcome::Accepted),
            outcome(goat2_contracts::DeliveryOutcome::Declined),
        ])
        .collect();
    assert!(one_dep(inspect_run_inputs_in(
        events.iter(),
        &run,
        &allowed,
        true
    )));
    let events: Vec<LogEvent> = base
        .iter()
        .cloned()
        .chain([outcome(goat2_contracts::DeliveryOutcome::Accepted)])
        .collect();
    assert_eq!(
        inspect_run_inputs_in(events.iter(), &run, &allowed, true),
        RunInputProvenance::Authorized {
            agent_deps: Vec::new(),
            child_wake_deps: Vec::new(),
        }
    );
}

#[test]
fn remote_launch_input_matching_is_exact_colon_safe_and_waived_only_in_started_set_with_person() {
    use crate::gate_log::Selector as _;

    let origin = RemoteLaunchOrigin {
        thread_id: ThreadId::new("thr_win_1"),
        origin_thread_id: "thr_hub:origin".to_owned(),
    };
    let remote_launch = |id: &str, key: &str| {
        accepted(
            id,
            serde_json::json!({"kind": "user"}),
            key,
            serde_json::json!({"createdBy": "agent", "creationSource": "mcp"}),
        )
    };
    let remote_send = |id: &str, key: &str| {
        accepted(
            id,
            serde_json::json!({"kind": "system"}),
            key,
            serde_json::json!({"createdBy": "agent", "creationSource": "mcp"}),
        )
    };
    fn extract(ev: &LogEvent) -> &goat2_contracts::InputAccepted {
        match ev {
            LogEvent::InputAccepted(i) => i,
            _ => unreachable!(),
        }
    }

    // Valid unkeyed and keyed (including colons inside origin_thread_id and dedupe key).
    let unkeyed = remote_launch("in_u", "remote:thr_win_1:launch");
    let keyed = remote_launch("in_k", "remote:mbp-hub:thr_hub:origin:launch:k:1:2");
    assert!(is_remote_launch_input_for(extract(&unkeyed), &origin));
    assert!(is_remote_launch_input_for(extract(&keyed), &origin));

    // DeskEvents::keep preserves the remote-launch key while scrubbing text.
    let mut selector = DeskEvents;
    let slimmed = selector.keep(&keyed).expect("kept in DeskEvents");
    assert!(is_remote_launch_input_for(extract(&slimmed), &origin));

    // Rejected shapes: remote thread.send (System), empty peer/key, wrong origin, local mcp key.
    for bad in [
        remote_send("b1", "remote:thr_win_1:launch"),
        remote_send("b2", "remote:mbp-hub:thr_hub:origin:send:call_1"),
        remote_launch("b3", "remote::thr_hub:origin:launch:k1"),
        remote_launch("b4", "remote:mbp-hub:thr_hub:origin:launch:   "),
        remote_launch("b5", "remote:mbp-hub:thr_other:launch:k1"),
        remote_launch("b6", "remote:thr_other:launch"),
        remote_launch("b7", "mcp:thr_win_1:launch"),
    ] {
        assert!(
            !is_remote_launch_input_for(extract(&bad), &origin),
            "must reject {bad:?}"
        );
    }

    let none = std::collections::HashSet::new();
    let on_time = std::collections::HashSet::new();
    let run = RunId::new("run_1");
    let no_deps = RunInputProvenance::Authorized {
        agent_deps: Vec::new(),
        child_wake_deps: Vec::new(),
    };

    // Without a person input, Turn 1 fails closed.
    let events = [keyed.clone(), started("run_1", &["in_k"])];
    assert_eq!(
        inspect_run_inputs_with_origin(events.iter(), &run, &none, true, &on_time, Some(&origin)),
        RunInputProvenance::Unauthorized
    );

    // With an accepted on-time person steer, Turn 1 is authorized (and survives DeskEvents).
    let events = [
        slimmed,
        started("run_1", &["in_k"]),
        person("in_p"),
        steered("run_1", "in_p"),
        pr_watch("in_w"),
        steered("run_1", "in_w"),
    ];
    assert_eq!(
        inspect_run_inputs_with_origin(events.iter(), &run, &none, true, &on_time, Some(&origin)),
        no_deps
    );

    // Late person steer (dispatch point before steer) still fails closed.
    let late: std::collections::HashSet<goat2_contracts::InputId> =
        [goat2_contracts::InputId::new("in_p")]
            .into_iter()
            .collect();
    assert_eq!(
        inspect_run_inputs_with_origin(events.iter(), &run, &none, true, &late, Some(&origin)),
        RunInputProvenance::Unauthorized
    );

    // Defense-in-depth (A-Gate R1 P2-1): a RemoteLaunch-shaped input arriving as a mid-run steer
    // (not in `started_set`) MUST fail closed even in a person run!
    let steer_launch_events = [
        person("in_p"),
        started("run_1", &["in_p"]),
        keyed,
        steered("run_1", "in_k"),
    ];
    assert_eq!(
        inspect_run_inputs_with_origin(
            steer_launch_events.iter(),
            &run,
            &none,
            true,
            &on_time,
            Some(&origin)
        ),
        RunInputProvenance::Unauthorized
    );

    // Remote thread.send steered into a person run ALWAYS fails closed.
    let send_events = [
        person("in_p"),
        started("run_1", &["in_p"]),
        remote_send("in_s", "remote:mbp-hub:thr_hub:origin:send:call_1"),
        steered("run_1", "in_s"),
    ];
    assert_eq!(
        inspect_run_inputs_with_origin(
            send_events.iter(),
            &run,
            &none,
            true,
            &on_time,
            Some(&origin)
        ),
        RunInputProvenance::Unauthorized
    );
}

/// The control gates take a run for the person's by its inputs: what they typed in the app or on the phone,
/// never a merge-back, although that is logged as theirs.
#[test]
fn a_phone_message_is_a_persons_and_a_merge_back_is_not() {
    let is_persons = |extra: serde_json::Value| {
        let from = serde_json::json!({"kind": "user"});
        let events = [accepted("in_1", from, "k", extra), started("r1", &["in_1"])];
        run_inputs_authorized_in(&events, &RunId::new("r1"), &Default::default())
    };
    assert!(is_persons(serde_json::json!({})));
    assert!(is_persons(serde_json::json!({"creationSource": "mobile"})));
    assert!(!is_persons(serde_json::json!({"kind": "merge_back"})));
    assert!(!is_persons(serde_json::json!({"creationSource": "mcp"})));
}
