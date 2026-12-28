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
    turns
        .begin(
            &EngineDriver::Aside,
            &RunId::from(run),
            Some(thread_grant(thread, "aside")),
        )
        .expect("an Aside turn")
}

#[test]
fn a_full_access_client_gets_the_running_threads_grant_until_the_lease_drops() {
    let turns = Arc::new(AsideTurns::default());
    assert!(turns.grant_for(&full(), |_| true).is_none(), "no turn runs");

    let lease = begin(&turns, "thr-1", "run-1");
    let grant = turns
        .grant_for(&full(), |id| id == "aside")
        .expect("the running thread's grant");
    assert_eq!(grant.thread_id.as_str(), "thr-1");
    assert_eq!((grant.process_generation, grant.host_generation), (3, 7));
    assert!(grant.client.is_none());
    let turn = grant.aside_turn.expect("which turn it is for");
    assert_eq!(turn.client_token_id, "tok-1");
    assert!(turns.is_running(&turn));

    drop(lease);
    assert!(!turns.is_running(&turn));
    assert!(turns.grant_for(&full(), |_| true).is_none());

    // The next turn of the same thread is another lease.
    let _next = begin(&turns, "thr-1", "run-2");
    assert!(!turns.is_running(&turn));
}

#[test]
fn the_setting_and_the_token_decide() {
    let turns = Arc::new(AsideTurns::default());
    let _lease = begin(&turns, "thr-1", "run-1");
    assert!(turns.grant_for(&full(), |_| false).is_none(), "setting off");
    for mode in [
        ClientTokenMode::ReadOnly,
        ClientTokenMode::ApprovalRequired,
        ClientTokenMode::AutoAcceptEdits,
        ClientTokenMode::Auto,
    ] {
        let weaker = client(mode, AUTH_STANDARD_CLIENT_SCOPES);
        assert!(turns.grant_for(&weaker, |_| true).is_none(), "{mode:?}");
    }
    let narrowed = client(ClientTokenMode::FullAccess, &["orchestration:read"]);
    assert!(turns.grant_for(&narrowed, |_| true).is_none());
}

fn thread_of(turns: &AsideTurns) -> Option<String> {
    let grant = turns.grant_for(&full(), |_| true)?;
    Some(grant.thread_id.to_string())
}

#[test]
fn a_queued_turn_of_the_same_account_leaves_the_working_one_alone() {
    let turns = Arc::new(AsideTurns::default());
    let first = begin(&turns, "thr-1", "run-1");
    let queued = begin(&turns, "thr-2", "run-2");
    assert_eq!(thread_of(&turns), None, "neither has shown it works");
    first.note_output();
    assert_eq!(thread_of(&turns).as_deref(), Some("thr-1"));
    queued.note_output();
    assert_eq!(thread_of(&turns), None, "both say they work");
    drop(first);
    assert_eq!(thread_of(&turns).as_deref(), Some("thr-2"));
}

#[test]
fn turns_of_different_accounts_give_none() {
    let turns = Arc::new(AsideTurns::default());
    let first = begin(&turns, "thr-1", "run-1");
    first.note_output();
    for other in [Some(thread_grant("thr-2", "aside-2")), None] {
        let second = turns.begin(&EngineDriver::Aside, &RunId::from("run-2"), other);
        assert!(second.is_some());
        assert_eq!(thread_of(&turns), None);
        drop(second);
        assert_eq!(thread_of(&turns).as_deref(), Some("thr-1"));
    }
}

#[test]
fn other_engines_and_a_panicking_turn_leave_nothing_behind() {
    let turns = Arc::new(AsideTurns::default());
    let grant = thread_grant("thr-1", "codex");
    assert!(
        turns
            .begin(&EngineDriver::Codex, &RunId::from("run-1"), Some(grant))
            .is_none()
    );
    let inner = Arc::clone(&turns);
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _lease = begin(&inner, "thr-1", "run-1");
        panic!("the turn failed");
    }));
    assert!(ended.is_err());
    assert!(turns.grant_for(&full(), |_| true).is_none());
}
