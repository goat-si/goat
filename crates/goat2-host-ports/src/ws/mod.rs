//! The parts of goat2-host `ws/` that core and the MCP router name (PART_HOT Wave 2 W2-ports).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::Value;

pub use goat2_host_peer::overflow::OverflowTrigger;

// Path alias for the moved bodies (`crate::ws::WsHost`, as in goat2-host).
pub(crate) use crate::api::WsHost;

pub mod peer;
pub mod remote_panel;
pub use goat2_host_peer::remote_settings;

/// A frame on a connection's terminal or workspace channel, with the subscription that sent it
/// ([Sub]; None for an answer to a request): the writer skips it once that subscription ended.
pub type Tagged = (Value, Option<Arc<AtomicBool>>);

/// One outbound frame on a connection's bounded terminal output queue (`terminal_rx`).
/// `Output` keeps raw PTY bytes so negotiated `terminal_ws.binary/1` sockets stream them without
/// `String::from_utf8_lossy` or JSON escaping; legacy/peer paths materialize JSON via
/// [`Self::into_json_value`].
#[derive(Debug, Clone)]
pub enum TerminalOutFrame {
    Output {
        sub_id: String,
        terminal_id: String,
        epoch: u64,
        position: u64,
        /// The attach's newest output event when this was read.
        seq: u64,
        gap: bool,
        reset: bool,
        data: Vec<u8>,
    },
    Json(Value),
}

impl TerminalOutFrame {
    /// Materializes this frame as a JSON `HostFrame` value for non-binary or peer relay paths.
    /// Sequence numbers only for a reader that asked for them ([goat2_contracts::TERMINAL_SEQ_CAP]).
    pub fn into_json_value(self, with_seq: bool) -> Value {
        match self {
            Self::Json(mut value) => {
                if !with_seq && let Some(frame) = value.as_object_mut() {
                    frame.remove("finalSeq");
                }
                value
            }
            Self::Output {
                sub_id,
                terminal_id,
                epoch,
                position,
                seq,
                gap,
                reset,
                data,
            } => {
                // Fast zero-copy path for valid UTF-8 (BoundedHistory::read preserves code-point
                // boundaries); falls back to lossy replacement only for invalid raw bytes.
                let text = String::from_utf8(data)
                    .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned());
                serde_json::to_value(goat2_contracts::HostFrame::TerminalOutput {
                    sub_id,
                    terminal_id,
                    cursor: goat2_contracts::TerminalCursor { epoch, position },
                    data: text,
                    gap: gap.then_some(true),
                    reset: reset.then_some(true),
                    seq: with_seq.then_some(seq),
                })
                .unwrap_or(Value::Null)
            }
        }
    }
}

/// One tagged terminal output frame paired with its subscription liveness flag.
pub type TaggedTerminal = (TerminalOutFrame, Option<Arc<AtomicBool>>);
