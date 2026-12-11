//! Native fork ([EngineFactory::fork]) for ACP agents that advertise a session fork.
//!
//! The fork runs the agent the way a session start does (launch, initialize, sign-in), then sends
//! one session/fork for the source session instead of opening a session, and ends the process.
//! The agent keeps the new session with the source's history, so the forked thread resumes with
//! the same prompt prefix through session/load or session/resume like any other.
//!
//! Errors keep the [EngineFactory::fork] contract: everything before session/fork is written
//! (a source of another agent, a turn-level fork ACP does not have, an agent that does not
//! advertise a fork it can reopen, a launch or sign-in failure) is Unsupported, and so is an agent
//! answering that it has no session/fork; once the request is out, an error answer or a lost
//! connection leaves the outcome open and is never Unsupported.

use super::*;
use goat2_engine_api::{McpEndpoint, NativeForkSpec};

/// One fork run on a factory clone ([AcpEngineFactory::fork_native]).
pub(crate) struct ForkRun {
    /// The source session id.
    pub(super) source: String,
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
        if spec.source_turn.is_some() {
            return Err(EngineError::Unsupported(
                "fork: ACP agents fork whole sessions only".into(),
            ));
        }
        let run = Arc::new(ForkRun {
            source: spec.source.id.clone(),
            written: AtomicBool::new(false),
        });
        let mut factory = self
            .for_target(Some(&spec.target_instance))
            .map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?
            .into_owned();
        factory.fork = Some(Arc::clone(&run));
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
        run.written.store(true, Ordering::SeqCst);
        let params = json!({
            "sessionId": run.source,
            "cwd": spec.engine.cwd,
            "mcpServers": json_or_null(&mcp_servers),
        });
        let value = shared
            .request("session/fork", params, self.timeouts.request)
            .await
            .map_err(|error| {
                HandshakeFailure::permanent(
                    if error.code == agent_client_protocol::ErrorCode::METHOD_NOT_FOUND {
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
}
