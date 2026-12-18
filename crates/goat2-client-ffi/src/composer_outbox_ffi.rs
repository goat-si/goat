//! UniFFI megazord seam for `M1-E` (`ComposerOutboxHandle`, drafts & offline approval sync).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-ffi/src/composer_outbox_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::composer::ComposerError;
pub use goat2_client_core::outbox_delivery::OutboxDeliveryError;
