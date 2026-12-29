//! Source history and assertions shared by the WS and MCP fork tests.
use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, FollowUpMode, LogEvent,
    NativeRefStrength, ProviderCapabilities, RunAccepted, RunFinished, RunId, RunOutcome,
    RunStarted, ThreadCard, ThreadCreated, ThreadId, ThreadKind, TurnItemBody,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::ThreadStore;
use std::sync::Arc;

pub(super) struct Harness {
    pub _dir: tempfile::TempDir,
    pub host: Host,
    pub fake: FakeEngine,
    pub source: ThreadId,
}

impl Harness {
    pub async fn start(
        dir: tempfile::TempDir,
        opts: HostOptions,
        store: Arc<dyn ThreadStore>,
        fake: FakeEngine,
        source: ThreadId,
    ) -> Self {
        let stall = StallRecorder::open(dir.path()).unwrap();
        let host = Host::open(opts, store, Arc::new(fake.clone()), stall).unwrap();
        host.start(&[]).await.unwrap();
        Self {
            _dir: dir,
            host,
            fake,
            source,
        }
    }

    pub fn card(&self, id: &ThreadId) -> ThreadCard {
        self.host.store().card(id).unwrap()
    }

    pub fn assert_child_started_once(&self, child: &ThreadId) {
        let lines = self.host.store().read_after(&self.source, 0).unwrap();
        let starts = lines.iter().filter(|line| {
            matches!(&line.event, LogEvent::ChildStarted(event) if &event.child_thread_id == child)
        });
        assert_eq!(starts.count(), 1);
    }

    pub fn native_target(&self, id: &str) -> EngineRef {
        let target = codex_ref(id);
        self.fake.set_fork_result(Ok(target.clone()));
        target
    }
}

pub(super) fn fork_engine(script: FakeScript) -> FakeEngine {
    let fake = FakeEngine::new(script);
    fake.set_fork_capabilities(fork_capabilities());
    fake
}

pub(super) fn fork_capabilities() -> ProviderCapabilities {
    let mut caps: ProviderCapabilities = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .unwrap();
    caps.identity.native_thread_ids = NativeRefStrength::Strong;
    caps.identity.native_turn_ids = NativeRefStrength::Strong;
    caps.threads.can_fork_thread = true;
    caps.threads.can_fork_from_turn = true;
    caps.context.accepts_synthetic_user_context = true;
    caps.context.can_consume_handoff_summaries = true;
    caps.context.supports_full_thread_handoff = true;

    caps
}

pub(super) fn source_thread() -> ThreadCreated {
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();

    user_thread("source", card.engine)
}

pub(super) fn user_thread(title: &str, engine: EngineConfig) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

pub(super) fn codex_ref(id: &str) -> EngineRef {
    EngineRef {
        driver: EngineDriver::Codex,
        id: id.into(),
    }
}

pub(super) fn started(run: &str, generation: u64, engine_ref: Option<EngineRef>) -> LogEvent {
    LogEvent::RunStarted(RunStarted {
        run_id: RunId::new(run),
        input_ids: vec![],
        generation,
        engine_ref,
    })
}

pub(super) fn accepted(run: &str, turn: &str) -> LogEvent {
    LogEvent::RunAccepted(RunAccepted {
        run_id: RunId::new(run),
        engine_turn_ref: Some(EngineTurnRef {
            driver: EngineDriver::Codex,
            id: turn.into(),
        }),
        actual_execution: None,
    })
}

pub(super) fn completed(run: &str) -> LogEvent {
    LogEvent::RunFinished(RunFinished {
        run_id: RunId::new(run),
        outcome: RunOutcome::Completed,
        stopped_by: None,
        reason: None,
        token_usage: None,
        model_unavailable: None,
    })
}

pub(super) fn user_message(message: &str, text: &str) -> TurnItemBody {
    TurnItemBody::UserMessage {
        created_by: goat2_contracts::Actor::User,
        creation_source: goat2_contracts::CreationSource::Web,
        message_id: goat2_contracts::MessageId::new(message),
        sender_thread_id: None,
        input_intent: goat2_contracts::UserMessageInputIntent::TurnStart,
        text: text.into(),
        attachments: vec![],
    }
}

pub(super) fn item(
    source: &ThreadId,
    run: &str,
    id: &str,
    ordinal: u32,
    updated_at: &str,
    body: TurnItemBody,
) -> LogEvent {
    LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
        run_id: RunId::new(run),
        item: goat2_contracts::TurnItem {
            id: goat2_contracts::ItemId::new(id),
            thread_id: source.clone(),
            run_id: Some(RunId::new(run)),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: goat2_contracts::TurnItemStatus::Completed,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: updated_at.into(),
            body,
        },
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

pub(super) fn seed_source(store: &dyn ThreadStore, created: ThreadCreated) -> ThreadId {
    let source = ThreadId::new("fork-source");
    store.create(&source, created).unwrap();
    store
        .append(
            &source,
            vec![
                started("run", 1, Some(codex_ref("native-source"))),
                accepted("run", "turn"),
                item(
                    &source,
                    "run",
                    "source-item",
                    0,
                    "2026-01-01T00:00:00Z",
                    user_message("source-message", "distinct source history"),
                ),
                completed("run"),
            ],
        )
        .unwrap();
    source
}
