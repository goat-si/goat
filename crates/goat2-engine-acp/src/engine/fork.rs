//! Native fork ([EngineFactory::fork]) for ACP agents that advertise a session fork.
//!
//! The fork runs the agent the way a session start does (launch, initialize, sign-in), then sends
//! one session/fork for the source session instead of opening a session, and ends the process.
//! The agent keeps the new session with the source's history, so the forked thread resumes with
//! the same prompt prefix through session/load or session/resume like any other.
//!
//! A fork from a turn needs an agent that forks at one of its step messages
//! ([AcpFlavor::forks_at_message]): such an agent tags its message and thought chunks with a
//! step `messageId`, and the fork names the last one of the source turn in the request's `_meta`
//! ([AcpFlavor::fork_at_message_meta]), so the new session holds the history up to the end of that
//! turn. Which message ended which turn is known only to the host process that ran the turn
//! ([ForkPoints]); a turn it does not know forks as Unsupported, before anything is written.
//!
//! Errors keep the [EngineFactory::fork] contract: everything before session/fork is written
//! (a source of another agent, a turn fork the agent cannot do or a turn this process does not
//! know, an agent that does not advertise a fork it can reopen, a launch or sign-in failure) is
//! Unsupported, and so is an agent answering that it has no session/fork, or answering a fork
//! from a turn with invalid params (JSON-RPC -32602: it did not take the message, so it did not
//! act); once the request is out, any other error answer or a lost connection leaves the outcome
//! open and is never Unsupported.

use std::collections::{HashMap, VecDeque};

use super::*;
use goat2_engine_api::{McpEndpoint, NativeForkSpec};

/// The most turns whose last step message a factory keeps (the oldest is forgotten first).
const MAX_FORK_POINTS: usize = 4096;

/// The agent's last step `messageId` of each turn its sessions ran in this host process, by
/// (session id, turn id). Shared by a factory's clones and its sessions.
#[derive(Default)]
pub(crate) struct ForkPoints {
    inner: Mutex<ForkPointsInner>,
}

#[derive(Default)]
struct ForkPointsInner {
    by_turn: HashMap<(String, String), String>,
    order: VecDeque<(String, String)>,
}

impl ForkPoints {
    /// `turn_id` of `session_id` reached the agent's step `message_id`.
    pub(crate) fn record(&self, session_id: &str, turn_id: &str, message_id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let key = (session_id.to_owned(), turn_id.to_owned());
        if let Some(known) = inner.by_turn.get_mut(&key) {
            message_id.clone_into(known);
            return;
        }
        if inner.order.len() >= MAX_FORK_POINTS
            && let Some(oldest) = inner.order.pop_front()
        {
            inner.by_turn.remove(&oldest);
        }
        inner.order.push_back(key.clone());
        inner.by_turn.insert(key, message_id.to_owned());
    }

    /// The last step message `turn_id` of `session_id` reached, when this process saw it.
    pub(crate) fn message_of(&self, session_id: &str, turn_id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .by_turn
            .get(&(session_id.to_owned(), turn_id.to_owned()))
            .cloned()
    }
}

/// One fork run on a factory clone ([AcpEngineFactory::fork_native]).
pub(crate) struct ForkRun {
    /// The source session id.
    pub(super) source: String,
    /// The step message to fork at (a fork from a turn); None forks the whole session.
    pub(super) message_id: Option<String>,
    /// Set right before session/fork is written.
    pub(super) written: AtomicBool,
}

impl AcpEngineFactory {
    pub(super) async fn fork_native(&self, spec: NativeForkSpec) -> Result<EngineRef, EngineError> {
        let driver = self.flavor.engine_driver();
        if spec.source.driver != driver || spec.source.id.trim().is_empty() {
            return Err(EngineError::Unsupported(
                "fork: the source is not a session of this agent".into(),
            ));
        }
        let message_id = match &spec.source_turn {
            None => None,
            Some(turn) if turn.driver != driver || turn.id.trim().is_empty() => {
                return Err(EngineError::Unsupported(
                    "fork: the source turn is not a turn of this agent".into(),
                ));
            }
            Some(_) if !self.turn_fork_advertised.load(Ordering::SeqCst) => {
                return Err(EngineError::Unsupported(
                    "fork: this agent forks whole sessions only".into(),
                ));
            }
            Some(turn) => Some(
                self.fork_points
                    .message_of(&spec.source.id, &turn.id)
                    .ok_or_else(|| {
                        EngineError::Unsupported(
                            "fork: the agent message that ended this turn is not known here".into(),
                        )
                    })?,
            ),
        };
        let run = Arc::new(ForkRun {
            source: spec.source.id.clone(),
            message_id,
            written: AtomicBool::new(false),
        });
        let mut factory = self
            .for_target(Some(&spec.target_instance))
            .map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?
            .into_owned();
        factory.fork = Some(Arc::clone(&run));
        // Held until the agent has ended.
        let (flavor, source) = (Arc::clone(&factory.flavor), run.source.clone());
        let _source = tokio::task::spawn_blocking(move || flavor.import_fork_source(&source))
            .await
            .map_err(|_| EngineError::Unsupported("fork: the source could not be read".into()))?
            .map_err(|why| EngineError::Unsupported(format!("fork: {why}")))?;
        // A fork needs no GOAT MCP endpoint: the resumed session sends its own servers.
        let session = SessionSpec::new(
            spec.target_thread_id,
            spec.target_engine,
            McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
        .with_instance(Some(spec.target_instance));
        match factory.start_inner(session).await {
            Ok(started) => {
                started.session.shutdown().await;
                Ok(started.engine_ref)
            }
            Err(failure) if !run.written.load(Ordering::SeqCst) => Err(match failure.error {
                EngineError::Unsupported(message) => EngineError::Unsupported(message),
                other => EngineError::Unsupported(format!(
                    "fork: the agent was not asked to fork: {other}"
                )),
            }),
            Err(failure) => Err(failure.error),
        }
    }

    /// The fork step of [Self::handshake] for a fork run: one session/fork, nothing else.
    pub(super) async fn fork_session(
        &self,
        run: &ForkRun,
        shared: &Arc<Shared>,
        spec: &SessionSpec,
        mcp_servers: &[agent_client_protocol::v1::schema::McpServer],
    ) -> Result<EngineRef, HandshakeFailure> {
        let mut params = json!({
            "sessionId": run.source,
            "cwd": spec.engine.cwd,
            "mcpServers": json_or_null(&mcp_servers),
        });
        if let Some(message_id) = &run.message_id {
            let meta = self
                .shared_init_forks_at_message(shared)
                .then(|| self.flavor.fork_at_message_meta(message_id))
                .flatten()
                .ok_or_else(|| {
                    HandshakeFailure::permanent(EngineError::Unsupported(
                        "fork: this agent does not fork at a turn's message".into(),
                    ))
                })?;
            params["_meta"] = meta;
        }
        run.written.store(true, Ordering::SeqCst);
        let value = shared
            .request("session/fork", params, self.timeouts.request)
            .await
            .map_err(|error| {
                HandshakeFailure::permanent(
                    if error.code == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND
                        || (run.message_id.is_some()
                            && error.code == agent_client_protocol::ErrorCode::INVALID_PARAMS)
                    {
                        EngineError::Unsupported(format!("fork: {error}"))
                    } else {
                        EngineError::Transport(crate::stderr::redact_extra_secrets(
                            &format!("session/fork: {error}"),
                            &shared.extra_secrets,
                        ))
                    },
                )
            })?;
        let id = value
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| {
                HandshakeFailure::permanent(EngineError::Transport(
                    "session/fork returned no sessionId".into(),
                ))
            })?;
        Ok(EngineRef {
            driver: self.flavor.engine_driver(),
            id: id.to_owned(),
        })
    }

    /// The agent this fork run started forks at its step messages.
    fn shared_init_forks_at_message(&self, shared: &Shared) -> bool {
        shared
            .init
            .get()
            .is_some_and(|init| self.flavor.forks_at_message(init))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fork_points_keep_each_turns_latest_message_and_forget_the_oldest_turn() {
        let points = ForkPoints::default();
        points.record("s", "turn-1", "step-1");
        points.record("s", "turn-1", "step-2");
        points.record("other", "turn-1", "step-9");
        assert_eq!(points.message_of("s", "turn-1").as_deref(), Some("step-2"));
        assert_eq!(
            points.message_of("other", "turn-1").as_deref(),
            Some("step-9")
        );
        assert_eq!(points.message_of("s", "turn-2"), None);
        for n in 0..MAX_FORK_POINTS {
            points.record("s", &format!("filler-{n}"), "step");
        }
        assert_eq!(
            points.message_of("s", "turn-1"),
            None,
            "the oldest turn went first"
        );
        assert_eq!(
            points
                .message_of("s", &format!("filler-{}", MAX_FORK_POINTS - 1))
                .as_deref(),
            Some("step")
        );
    }
}
