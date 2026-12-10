//! Native GitCafe backend, owned by Forge-to-Rust Track B Step 5 (Forgejo + GitCafe + Cursor Origin lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/gitcafe*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/gitcafe/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

mod activity;
mod admission;
mod diff;
mod http;
mod json;
mod mapping;
mod read;
mod viewer;

pub(crate) use http::MAX_BODY_BYTES;

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
