//! Authenticated UI WebSocket handler for `codex_hooks` (`list` and `update`), served outside
//! `goat2-host-core`'s command lock via [`WsHost::codex_hooks`].

use goat2_contracts::{ClientFrame, CodexHooksRequest, CommandValue, HostFrame};

use crate::api::{Reason, WsHost, command_error};

/// A `codex_hooks` frame taken apart for local serving.
pub(super) struct Taken {
    pub(super) req_id: String,
    pub(super) request: CodexHooksRequest,
}

/// Extracts a local `codex_hooks` frame, returning any other frame untouched.
#[allow(clippy::result_large_err)] // reason: returns unmatched ClientFrame untouched, matching thread_groups::take_frame
pub(super) fn take_frame(frame: ClientFrame) -> Result<Taken, ClientFrame> {
    match frame {
        ClientFrame::CodexHooks {
            req_id, request, ..
        } => Ok(Taken { req_id, request }),
        other => Err(other),
    }
}

/// Serves a local `codex_hooks` frame via [`WsHost::codex_hooks`].
pub(super) async fn serve(host: &dyn WsHost, taken: Taken) -> HostFrame {
    match host.codex_hooks(taken.request).await {
        Some(Ok(result)) => HostFrame::command_ok(
            taken.req_id,
            CommandValue {
                codex_hooks: Some(Box::new(result)),
                ..CommandValue::default()
            },
        ),
        Some(Err(err)) => HostFrame::command_err(taken.req_id, err),
        None => HostFrame::command_err(
            taken.req_id,
            command_error(
                Reason::NotAvailable,
                "Codex hooks are not available on this host.",
            ),
        ),
    }
}
