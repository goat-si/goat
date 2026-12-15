//! Serving a `board_call` from another machine (Board W2 C05, `board/1`): the checks of
//! [goat2_host_peer::rpc::admit_board_call], then the call on this host's board service as the
//! calling thread. The host passes what it knows of the Pen-proved asker; nothing in the frame is
//! trusted for identity.

use std::future::Future;

use goat2_contracts::ThreadId;
use goat2_host_api::{ErrorCode, SurfaceResult};
use goat2_host_peer::rpc::{BoardPeerCall, admit_board_call, board_call_answer};

use crate::board::{BoardCaller, BoardService, BoardTool, dispatch_tool};

/// Runs `call` for `caller` when the asker may dispatch here and this host launched `caller` on it.
/// `enrol` (the caller's first use of the board of the thread that launched it) runs first, once
/// the call is admitted; on a Hub bot's board only under the Hub's write admission.
///
/// `hub_write` is the Hub's write admission when the board belongs to a Hub bot: a write on such a
/// board is a Hub write, so it runs under that admission (which marks the Hub's copy to replicate),
/// and is refused, retryable, while the admission is closed (a Hub move's cutover, or a machine that
/// handed its bots on). Reads never wait for it.
pub async fn serve_board_call<G>(
    service: &dyn BoardService,
    caller: ThreadId,
    call: BoardPeerCall,
    (may_dispatch, launched, full_peer): (bool, bool, bool),
    hub_write: Option<impl Future<Output = Result<G, String>>>,
    enrol: Option<impl Future<Output = ()>>,
) -> SurfaceResult {
    let writes = call.writes();
    let hub_board = hub_write.is_some();
    let (caller, partition, path, args) =
        match admit_board_call(caller, call, may_dispatch, launched, full_peer) {
            Ok(admitted) => admitted,
            Err(refusal) => return *refusal,
        };
    let Some(tool) = BoardTool::from_path(path) else {
        return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", path, false);
    };
    let _write = match hub_write {
        Some(admit) if writes => match admit.await {
            Ok(guard) => Some(guard),
            Err(reason) => {
                let message = format!("This board's Hub takes no writes now ({reason}); retry");
                return SurfaceResult::err(ErrorCode::Unavailable, "board_frozen", message, true);
            }
        },
        _ => None,
    };
    if let Some(enrol) = enrol
        && (!hub_board || _write.is_some())
    {
        enrol.await;
    }
    let caller = BoardCaller::thread(caller, partition);
    board_call_answer(
        dispatch_tool(service, &caller, tool, args)
            .await
            .map_err(|error| *error.body),
    )
}
