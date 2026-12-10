//! Native Cursor Origin backend, owned by Forge-to-Rust Track B Step 5 (Forgejo + GitCafe + Cursor Origin lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/cursor-origin*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/cursor-origin/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

mod activity;
mod detail;
mod diff;
mod driver;
mod model;
mod paths;
mod provider;
mod reads;
mod response;
mod transport;
mod writes;

#[allow(
    unused_imports,
    reason = "exported for the pending native bridge integration"
)]
pub(crate) use provider::CursorOriginProvider;
#[allow(
    unused_imports,
    reason = "exported for the pending native bridge integration"
)]
pub(crate) use transport::MAX_BODY_BYTES;

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
