//! The parts of goat2-host `ws/` that core and the MCP router name (PART_HOT Wave 2 W2-ports).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::Value;

pub use goat2_host_peer::overflow::OverflowTrigger;

// Path alias for the moved bodies (`crate::ws::WsHost`, as in goat2-host).
pub(crate) use crate::api::WsHost;

pub mod peer;
pub mod remote_panel;
pub mod remote_settings;

/// A frame on a connection's terminal or workspace channel, with the subscription that sent it
/// ([Sub]; None for an answer to a request): the writer skips it once that subscription ended.
pub type Tagged = (Value, Option<Arc<AtomicBool>>);
