//! Native fork ([EngineFactory::fork]): one short-lived `codex app-server` answers
//! `thread/fork` (pinned codex 0.167.0 `ThreadForkParams`). Codex copies the source thread's
//! persisted history (through `lastTurnId` when the fork starts from an earlier turn) into a new
//! thread, so the fork resumes with the same prompt prefix. No turn and no input is sent; the host
//! resumes the new thread later like any other.
//!
//! Errors keep the [EngineFactory::fork] contract: `Unsupported` only while no `thread/fork` has
//! been written (or Codex answered that it has no such method), so the host's portable fork is a
//! safe fallback; once the request is out, an error answer, a lost connection or a missed deadline
//! leaves the outcome open (a native thread may exist), so they are never `Unsupported`.

use super::fence::Purpose;
use super::*;
use crate::protocol::METHOD_NOT_FOUND;
use crate::protocol::client::ThreadForkParams;
use goat2_engine_api::{McpEndpoint, NativeForkSpec};

pub(super) async fn fork_thread(
    options: CodexEngineOptions,
    spec: NativeForkSpec,
) -> Result<EngineRef, EngineError> {
    let foreign =
        |driver: &EngineDriver, id: &str| *driver != EngineDriver::Codex || id.trim().is_empty();
    if foreign(&spec.source.driver, &spec.source.id) {
        return Err(EngineError::Unsupported(
            "fork: the source is not a Codex thread".into(),
        ));
    }
    if let Some(turn) = &spec.source_turn
        && foreign(&turn.driver, &turn.id)
    {
        return Err(EngineError::Unsupported(
            "fork: the source turn is not a Codex turn".into(),
        ));
    }
    // The launch a session of the target instance gets (its home, launch settings and scrubbed
    // environment); a fork needs no GOAT MCP endpoint, the resumed session sends its own.
    let session = SessionSpec::new(
        spec.target_thread_id.clone(),
        spec.target_engine.clone(),
        McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    )
    .with_instance(Some(spec.target_instance.clone()));
    let (launch, redact) = launch_for(&options, &session, Purpose::Helper)
        .map_err(|e| EngineError::Unsupported(format!("fork: {e}")))?;
    let mut attempts = crate::program_fallback::ProgramAttempts::new(&launch);
    loop {
        let Some(candidate) = attempts.next() else {
            unreachable!("first attempt always exists")
        };
        let mut child = match ChildProcess::start(&candidate).await {
            Ok(child) => child,
            Err(error) => {
                attempts.failed("could not start");
                if attempts.has_more() {
                    continue;
                }
                return Err(EngineError::Unsupported(redact.diagnostic(&format!(
                    "fork: spawn {}: {}{}",
                    launch.program.display(),
                    candidate.spawn_error_detail(&error),
                    attempts.tried_suffix(),
                ))));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
            child.kill_group();
            return Err(EngineError::Unsupported(
                "fork: codex stdio unavailable".into(),
            ));
        };
        let (conn, inbound) = Connection::start_with(
            stdin,
            stdout,
            options.tap.clone(),
            options.transport.clone(),
        );
        // Only the read-only handshake may be repeated. Once initialized,
        // a lost reply can mean the new thread already exists.
        let init = conn
            .request_value(
                methods::INITIALIZE,
                &InitializeParams::goat(&options.client_version),
            )
            .await;
        let outcome = match &init {
            Ok(_) => {
                attempts.started();
                request_fork(&conn, &spec).await
            }
            Err(error) => Err(EngineError::Unsupported(format!(
                "fork: initialize: {error}"
            ))),
        };
        // Closing stdin lets app-server finish writing the new thread before it exits.
        conn.close_input();
        let _ = child.terminate_group().await;
        drop(inbound);
        if matches!(init, Err(CallError::Closed)) {
            let brief = crate::state_volume::brief_stderr_cause(&redact, &child.stderr_tail());
            attempts.closed(brief.as_ref().map(|(cause, _)| cause.as_str()));
            if !matches!(brief, Some((_, Some(_)))) && attempts.has_more() {
                continue;
            }
        }
        return outcome.map_err(|e| redact_error(&redact, e));
    }
}

async fn request_fork(conn: &Connection, spec: &NativeForkSpec) -> Result<EngineRef, EngineError> {
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|e| EngineError::Unsupported(format!("fork: initialized: {e}")))?;
    let model = &spec.target_engine.model_selection.model;
    let params = ThreadForkParams {
        thread_id: spec.source.id.clone(),
        last_turn_id: spec.source_turn.as_ref().map(|turn| turn.id.clone()),
        cwd: Some(spec.target_engine.cwd.clone()),
        model: (!model.trim().is_empty()).then(|| model.clone()),
        exclude_turns: true,
        ..Default::default()
    };
    match conn
        .request::<_, ThreadOpenResponse>(methods::THREAD_FORK, &params)
        .await
    {
        Ok(opened) if !opened.thread.id.trim().is_empty() => Ok(EngineRef {
            driver: EngineDriver::Codex,
            id: opened.thread.id,
        }),
        Ok(_) => Err(EngineError::Transport(
            "fork: Codex answered thread/fork without a thread id".into(),
        )),
        Err(CallError::Rpc(error)) if error.code == METHOD_NOT_FOUND => Err(
            EngineError::Unsupported("fork: this Codex has no thread/fork".into()),
        ),
        Err(error) => Err(EngineError::Transport(format!(
            "fork: thread/fork: {error}"
        ))),
    }
}
