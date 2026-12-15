//! Serving a `board_call` from another machine (Board W2 C05, `board/1`): the checks of
//! [goat2_host_peer::rpc::admit_board_call], then the call on this host's board service as the
//! calling thread. The host passes what it knows of the Pen-proved asker; nothing in the frame is
//! trusted for identity.

use goat2_contracts::ThreadId;
use goat2_host_api::{ErrorCode, SurfaceResult};
use goat2_host_peer::rpc::{BoardPeerCall, admit_board_call, board_call_answer};

use crate::board::{BoardCaller, BoardService, BoardTool, dispatch_tool};

/// Runs `call` for `caller` when the asker may dispatch here and this host launched `caller` on it;
/// writes wait while `frozen` ([admit_board_call]).
pub async fn serve_board_call(
    service: &dyn BoardService,
    caller: ThreadId,
    call: BoardPeerCall,
    may_dispatch: bool,
    launched: bool,
    full_peer: bool,
    frozen: bool,
) -> SurfaceResult {
    let (caller, partition, path, args) =
        match admit_board_call(caller, call, may_dispatch, launched, full_peer, frozen) {
            Ok(admitted) => admitted,
            Err(refusal) => return refusal,
        };
    let Some(tool) = BoardTool::from_path(path) else {
        return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", path, false);
    };
    let caller = BoardCaller::thread(caller, partition);
    board_call_answer(
        dispatch_tool(service, &caller, tool, args)
            .await
            .map_err(|error| *error.body),
    )
}
