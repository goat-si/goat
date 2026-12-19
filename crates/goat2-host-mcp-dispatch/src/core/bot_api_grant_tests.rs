//! B-08 MCP boundary: a thread fenced for the external bot API gets no MCP grant, whatever token
//! its session holds (its engine is also started without any MCP server).

use goat2_contracts::bot_api::ExecutionFence;
use goat2_contracts::{LogEvent, RuntimeMode, ThreadChanged};

use crate::api::McpHost;
use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};
use crate::surface::McpSurface;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fenced_thread_gets_no_mcp_grant() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (thread, _caller) =
        start_thread_with_mode(&host, &codex, "fence-grant", &cwd, RuntimeMode::FullAccess).await;
    let surface = McpSurface::of(&host);
    let token = host.issue_token(&thread, 7, false);
    assert!(
        surface.grant(&token).is_some(),
        "an ordinary thread's token answers"
    );
    host.append(
        &thread,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            execution_fence: Some(ExecutionFence::BotApiConfined),
            ..ThreadChanged::default()
        }))],
    )
    .unwrap();
    assert!(
        surface.grant(&token).is_none(),
        "fenced: the old token is refused"
    );
    let fresh = host.issue_token(&thread, 8, false);
    assert!(
        surface.grant(&fresh).is_none(),
        "fenced: a new token is refused too"
    );
    // The fence only goes up: a later change without it, or asking for none, keeps it.
    host.append(
        &thread,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            execution_fence: Some(ExecutionFence::None),
            ..ThreadChanged::default()
        }))],
    )
    .unwrap();
    assert_eq!(
        host.store().card(&thread).unwrap().execution_fence,
        ExecutionFence::BotApiConfined
    );
    assert!(surface.grant(&fresh).is_none());
}
