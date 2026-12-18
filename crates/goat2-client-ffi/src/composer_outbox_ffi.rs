//! UniFFI megazord seam for `M1-E` (`ComposerOutboxHandle`, drafts & offline approval sync).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-ffi/src/composer_outbox_ffi.rs`.
//! Re-exported at the crate root via `pub use composer_outbox_ffi::*;` in `lib.rs`.

pub use goat2_client_core::composer::ComposerError;
pub use goat2_client_core::outbox_delivery::OutboxDeliveryError;
