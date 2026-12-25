//! The lines of the computer use activity stream (moved from goat2-host-core lifecycle.rs).

use super::app_port::CuaActivityState;

/// An idle `/lifecycle/cua/events` stream writes an empty line this often. Node's fetch (undici)
/// drops a response body that sends nothing for 300 s (`bodyTimeout`), which the desktop's safety
/// bridge logged as "cua-safety: events stream dropped: TypeError: terminated" every 5 minutes,
/// clearing its Esc stop and power hold until it reconnected. Readers skip empty lines.
pub const CUA_EVENTS_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(30);

/// The NDJSON lines of the CUA activity stream: the current state, each change, and an empty
/// heartbeat line after `heartbeat` without a change. Ends when the watch closes.
pub fn cua_event_lines(
    initial: CuaActivityState,
    rx: Option<tokio::sync::watch::Receiver<CuaActivityState>>,
    heartbeat: std::time::Duration,
) -> impl futures_util::Stream<Item = String> {
    let line = |state: &CuaActivityState| {
        format!(
            "{}\n",
            serde_json::to_string(state).unwrap_or_else(|_| "{}".to_owned())
        )
    };
    futures_util::stream::unfold((Some(initial), rx), move |(pending, rx)| async move {
        if let Some(state) = pending {
            return Some((line(&state), (None, rx)));
        }
        let mut rx = rx?;
        match tokio::time::timeout(heartbeat, rx.changed()).await {
            Err(_) => Some(("\n".to_owned(), (None, Some(rx)))),
            Ok(Err(_)) => None,
            Ok(Ok(())) => {
                let state = *rx.borrow_and_update();
                Some((line(&state), (None, Some(rx))))
            }
        }
    })
}
