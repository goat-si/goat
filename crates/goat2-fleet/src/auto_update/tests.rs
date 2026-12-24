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
        interrupt: false,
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
fn a_child_moves_opencodex_only_after_home_reaches_target_and_its_server_never_waits() {
    let rows = [
        candidate(
            "local:opencodex",
            ItemKind::OpenCodex,
            "2.100.12",
            "2.100.14",
        ),
        candidate(
            "local:server",
            ItemKind::Server,
            "goat2-v0.1.0-nightly.20261205.3",
            "goat2-v0.1.0-nightly.20261205.6",
        ),
        candidate("local:agy", ItemKind::ProviderCli, "1.5.22", "1.5.24"),
    ];
    let memory = Memory::default();
    let home_behind = HomeView {
        opencodex_version: Some("2.100.12".into()),
        ..HomeView::default()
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
    // OpenCodex never runs ahead of its Home; the server and provider CLIs go on.
    assert_eq!(ids(&plan), ["local:server", "local:agy"]);
    assert_eq!(
        plan.held
            .iter()
            .map(|(c, h)| (c.id.as_str(), h.clone()))
            .collect::<Vec<_>>(),
        [("local:opencodex", Held::WaitingForHome)]
    );

    // Unreachable Home: OpenCodex fails closed, the server still updates (GOAT 1 runs the server
    // update per server, autoUpdate.ts:104-150).
    let unreadable_home = plan_round(ON, Some(0), Some(Role::Child), None, &rows, &memory, 0);
    assert_eq!(ids(&unreadable_home), ["local:server", "local:agy"]);
    assert_eq!(
        unreadable_home
            .held
            .iter()
            .map(|(c, h)| (c.id.as_str(), h.clone()))
            .collect::<Vec<_>>(),
        [("local:opencodex", Held::WaitingForHome)]
    );

    // Home at (or ahead of) the target unlocks OpenCodex.
    for version in ["v2.100.14", "2.100.15"] {
        let home = HomeView {
            opencodex_version: Some(version.into()),
            ..HomeView::default()
        };
        let plan = plan_round(
            ON,
            Some(0),
            Some(Role::Child),
            Some(&home),
            &rows,
            &memory,
            0,
        );
        assert_eq!(ids(&plan), ["local:opencodex", "local:server", "local:agy"]);
    }

    // A Home (or a machine without OpenCodex) never waits for anyone.
    let home = plan_round(ON, Some(0), Some(Role::Home), None, &rows, &memory, 0);
    assert_eq!(ids(&home).len(), 3);
}

#[test]
fn version_comparison_handles_prefixes_and_numeric_nightly_segments() {
    assert!(!version_at_least(
        "goat2-v0.1.0-nightly.20261205.3",
        "goat2-v0.1.0-nightly.20261205.6"
    ));
    assert!(version_at_least(
        "0.1.0-nightly.20261205.6",
        "goat2-v0.1.0-nightly.20261205.6"
    ));
    assert!(version_at_least(
        "goat2-v0.1.0-nightly.20261205.10",
        "goat2-v0.1.0-nightly.20261205.6"
    ));
    assert!(version_at_least("0.1.0", "goat2-v0.1.0-nightly.20261205.6"));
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

    // A Child takes its Home's runtime switch; the server switch stays its own.
    assert_eq!(
        effective_switches(ON, Some(Role::Child), Some(off)),
        servers_only
    );
    assert!(!effective_switches(off, Some(Role::Child), Some(ON)).servers);
    // A Child that cannot read its Home's switches updates no runtime, but its server still goes.
    assert_eq!(
        effective_switches(ON, Some(Role::Child), None),
        servers_only
    );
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
        interrupt: false,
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
fn a_machine_with_opencodex_but_no_readable_role_still_updates_its_server() {
    let rows = [
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
        candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0"),
    ];
    let context = Context {
        busy_threads: Some(0),
        role: None,
        home: None,
        children_busy: Some(0),
        interrupt: false,
    };
    let unknown = super::plan_round(ON, &context, &rows, &Memory::default(), 0);
    // The server follows this machine's own switch whatever its OpenCodex role.
    assert_eq!(ids(&unknown), ["local:server", "local:codex"]);
}

#[test]
fn a_backing_off_target_never_holds_back_the_others() {
    let codex = candidate("local:codex", ItemKind::ProviderCli, "0.167.2", "0.174.0");
    let server = candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0");
    let mut memory = Memory::default();
    record_round(&mut memory, &[(codex.clone(), false)], 0);
    assert!(memory.not_before_ms > 0);

    // Only the failed target is due: the machine backs off.
    let alone = plan_round(
        ON,
        Some(0),
        None,
        None,
        std::slice::from_ref(&codex),
        &memory,
        1,
    );
    assert_eq!(
        alone.wait,
        Some(Wait::BackingOff {
            until_ms: memory.not_before_ms
        })
    );
    // Another target goes now; the failed one waits out its backoff.
    let both = plan_round(ON, Some(0), None, None, &[codex, server], &memory, 1);
    assert_eq!(both.wait, None);
    assert_eq!(ids(&both), ["local:server"]);
    assert!(matches!(both.held[0].1, Held::BackingOff { .. }));

    // The server succeeds while Codex still backs off: Codex keeps its backoff.
    let until = memory.not_before_ms;
    let server = candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0");
    record_round(&mut memory, &[(server, true)], 2);
    assert_eq!(memory.not_before_ms, until);
    assert_eq!(memory.failures.len(), 1);
}

/// #4768: a Child's GOAT 2 server waits while its Home is known to run an older server and updates
/// it itself; an unknown Home, a Home that does not update its server, or a wait past
/// MAX_HOME_SERVER_WAIT_MS never holds it (the 2026-12-07 wedge).
#[test]
fn a_childs_server_waits_for_a_home_that_is_behind_but_never_for_good() {
    let rows = [candidate(
        "local:server",
        ItemKind::Server,
        "goat2-v0.1.0-nightly.20261205.3",
        "goat2-v0.1.0-nightly.20261205.6",
    )];
    let memory = Memory::default();
    let child = |home: &HomeView| {
        plan_round(
            ON,
            Some(0),
            Some(Role::Child),
            Some(home),
            &rows,
            &memory,
            0,
        )
    };
    let behind = HomeView {
        server_version: Some("goat2-v0.1.0-nightly.20261205.3".into()),
        ..HomeView::default()
    };
    let plan = child(&behind);
    assert!(plan.apply.is_empty(), "{plan:?}");
    assert_eq!(plan.held[0].1, Held::WaitingForHome);
    for home in [
        HomeView {
            server_version: Some("goat2-v0.1.0-nightly.20261205.6".into()),
            ..HomeView::default()
        },
        HomeView::default(),
        HomeView {
            server_wait_over: true,
            ..behind.clone()
        },
    ] {
        assert_eq!(ids(&child(&home)), ["local:server"], "{home:?}");
    }
    // No Home at all, and the Home itself: never held.
    assert_eq!(
        ids(&plan_round(
            ON,
            Some(0),
            Some(Role::Child),
            None,
            &rows,
            &memory,
            0
        )),
        ["local:server"]
    );
    assert_eq!(
        ids(&plan_round(
            ON,
            Some(0),
            Some(Role::Home),
            Some(&behind),
            &rows,
            &memory,
            0
        )),
        ["local:server"]
    );
}

#[test]
fn a_target_given_up_at_once_is_held_until_a_newer_release() {
    let cursor = candidate(
        "local:cursor",
        ItemKind::ProviderCli,
        "2026.09.18-9a7762b",
        "2026.12.15-99da7c2",
    );
    let mut memory = Memory::default();
    record_round(&mut memory, &[(cursor.clone(), false)], 1_000);
    give_up(&mut memory, &cursor);
    let later = 1_000 + MAX_BACKOFF_MS;
    let held = plan_round(
        ON,
        Some(0),
        None,
        None,
        std::slice::from_ref(&cursor),
        &memory,
        later,
    );
    assert!(held.apply.is_empty());
    assert_eq!(
        held.held[0].1,
        Held::GaveUp {
            attempts: MAX_ATTEMPTS_PER_TARGET
        }
    );

    let newer = candidate(
        "local:cursor",
        ItemKind::ProviderCli,
        "2026.09.18-9a7762b",
        "2026.12.20-aaaaaaa",
    );
    let plan = plan_round(
        ON,
        Some(0),
        None,
        None,
        std::slice::from_ref(&newer),
        &memory,
        later,
    );
    assert_eq!(ids(&plan), ["local:cursor"]);
}

/// #7237: inside the update window its owner opted into, a machine that is never idle updates too.
#[test]
fn inside_the_update_window_running_work_no_longer_holds_updates() {
    let rows = [
        candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0"),
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
    ];
    let memory = Memory::default();
    let mut context = Context {
        busy_threads: Some(3),
        children_busy: Some(0),
        ..Context::default()
    };
    let outside = super::plan_round(ON, &context, &rows, &memory, 0);
    assert_eq!(outside.wait, Some(Wait::Busy { threads: 3 }));

    context.interrupt = true;
    let inside = super::plan_round(ON, &context, &rows, &memory, 0);
    assert_eq!(inside.wait, None);
    assert_eq!(ids(&inside), ["local:codex", "local:server"]);

    // Activity that cannot be read is no permission to stop work nobody can name.
    context.busy_threads = None;
    let unknown = super::plan_round(ON, &context, &rows, &memory, 0);
    assert_eq!(unknown.wait, Some(Wait::ActivityUnknown));
    assert!(unknown.apply.is_empty());
}

/// A bad release must not stop work again and again. A failure that stopped nothing (an npm timeout) is retried.
#[test]
fn a_target_that_stopped_work_once_never_does_it_again() {
    let rows = [
        candidate("local:codex", ItemKind::ProviderCli, "0.172.0", "0.174.0"),
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
    ];
    let mut memory = Memory::default();
    memory.failures.insert(target_key(&rows[0]), 1);
    memory.interrupted.insert(target_key(&rows[1]));
    let mut context = Context {
        busy_threads: Some(1),
        children_busy: Some(0),
        interrupt: true,
        ..Context::default()
    };
    let plan = super::plan_round(ON, &context, &rows, &memory, 0);
    assert_eq!(plan.wait, None);
    assert_eq!(ids(&plan), ["local:codex"]);

    let only_again = super::plan_round(ON, &context, &rows[1..], &memory, 0);
    assert_eq!(only_again.wait, Some(Wait::Busy { threads: 1 }));
    assert!(only_again.apply.is_empty());

    context.busy_threads = Some(0);
    let idle = super::plan_round(ON, &context, &rows[1..], &memory, 0);
    assert_eq!(ids(&idle), ["local:server"]);
}

/// Restarting OpenCodex cuts off the threads that run through it, so it waits for them inside the window too.
#[test]
fn opencodex_waits_for_running_threads_inside_the_window() {
    let rows = [
        candidate(
            "local:opencodex",
            ItemKind::OpenCodex,
            "2.100.12",
            "2.100.14",
        ),
        candidate("local:server", ItemKind::Server, "0.4.0", "0.5.0"),
    ];
    let home = HomeView {
        opencodex_version: Some("2.100.14".into()),
        ..HomeView::default()
    };
    let memory = Memory::default();
    for role in [Role::Home, Role::Child] {
        let mut context = Context {
            busy_threads: Some(3),
            role: Some(role),
            home: Some(&home),
            children_busy: Some(0),
            interrupt: true,
        };
        let both = super::plan_round(ON, &context, &rows, &memory, 0);
        assert_eq!(ids(&both), ["local:server"]);
        assert_eq!(both.held, [(rows[0].clone(), Held::WaitingForIdle)]);

        let alone = super::plan_round(ON, &context, &rows[..1], &memory, 0);
        assert_eq!(alone.wait, Some(Wait::Busy { threads: 3 }));
        assert!(alone.apply.is_empty());

        context.busy_threads = Some(0);
        let idle = super::plan_round(ON, &context, &rows, &memory, 0);
        assert_eq!(ids(&idle), ["local:opencodex", "local:server"]);
    }
}
