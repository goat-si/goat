//! GOAT 2 device mesh (lane R-D, PRD part4/plan.md section 2): the host's side of Pen 2.
//!
//! The host talks to its machine's Pen 2 node (`pen/`, Go) only over the node's control socket, and
//! to other machines' hosts over Pen service streams named `goat2`. It depends only on `goat2-contracts`
//! (cards); `goat2-host` wires it.

pub mod cards;
pub mod connect;
pub mod fleet_delta;
pub mod link;
pub mod live_heads;
pub mod memory_sync;
pub mod pen;
pub mod port_scan;
pub mod relay_health;
pub mod remote;
pub mod rollups;
pub mod ssh_mux;

pub use cards::MAX_HOT_CARDS;
pub use live_heads::{
    LiveHead, LiveHeadDelta, LiveHeadDigest, LiveHeadDirectory, LiveHeadError, LiveHeadPoke,
    LiveHeadStatus, LiveHeadTracker,
};
pub use remote::MAX_FLEET_MACHINES;
