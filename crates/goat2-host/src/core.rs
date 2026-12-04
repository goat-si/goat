//! Moved to goat2-host-core (PART_HOT Wave 2 W2-core); `crate::core::...` and `goat2_host::core::...` keep
//! resolving. The card order tests start a whole server (`server::start_with_engine`) and the WebSocket
//! router, so they stay here, declared as `core::card_order_tests` so they keep their names.

pub use goat2_host_core::core::*;

#[cfg(test)]
mod card_order_tests;
