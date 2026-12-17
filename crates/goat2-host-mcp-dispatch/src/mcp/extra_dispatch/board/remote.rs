//! `board.*` on a board another machine owns (Board W2 C05, `board/1`): a thread a Pen 2 peer
//! launched here that calls the board of the thread that launched it is forwarded to that peer as a
//! typed `board_call`. The peer resolves the caller from its own dispatch ledger, enrols it on first
//! use, and runs the call; nothing here is trusted for identity beyond the authenticated [Caller].
//!
//! A peer that does not serve `board/1` is sent nothing (`unsupported_peer`); a synchronous wait
//! is refused before anything is sent; a parked wait is woken later by the owner's push wake, so the
//! local park gate never runs for a forwarded call.

use std::time::Duration;

use goat2_contracts::BoardId;
use goat2_host_bot::bot::board_peer_rpc;
use goat2_host_ports::board::{BoardError, BoardServiceError};
use goat2_host_ports::mcp::remote_dispatch::{BoardPeerAnswer, BoardPeerCall, PeerRpcBody};
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

use super::errors;

/// One forwarded call, from dial to answer.
const FORWARD_WAIT: Duration = Duration::from_secs(30);

/// The Pen 2 peer that owns `board` for `caller`: the board's owner has no card here and the
/// caller is a thread that peer launched here from that owner (its origin binding). None: the board
/// is this host's (or nobody's), and the call runs locally.
pub(super) fn owner_peer(host: &Host, caller: &Caller, board: &BoardId) -> Option<String> {
    let owner = board.owner_thread_id()?;
    if host.store().card(&owner).is_some() {
        return None;
    }
    let service = host.remote_dispatch();
    let state = service.state.lock().unwrap_or_else(|p| p.into_inner());
    state
        .persisted
        .origin_bindings
        .values()
        .find(|b| b.thread_id == caller.thread_id && b.origin_thread_id == owner)
        .map(|b| b.origin_peer_node_id.clone())
}

/// Sends `path` with `args` to `node` as the caller's `board_call` and answers with its result.
pub(super) async fn forward(
    host: &Host,
    caller: &Caller,
    node: &str,
    path: &str,
    args: Value,
) -> SurfaceResult {
    let tool = path.trim_start_matches("board.").replace('.', "_");
    let call: BoardPeerCall = match serde_json::from_value(json!({"tool": tool, "input": args})) {
        Ok(call) => call,
        Err(error) => {
            let error = BoardError::InvalidInput(format!("{path}: {error}"));
            return errors::surface(error.into(), None);
        }
    };
    if let Err(message) = call.check() {
        return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false);
    }
    // board_peer_rpc gates the typed call on the negotiated capabilities before sending.
    let body = PeerRpcBody::BoardCall {
        caller_thread_id: caller.thread_id.clone(),
        call,
    };
    let answer = match board_peer_rpc(host, node, body, FORWARD_WAIT).await {
        Ok(value) => serde_json::from_value::<BoardPeerAnswer>(value),
        Err(error) => {
            let (reason, retryable) = (error.reason().to_owned(), error.retryable());
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                &reason,
                error.to_string(),
                retryable,
            );
        }
    };
    match answer {
        Ok(BoardPeerAnswer::Done { value }) => SurfaceResult::ok(value),
        Ok(BoardPeerAnswer::Refused { error }) => errors::surface(
            BoardServiceError {
                body: Box::new(error),
            },
            None,
        ),
        Err(_) => SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unreachable",
            "The machine answered with an unreadable board response",
            true,
        ),
    }
}
