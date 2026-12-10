//! Native Cursor Origin backend, owned by Forge-to-Rust Track B Step 5 (Forgejo + GitCafe + Cursor Origin lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/cursor-origin*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/cursor-origin/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

mod driver;
mod diff;
mod model;
mod paths;
mod reads;
mod response;
mod transport;
mod writes;

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
