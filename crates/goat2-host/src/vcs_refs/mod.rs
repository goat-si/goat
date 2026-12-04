//! `vcs_refs`: the `list_refs` reader lives in goat2-host-mesh (W2-mesh) and `reply_for_host` in
//! goat2-host-ports (W2-ports; it takes a `WsHost`). Both are re-exported here, so `crate::vcs_refs::...`
//! keeps resolving.

pub use goat2_host_ports::vcs_refs::*;
