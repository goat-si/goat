//! HostSettings.agent_tool_listing reaches the MCP grant an agent process gets (issue_token), so
//! MCP `tools/list` lists what the saved setting asks for.
use super::*;
use crate::HostMcp as _;
use crate::api::McpHost;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_contracts::AgentToolListing;
use goat2_contracts::ThreadId;
use std::sync::Arc;

fn test_host(dir: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

#[test]
fn issued_grants_carry_the_saved_agent_tool_listing() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    let thread = ThreadId::from("listing-thread");

    // Unset: the default listing (core).
    let token = host.issue_token(&thread, 1, false);
    assert_eq!(
        host.mcp().grant(&token).unwrap().agent_tool_listing,
        AgentToolListing::Core
    );

    for listing in [
        AgentToolListing::Full,
        AgentToolListing::CoreEval,
        AgentToolListing::Core,
    ] {
        let _ = host
            .settings_store()
            .update(|s| s.agent_tool_listing = listing);
        // The next agent process gets the saved listing.
        let token = host.issue_token(&thread, 2, false);
        assert_eq!(
            host.mcp().grant(&token).unwrap().agent_tool_listing,
            listing
        );
    }
}
