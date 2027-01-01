use goat2_engine_api::goat_turn::new_goat_turn;

use super::*;
use goat2_contracts::{AgentToolListing, ProviderCodeMode, ThreadId};

fn client(mode: ClientTokenMode, scopes: &[&str]) -> ClientTokenGrant {
    ClientTokenGrant {
        token_id: "tok-1".into(),
        label: "Aside".into(),
        mode,
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn full() -> ClientTokenGrant {
    client(ClientTokenMode::FullAccess, AUTH_STANDARD_CLIENT_SCOPES)
}

fn thread_grant(thread: &str, instance: &str) -> McpGrant {
    McpGrant {
        thread_id: ThreadId::from(thread),
        process_generation: 3,
        host_generation: 7,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("aside".into()),
        provider_instance_id: Some(instance.into()),
        code_mode_setting: ProviderCodeMode::Auto,
        agent_tool_listing: AgentToolListing::Core,
        client: None,
        aside_turn: None,
    }
}

fn begin(turns: &Arc<AsideTurns>, thread: &str, run: &str) -> AsideTurnLease {
    turns.begin(&RunId::from(run), thread_grant(thread, "aside"))
}

fn thread(found: AsideTurnMatch) -> Option<McpGrant> {
    match found {
        AsideTurnMatch::Thread(grant) => Some(*grant),
        _ => None,
    }
}

#[test]
fn a_named_turn_gives_its_threads_grant_until_the_lease_drops() {
    let turns = Arc::new(AsideTurns::default());
    let lease = begin(&turns, "thr-1", "run-1");
    let id = lease.goat_turn().to_owned();
    let grant = thread(turns.named(&id, &full(), |account| account == "aside")).expect("a grant");
    assert_eq!(grant.thread_id.as_str(), "thr-1");
    assert_eq!((grant.process_generation, grant.host_generation), (3, 7));
    assert!(grant.client.is_none());
    let turn = grant.aside_turn.expect("which turn it is for");
    assert_eq!(turn.client_token_id, "tok-1");
    assert!(turns.is_running(&turn));

    drop(lease);
    assert!(!turns.is_running(&turn));
    // The next turn of the same thread has another id, and the old one does not find it.
    let next = begin(&turns, "thr-1", "run-2");
    assert_ne!(next.goat_turn(), id);
    assert!(!turns.is_running(&turn));
    let old = turns.named(&id, &full(), |_| true);
    assert!(matches!(old, AsideTurnMatch::NotRunning));
}

#[test]
fn the_only_running_turn_is_not_a_guess_for_another_id() {
    let turns = Arc::new(AsideTurns::default());
    let _lease = begin(&turns, "thr-1", "run-1");
    for wrong in ["", "goat-turn-", "thr-1", &new_goat_turn()] {
        let found = turns.named(wrong, &full(), |_| true);
        assert!(matches!(found, AsideTurnMatch::NotRunning), "{wrong}");
    }
}

#[test]
fn each_of_a_thousand_turns_finds_its_own_thread() {
    let turns = Arc::new(AsideTurns::default());
    let leases: Vec<_> = (0..1000)
        .map(|n| {
            let grant = thread_grant(&format!("thr-{n}"), ["aside", "aside-2"][n % 2]);
            turns.begin(&RunId::from(format!("run-{n}")), grant)
        })
        .collect();
    for (n, lease) in leases.iter().enumerate() {
        let grant = thread(turns.named(lease.goat_turn(), &full(), |_| true)).expect("a grant");
        assert_eq!(grant.thread_id.as_str(), format!("thr-{n}"));
    }
}

#[test]
fn the_setting_and_the_token_decide() {
    let turns = Arc::new(AsideTurns::default());
    let lease = begin(&turns, "thr-1", "run-1");
    let refused = |client: ClientTokenGrant, shares: bool| {
        let found = turns.named(lease.goat_turn(), &client, |_| shares);
        assert!(matches!(found, AsideTurnMatch::NotAllowed), "{client:?}");
    };
    refused(full(), false);
    for mode in [
        ClientTokenMode::ReadOnly,
        ClientTokenMode::ApprovalRequired,
        ClientTokenMode::AutoAcceptEdits,
        ClientTokenMode::Auto,
    ] {
        refused(client(mode, AUTH_STANDARD_CLIENT_SCOPES), true);
    }
    let narrowed = client(ClientTokenMode::FullAccess, &["orchestration:read"]);
    refused(narrowed, true);
}

#[test]
fn only_a_turn_of_an_account_that_shares_counts_as_running() {
    let turns = Arc::new(AsideTurns::default());
    assert!(!turns.any_running(|_| true));
    let _lease = begin(&turns, "thr-1", "run-1");
    assert!(turns.any_running(|account| account == "aside"));
    assert!(!turns.any_running(|account| account == "aside-2"));
}

#[test]
fn a_panicking_turn_leaves_nothing_behind() {
    let turns = Arc::new(AsideTurns::default());
    let inner = Arc::clone(&turns);
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _lease = begin(&inner, "thr-1", "run-1");
        panic!("the turn failed");
    }));
    assert!(ended.is_err());
    assert!(!turns.any_running(|_| true));
}
