//! GOAT 2 host API data types, moved out of goat2-host (PART_HOT Wave 0b,
//! `docs/structure/41_host_crates.md`): the arguments, result envelope, commands and live-update
//! types that the WebSocket and MCP modules exchange with the core. goat2-host keeps `WsHost` and
//! `McpHost` in its `src/api.rs` and re-exports this crate there, so `goat2_host::api::...` and
//! `crate::api::...` keep resolving.

mod api;
pub mod app_image;
pub mod code_join_address;

pub use api::*;

// Aliases so the moved files keep their `crate::...` paths unchanged.
use goat2_host_kit::auth;
mod screen {
    pub mod app_port {
        pub use crate::app_image::AppImage;
    }
}
