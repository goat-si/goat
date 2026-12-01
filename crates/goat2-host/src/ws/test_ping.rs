//! WebSocket test clients answer the host's heartbeat as the app does
//! (`apps/web/src/host/store.ts`): a `ping` text frame gets `{"type":"pong","at":<its at>}` back
//! and is never handed to the test. A test that runs past the ping interval (30 s, which a loaded
//! machine reaches) would otherwise read a ping where it asserts a card, and a client silent for
//! three intervals has its connection dropped by the host.

use futures_util::{Sink, SinkExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// True when `frame` is the host's ping, after answering it with the client's pong on `ws`. A
/// failed send means the socket closed, which the caller's next read reports.
pub(crate) async fn answered_ping<S>(ws: &mut S, frame: &Value) -> bool
where
    S: Sink<Message> + Unpin,
{
    if frame["type"] != "ping" {
        return false;
    }
    let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
    let _ = ws.send(Message::text(pong)).await;
    true
}
