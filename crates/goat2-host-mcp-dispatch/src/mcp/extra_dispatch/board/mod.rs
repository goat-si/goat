//! `board.*`: the thread board tools, reached only through the meta tools (`goat_call`, `goat_run`;
//! found with `goat_describe`).
//!
//! The board principal and its trust partition come from the host-authenticated [Caller] and the
//! calling thread's card, never from the arguments (every board input denies unknown fields, so an
//! author, member or partition field is refused before this runs). The owner thread and its direct
//! execution children (`parent`, a local launch, `launchedBy`) use the owner's tree board
//! `brd_<owner>` without joining: the first use creates it and enrols the child once. A thread placed
//! under the owner only in the sidebar (`organizedParentThreadId`) is never enrolled; it calls
//! `board.join` (which creates the board when the owner never used it) and sees only events posted
//! after that.
//!
//! A parked `board.wait` is only kept while something delivers board wakes (a wake listener on
//! `host.board().effects()`, which the actor-wake lane registers with `register_wake_listener`; a
//! WebSocket live view never counts). Without one, a wait with nothing ready is closed again and
//! refused with `board_wake_unavailable`, so no thread ends its turn on a wake that never comes; a
//! wait with events ready answers as usual.

mod access;
mod errors;
mod remote;

use goat2_contracts::{BoardId, BoardPostResult, BoardWaitResult};
use goat2_host_ports::board::{BoardError, BoardServiceError, BoardTool, dispatch_tool};
use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult, WsHost};
use crate::core::Host;

use access::{Access, MEMBERSHIP};

/// Whether `path` is a `board.*` tool.
pub(crate) fn handles(path: &str) -> bool {
    BoardTool::from_path(path).is_some()
}

/// Runs one `board.*` call for the authenticated caller.
pub(crate) async fn handle(host: &Host, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
    let Some(tool) = BoardTool::from_path(path) else {
        return errors::surface(
            BoardError::InvalidInput(format!("{path} is not a board tool")).into(),
            None,
        );
    };
    let Some(board_id) = args
        .get("boardId")
        .and_then(Value::as_str)
        .map(BoardId::new)
    else {
        return errors::surface(
            BoardError::InvalidInput("boardId is required".into()).into(),
            None,
        );
    };
    if let Some(node) = remote::owner_peer(host, caller, &board_id) {
        return remote::forward(host, caller, &node, path, args).await;
    }
    let access = match Access::resolve(host, caller, &board_id) {
        Ok(access) => access,
        Err(error) => {
            let error = errors::explain_not_found(error, &board_id, tool == BoardTool::Join);
            return errors::surface(error, None);
        }
    };
    // Admission covers lazy creation and enrolment as well as the post itself. A worker
    // posting to a bot's board needs the same guard as a remote child on that board. A join
    // writes a membership and may create the owner's board (#6220), and channel mutations write
    // metadata, so all three are admitted through the Hub write guard.
    let write = if matches!(tool, BoardTool::Post | BoardTool::Join)
        || (tool == BoardTool::Channel && args["op"] != "list")
    {
        match host.begin_board_write(&board_id).await {
            Ok(guard) => guard,
            Err(reason) => {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "board_frozen",
                    format!("This board's Hub takes no writes now ({reason}); retry"),
                    true,
                );
            }
        }
    } else {
        None
    };
    if let Some(write) = write {
        // Blocking store jobs outlive cancellation of the request. Keep the whole
        // admitted operation (including effects and post bookkeeping) alive with them.
        let (host, caller) = (host.clone(), caller.clone());
        return tokio::spawn(async move {
            let _write = write;
            finish(&host, &caller, access, tool, args).await
        })
        .await
        .unwrap_or_else(|_| {
            let (reason, message) = match tool {
                BoardTool::Join => (
                    "board_join_interrupted",
                    "The board join was interrupted. Retry: joining again returns the current membership.",
                ),
                _ => (
                    "board_post_interrupted",
                    "The board post was interrupted. Retry with the same clientRequestId.",
                ),
            };
            SurfaceResult::err(ErrorCode::Unavailable, reason, message, true)
        });
    }
    finish(host, caller, access, tool, args).await
}

async fn finish(
    host: &Host,
    caller: &Caller,
    access: Access,
    tool: BoardTool,
    args: Value,
) -> SurfaceResult {
    match run(host, caller, &access, tool, args).await {
        Ok(value) if tool == BoardTool::Wait => {
            refuse_unwakeable_park(host, caller, &access.board, value).await
        }
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => {
            let error = access.screen_error(host, tool, error).await;
            let error = errors::explain_not_found(error, &access.board, tool == BoardTool::Join);
            errors::surface(error, (tool == BoardTool::Post).then_some(&access))
        }
    }
}

/// A parked waiter nobody can wake is closed again and refused; any other wait answer passes.
async fn refuse_unwakeable_park(
    host: &Host,
    caller: &Caller,
    board: &BoardId,
    value: Value,
) -> SurfaceResult {
    let Ok(BoardWaitResult::Parked { waiter }) = serde_json::from_value(value.clone()) else {
        return SurfaceResult::ok(value);
    };
    if host.board().effects().has_wake_listener() {
        goat2_host_bot::bot::board_collab::work_started(
            host,
            &caller.thread_id,
            Some(&caller.run_id),
            waiter.waiter_id.as_str(),
        );
        return SurfaceResult::ok(value);
    }
    let (board, waiter_id) = (board.clone(), waiter.waiter_id.clone());
    let closed = host
        .board()
        .with_store(move |store| {
            goat2_host_ports::board::BoardStore::close_waiter(
                store,
                &board,
                &waiter_id,
                "no_wake_delivery",
            )
        })
        .await;
    let refusal = match closed {
        Ok(_) => SurfaceError::new(
            ErrorCode::Unavailable,
            "board_wake_unavailable",
            "Nothing matched yet, and this host cannot wake a thread on board events yet, so no waiter was parked. Continue your work and board.read again later.",
            false,
        ),
        Err(error) => {
            tracing::warn!(code = ?error.code(), "board wait refused; its waiter could not be closed");
            SurfaceError::new(
                ErrorCode::Unavailable,
                "board_wake_unavailable",
                "Nothing matched yet, and this host cannot wake a thread on board events yet. The waiter could not be closed and stays parked until it expires or board.leave; a new board.wait replaces it. Continue your work and board.read again later.",
                true,
            )
        }
    };
    refusal
        .with_details(serde_json::json!({ "waiterId": waiter.waiter_id }))
        .into()
}

async fn run(
    host: &Host,
    caller: &Caller,
    access: &Access,
    tool: BoardTool,
    args: Value,
) -> Result<Value, BoardServiceError> {
    let service = host.board().service_dyn();
    let value = match tool {
        // Membership changes from MCP run one at a time, so an enrolment check and its write never
        // interleave with another join or leave.
        BoardTool::Join => {
            let _membership = MEMBERSHIP.lock().await;
            let input = serde_json::from_value(args)
                .map_err(|e| BoardError::InvalidInput(format!("board.join: {e}")))?;
            access.prepare_join(host, caller).await?;
            let mut result = service.join(&access.principal, input).await?;
            access.decorate(host, &mut result.membership).await?;
            serde_json::to_value(result).map_err(|e| BoardError::Io(e.to_string()))?
        }
        BoardTool::Leave => {
            let _membership = MEMBERSHIP.lock().await;
            dispatch_tool(service.as_ref(), &access.principal, tool, args).await?
        }
        _ => {
            {
                let _membership = MEMBERSHIP.lock().await;
                access.ensure_tree_membership(host).await?;
            }
            if tool == BoardTool::Members {
                return goat2_host_ports::board::live_members(
                    host,
                    service.as_ref(),
                    &access.principal,
                    args,
                    access.partition == goat2_contracts::BoardTrustPartition::External,
                )
                .await;
            }
            // A bot's post is a hand-off of this run: the wakes it causes are checked against the
            // run's bot-to-bot flow, so the host records the run before the post commits, and takes
            // the record back when the post committed nothing new.
            let key = (tool == BoardTool::Post)
                .then(|| args.get("clientRequestId").and_then(Value::as_str))
                .flatten()
                .map(str::to_owned);
            let (thread, run) = (&caller.thread_id, &caller.run_id);
            let noted = key.as_deref().is_some_and(|key| {
                goat2_host_bot::bot::board_collab::note_post(host, &access.board, key, thread, run)
            });
            let done = dispatch_tool(service.as_ref(), &access.principal, tool, args).await;
            let committed = done.as_ref().is_ok_and(|v| v["replayed"] != true);
            if let (true, false, Some(key)) = (noted, committed, key.as_deref()) {
                goat2_host_bot::bot::board_collab::forget_post(
                    host,
                    &access.board,
                    key,
                    thread,
                    run,
                );
            }
            done?
        }
    };
    if tool == BoardTool::Post {
        let posted: BoardPostResult = serde_json::from_value(value.clone())
            .map_err(|error| BoardServiceError::from(BoardError::Io(error.to_string())))?;
        if posted.replayed {
            access.check_replay_visible(host, posted.event.seq).await?;
        }
    }
    Ok(value)
}
