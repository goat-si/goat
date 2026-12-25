//! The inbox carries the choices an engine approval offers (`DecisionItem.pending.approval.options`), so the
//! inbox card of a worker's approval shows "Allow session" only when the request offers it.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, DecisionItem, EngineConfig, FollowUpMode, ItemId, LogEvent,
    ModelSelection, ProviderRequestKind, RequestId, RequestKind, RequestOpened, RuntimeMode,
    ThreadCreated, ThreadId, ThreadKind, TurnItemBody,
};
use goat2_host::api::WsHost;
use goat2_host::bot::decisions;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript, assistant_item};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

fn thread(title: &str) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

fn approval(thread: &ThreadId, options: Option<Vec<ApprovalOption>>) -> LogEvent {
    let request_id = RequestId::new(format!("req-{thread}"));
    let mut item = assistant_item(thread, &ItemId::new("approval-1"), "turn-1", "");
    item.body = TurnItemBody::ApprovalRequest {
        request_id: request_id.clone(),
        request_kind: ProviderRequestKind::Command,
        prompt: Some("cargo test".into()),
        reason: None,
        options,
        exact: false,
    };
    LogEvent::RequestOpened(RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        opened_at: None,
        request_id,
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: "Run cargo test?".into(),
        context: None,
        options: None,
        recommended: None,
        item: Some(Box::new(item)),
        origin: None,
        expires_at: None,
        secret: None,
        handoff: None,
        code_cell_approval: None,
    })
}

fn option(decision: ApprovalDecision, label: &str) -> ApprovalOption {
    ApprovalOption {
        decision,
        label: label.into(),
        warning: None,
    }
}

fn offered(items: &[DecisionItem], thread: &ThreadId) -> Option<Vec<ApprovalOption>> {
    let item = items
        .iter()
        .find(|i| i.from.thread_id.as_ref() == Some(thread))
        .unwrap_or_else(|| panic!("no inbox item for {thread}"));
    let approval = item.pending.as_ref().unwrap().approval.as_ref().unwrap();
    approval.options.clone()
}

#[tokio::test]
async fn the_inbox_offers_exactly_the_choices_of_each_approval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let cases = [
        (
            ThreadId::new("once-only"),
            Some(vec![
                option(ApprovalDecision::Accept, "Allow"),
                option(ApprovalDecision::Decline, "Decline"),
            ]),
        ),
        (
            ThreadId::new("session-offered"),
            Some(vec![
                option(ApprovalDecision::Accept, "Allow"),
                option(ApprovalDecision::AcceptForSession, "Allow for session"),
                option(ApprovalDecision::Decline, "Decline"),
            ]),
        ),
        // The engine named no choices: the standard ones apply, as on the thread's own card.
        (ThreadId::new("unnamed"), None),
    ];
    for (id, options) in &cases {
        store.create(id, thread(id.as_str())).unwrap();
        store
            .append(id, vec![approval(id, options.clone())])
            .unwrap();
    }
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let options = HostOptions::new(path, 1, "ui-token".into(), "/tmp".into());
    let host = Host::open(options, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // What the host projects, and what the feed publishes to clients.
    let read = decisions::inbox(&host).unwrap().items;
    let feed = host.watch_inbox().unwrap();
    let published = feed.borrow().as_ref().unwrap().clone();
    for (id, options) in &cases {
        assert_eq!(&offered(&read, id), options, "inbox: {id}");
        assert_eq!(&offered(&published, id), options, "feed: {id}");
    }
    host.shutdown().await;
}
