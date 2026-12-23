//! Gate standing-approval unit tests (extracted from `gate.rs`).

use super::*;
use crate::gate_log::GateEvents;
use goat2_host_cua::gate_log::fixture::{self, Always, Live};

fn policy(scope: &str, allow_session: bool) -> GatePolicy {
    GatePolicy {
        scope: scope.to_owned(),
        full_access_bypass: true,
        allow_session,
        summary: String::new(),
        detail: String::new(),
        handoff_title: String::new(),
    }
}

fn accept_last(history: &mut [Vec<LogEvent>]) {
    let Some(LogEvent::RequestResolved(answer)) =
        history.last_mut().and_then(|chunk| chunk.last_mut())
    else {
        panic!("missing decision");
    };
    answer.outcome = RequestOutcome::Accept;
}

#[test]
fn approving_one_work_machine_never_approves_another_or_clear() {
    use goat2_host_ports::mcp::control_extended::bot_update_gate_target;
    use serde_json::json;
    let thread = fixture::thread();
    let for_machine = |id: Option<&str>| {
        let args = serde_json::from_value(json!({
            "botId":"helper","clientRequestId":"same-key",
            "runtimeMode":"auto","defaultWorkMachineId":id,
        }))
        .unwrap();
        GatePolicy::for_call("bot.update", Some(&bot_update_gate_target(&args))).unwrap()
    };
    let approved = for_machine(Some("desk-a"));
    assert!(approved.detail.contains("desk-a") && approved.detail.contains("runtime mode"));
    let ask = |run: &RunId| request_id_for_scope(&thread, run, &approved.scope);
    let (mut history, run) = fixture::gate_history(&ask, Always::Never, Live::Declined, 0);
    accept_last(&mut history);
    let events = history.iter().flatten().collect::<Vec<_>>();
    assert_eq!(
        standing_in(&events, &thread, &run, &approved, None),
        Standing::Allowed
    );
    for next in [Some("desk-b"), None] {
        assert!(matches!(
            standing_in(&events, &thread, &run, &for_machine(next), None),
            Standing::Ask(_)
        ));
    }
}

#[test]
fn secret_fetch_policy_binds_the_request_and_never_offers_a_session() {
    use goat2_host_ports::mcp::secret_fetch::secret_fetch_gate_target;
    use serde_json::json;
    let policy = |body: &str, secret: &str| {
        let args = serde_json::from_value(json!({
            "secret": secret, "url": "https://api.example.com/v1?q=private-query", "method": "POST",
            "headers": {"Authorization": "Bearer {{secret}}"}, "body": body, "clientRequestId": "k",
        }))
        .unwrap();
        GatePolicy::for_call("secret.fetch", secret_fetch_gate_target(&args).as_deref()).unwrap()
    };
    let first = policy("private-body", "SHOP_KEY");
    assert!(first.scope.starts_with("secret.fetch:"), "{}", first.scope);
    assert!(first.full_access_bypass && !first.allow_session);
    assert_eq!(first.scope, policy("private-body", "SHOP_KEY").scope);
    assert_ne!(first.scope, policy("other-body", "SHOP_KEY").scope);
    let shown = format!("{} {} {}", first.summary, first.detail, first.handoff_title);
    for named in ["SHOP_KEY", "POST", "api.example.com"] {
        assert!(shown.contains(named), "{shown}");
    }
    for hidden in ["private-query", "private-body", "Bearer", "/v1"] {
        assert!(!shown.contains(hidden), "{shown}");
    }
    // A direction mark in a name is written out, so it cannot reorder the sentence.
    let marked = policy("b", "KEY\u{202e}moc.live");
    assert!(!marked.detail.contains('\u{202e}'), "{}", marked.detail);
    for bad in [
        None,
        Some(""),
        Some("digest"),
        Some("digest\nGET\nhost\nname"),
    ] {
        assert!(
            GatePolicy::for_call("secret.fetch", bad).is_err(),
            "{bad:?}"
        );
    }
    // Full access skips the card only for a run a person stands behind, as for bot.create.
    assert!(full_access::lifted_for_person("secret.fetch", None));
}

#[test]
fn machine_forget_standing_is_target_scoped_and_rejects_unscoped_calls() {
    let thread = fixture::thread();
    assert!(GatePolicy::for_call("machine.forget", None).is_err());
    assert!(GatePolicy::for_call("machine.forget", Some("")).is_err());
    assert!(GatePolicy::for_call("machine.forget", Some("bad:id")).is_err());

    let policy_a = GatePolicy::for_call("machine.forget", Some("machine-a")).unwrap();
    let policy_b = GatePolicy::for_call("machine.forget", Some("machine-b")).unwrap();
    assert_eq!(policy_a.scope, "machine.forget:machine-a");
    assert_eq!(policy_b.scope, "machine.forget:machine-b");
    assert!(policy_a.detail.contains("machine-a"));

    let ask = |run: &RunId| request_id_for_scope(&thread, run, &policy_a.scope);
    let (mut history, run) = fixture::gate_history(&ask, Always::Never, Live::Declined, 0);
    accept_last(&mut history);
    let events = history.iter().flatten().collect::<Vec<_>>();
    assert_eq!(
        standing_in(&events, &thread, &run, &policy_a, None),
        Standing::Allowed
    );
    assert!(matches!(
        standing_in(&events, &thread, &run, &policy_b, None),
        Standing::Ask(_)
    ));
}

#[test]
fn provider_destructive_standing_is_instance_scoped_local_and_remote() {
    let thread = fixture::thread();
    for (path, target_a, target_b) in [
        ("provider.remove", "instance:codex", "instance:claude"),
        (
            "provider.remove",
            "instance:codex|host:node-1:Node1",
            "instance:claude|host:node-1:Node1",
        ),
        ("provider.logout", "instance:codex", "instance:claude"),
        (
            "provider.logout",
            "instance:codex|host:node-1:Node1",
            "instance:claude|host:node-1:Node1",
        ),
        (
            "provider.install",
            "remove:instance:codex",
            "remove:instance:claude",
        ),
        (
            "provider.install",
            "remove:instance:codex|host:node-1:Node1",
            "remove:instance:claude|host:node-1:Node1",
        ),
    ] {
        let policy_a = GatePolicy::for_call(path, Some(target_a)).unwrap();
        let policy_b = GatePolicy::for_call(path, Some(target_b)).unwrap();
        assert_ne!(policy_a.scope, policy_b.scope);
        let ask = |run: &RunId| request_id_for_scope(&thread, run, &policy_a.scope);
        let (mut history, run) = fixture::gate_history(&ask, Always::Never, Live::Declined, 0);
        accept_last(&mut history);
        let events = history.iter().flatten().collect::<Vec<_>>();
        assert_eq!(
            standing_in(&events, &thread, &run, &policy_a, None),
            Standing::Allowed
        );
        assert!(matches!(
            standing_in(&events, &thread, &run, &policy_b, None),
            Standing::Ask(_)
        ));
    }
}

#[test]
fn a_compacted_gate_view_decides_control_writes_as_the_whole_log() {
    let thread = fixture::thread();
    let cell = CodeCellGateScope {
        lineage_id: "lineage".into(),
        step_index: 2,
        fingerprint: "fp".into(),
    };
    let policies = [
        policy(SETTINGS_WRITE_SCOPE, true),
        policy(&format!("{SETTINGS_WRITE_SCOPE}:host:node_1"), true),
        policy(&format!("{MACHINE_FORGET_SCOPE}:node_1"), false),
    ];
    for policy in &policies {
        for in_cell in [false, true] {
            for always in Always::ALL {
                for live in Live::ALL {
                    let ask = |run: &RunId| {
                        if in_cell {
                            request_id_for_code_cell_scope(&thread, run, &policy.scope, &cell)
                        } else {
                            request_id_for_scope(&thread, run, &policy.scope)
                        }
                    };
                    let (chunks, run) = fixture::gate_history(&ask, always, live, 3);
                    let (viewed, whole, _) =
                        fixture::decide_both::<GateEvents, _>(&chunks, |events| {
                            (
                                standing_in(events, &thread, &run, policy, None),
                                standing_in(events, &thread, &run, policy, Some(&cell)),
                                person_runs(events.iter().copied()).contains(&run),
                            )
                        });
                    assert_eq!(
                        viewed, whole,
                        "{} cell {in_cell} {always:?} {live:?}",
                        policy.scope
                    );
                }
            }
        }
    }
}
