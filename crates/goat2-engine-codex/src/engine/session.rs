//! The session handle the host drives, and its usage and goal reads.

use super::*;

pub(super) enum Command {
    StartTurn {
        inputs: Vec<EngineInput>,
        settings: TurnSettings,
        /// P0-01.8: the turn/start (or adopting turn/steer) is written only under its permit.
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
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

/// The handle the host holds.
pub struct CodexSession {
    pub(super) commands: mpsc::UnboundedSender<Command>,
    /// Part 4 P4-D: set by the driver while it is not quiet ([Actor::is_quiet]): a native turn GOAT
    /// does not own, a native subagent still working, pending work, steers or dispatch.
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
}

impl CodexSession {
    fn redact_start(&self, result: TurnStartResult) -> TurnStartResult {
        let r = |reason: String| self.redact.diagnostic(&reason);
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
        let r = |reason: String| self.redact.diagnostic(&reason);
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

    /// List paginated turn metadata records for this thread (or one turn) via Codex `0.177.4`'s
    /// `thread/metadata/list` RPC. Uses a bounded 30s optional read so an older or silent server
    /// never hangs or retires the session, maps `-32601` to [`EngineError::Unsupported`], and
    /// scrubs both session-scoped secrets and shared credentials from every returned record.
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
                .scrub_output_text(&self.redact.diagnostic(msg))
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
    async fn start_turn(
        &self,
        inputs: Vec<EngineInput>,
        settings: &TurnSettings,
    ) -> TurnStartResult {
        self.send_start(inputs, settings, None).await
    }

    /// P0-01.8: [Self::start_turn_gated] gates every write that carries GOAT's instructions or
    /// the turn's memory: turn/start (with additionalContext) and the adopting turn/steer.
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
            .map_err(|e| redact_error(&self.redact, e))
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
            .map_err(|e| redact_error(&self.redact, e))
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
            .map_err(|e| redact_error(&self.redact, e))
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
            .map_err(|e| redact_error(&self.redact, e))
    }

    /// Codex takes the model and runtime mode with every turn/start (v1 CodexTurnStartParams), so
    /// an in-session switch records the requested settings on the actor immediately: the next
    /// `start_turn` sends them on `turn/start`, and any mid-turn `steer` whose settings differ
    /// from the active turn declines cleanly to queue instead of silently dropping them.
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
            .map_err(|e| redact_error(&self.redact, e))
    }

    async fn read_item(&self, locator: &EngineItemLocator) -> Result<TurnItem, EngineError> {
        // One item of one turn (app-server thread/items/read, schema codex-0.179.0
        // v2/ThreadItemsReadParams.json), not the whole history (thread/read includeTurns,
        // deprecated for paginated threads; lane B review). Deadline: transport::deadline_for.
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
            .map_err(|e| EngineError::Transport(self.redact.diagnostic(&e.to_string())))?;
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
            .map_err(|e| fail(&self.redact.diagnostic(&format!("invalid Codex item: {e}"))))?;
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
        // The metadata as the logged item has it (pen-cc-03 round 2), scrubbed on its own first:
        // a replacement can make it longer than the contract's bound, and it is then dropped
        // instead of failing the whole read (pen-cc-02).
        let mut meta = match &mut item.body {
            goat2_contracts::TurnItemBody::DynamicTool { output_meta, .. } => output_meta.take(),
            _ => None,
        };
        crate::output::scrub_output_meta(&mut meta, &self.output_redaction);
        // The live stream's rule (crate::output) for the full record: no GOAT MCP token, no
        // private home, anywhere in the item.
        let mut json = serde_json::to_value(&item).map_err(|e| {
            EngineError::Transport(self.redact.diagnostic(&format!("invalid Codex item: {e}")))
        })?;
        self.output_redaction.value_in_place(&mut json);
        let mut item: TurnItem = serde_json::from_value(json).map_err(|e| {
            EngineError::Transport(self.redact.diagnostic(&format!("invalid Codex item: {e}")))
        })?;
        // A tool call's arguments also pass the credential ruleset (lane E): the log keeps only a
        // goat_call's target, so this expanded view is the one place they show. The output keeps
        // the live stream's rule, so an expanded output reads as it did live.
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
            *patch = crate::items::scrub_unified_patch_with(patch, |s| {
                self.output_redaction.scrub_output_text(s)
            });
        }
        Ok(item)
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

    /// Reports `Stale` once a `codex_hooks` update advances the shared config-home generation so
    /// idle Codex sessions recycle cleanly and busy turns recycle before their next turn.
    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        if self.hooks_gen.load(std::sync::atomic::Ordering::Acquire) != self.spawn_hooks_gen {
            goat2_engine_api::ProgramStatus::Stale
        } else {
            goat2_engine_api::ProgramStatus::Current
        }
    }

    /// Part 4 P4-D: a later process continues the thread with thread/resume.
    fn is_resumable(&self) -> bool {
        true
    }

    /// Part 4 P4-D: what keeps the driver's own idle exit away keeps the host's idle reclaim away
    /// too (v1 CodexTurnStartGuard.ts:78-105: a working thread is busy).
    fn has_pending_background_work(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::Acquire)
    }

    async fn shutdown(&self) {
        let (reply, done) = oneshot::channel();
        if self.commands.send(Command::Shutdown { reply }).is_ok() {
            let _ = done.await;
        }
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

/// The session's route and the account's limits once, as the session opens (src/usage.rs), so
/// the composer ring has a value before the first turn. The route read (`config/read` for the
/// session's cwd) decides whether those limits are the instance's at all: a session Codex sends
/// to another endpoint (OpenCodex, a gateway) is not gated by the sign-in's limits, whatever
/// Codex reports for it (`account/rateLimits/read` always reads the ChatGPT backend, and
/// `account/rateLimits/updated` carries whatever limits the endpoint's response headers name).
/// Both requests are written before this returns, so they come before anything the actor sends
/// (a fixed place in the session's frames); their answers arrive as [Internal::UsageRoute] and
/// [Internal::UsageRead], off the start path.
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
            .request::<_, crate::usage::RateLimitsRead>(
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
