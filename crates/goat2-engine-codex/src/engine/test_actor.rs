//! A quiet [Actor] on an in-memory connection, for tests that drive its state directly.

use super::*;

pub(super) struct TestActor {
    pub(super) actor: Actor,
    pub(super) commands: mpsc::UnboundedSender<Command>,
    pub(super) events: mpsc::UnboundedReceiver<EngineEvent>,
    pub(super) busy: Arc<std::sync::atomic::AtomicBool>,
    pub(super) goal_ready: tokio::sync::watch::Receiver<GoalKnowledge>,
    pub(super) redact: Redactor,
    pub(super) output_redaction: crate::output::OutputRedaction,
    pub(super) hooks_gen: Arc<std::sync::atomic::AtomicU64>,
    pub(super) force_stop: tokio::sync::watch::Sender<Option<String>>,
    pub(super) grants: crate::auth_hygiene::SharedGrantCoordinator,
}

pub(super) fn test_actor(conn: Connection, inbound: mpsc::UnboundedReceiver<Inbound>) -> TestActor {
    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, event_rx) = mpsc::unbounded_channel();
    let (internal, internal_rx) = mpsc::unbounded_channel();
    let (goal_knowledge, goal_ready) = tokio::sync::watch::channel(GoalKnowledge::Pending);
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hooks_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let hooks_generations = Arc::new(crate::hooks::HooksGenerations::default());
    let hook_trust = hook_trust::HookTrust::new(hooks_generations, Path::new("/tmp"));
    let (settings_answers, settings_answers_rx) = mpsc::unbounded_channel();
    let (force_stop, force_stop_rx) = tokio::sync::watch::channel(None);
    let options = CodexEngineOptions::default();
    let redact = Redactor::default();
    let output_redaction = crate::output::OutputRedaction::new("", &[]);
    let grants: crate::auth_hygiene::SharedGrantCoordinator = Default::default();
    let grant_binding = grants.bind("codex");
    let actor = Actor {
        audio: Default::default(),
        busy: busy.clone(),
        codex_zone: jiff::tz::TimeZone::UTC,
        rejected: Arc::new(crate::auth::Rejections::default()),
        instance: "codex".into(),
        redact: redact.clone(),
        output_redaction: output_redaction.clone(),
        options: options.clone(),
        spec_thread: ThreadId::from("thr-test"),
        cwd: "/tmp/test-actor-cwd".into(),
        additional_workspace_roots: Vec::new(),
        context: None,
        process_generation: 1,
        codex_thread: "thr-live".into(),
        runtime_mode: RuntimeMode::FullAccess,
        child: Default::default(),
        conn,
        inbound,
        commands: command_rx,
        internal,
        internal_rx,
        events,
        owned: None,
        settled: VecDeque::new(),
        dispatch: None,
        next_attempt: 0,
        interrupt_pending: false,
        native_running: None,
        thread_active: false,
        goal_active: false,
        goal_knowledge,
        goal_revision: 0,
        goal_delivery: Arc::new(std::sync::Mutex::new(GoalDelivery::default())),
        held_goal: None,
        goal_activating: false,
        goal_activation_stopped: false,
        goal_activation_generation: 0,
        stopped_goal_activations: HashSet::new(),
        goal_pausing: 0,
        next_direct_goal: 0,
        direct_goals: HashMap::new(),
        last_finished_host_turn: None,
        turn_aliases: VecDeque::new(),
        allowance_epoch: 0,
        resume_busy: false,
        status_gen: 0,
        stopped_turns: HashSet::new(),
        usage: Default::default(),
        usage_route: UsageRouteState::Pending,
        subagents: crate::subagents::Subagents::default(),
        early: Vec::new(),
        pending: HashMap::new(),
        allowance: SessionAllowance::default(),
        subagent_allowances: HashMap::new(),
        file_change_kinds: HashMap::new(),
        steers: HashMap::new(),
        next_steer: 0,
        stop_deadline: None,
        late_stops: HashMap::new(),
        late_deferred: HashSet::new(),
        idle_deadline: None,
        terminals: terminal_watch::TerminalWatch::new(options.terminal_recheck, true),
        native_code_mode_reported: None,
        start_hold: None,
        strict_mcp_only_tools: None,
        bot_api_confined: false,
        hook_trust,
        configured_settings: None,
        last_turn_settings: None,
        thread_settings: None,
        settings_answers,
        settings_answers_rx,
        turn_settings_in_flight: 0,
        turn_settings_unsupported: false,
        thread_settings_unsupported: false,
        session_notices: Default::default(),
        answered_secrets: Default::default(),
        ended: Default::default(),
        force_stop: force_stop_rx,
        catalog_refresh: Default::default(),
        model_catalog_cache: Default::default(),
        catalog_reconnect_epoch: 0,
        rollout_usage: Default::default(),
        grants: Arc::clone(&grants),
        grant_binding,
        exited: false,
    };
    TestActor {
        actor,
        commands,
        events: event_rx,
        busy,
        goal_ready,
        redact,
        output_redaction,
        hooks_gen,
        force_stop,
        grants,
    }
}
