//! The session handle the host drives, and its usage and goal reads.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use goat2_engine_api::version_cache::Executable;
use goat2_engine_api::{ProgramStatus, RunningProgram};

use super::*;

pub(super) enum Command {
    StartTurn {
        inputs: Vec<EngineInput>,
        settings: TurnSettings,
        /// Hold its permit for turn/start and any adopting turn/steer.
        gate: Option<Arc<dyn SendGate>>,
        reply: oneshot::Sender<TurnStartResult>,
    },
    Steer {
        turn_id: String,
        inputs: Vec<EngineInput>,
        reply: oneshot::Sender<SteerResult>,
    },
    SetConfig {
        settings: TurnSettings,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    PausePersistence {
        turn_id: String,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Interrupt {
        turn_id: String,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    StopHeldTurn {
        native_turn_id: String,
        reply: oneshot::Sender<Result<goat2_contracts::StopHeldTurnOutcome, EngineError>>,
    },
    GoalControl {
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
        reply: oneshot::Sender<Result<goat2_engine_api::EngineGoalControlResult, EngineError>>,
    },
    Answer {
        key: String,
        answer: RequestAnswer,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    ReadSubagentDetail {
        item_id: String,
        reply: oneshot::Sender<Option<goat2_engine_api::SubagentDetail>>,
    },
    StopSubagent {
        subagent_id: String,
        /// Whether it was working.
        reply: oneshot::Sender<bool>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

pub struct CodexSession {
    pub(super) commands: mpsc::UnboundedSender<Command>,
    /// Inverse of [Actor::is_quiet], including work outside the current GOAT turn.
    pub(super) busy: Arc<std::sync::atomic::AtomicBool>,
    pub(super) goal_delivery: Arc<std::sync::Mutex<GoalDelivery>>,
    pub(super) goal_ready: tokio::sync::watch::Receiver<GoalKnowledge>,
    pub(super) pgid: u32,
    pub(super) conn: Connection,
    pub(super) thread_id: ThreadId,
    pub(super) codex_thread_id: String,
    /// The thread workspace: re-read patches name files inside it repo-relative (v1).
    pub(super) cwd: String,
    /// The GOAT MCP token and the private home never leave in a re-read output either.
    pub(super) output_redaction: crate::output::OutputRedaction,
    /// The instance's private home never leaves in a reason or error.
    pub(super) redact: Redactor,
    /// Shared config-home hook generation counter and the value observed when this session spawned.
    pub(super) hooks_gen: Arc<std::sync::atomic::AtomicU64>,
    pub(super) spawn_hooks_gen: u64,
    /// The program this session runs. None: not tracked (tests that start no process).
    pub(super) program: Option<SessionProgram>,
    /// Set by the driver as soon as it begins to end ([Actor::exit]).
    pub(super) ended: Arc<std::sync::atomic::AtomicBool>,
    pub(super) force_stop: tokio::sync::watch::Sender<Option<String>>,
    pub(super) child: SharedChild,
    pub(super) answered_secrets: AnsweredSecrets,
    /// None: a confined session, which gets no skills from GOAT and names none to Codex.
    pub(super) native_skills: Option<native_skills::NativeSkills>,
}

/// How long [CodexSession]'s force_shutdown waits for the killed process to be reaped.
const FORCE_SHUTDOWN_LIMIT: Duration = Duration::from_secs(2);

impl CodexSession {
    /// For reasons and errors: also without the answers to secret questions.
    fn redactor(&self) -> Redactor {
        self.redact
            .clone()
            .with_extra_secrets(self.answered_secrets.all())
    }

    fn redact_start(&self, result: TurnStartResult) -> TurnStartResult {
        let r = |reason: String| self.redactor().diagnostic(&reason);
        match result {
            TurnStartResult::Accepted { turn_id } => TurnStartResult::Accepted { turn_id },
            TurnStartResult::RefusedUnowned { reason } => {
                TurnStartResult::RefusedUnowned { reason: r(reason) }
            }
            TurnStartResult::Declined { reason } => TurnStartResult::Declined { reason: r(reason) },
            TurnStartResult::Unknown { reason } => TurnStartResult::Unknown { reason: r(reason) },
        }
    }

    fn redact_steer(&self, result: SteerResult) -> SteerResult {
        let r = |reason: String| self.redactor().diagnostic(&reason);
        match result {
            SteerResult::Accepted => SteerResult::Accepted,
            SteerResult::Declined { reason } => SteerResult::Declined { reason: r(reason) },
            SteerResult::RefusedUnowned { reason } => {
                SteerResult::RefusedUnowned { reason: r(reason) }
            }
            SteerResult::Unknown { reason } => SteerResult::Unknown { reason: r(reason) },
        }
    }

    async fn send_start(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        let (reply, answer) = oneshot::channel();
        let sent = self.commands.send(Command::StartTurn {
            inputs,
            settings: settings.clone(),
            gate,
            reply,
        });
        if sent.is_err() {
            return TurnStartResult::Declined {
                reason: "the Codex process has ended".into(),
            };
        }
        self.redact_start(answer.await.unwrap_or(TurnStartResult::Unknown {
            reason: "the Codex driver stopped before answering".into(),
        }))
    }

    /// Stops one native subagent of this session and leaves the turn that started it running.
    /// `subagent_id` is the Codex child thread, the id its item and updates carry. False when it is
    /// not working (unknown, or already ended).
    pub async fn stop_native_subagent(&self, subagent_id: &str) -> bool {
        let (reply, answer) = oneshot::channel();
        let sent = self.commands.send(Command::StopSubagent {
            subagent_id: subagent_id.to_owned(),
            reply,
        });
        sent.is_ok() && answer.await.unwrap_or(false)
    }

    /// Read paginated turn metadata with a 30 s timeout that leaves the session alive. Map -32601 to
    /// [EngineError::Unsupported] and scrub session secrets and shared credentials.
    pub async fn list_thread_metadata(
        &self,
        turn_id: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<crate::protocol::client::ThreadMetadataListResponse, EngineError> {
        let turn_id = match turn_id {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(EngineError::Unsupported(
                        "thread/metadata/list turn_id must not be blank".into(),
                    ));
                }
                Some(trimmed)
            }
            None => None,
        };
        let cursor = cursor.map(str::trim).filter(|c| !c.is_empty());
        let params = crate::protocol::client::ThreadMetadataListParams::new(
            &self.codex_thread_id,
            turn_id,
            cursor,
            limit,
        );
        let scrub_err = |msg: &str| {
            self.output_redaction
                .scrub_output_text(&self.redactor().diagnostic(msg))
        };
        let value = self
            .conn
            .optional_read(
                methods::THREAD_METADATA_LIST,
                &params,
                Duration::from_secs(30),
            )
            .await
            .map_err(|err| match err {
                CallError::Rpc(rpc) if rpc.code == crate::protocol::METHOD_NOT_FOUND => {
                    EngineError::Unsupported(scrub_err(&rpc.message))
                }
                other => EngineError::Transport(scrub_err(&other.to_string())),
            })?;
        let mut response: crate::protocol::client::ThreadMetadataListResponse =
            serde_json::from_value(value).map_err(|err| {
                EngineError::Transport(scrub_err(&format!(
                    "invalid thread/metadata/list response: {err}"
                )))
            })?;
        for entry in &mut response.data {
            self.output_redaction.value_in_place(&mut entry.record);
            crate::output::redact_credentials(&mut entry.record);
            self.answered_secrets.hide_in_value(&mut entry.record);
        }
        Ok(response)
    }
}

/// Continuations: Codex offers none (its goal turns continue inside the run), so
/// start_continuation and start_continuation_gated keep the trait's default and decline
/// without writing anything. Steers (turn/steer) carry no additionalContext and need no gate.
#[async_trait]
impl EngineSession for CodexSession {
    fn goal_recorded(&self, goal: Option<goat2_contracts::ProviderGoal>, recorded: bool) {
        self.goal_delivery
            .lock()
            .expect("goal delivery")
            .recorded(&goal, recorded);
    }

    async fn native_skill_snapshot(
        &self,
    ) -> Result<Option<Arc<goat2_engine_api::NativeSkillSnapshot>>, EngineError> {
        match &self.native_skills {
            Some(skills) => Ok(Some(Arc::new(skills.snapshot().await?))),
            None => Ok(None),
        }
    }

    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.send_start(inputs, settings, None).await
    }

    /// [Self::start_turn_gated] protects instructions and memory in both turn/start and adopting
    /// turn/steer.
    fn send_gate_support(&self) -> bool {
        true
    }

    /// The transport's writer takes the permit right before it writes turn/start (or the
    /// adopting turn/steer) and drops it after the flush; a refusal writes nothing and answers
    /// Declined with [SEND_REFUSED_MEMORY_WITHDRAWN], never retried here.
    async fn start_turn_gated(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
        gate: Option<Arc<dyn SendGate>>,
    ) -> TurnStartResult {
        self.send_start(inputs, settings, gate).await
    }

    async fn steer(&self, turn_id: &str, inputs: Vec<EngineInput>) -> SteerResult {
        let (reply, answer) = oneshot::channel();
        let sent = self.commands.send(Command::Steer {
            turn_id: turn_id.to_string(),
            inputs,
            reply,
        });
        if sent.is_err() {
            return SteerResult::Declined {
                reason: "the Codex process has ended".into(),
            };
        }
        self.redact_steer(answer.await.unwrap_or(SteerResult::Unknown {
            reason: "the Codex driver stopped before answering".into(),
        }))
    }

    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::Interrupt {
                turn_id: turn_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(());
        }
        answer
            .await
            .unwrap_or(Ok(()))
            .map_err(|e| redact_error(&self.redactor(), e))
    }

    async fn pause_persistence(&self, turn_id: &str) -> Result<(), EngineError> {
        let (reply, answer) = oneshot::channel();
        let closed =
            || EngineError::Transport("The session ended before confirming the pause.".into());
        // The bounded startup read completes on the actor. Do not block its
        // event loop or assume a missing answer means the goal is inactive.
        self.goal_ready
            .clone()
            .wait_for(|state| *state != GoalKnowledge::Pending)
            .await
            .map_err(|_| closed())?;
        self.commands
            .send(Command::PausePersistence {
                turn_id: turn_id.to_owned(),
                reply,
            })
            .map_err(|_| closed())?;
        answer.await.map_err(|_| closed())?
    }

    async fn stop_held_turn(
        &self,
        native_turn_id: &str,
    ) -> Result<goat2_contracts::StopHeldTurnOutcome, EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::StopHeldTurn {
                native_turn_id: native_turn_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(goat2_contracts::StopHeldTurnOutcome::None);
        }
        answer
            .await
            .unwrap_or(Ok(goat2_contracts::StopHeldTurnOutcome::None))
            .map_err(|e| redact_error(&self.redactor(), e))
    }

    async fn stop_subagent(&self, target_id: &str) -> Result<(), EngineError> {
        if self.stop_native_subagent(target_id).await {
            Ok(())
        } else {
            Err(EngineError::Unavailable(
                "the Codex subagent is not working".into(),
            ))
        }
    }

    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<goat2_engine_api::SubagentDetail>, EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::ReadSubagentDetail {
                item_id: item_id.to_string(),
                reply,
            })
            .is_err()
        {
            return Ok(None);
        }
        let detail = tokio::time::timeout(Duration::from_secs(5), answer)
            .await
            .ok()
            .and_then(|res| res.ok())
            .flatten();
        Ok(detail)
    }

    async fn goal_control(
        &self,
        action: goat2_contracts::GoalControlAction,
        run_id: Option<goat2_contracts::RunId>,
    ) -> Result<goat2_engine_api::EngineGoalControlResult, EngineError> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(Command::GoalControl {
                action,
                run_id,
                reply,
            })
            .map_err(|_| EngineError::Transport("the Codex process has ended".into()))?;
        answer
            .await
            .unwrap_or_else(|_| Err(EngineError::Transport("the Codex driver stopped".into())))
            .map(|mut result| {
                if let Some(goal) = &mut result.goal {
                    let objective = std::mem::take(&mut goal.objective);
                    goal.objective = self.answered_secrets.hide_in_text(objective);
                }
                result
            })
            .map_err(|e| redact_error(&self.redactor(), e))
    }

    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(Command::Answer {
                key: key.to_string(),
                answer,
                reply,
            })
            .map_err(|_| EngineError::Transport("the Codex process has ended".into()))?;
        result
            .await
            .unwrap_or_else(|_| Err(EngineError::Transport("the Codex driver stopped".into())))
            .map_err(|e| redact_error(&self.redactor(), e))
    }

    /// Apply settings on the next turn/start. Queue a steer whose settings differ from the active
    /// turn.
    async fn set_config(&self, settings: &TurnSettings) -> Result<(), EngineError> {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::SetConfig {
                settings: settings.clone(),
                reply,
            })
            .is_err()
        {
            return Ok(());
        }
        answer
            .await
            .unwrap_or(Ok(()))
            .map_err(|e| redact_error(&self.redactor(), e))
    }

    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        // Read one item via thread/items/read. Paginated threads deprecate thread/read with
        // includeTurns.
        let fail = |what: &str| EngineError::Transport(what.to_string());
        let result: Value = self
            .conn
            .request(
                "thread/items/read",
                &json!({
                    "threadId": self.codex_thread_id,
                    "turnId": locator.turn_id,
                    "itemIds": [locator.item_id],
                }),
            )
            .await
            .map_err(|e| EngineError::Transport(self.redactor().diagnostic(&e.to_string())))?;
        let entry = result
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| fail("thread/items/read response missing data"))?
            .iter()
            .find(|entry| {
                entry.pointer("/item/id").and_then(Value::as_str) == Some(locator.item_id.as_str())
            })
            .ok_or_else(|| EngineError::Unavailable("Codex item not found".into()))?;
        let raw = entry.get("item").expect("matched on /item/id");
        let native: crate::protocol::server::ThreadItem = serde_json::from_value(raw.clone())
            .map_err(|e| {
                fail(
                    &self
                        .redactor()
                        .diagnostic(&format!("invalid Codex item: {e}")),
                )
            })?;
        let ctx = ItemContext {
            thread_id: &self.thread_id,
            codex_thread_id: &self.codex_thread_id,
            turn_id: &locator.turn_id,
            // The host keeps the log's identity and position; only the body is taken from here.
            ordinal: 0,
            started_at_ms: entry.get("startedAtMs").and_then(Value::as_i64),
            completed_at_ms: entry
                .get("completedAtMs")
                .and_then(Value::as_i64)
                .unwrap_or_else(now_ms),
            root: Some(self.cwd.as_str()),
        };
        let mut item = items::read_item(&native, raw, &ctx, Some(self.cwd.as_str()))
            .ok_or_else(|| EngineError::Unsupported("Codex item cannot be projected".into()))?;
        let secrets = self.answered_secrets.all();
        let redaction = self
            .output_redaction
            .clone()
            .with_extra_secrets(secrets.iter().map(String::as_str));
        // The metadata as the logged item has it (pen-cc-03 round 2), scrubbed on its own first:
        // a replacement can make it longer than the contract's bound, and it is then dropped
        // instead of failing the whole read (pen-cc-02).
        let mut meta = match &mut item.body {
            goat2_contracts::TurnItemBody::DynamicTool { output_meta, .. } => output_meta.take(),
            _ => None,
        };
        crate::output::scrub_output_meta(&mut meta, &redaction);
        // The live stream's rule (crate::output) for the full record: no GOAT MCP token, no
        // private home, anywhere in the item.
        let mut json = serde_json::to_value(&item).map_err(|e| {
            EngineError::Transport(
                self.redactor()
                    .diagnostic(&format!("invalid Codex item: {e}")),
            )
        })?;
        self.output_redaction.value_in_place(&mut json);
        let mut item: TurnItem = serde_json::from_value(json).map_err(|e| {
            EngineError::Transport(
                self.redactor()
                    .diagnostic(&format!("invalid Codex item: {e}")),
            )
        })?;
        // Only expanded detail exposes arguments, so apply credential rules here too. Redact output
        // as in the live stream.
        if let goat2_contracts::TurnItemBody::DynamicTool {
            input, output_meta, ..
        } = &mut item.body
        {
            crate::output::redact_credentials(input);
            *output_meta = meta;
        } else if let goat2_contracts::TurnItemBody::FileChange {
            patch: Some(patch), ..
        } = &mut item.body
        {
            *patch =
                crate::items::scrub_unified_patch_with(patch, |s| redaction.scrub_output_text(s));
        }
        Ok(self.answered_secrets.hide_in_item(item))
    }

    /// Codex reports its turn's start (turn/start answer or turn/started) before the agent's
    /// first tool call in it: the driver sends TurnStarted then (Actor::announce).
    fn reports_turn_started(&self) -> bool {
        true
    }

    fn group_rss_bytes(&self) -> Option<u64> {
        group_rss_bytes_of(self.pgid).ok()
    }

    fn uses_os_group_rss(&self) -> bool {
        cfg!(unix)
    }

    fn process_group_id(&self) -> Option<i32> {
        if cfg!(unix) {
            i32::try_from(self.pgid).ok()
        } else {
            None
        }
    }
    /// Off Unix too: [Self::process_group_id] names no group there.
    fn root_process_id(&self) -> Option<u32> {
        Some(self.pgid).filter(|pid| *pid > 0)
    }

    fn running_program(&self) -> Option<goat2_engine_api::RunningProgram> {
        self.program.as_ref().map(SessionProgram::running)
    }

    /// Reports `Stale` once a `codex_hooks` update advances the shared config-home generation, the
    /// instance's launch settings change or its Codex program is replaced, so idle Codex sessions
    /// recycle cleanly and busy turns recycle before their next turn.
    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        if self.hooks_gen.load(std::sync::atomic::Ordering::Acquire) != self.spawn_hooks_gen {
            return goat2_engine_api::ProgramStatus::Stale;
        }
        self.program
            .as_ref()
            .map_or(goat2_engine_api::ProgramStatus::Current, |program| {
                program.status()
            })
    }

    fn is_exited(&self) -> bool {
        self.ended.load(std::sync::atomic::Ordering::Acquire) || self.commands.is_closed()
    }

    /// A later process continues via thread/resume.
    fn is_resumable(&self) -> bool {
        true
    }

    /// Host reclaim follows the same busy check as driver idle exit.
    fn has_pending_background_work(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::Acquire)
    }

    async fn shutdown(&self) {
        let (reply, done) = oneshot::channel();
        if self.commands.send(Command::Shutdown { reply }).is_ok() {
            let _ = done.await;
        }
    }

    /// The kill is done here unless the driver is already ending the process, which the reason
    /// below cuts short: a driver that is busy or stuck does not keep the process alive.
    async fn force_shutdown(&self, reason: &str) {
        self.ended.store(true, std::sync::atomic::Ordering::Release);
        self.force_stop.send_if_modified(|stop| {
            let first = stop.is_none();
            stop.get_or_insert_with(|| reason.to_owned());
            first
        });
        self.conn.close_input();
        let _ = tokio::time::timeout(FORCE_SHUTDOWN_LIMIT, async {
            {
                let mut slot = self.child.lock().await;
                if let Some(mut child) = slot.take() {
                    actor_timers::end_child_now(&mut child).await;
                }
            }
            self.commands.closed().await;
        })
        .await;
    }
}

/// The `OPENAI_BASE_URL` the session's Codex process sees: set by the launch, else inherited
/// unless the launch removes it.
pub(super) fn launch_openai_base_url(launch: &Launch) -> Option<String> {
    const NAME: &str = "OPENAI_BASE_URL";
    if let Some((_, value)) = launch.env_set.iter().rev().find(|(k, _)| k == NAME) {
        return Some(value.to_string_lossy().into_owned());
    }
    let removed = launch.env_remove.iter().any(|k| k == NAME)
        || launch
            .env_remove_prefixes
            .iter()
            .any(|p| NAME.starts_with(p.as_str()));
    if removed {
        return None;
    }
    std::env::var(NAME).ok()
}

/// Queue both usage requests before actor traffic and process [Internal::UsageRoute] and
/// [Internal::UsageRead] asynchronously. The cwd route decides whether account limits apply. The
/// read always queries ChatGPT, whereas live updates reflect the active endpoint's headers.
pub(super) async fn read_usage(
    conn: Connection,
    internal: mpsc::UnboundedSender<Internal>,
    generation: u64,
    cwd: String,
    route_env: Option<String>,
) {
    let route_conn = conn.clone();
    let route_internal = internal.clone();
    let mut route = Box::pin(async move {
        let route = route_conn
            // Without `includeLayers` (optional, false by default): the one read a recording
            // can tell from the per-start setting read (src/bin/fake_codex.rs).
            .request_value(methods::CONFIG_READ, &json!({ "cwd": cwd }))
            .await
            .ok()
            .and_then(|answer| crate::probe::session_usage_route(answer, route_env.as_deref()));
        let _ = route_internal.send(Internal::UsageRoute { route });
    });
    let mut read = Box::pin(async move {
        let read = conn
            .request::<_, goat2_usage::codex::usage::RateLimitsRead>(
                methods::ACCOUNT_RATE_LIMITS_READ,
                &Value::Null,
            )
            .await
            .ok()
            .map(Box::new);
        let _ = internal.send(Internal::UsageRead { generation, read });
    });
    // One poll runs each call up to its wait for the answer: the request is written by then.
    std::future::poll_fn(|cx| {
        let _ = route.as_mut().poll(cx);
        let _ = read.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    tokio::spawn(route);
    tokio::spawn(read);
}

/// Whether the session's limits reports are the instance's ([read_usage]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UsageRouteState {
    /// The route read has not answered: limits are kept, nothing is reported yet.
    Pending,
    /// Codex's own OpenAI service: the sign-in's limits are reported.
    Native,
    /// Another endpoint: the sign-in's limits are never reported.
    Routed,
    /// The route read failed or answered unreadably: nothing is reported (the probe's rule, v1
    /// `codexRoutesSpendNativeQuota`, records native limits only from a readable config).
    Unread,
}

/// Begin the session's optional goal reconciliation without waiting on Codex's answer.
pub(super) async fn read_goal(
    conn: Connection,
    internal: mpsc::UnboundedSender<Internal>,
    thread: String,
    revision: u64,
) {
    let mut read = Box::pin(async move {
        let result = conn
            .optional_read(
                methods::THREAD_GOAL_GET,
                &json!({"threadId":thread}),
                Duration::from_secs(10),
            )
            .await;
        let _ = internal.send(Internal::GoalRead { revision, result });
    });
    let pending =
        std::future::poll_fn(|cx| std::task::Poll::Ready(read.as_mut().poll(cx).is_pending()))
            .await;
    if pending {
        tokio::spawn(read);
    }
}

/// Per provider instance: how often its launch settings (program, arguments, environment, homes)
/// changed since this host started. One host runs per process.
static LAUNCH_GENERATIONS: LazyLock<Mutex<HashMap<String, Arc<AtomicU64>>>> =
    LazyLock::new(Default::default);

pub fn launch_generation(instance_id: &str) -> Arc<AtomicU64> {
    let mut generations = LAUNCH_GENERATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(generations.entry(instance_id.to_owned()).or_default())
}

/// The instance's launch settings changed: its sessions started before this are stale.
pub fn launch_settings_changed(instance_id: &str) {
    launch_generation(instance_id).fetch_add(1, Ordering::AcqRel);
}

/// The file a program is. An npm install starts Codex through a script, which
/// [Executable::read] does not identify, so a script counts by its own file.
#[derive(PartialEq, Eq)]
enum Identity {
    Native(Executable),
    Script {
        path: PathBuf,
        modified: SystemTime,
        size: u64,
        #[cfg(unix)]
        file: (u64, u64),
    },
}

impl Identity {
    fn read(program: &Path) -> Option<Self> {
        let path = program.canonicalize().ok()?;
        if let Some(native) = Executable::read(&path) {
            return Some(Self::Native(native));
        }
        let meta = path.metadata().ok().filter(std::fs::Metadata::is_file)?;
        Some(Self::Script {
            modified: meta.modified().ok()?,
            size: meta.len(),
            #[cfg(unix)]
            file: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
            path,
        })
    }
}

/// The program of one start attempt, read before it is spawned: a file replaced while the process
/// starts then counts as replaced.
pub(super) struct SpawnedProgram {
    path: PathBuf,
    identity: Option<Identity>,
    /// How a new start finds its program. None when this one is a later PATH candidate, taken
    /// because an earlier one is broken: a new start tries that one first again, which says
    /// nothing about this program, so only this file is watched.
    lookup: Option<Lookup>,
}

struct Lookup {
    program: PathBuf,
    path: Option<OsString>,
    cwd: Option<PathBuf>,
}

impl Lookup {
    fn resolve(&self) -> std::io::Result<PathBuf> {
        crate::process::resolve_program(&self.program, self.path.as_deref(), self.cwd.as_deref())
    }
}

impl SpawnedProgram {
    pub(super) fn read(launch: &Launch, candidate: &Launch) -> Self {
        let path = candidate
            .resolved_program()
            .unwrap_or_else(|_| candidate.program.clone());
        let lookup = Lookup {
            program: launch.program.clone(),
            path: launch.child_path(),
            cwd: launch.cwd.clone(),
        };
        let first = lookup.resolve().is_ok_and(|first| first == path);
        Self {
            identity: Identity::read(&path),
            lookup: first.then_some(lookup),
            path,
        }
    }
}

pub(super) struct SessionProgram {
    running: RunningProgram,
    spawned: SpawnedProgram,
    launch_generation: Arc<AtomicU64>,
    spawned_generation: u64,
}

impl SessionProgram {
    /// `generation`: the instance's counter and its value when the start began.
    pub(super) fn new(
        spawned: SpawnedProgram,
        version: Option<String>,
        redact: &Redactor,
        (launch_generation, spawned_generation): (Arc<AtomicU64>, u64),
    ) -> Self {
        Self {
            running: RunningProgram {
                path: redact.apply(&spawned.path.display().to_string()),
                version,
            },
            spawned,
            launch_generation,
            spawned_generation,
        }
    }

    pub(super) fn running(&self) -> RunningProgram {
        self.running.clone()
    }

    pub(super) fn status(&self) -> ProgramStatus {
        if self.launch_generation.load(Ordering::Acquire) != self.spawned_generation {
            return ProgramStatus::Stale;
        }
        let now = match &self.spawned.lookup {
            Some(lookup) => lookup.resolve().ok(),
            None => Some(self.spawned.path.clone()),
        };
        match (
            &self.spawned.identity,
            now.as_deref().and_then(Identity::read),
        ) {
            (Some(spawned), Some(now)) if *spawned == now => ProgramStatus::Current,
            (Some(_), Some(_)) => ProgramStatus::Stale,
            _ => ProgramStatus::Unknown,
        }
    }
}
