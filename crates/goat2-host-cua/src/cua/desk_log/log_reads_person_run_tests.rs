// Included by log_reads.rs's tests: a person's run that also holds inputs from the thread's own
// local ancestors (a launch message, a `thread.send` follow-up) is the person's run; those agent
// inputs are data there, like host wakes (owner 2026-12-11, live Turn 2 bug).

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
            inspect_run_inputs_in(events.iter(), &RunId::new("run_1"), &allowed, allow_child_wakes),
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
            inspect_run_inputs_in(events.iter(), &RunId::new("run_1"), &allowed, allow_child_wakes),
            no_deps
        );
    }
}

#[test]
fn agent_only_runs_and_non_ancestor_senders_keep_their_checks() {
    let allowed = ancestors(&["thr_coord"]);
    // No person: the ancestor's input stays a dependency the caller verifies recursively.
    let events = [ancestor_send("in_a", "thr_coord"), started("run_1", &["in_a"])];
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
    let late: std::collections::HashSet<goat2_contracts::InputId> =
        ["in_p", "in_x"].iter().map(|i| goat2_contracts::InputId::new(*i)).collect();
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
    let one_dep = |result: RunInputProvenance| {
        matches!(result, RunInputProvenance::Authorized { ref agent_deps, .. } if agent_deps.len() == 1)
    };
    // In flight: the launcher's input still needs its sender run verified.
    assert!(one_dep(inspect_run_inputs_in(base.iter(), &run, &allowed, true)));
    for unsettled in [
        goat2_contracts::DeliveryOutcome::KnownUnknown,
        goat2_contracts::DeliveryOutcome::Declined,
    ] {
        let events: Vec<LogEvent> = base.iter().cloned().chain([outcome(unsettled)]).collect();
        assert!(one_dep(inspect_run_inputs_in(events.iter(), &run, &allowed, true)));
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
    assert!(one_dep(inspect_run_inputs_in(events.iter(), &run, &allowed, true)));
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
