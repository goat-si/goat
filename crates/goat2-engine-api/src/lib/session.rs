use super::*;

/// One provider instance, as a session, probe or sign-in runs it: several instances can share
/// one driver kind, each with its own binary, environment and home (v1 provider instances).
///
/// `home` is a private folder the host owns for this instance
/// (`<dataDir>/provider-homes/<instanceId>`, mode 0700, created by the host before it hands the
/// target over). The driver lays out its own files in it (Codex: v1's auth overlay shadow
/// home, CodexHomeLayout.ts) and points its CLI there. None = the driver's shared home (the
/// default instance, whose id is the driver kind). `shared_home` is the shared home a person
/// set for the instance (v1 provider settings `homePath`); None = the driver's default (e.g.
/// `~/.codex`).
///
/// Lifetime: turning an instance off or removing it never deletes its home; its credentials
/// stay until the person signs out (`auth_logout`), as in v1. Home paths are never written to
/// goat.jsonl, tracing or the providers frame: `Debug` prints whether they are set, not the
/// paths, and the launch environment's keys only.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderTarget {
    pub instance_id: ProviderInstanceId,
    pub launch: Option<LaunchSpec>,
    pub home: Option<PathBuf>,
    pub shared_home: Option<PathBuf>,
    /// Optional external server URL (e.g. OpenCode external-server mode `serverUrl`).
    pub server_url: Option<String>,
    /// Optional external server password (e.g. OpenCode `serverPassword`). Redacted in `Debug`.
    pub server_password: Option<String>,
}

impl ProviderTarget {
    /// Whether the instance's own launch environment sets one of names.
    pub fn launch_sets(&self, names: &[&str]) -> bool {
        self.launch.as_ref().is_some_and(|launch| {
            launch.env.keys().any(|set| {
                names
                    .iter()
                    .any(|name| crate::process::env_name_matches(set, name))
            })
        })
    }
}

/// What one driver's [EngineFactory::generate_text] launch can reach
/// ([EngineFactory::text_completion_isolation]). Every field is read off the launch the driver
/// builds, never assumed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextCompletionIsolation {
    /// Tools the model may call (names as the provider spells them); empty when none.
    pub tools: Vec<String>,
    /// MCP servers may load (a managed or user MCP configuration is not shut out).
    pub mcp_servers: bool,
    /// The model can read or write files.
    pub file_access: bool,
    /// The model can run commands.
    pub shell: bool,
    /// Provider hooks (user scripts) may run around the call.
    pub hooks: bool,
    /// The call runs in a private, empty working directory the driver made for it.
    pub private_empty_cwd: bool,
}

impl TextCompletionIsolation {
    /// No tool, MCP server, file or shell access or hook, in a private empty folder.
    pub fn is_tool_free(&self) -> bool {
        self.tools.is_empty()
            && !self.mcp_servers
            && !self.file_access
            && !self.shell
            && !self.hooks
            && self.private_empty_cwd
    }
}

/// One [EngineFactory::generate_text] call (v1 `TextGenerationOperations.Request`).
#[derive(Clone)]
pub struct TextGenerationRequest {
    /// The thread the text is for (a title job's thread), so a driver can file its diagnostics
    /// with that thread; `None` for text not tied to a thread.
    pub thread_id: Option<ThreadId>,
    /// The provider's model id (v1 `modelSelection.model`).
    pub model: String,
    /// v1 `reasoningEffort` option; `None` lets the driver use v1's text-generation default.
    pub reasoning_effort: Option<String>,
    pub prompt: String,
    /// A strict JSON Schema object for the answer (every property required, no additional
    /// properties), as v1 `toStrictJsonSchemaObject` produces.
    pub output_schema: serde_json::Value,
    /// The working directory the model runs in (v1 passes the thread's folder for titles).
    pub cwd: PathBuf,
    /// The whole call's deadline (v1 Codex: 180 s).
    pub timeout: std::time::Duration,
}

impl std::fmt::Debug for TextGenerationRequest {
    /// The prompt (a person's message) and the folder are never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextGenerationRequest")
            .field("thread_id", &self.thread_id)
            .field("model", &self.model)
            .field("reasoning_effort", &self.reasoning_effort)
            .field(
                "prompt",
                &format_args!("<{} chars>", self.prompt.chars().count()),
            )
            .field("cwd", &"<redacted>")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ProviderTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |p: &Option<PathBuf>| if p.is_some() { "<set>" } else { "<none>" };
        let password = if self.server_password.is_some() {
            "<redacted>"
        } else {
            "<none>"
        };
        f.debug_struct("ProviderTarget")
            .field("instance_id", &self.instance_id)
            .field("launch", &self.launch)
            .field("home", &set(&self.home))
            .field("shared_home", &set(&self.shared_home))
            .field("server_url", &self.server_url)
            .field("server_password", &password)
            .finish()
    }
}

/// Usage-limits side effect returned alongside a provider probe
/// ([EngineFactory::probe_instance_full]).
#[derive(Debug, Clone, PartialEq)]
pub enum ProbeUsageUpdate {
    /// Leave any previously recorded usage for this instance untouched (default for
    /// session-driven drivers and ACP registry agents that report via `RegistryUsageSink`).
    Unchanged,
    /// Record a new usage snapshot for this instance (honoring the host's pre-probe epoch).
    Snapshot(ProviderUsageSnapshot),
    /// Clear any previously recorded usage for this instance (e.g. signed out or unsupported).
    Clear,
}

/// Combined status and optional usage-limits outcome of [EngineFactory::probe_instance_full].
#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub probe: ProviderProbeResult,
    pub usage: ProbeUsageUpdate,
}

/// What the person asked of one provider probe ([EngineFactory::probe_instance_with]).
/// Background probes (the initial one, after a settings change, a sign-in or an install) use
/// the default. `#[non_exhaustive]`: build it from [ProbeOptions::default] and the `with_*`
/// methods, so a later option does not break drivers.
#[non_exhaustive]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeOptions {
    /// The person asked to reload the model catalog (`refresh_providers` with
    /// `refreshModels: true`, Settings > Providers Refresh and the provider status banner): a
    /// driver bypasses a cached catalog and starts a new background catalog check even if one
    /// already finished. Drivers without a catalog ignore it. The host's refresh answer bound
    /// still applies: a catalog check slower than it reports later, as any probe result does.
    pub refresh_models: bool,
    /// Which refresh request these options belong to ([ProbeOptions::refresh]): set by
    /// [ProbeOptions::with_refresh_models] and kept by clones, so the probes of one refresh
    /// (the host clones one value into each) carry the same one and a later refresh another.
    refresh: u64,
    /// When `true` (and `refresh_models` is `false`), heavy-bundle drivers such as Antigravity
    /// must not auto-spawn a disposable catalog session on background/periodic probes.
    pub skip_heavy_spawn: bool,
}

impl ProbeOptions {
    /// These options with [ProbeOptions::refresh_models] set to `refresh_models`; `true` starts
    /// a new refresh request ([ProbeOptions::refresh]).
    pub fn with_refresh_models(mut self, refresh_models: bool) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.refresh_models = refresh_models;
        self.refresh = if refresh_models {
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        } else {
            0
        };
        self
    }

    /// These options with [ProbeOptions::skip_heavy_spawn] set.
    pub fn with_skip_heavy_spawn(mut self, skip_heavy_spawn: bool) -> Self {
        self.skip_heavy_spawn = skip_heavy_spawn;
        self
    }

    /// The refresh request a [ProbeOptions::refresh_models] probe belongs to: equal for the
    /// probes of one refresh, different for a later one (a driver reloading a cache shared by
    /// several instances reloads it once per request). `None` without `refresh_models`, or
    /// when it was set on the field directly: such a probe is a request of its own.
    /// The value identifies one refresh within this host process only: it comes from a
    /// process-wide counter that starts again at every host start, so a driver must never
    /// persist it or compare it across restarts.
    pub fn refresh(&self) -> Option<u64> {
        (self.refresh_models && self.refresh != 0).then_some(self.refresh)
    }
}

/// Reserved input id prefix for a host-admitted persistence continuation.
/// Drivers can enforce additional guards, never grant admission from this prefix.
pub const PERSISTENCE_RESUME_INPUT_PREFIX: &str = "persist:";

/// The host preserves the original input id under a usage-limit retry.
/// Return the complete persistence id so the host can also check its session key.
pub fn persistence_resume_id(id: &InputId) -> Option<&str> {
    let mut raw = id.as_str();
    while let Some(rest) = raw.strip_prefix("retry:") {
        let (run, original) = rest.split_once(':')?;
        if run.is_empty() || original.is_empty() {
            return None;
        }
        raw = original;
    }
    raw.starts_with(PERSISTENCE_RESUME_INPUT_PREFIX)
        .then_some(raw)
}

/// Controls one engine process.
///
/// The host's thread actor awaits `start_turn`, `start_continuation`, `steer`, `interrupt` and
/// `answer_request` one at a time and handles no engine event of that thread while one is
/// pending. So none of them may wait on something only the host can provide (an answer to a
/// request it raised, a later event being consumed): answer as soon as the engine accepted or
/// refused, and report later outcomes as events (e.g. OpenCode accepts, sends once background
/// work is idle, and reports a failed send as `TurnFinished` failed).
/// Outcome of [EngineSession::goal_control].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineGoalControlResult {
    /// Updated provider goal when still set (redacted and bounded).
    pub goal: Option<goat2_contracts::ProviderGoal>,
    /// Whether `Clear` removed an existing goal.
    pub cleared: bool,
    /// When `Resume` armed a run-hold slot to adopt Codex's server-initiated goal turn
    /// (`start_goal_turn_if_idle`), the host-facing turn id under which `TurnStarted`, items,
    /// and `TurnFinished` will be emitted.
    pub resumed_turn_id: Option<String>,
}

/// What one [EngineFactory::cache_keepwarm_ping] cost, as the provider reported it (B-13).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheKeepwarmUsage {
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[async_trait]
pub trait EngineSession: Send + Sync {
    /// Live negotiated capabilities, or None to use the factory's static capabilities.
    fn live_capabilities(&self) -> Option<goat2_contracts::ProviderCapabilities> {
        None
    }
    /// Provider-owned invocable skills that must not be expanded by the host's skill injector.
    /// Paths remain in the driver. Other drivers retain their existing behavior.
    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<std::sync::Arc<NativeSkillSnapshot>>, EngineError> {
        Ok(None)
    }
    /// A goal event was durably recorded, already matched the card, or failed to record. A
    /// driver may use the result to suppress only confirmed changes and retry a failed one.
    /// The host must call this after handling each session-level GoalUpdated event.
    fn goal_recorded(&self, _goal: Option<goat2_contracts::ProviderGoal>, _recorded: bool) {}
    /// The id of the turn that starts next ([crate::goat_turn]), or None. Set before every start. A driver whose agent
    /// has to name its turn in GOAT calls sends it with each message of the turn, steers too. Default: ignored.
    fn set_goat_turn(&self, _goat_turn: Option<String>) {}
    /// Start a turn. `settings` carries the thread's current model and runtime mode, so a
    /// `change_thread` takes effect from the next run (Codex accepts both per turn).
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult;
    /// Whether [Self::start_turn_gated] and [Self::start_continuation_gated] pass the input
    /// through their gate ([EngineFactory::send_gate_support]). Default false.
    fn send_gate_support(&self) -> bool {
        false
    }
    /// [Self::start_turn] whose input carries GOAT memory: the driver passes its write of the
    /// input to the provider through `gate` ([SendGate]). The default ignores the gate.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<std::sync::Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _ = gate;
        self.start_turn(inputs, settings).await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult;
    /// Take back a message an accepted [Self::steer] sent into the running turn, named by its
    /// [crate::interject_id], up to the moment a model step reads it. Every input that steer carried goes
    /// with it. An error means that the message is unknown or that the engine did not say what became of
    /// it: it then still counts as sent. Default: Unsupported.
    async fn interject_withdraw(
        &self,
        interject_id: &str,
    ) -> Result<crate::InterjectWithdrawal, EngineError> {
        let _ = interject_id;
        Ok(crate::InterjectWithdrawal::Unsupported)
    }
    /// Run a continuation the engine offered ([EngineEvent::ContinuationRequested]): resume the
    /// turn it holds under `key`, with `inputs` (the continuation's own input). A driver that
    /// no longer holds `key` (a restart, a later offer replaced it, the workflow ended) answers
    /// `Declined`; the host then drops that input and never sends its text as a fresh prompt.
    /// The default declines, for engines that never offer continuations.
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        let _ = (key, inputs, settings);
        TurnStartResult::Declined {
            reason: "continuation no longer available".into(),
        }
    }
    /// [Self::start_continuation] whose input carries GOAT memory ([Self::start_turn_gated]).
    async fn start_continuation_gated(
        &self,
        key: &str,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<std::sync::Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let _ = gate;
        self.start_continuation(key, inputs, settings).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError>;
    /// Request an interrupt of this exact running persistent turn. Success acknowledges
    /// the request only. A pause requires a matching interrupted finish as well.
    async fn pause_persistence(&self, _turn_id: &str) -> Result<(), EngineError> {
        Err(EngineError::Unsupported("persistence pause".into()))
    }
    /// Stop a specific unowned native turn that holds a pending start on this session, without
    /// cancelling the pending start itself (so the held message starts once that foreign turn
    /// ends). Default returns `None` for drivers without unowned native-turn start holds.
    async fn stop_held_turn(
        &self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let _ = native_turn_id;
        Ok(goat2_contracts::StopHeldTurnOutcome::None)
    }
    /// Direct non-chat 1-click control of the provider's native thread goal (ChatGPT.app parity:
    /// `thread/goal/set { origin: "user", status: "active" | "paused" }` and
    /// `thread/goal/clear { origin: "user" }` on Codex). Default returns `EngineError::Unsupported`.
    async fn goal_control(
        &self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Result<EngineGoalControlResult, EngineError> {
        let _ = (action, run_id);
        Err(EngineError::Unsupported(
            "native thread goal control".into(),
        ))
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError>;
    /// P0-01.8 (GOAT 1 #3973): memory was turned off, or this thread's memory ceiling changed,
    /// after the session started with GOAT memory in its instructions. Replace any session
    /// instructions the engine keeps outside its own writes (state a provider or server reads
    /// on its own, e.g. OpenCode 2's server-side instructions entry; instructions the driver
    /// holds to send with later prompts) with `replacement`: the session's instructions
    /// recomposed without `<goat_memory>` (None: no instructions at all). Instructions the
    /// engine already sent stay in its history; the host still restarts the session before its
    /// next turn. The host calls it once per session, outside the memory send fence, bounded
    /// (it stops the session when this fails or does not answer in time), possibly while a turn
    /// or another call runs. Default Ok(()): the engine keeps no such copy (its instructions go
    /// out only with writes the send gate fences, or only at its start).
    async fn withdraw_memory(&self, replacement: Option<Instructions>) -> Result<(), EngineError> {
        let _ = replacement;
        Ok(())
    }
    /// Change model or runtime mode inside the running session (Claude `set_model` /
    /// `set_permission_mode`, ACP `session/set_mode` / `set_model`). The host calls it only when
    /// the capabilities allow a switch in session; otherwise settings apply from the next turn.
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let _ = settings;
        Err(EngineError::Unsupported("set_config".into()))
    }
    /// Read one finished item back from the engine's own record (lazy details: tool output,
    /// diffs). The host calls it through a live or resumed session, with the locator recorded on
    /// `item.completed`.
    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        let _ = locator;
        Err(EngineError::Unsupported("read_item".into()))
    }
    /// G25 2C: what the engine can read about the run of native subagent item `item_id` (its
    /// child's transcript), for get_turn_item. Ok(None): nothing to read (not a subagent of this
    /// session, no transcript, an engine without the reader). Bounded and redacted by the driver;
    /// never logged or sent live (C5-40 `CommandValue.subagentActivity`). Default Ok(None).
    /// Item ids are run-unique: an ACP subagent's is "<turn id>:subagent:<native task id>", and
    /// its turn id carries a per-launch nonce; a driver answers only from its current session.
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        let _ = item_id;
        Ok(None)
    }
    /// Stop one native subagent or workflow of this session, named by its `subagent_id`, and
    /// nothing else: its turn, when one still runs, goes on. Ok means the engine took the request.
    /// The end arrives as a terminal [EngineEvent::SubagentUpdate]. Unavailable means that it does not
    /// run. Default: Unsupported.
    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        let _ = target_id;
        Err(EngineError::Unsupported(
            "stopping one native subagent".into(),
        ))
    }
    /// The final output of background task `task_id` (a `subagent_id`) from the engine's own
    /// record, for get_turn_item when [Self::read_subagent_detail] has nothing. Bounded and redacted
    /// by the driver. Default Ok(None): nothing to read, as for [Self::read_subagent_detail].
    async fn read_task_output(&self, task_id: &str) -> Result<Option<String>, EngineError> {
        let _ = task_id;
        Ok(None)
    }
    /// true: sends [EngineEvent::TurnStarted] for every GOAT-started turn whose `start_turn`
    /// carried a `run_id` (the host always fills it) and that ran, before that turn's first
    /// item, request, delta or subagent update, so the host can bind the agent's GOAT calls to
    /// that run; a turn that ends without having run can finish with no TurnStarted, and the
    /// calls themselves can reach the host just before the event (see
    /// [EngineEvent::TurnStarted]). The host then holds a call that arrives while a start is in
    /// flight (bounded) until the event binds the run or the start or turn ends. false
    /// (default): no such event; the host binds calls when it starts the turn. This is an
    /// engine-api promise, separate from the v1 `emitsTurnStarted` capability flag.
    fn reports_turn_started(&self) -> bool {
        false
    }
    /// Resident memory of the engine's whole process group, when the driver can measure it
    /// (lane B `ChildProcess::group_rss_bytes()`). Sampled by the host's memory policy.
    fn group_rss_bytes(&self) -> Option<u64> {
        None
    }
    /// True when `group_rss_bytes()` reads the OS process table for `process_group_id()`.
    /// Lets `Host::sample_memory()` resolve every live Unix engine session from one O(1)
    /// process-table snapshot per tick instead of spawning `/bin/ps` once per session.
    fn uses_os_group_rss(&self) -> bool {
        false
    }
    /// The engine's process group id, recorded in `host.json` so the next start can kill it
    /// if this host dies.
    fn process_group_id(&self) -> Option<i32> {
        None
    }
    /// The first process of this session, for reading what its process tree uses. On Unix it leads
    /// the group. A driver that keeps no group on Windows still names its process here.
    fn root_process_id(&self) -> Option<u32> {
        self.process_group_id()
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 0)
    }
    /// The program this session's process was started with, recorded at spawn (no I/O):
    /// its display path (a path inside an instance's private home is redacted) and the version
    /// the engine reported when it started. None (default): the driver does not track it. The
    /// host aggregates it per provider instance for runningPrograms ("N threads still run
    /// vX · Restart them").
    fn running_program(&self) -> Option<RunningProgram> {
        None
    }
    /// Whether a process started now would run another program or config generation than this
    /// session's: binary identity (resolved path, canonical path, dev/inode/size/mtime) or
    /// host-tracked config generation (e.g. account switches or Codex hook trust/enablement
    /// writes sharing `config.toml`). Cheap and synchronous: no process spawn, no version read,
    /// nothing awaited. The host calls it right before `start_turn` on a reused session whose
    /// thread has no active run (and on idle sessions via `restart_stale_sessions`); on `Stale` it
    /// stops the session as the idle stop does and starts a new one (resume, new
    /// process_generation, current provider settings) before the turn. A running turn is never
    /// interrupted for it, and a steer is unaffected. `Unknown` (default; also when the program
    /// cannot be resolved now, e.g. mid-update): the host keeps the session.
    fn program_status(&self) -> ProgramStatus {
        ProgramStatus::Unknown
    }
    /// True once this session has exited or begun shutting down after a turn that required a fresh
    /// process, so it cannot accept another turn. The host checks this before calling `start_turn`
    /// on a cached session so a queued follow-up never races an in-flight `EngineEvent::Exited`
    /// and falls into a manual resend hold.
    fn is_exited(&self) -> bool {
        false
    }
    /// Part 4 P4-D: a process started later from this session's engine reference continues the
    /// same conversation (Codex thread/resume, Claude --resume, ACP session/load or
    /// session/resume, Pi --session, a helper's resume). Only then may the host stop the idle
    /// process early and resume it on the next turn; false (default) keeps it for as long as the
    /// thread lives, since its context exists only in the process.
    fn is_resumable(&self) -> bool {
        false
    }
    /// Part 4 P4-D: process-bound background work (background commands, async subagents, a held
    /// wake turn) still runs inside this idle process and would die with it. The host never
    /// stops an idle process while this is true, however long the work runs. Default false.
    fn has_pending_background_work(&self) -> bool {
        false
    }
    /// [Self::has_pending_background_work] as the engine says at this moment, asked right before the
    /// host stops an idle process. A driver whose engine can hold work without announcing every change
    /// asks it here, within a short bound, and answers true when it cannot tell. Default: what the
    /// driver has tracked.
    async fn background_work_now(&self) -> bool {
        self.has_pending_background_work()
    }
    /// Asked right before the host stops this idle process to save memory (goat-si/goat#8154). What its
    /// commands left running on their own (`nohup`, `setsid`, a daemon) has to outlive that stop. An
    /// error: it would not, so the host keeps the process and asks again later. Default: see
    /// [crate::agent_memory_limit::keep_detached].
    async fn keep_detached(&self) -> Result<Option<crate::agent_memory_limit::AgentScope>, String> {
        match self.root_process_id() {
            Some(agent) => crate::agent_memory_limit::keep_detached(agent).await,
            None => Ok(None),
        }
    }
    /// What to tell the person when this process ends, or has ended, before background work that would
    /// have woken the thread did: one or more full sentences. The host asks when it lets go of the
    /// session and writes the answer to the thread. Answered once, because a host that shuts down can
    /// see the same end twice. None (default): nothing was lost, or it was told already.
    fn take_dropped_work_notice(&self) -> Option<String> {
        None
    }
    /// Stop the process group (lane B `kill_group()`). Idempotent.
    async fn shutdown(&self);
    /// Stop an idle, resumable session for planned idle engine reclaim (Part 4 P4-D).
    ///
    /// Distinct from [Self::shutdown] (crash recovery, user stop, settings/workspace change) so a
    /// driver whose runtime injects a generic "server restart" notice on `session/resume` can
    /// verify zero interrupted work and clarify the next resumed turn without masking genuine
    /// crashes or host restarts. Default delegates to [Self::shutdown].
    async fn shutdown_for_idle_reclaim(&self) {
        self.shutdown().await;
    }
    /// The hard teardown of `thread.force_stop`: stop the process group at once, without the graceful wait
    /// `shutdown` gives. It must return promptly (the thread's actor awaits it before it ends the run), it is
    /// idempotent, and a later `shutdown` finds nothing left to stop. Default: nothing, so the host's stop
    /// that follows (`shutdown` within the host's shutdown budget, then the process group killed) is the
    /// teardown.
    async fn force_shutdown(&self, reason: &str) {
        let _ = reason;
    }
}

/// What [EngineSession::running_program] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProgram {
    /// Display path of the program as resolved at spawn (redacted inside a private home).
    pub path: String,
    /// The version the engine reported at start (Codex: initialize.userAgent), when known.
    pub version: Option<String>,
}

/// [EngineSession::program_status]: whether a new process would run the same program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatus {
    /// A fresh resolve finds the program this session runs.
    Current,
    /// A fresh resolve finds another program (updated or replaced): restart before the next
    /// turn.
    Stale,
    /// Cannot tell (the driver does not track it, or the program does not resolve now): keep
    /// the session.
    Unknown,
}

/// Projects an MCP form-elicitation JSON Schema (`{ properties, required }`) into host-facing
/// [goat2_contracts::UserInputQuestion] items so engine drivers share one projection contract.
///
/// Rejects malformed schemas whole (returns an empty `Vec`) when `schema` lacks an object
/// `properties` map, `properties` is empty, or any property definition is not a JSON object so a
/// broken schema is never partially projected with silently dropped fields.
pub fn mcp_elicitation_form_questions(
    schema: &serde_json::Value,
    fallback_message: &str,
) -> Vec<goat2_contracts::UserInputQuestion> {
    use serde_json::Value;

    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    if props.is_empty() || !props.values().all(Value::is_object) {
        return Vec::new();
    }
    let required: std::collections::HashSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let prop_count = props.len();
    props
        .iter()
        .map(|(key, field)| {
            let header = field
                .get("title")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(key.as_str())
                .to_owned();
            let question = field
                .get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if prop_count == 1 && !fallback_message.trim().is_empty() {
                        fallback_message.to_owned()
                    } else {
                        header.clone()
                    }
                });
            let mut options = Vec::new();
            if let Some(one_of) = field.get("oneOf").and_then(Value::as_array) {
                for entry in one_of {
                    if let Some(val) = entry.get("const").and_then(Value::as_str) {
                        let label = entry
                            .get("title")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(val)
                            .to_owned();
                        options.push(goat2_contracts::UserInputOption {
                            label: label.clone(),
                            description: label,
                            value: Some(val.to_owned()),
                            preview: None,
                        });
                    }
                }
            } else if let Some(enums) = field.get("enum").and_then(Value::as_array) {
                let enum_names = field.get("enumNames").and_then(Value::as_array);
                for (idx, val) in enums.iter().enumerate() {
                    if let Some(v) = val.as_str() {
                        let label = enum_names
                            .and_then(|n| n.get(idx))
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(v)
                            .to_owned();
                        options.push(goat2_contracts::UserInputOption {
                            label: label.clone(),
                            description: label,
                            value: Some(v.to_owned()),
                            preview: None,
                        });
                    }
                }
            }
            if options.is_empty() && field.get("type").and_then(Value::as_str) == Some("boolean") {
                for (val, label) in [("true", "Yes"), ("false", "No")] {
                    options.push(goat2_contracts::UserInputOption {
                        label: label.to_owned(),
                        description: label.to_owned(),
                        value: Some(val.to_owned()),
                        preview: None,
                    });
                }
            }
            let allow_custom_answer = options.is_empty();
            let initial_answer = field.get("default").and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            });
            goat2_contracts::UserInputQuestion {
                id: key.clone(),
                header,
                question,
                options,
                multi_select: Some(false),
                allow_custom_answer: Some(allow_custom_answer),
                initial_answer,
                required: Some(required.contains(key.as_str())),
            }
        })
        .collect()
}

/// Collects non-null `default` values from an MCP elicitation JSON Schema's `properties` map.
pub fn mcp_elicitation_default_content(
    schema: &serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    if let Some(props) = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
    {
        for (key, field) in props {
            if let Some(def) = field.get("default").filter(|v| !v.is_null()) {
                out.insert(key.clone(), def.clone());
            }
        }
    }
    out
}

/// Encodes user answers against an MCP elicitation JSON Schema, pre-populating schema defaults
/// and applying fail-closed scalar type coercion (`boolean`, `integer`, finite `number`).
///
/// Unparseable values (e.g., `"maybe"` for boolean, `"1.5"` for integer, `"NaN"`/`"inf"` for
/// number) are preserved verbatim rather than silently defaulted or truncated so upstream schema
/// validation can reject them cleanly.
pub fn mcp_elicitation_answers_to_content(
    schema: &serde_json::Value,
    answers: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::Value;

    let mut out = mcp_elicitation_default_content(schema);
    let props = schema.get("properties").and_then(Value::as_object);
    for (key, val) in answers {
        let field_type = props
            .and_then(|p| p.get(key))
            .and_then(|f| f.get("type"))
            .and_then(Value::as_str);
        let coerced = match (field_type, val) {
            (Some("boolean"), Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => Value::Bool(true),
                "false" | "no" | "0" => Value::Bool(false),
                _ => val.clone(),
            },
            (Some("integer"), Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| val.clone()),
            (Some("number"), Value::String(s)) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or_else(|| val.clone()),
            _ => val.clone(),
        };
        out.insert(key.clone(), coerced);
    }
    out
}

#[cfg(test)]
mod mcp_elicitation_tests {
    use super::{
        mcp_elicitation_answers_to_content, mcp_elicitation_default_content,
        mcp_elicitation_form_questions,
    };
    use serde_json::{Map, Value, json};

    #[test]
    fn projects_one_of_enum_boolean_and_defaults_and_fails_closed_on_invalid_schemas() {
        assert!(mcp_elicitation_form_questions(&json!(null), "fallback").is_empty());
        assert!(mcp_elicitation_form_questions(&json!({"properties": {}}), "fallback").is_empty());
        assert!(
            mcp_elicitation_form_questions(&json!({"properties": {"bad": 123}}), "fallback")
                .is_empty()
        );
        // Mixed valid + non-object properties reject the whole schema (no partial projection).
        assert!(
            mcp_elicitation_form_questions(
                &json!({"properties": {"name": {"type": "string"}, "token": 123}, "required": ["name", "token"]}),
                "fallback"
            )
            .is_empty()
        );

        let single = json!({
            "type": "object",
            "properties": {
                "target": { "type": "string", "title": "Target" }
            },
            "required": ["target"]
        });
        let q = mcp_elicitation_form_questions(&single, "Choose target");
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].header, "Target");
        assert_eq!(q[0].question, "Choose target");
        assert_eq!(q[0].allow_custom_answer, Some(true));
        assert_eq!(q[0].required, Some(true));

        // Blank fallback falls back to header instead of producing an empty prompt.
        let q_blank = mcp_elicitation_form_questions(&single, "   ");
        assert_eq!(q_blank[0].question, "Target");

        let multi = json!({
            "type": "object",
            "properties": {
                "env": {
                    "type": "string",
                    "enum": ["staging", "prod"],
                    "enumNames": ["Staging", ""]
                },
                "mode": {
                    "type": "string",
                    "oneOf": [
                        { "const": "fast", "title": "Fast" },
                        { "const": "safe", "title": " " }
                    ],
                    "default": "fast"
                },
                "dryRun": {
                    "type": "boolean",
                    "enum": [],
                    "default": false
                },
                "retries": {
                    "type": "integer",
                    "default": 3
                }
            },
            "required": ["env"]
        });
        let qs = mcp_elicitation_form_questions(&multi, "Ignored for multi");
        assert_eq!(qs.len(), 4);
        let by_id = |id: &str| qs.iter().find(|q| q.id == id).unwrap();
        assert_eq!(by_id("env").options[0].label, "Staging");
        assert_eq!(by_id("env").options[1].label, "prod");
        assert_eq!(by_id("env").required, Some(true));
        assert_eq!(by_id("mode").options[0].label, "Fast");
        assert_eq!(by_id("mode").options[1].label, "safe");
        assert_eq!(by_id("mode").initial_answer.as_deref(), Some("fast"));
        assert_eq!(by_id("mode").allow_custom_answer, Some(false));
        assert_eq!(by_id("dryRun").options.len(), 2);
        assert_eq!(by_id("dryRun").options[0].value.as_deref(), Some("true"));
        assert_eq!(by_id("dryRun").initial_answer.as_deref(), Some("false"));
        assert_eq!(by_id("retries").initial_answer.as_deref(), Some("3"));
        assert_eq!(by_id("retries").allow_custom_answer, Some(true));
    }

    #[test]
    fn coerces_valid_scalars_and_fails_closed_on_invalid_or_non_finite_inputs() {
        let schema = json!({
            "type": "object",
            "properties": {
                "flag": { "type": "boolean", "default": false },
                "flag2": { "type": "boolean" },
                "badFlag": { "type": "boolean" },
                "count": { "type": "integer", "default": 1 },
                "badCount": { "type": "integer" },
                "ratio": { "type": "number" },
                "nanRatio": { "type": "number" },
                "infRatio": { "type": "number" },
                "untouched": { "type": "string", "default": "kept" },
                "nullDef": { "type": "string", "default": null }
            }
        });
        let defaults = mcp_elicitation_default_content(&schema);
        assert_eq!(
            Value::Object(defaults),
            json!({"flag": false, "count": 1, "untouched": "kept"})
        );

        let mut answers = Map::new();
        answers.insert("flag".into(), json!(" Yes "));
        answers.insert("flag2".into(), json!("0"));
        answers.insert("badFlag".into(), json!("maybe"));
        answers.insert("count".into(), json!(" -42 "));
        answers.insert("badCount".into(), json!("1.5"));
        answers.insert("ratio".into(), json!("3.25"));
        answers.insert("nanRatio".into(), json!("NaN"));
        answers.insert("infRatio".into(), json!("inf"));

        let content = mcp_elicitation_answers_to_content(&schema, &answers);
        assert_eq!(
            Value::Object(content),
            json!({
                "flag": true,
                "flag2": false,
                "badFlag": "maybe",
                "count": -42,
                "badCount": "1.5",
                "ratio": 3.25,
                "nanRatio": "NaN",
                "infRatio": "inf",
                "untouched": "kept"
            })
        );
    }
}
