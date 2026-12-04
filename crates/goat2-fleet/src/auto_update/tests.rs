//! The automatic-update policy: idle-only, Home before Children, switches, retries with backoff.

use super::*;

/// [super::plan_round] for a machine whose Children (if it is a Home) are idle.
fn plan_round(
    switches: Switches,
    busy_threads: Option<u32>,
    role: Option<Role>,
    home: Option<&HomeView>,
    candidates: &[Candidate],
    memory: &Memory,
    now_ms: u64,
) -> Plan {
    let context = Context {
        busy_threads,
        role,
        home,
        children_busy: Some(0),
        opencodex_installed: false,
    };
    super::plan_round(switches, &context, candidates, memory, now_ms)
}

fn candidate(id: &str, kind: ItemKind, from: &str, to: &str) -> Candidate {
    Candidate {
        id: id.to_owned(),
        kind,
        label: id.to_owned(),
        from_version: Some(from.to_owned()),
        to_version: to.to_owned(),
    }
}

const ON: Switches = Switches {
    runtimes: true,
    servers: true,
};

fn ids(plan: &Plan) -> Vec<&str> {
    plan.apply.iter().map(|c| c.id.as_str()).collect()
}

#[test]
fn a_machine_with_running_work_is_never_updated() {
    let codex = [candidate(
        "local:codex",
        ItemKind::ProviderCli,
        "0.172.0",
        "0.174.0",
    )];
    let memory = Memory::default();

    let busy = plan_round(ON, Some(2), None, None, &codex, &memory, 0);
    assert_eq!(busy.wait, Some(Wait::Busy { threads: 2 }));
    assert!(busy.apply.is_empty());

    let unknown = plan_round(ON, None, None, None, &codex, &memory, 0);
    assert_eq!(unknown.wait, Some(Wait::ActivityUnknown));
    assert!(unknown.apply.is_empty());

    let idle = plan_round(ON, Some(0), None, None, &codex, &memory, 0);
    assert_eq!(idle.wait, None);
    assert_eq!(ids(&idle), ["local:codex"]);
}

#[test]
fn a_child_moves_opencodex_and_its_server_only_to_what_its_home_runs() {
    let rows = [
        candidate(
            "local:opencodex",
            ItemKind::OpenCodex,
            "2.100.12",
            "2.100.14",
        ),
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
        candidate("local:agy", ItemKind::ProviderCli, "1.5.22", "1.5.24"),
    ];
    let memory = Memory::default();
    let home_behind = HomeView {
        opencodex_version: Some("2.100.12".into()),
        server_version: Some("0.4.0".into()),
    };
    let plan = plan_round(
        ON,
        Some(0),
        Some(Role::Child),
        Some(&home_behind),
        &rows,
        &memory,
        0,
    );
    assert_eq!(ids(&plan), ["local:agy"]);
    assert_eq!(
        plan.held
            .iter()
            .map(|(c, h)| (c.id.as_str(), h.clone()))
            .collect::<Vec<_>>(),
        [
            ("local:opencodex", Held::WaitingForHome),
            ("local:server", Held::WaitingForHome)
        ]
    );

    let unreadable_home = plan_round(ON, Some(0), Some(Role::Child), None, &rows, &memory, 0);
    assert_eq!(ids(&unreadable_home), ["local:agy"]);

    let home_done = HomeView {
        opencodex_version: Some("v2.100.14".into()),
        server_version: Some("0.5.0".into()),
    };
    let plan = plan_round(
        ON,
        Some(0),
        Some(Role::Child),
        Some(&home_done),
        &rows,
        &memory,
        0,
    );
    assert_eq!(ids(&plan), ["local:opencodex", "local:server", "local:agy"]);

    // A Home (or a machine without OpenCodex) never waits for anyone.
    let home = plan_round(ON, Some(0), Some(Role::Home), None, &rows, &memory, 0);
    assert_eq!(ids(&home).len(), 3);
}

#[test]
fn each_switch_holds_only_its_own_updates_and_a_child_follows_its_home() {
    let rows = [
        candidate("local:codex", ItemKind::ProviderCli, "1", "2"),
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
    ];
    let memory = Memory::default();
    let servers_only = Switches {
        runtimes: false,
        servers: true,
    };
    let plan = plan_round(servers_only, Some(0), None, None, &rows, &memory, 0);
    assert_eq!(ids(&plan), ["local:server"]);
    assert_eq!(plan.held[0].1, Held::SwitchedOff);

    let off = Switches {
        runtimes: false,
        servers: false,
    };
    assert_eq!(
        plan_round(off, Some(0), None, None, &rows, &memory, 0).wait,
        Some(Wait::Off)
    );

    assert_eq!(effective_switches(ON, Some(Role::Child), Some(off)), off);
    // A Child that cannot read its Home's switches updates nothing.
    assert_eq!(effective_switches(ON, Some(Role::Child), None), off);
    assert_eq!(effective_switches(ON, Some(Role::Home), Some(off)), ON);
    assert_eq!(effective_switches(ON, None, Some(off)), ON);
}

#[test]
fn failures_back_off_then_stop_at_that_version_until_a_newer_release() {
    assert_eq!(backoff_ms(1), ACTIVATION_INTERVAL_MS);
    assert_eq!(backoff_ms(2), 2 * ACTIVATION_INTERVAL_MS);
    assert_eq!(backoff_ms(3), 4 * ACTIVATION_INTERVAL_MS);
    assert_eq!(backoff_ms(40), MAX_BACKOFF_MS);

    let codex = candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0");
    let mut memory = Memory::default();
    let mut now = 1_000;
    for attempt in 1..=MAX_ATTEMPTS_PER_TARGET {
        let plan = plan_round(
            ON,
            Some(0),
            None,
            None,
            std::slice::from_ref(&codex),
            &memory,
            now,
        );
        assert_eq!(ids(&plan), ["local:codex"], "attempt {attempt}");
        record_round(&mut memory, &[(codex.clone(), false)], now);
        assert_eq!(memory.not_before_ms, now + backoff_ms(attempt));
        if attempt < MAX_ATTEMPTS_PER_TARGET {
            let early = plan_round(
                ON,
                Some(0),
                None,
                None,
                std::slice::from_ref(&codex),
                &memory,
                now + 1,
            );
            assert_eq!(
                early.wait,
                Some(Wait::BackingOff {
                    until_ms: memory.not_before_ms
                })
            );
        }
        now = memory.not_before_ms;
    }
    let given_up = plan_round(
        ON,
        Some(0),
        None,
        None,
        std::slice::from_ref(&codex),
        &memory,
        now,
    );
    assert!(given_up.apply.is_empty());
    assert_eq!(given_up.held[0].1, Held::GaveUp { attempts: 3 });

    // A newer release is a new target: it runs, and its success clears the old failures.
    let newer = candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.175.0");
    let plan = plan_round(
        ON,
        Some(0),
        None,
        None,
        std::slice::from_ref(&newer),
        &memory,
        now,
    );
    assert_eq!(ids(&plan), ["local:codex"]);
    record_round(&mut memory, &[(newer, true)], now);
    assert_eq!(memory, Memory::default());
}

#[test]
fn opencodex_with_an_unreadable_role_is_never_updated_on_a_guess() {
    let rows = [
        candidate(
            "local:opencodex",
            ItemKind::OpenCodex,
            "2.100.12",
            "2.100.14",
        ),
        candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0"),
    ];
    let plan = plan_round(ON, Some(0), None, None, &rows, &Memory::default(), 0);
    assert_eq!(ids(&plan), ["local:codex"]);
    assert_eq!(plan.held[0].1, Held::RoleUnknown);
}

#[test]
fn a_home_restarts_opencodex_only_while_every_child_is_idle() {
    let rows = [
        candidate(
            "local:opencodex",
            ItemKind::OpenCodex,
            "2.100.12",
            "2.100.14",
        ),
        candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0"),
    ];
    let memory = Memory::default();
    let home = |children_busy| Context {
        busy_threads: Some(0),
        role: Some(Role::Home),
        home: None,
        children_busy,
        opencodex_installed: true,
    };
    for children_busy in [Some(2), None] {
        let plan = super::plan_round(ON, &home(children_busy), &rows, &memory, 0);
        assert_eq!(ids(&plan), ["local:codex"], "{children_busy:?}");
        assert_eq!(plan.held[0].1, Held::WaitingForChildren);
    }
    let idle = super::plan_round(ON, &home(Some(0)), &rows, &memory, 0);
    assert_eq!(ids(&idle), ["local:opencodex", "local:codex"]);
}

#[test]
fn a_machine_with_opencodex_but_no_readable_role_keeps_its_server_too() {
    let rows = [
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
        candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0"),
    ];
    let context = |opencodex_installed| Context {
        busy_threads: Some(0),
        role: None,
        home: None,
        children_busy: Some(0),
        opencodex_installed,
    };
    let unknown = super::plan_round(ON, &context(true), &rows, &Memory::default(), 0);
    assert_eq!(ids(&unknown), ["local:codex"]);
    assert_eq!(unknown.held[0].1, Held::RoleUnknown);
    // A machine without OpenCodex is standalone: its server follows its own switch.
    let standalone = super::plan_round(ON, &context(false), &rows, &Memory::default(), 0);
    assert_eq!(ids(&standalone), ["local:server", "local:codex"]);
}
