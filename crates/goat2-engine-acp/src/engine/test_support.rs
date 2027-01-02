//! Fixtures shared by the engine's unit tests.

use super::*;

pub(super) fn test_shared() -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
    test_shared_with(None, None)
}

pub(super) fn test_shared_with(
    resolver: Option<AttachmentResolver>,
    init_info: Option<InitializeInfo>,
) -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
    let (events, rx) = mpsc::unbounded_channel();
    let session_id = OnceLock::new();
    session_id.set("sess-1".into()).unwrap();
    let init = OnceLock::new();
    if let Some(info) = init_info {
        let _ = init.set(info);
    }
    let shared = Arc::new(Shared {
        flavor: Arc::new(crate::agents::grok::Grok::default()),
        goat_turn: Mutex::default(),
        provider_instance_key: "test".into(),
        thread_id: "thread-1".into(),
        provider_instance_id: goat2_contracts::ProviderInstanceId::new("test"),
        provider_catalog_epoch: 0,
        events,
        state: Mutex::new(State::default()),
        wake_gate: Mutex::new(()),
        policy: Mutex::new(RuntimePolicy {
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: None,
            extra_roots: Vec::new(),
        }),
        session_id,
        init,
        conn: OnceLock::new(),
        child: tokio::sync::Mutex::new(None),
        pgid: OnceLock::new(),
        killer: OnceLock::new(),
        transport_failure: Mutex::new(None),
        closing: AtomicBool::new(false),
        stopping: AtomicBool::new(false),
        teardown_done: watch::channel(false).0,
        force_requested: AtomicBool::new(false),
        force_stop_notify: tokio::sync::Notify::new(),
        setup_mcp_servers: Mutex::new(Vec::new()),
        setup_additional_directories: Mutex::new(Vec::new()),
        loading_session: AtomicBool::new(false),
        any_turn_started: AtomicBool::new(true),
        exited: AtomicBool::new(false),
        timeouts: AcpTimeouts::default(),
        resolver,
        attachment_files: Mutex::new(Vec::new()),
        skill_read_roots: Vec::new(),
        shutdown_tx: Mutex::new(None),
        advertised: watch::channel(0).0,
        mcp_over_acp: OnceLock::new(),
        probe: false,
        suppress_instance_notifications: false,
        text_generation: false,
        url_auth: None,
        url_auth_waits: Mutex::new(Vec::new()),
        last_stderr: Mutex::new(String::new()),
        last_exit: Mutex::new(None),
        agent_env: AgentEnv::default(),
        terminals: None,
        execute_grants: Mutex::new(ExecuteGrants::default()),
        deferred_finalize: Duration::from_secs(3600),
        background_command_hold: BACKGROUND_COMMAND_HOLD,
        idle_turn_settlement: None,
        transcript_settlement: None,
        subagent_idle_watch: None,
        cwd: String::new(),
        workspace_root: None,
        program: PathBuf::new(),
        tool_redaction: Arc::new(crate::tool_redaction::ToolRedaction::new("", None)),
        extra_secrets: Vec::new(),
        launch_nonce: "test".into(),
        gated: Arc::default(),
        session_gate: None,
        send_refused: AtomicBool::new(false),
        program_status_check: None,
        strict_mcp_only_tools: None,
        fork_points: Arc::default(),
        idle_reclaimed: Arc::default(),
        held_requests: Arc::default(),
        read_interjects: Mutex::default(),
        desktop_control: None,
    });
    (shared, rx)
}

pub(super) fn registry_shared() -> (Arc<Shared>, mpsc::UnboundedReceiver<EngineEvent>) {
    let (mut shared, rx) = test_shared();
    let shared_mut = Arc::get_mut(&mut shared).unwrap();
    shared_mut.flavor = Arc::new(crate::registry::RegistryAgentFlavor::new(
        "mock",
        crate::LaunchCommand::new("mock", Vec::<String>::new()),
        false,
    ));
    shared_mut
        .init
        .set(InitializeInfo {
            agent_name: Some("hermes-agent".into()),
            ..Default::default()
        })
        .unwrap();
    (shared, rx)
}

pub(super) fn active_turn(protocol_version: u64, prompt: &str) -> ActiveTurn {
    let init = InitializeInfo {
        protocol_version,
        ..Default::default()
    };
    let blocks = vec![ContentBlock::Text(TextContent::new(prompt))];
    let (settled_tx, _) = watch::channel(false);
    ActiveTurn {
        turn_id: "turn-1".into(),
        continuation: false,
        projector: TurnProjector::new("thread-1".into(), "grok", "sess-1", "turn-1", 0),
        prompt_seq: 1,
        interrupted: false,
        settled_tx,
        resend: Default::default(),
        work_accepted: false,
        prompt_settled: None,
        finalize_generation: 0,
        last_deferred_update: std::time::Instant::now(),
        background_hold_armed: false,
        preserve_runtime: false,
        outgoing_prompt: outgoing_v2_prompt(Some(&init), &blocks),
        consumed_prompt_message_id: None,
        consumed_prompt_without_id: false,
        prompt_idempotency_key: None,
        accept_fresh_message_id: false,
        schedule_tool_calls: HashSet::new(),
        schedule_settle_ready: false,
        background_command_tasks: HashSet::new(),
        unnamed_background_command_tasks: HashSet::new(),
        processed_task_kills: HashSet::new(),
        background_only_deferral: false,
        idle_generation: 0,
        idle_timer: None,
        transcript_baseline: None,
        transcript_settle_armed: false,
        transcript_generation: 0,
        transcript_timer: None,
        token_usage_emitted: false,
        pending_token_usage: None,
        prompt_aborts: Vec::new(),
        in_flight_prompts: BTreeSet::new(),
        active_prompts: BTreeSet::new(),
        succeeded_prompts: HashSet::new(),
        prompt_rpc_ids: HashMap::new(),
        steered_inputs: Vec::new(),
        permission_decline: None,
        last_message_id: None,
        steps: SteerSteps::default(),
    }
}

/// A real responder for one incoming `method` request, for tests that need an open [Pending]
/// entry: a client connection over in-memory lines receives the request and hands its responder
/// over. The line the responder answers with comes back on the returned receiver.
pub(super) async fn test_responder(
    method: &str,
    params: Value,
) -> (
    ValueResponder,
    futures::channel::mpsc::UnboundedReceiver<String>,
) {
    let (responder, lines, _task) = test_responder_connection(method, params).await;
    (responder, lines)
}

pub(super) async fn test_responder_connection(
    method: &str,
    params: Value,
) -> (
    ValueResponder,
    futures::channel::mpsc::UnboundedReceiver<String>,
    tokio::task::JoinHandle<()>,
) {
    use futures::SinkExt;
    let (incoming_tx, incoming_rx) = futures::channel::mpsc::unbounded::<std::io::Result<String>>();
    let (outgoing_tx, outgoing_rx) = futures::channel::mpsc::unbounded::<String>();
    let transport = Lines::new(outgoing_tx.sink_map_err(std::io::Error::other), incoming_rx);
    let (responder_tx, responder_rx) = oneshot::channel::<ValueResponder>();
    let responder_tx = Arc::new(Mutex::new(Some(responder_tx)));
    let builder = agent_client_protocol::Builder::new(Client)
        .name("goat-test")
        .on_receive_request(
            async move |_message: UntypedMessage, responder: ValueResponder, _cx| {
                if let Some(tx) = responder_tx.lock().expect("responder").take() {
                    let _ = tx.send(responder);
                }
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        );
    let task = tokio::spawn(async move {
        let _ = builder
            .connect_with(transport, async move |_cx: Conn| {
                std::future::pending::<()>().await;
                Ok(())
            })
            .await;
    });
    incoming_tx
        .unbounded_send(Ok(
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
        ))
        .expect("request line");
    let responder = tokio::time::timeout(Duration::from_secs(10), responder_rx)
        .await
        .expect("the request reaches its handler")
        .expect("responder");
    (responder, outgoing_rx, task)
}
