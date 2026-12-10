//! Native Cursor Origin backend, owned by Forge-to-Rust Track B Step 5 (Forgejo + GitCafe + Cursor Origin lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/cursor-origin*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/cursor-origin/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{ForgeHttpConfig, NativeContext, NativeForgeBackend};
use super::v1_bridge::{ClientPool, Clock, backend::backend};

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

pub(crate) use provider::CursorOriginProvider;
pub(crate) use transport::MAX_BODY_BYTES;

/// The native Cursor Origin backend, answers bounded at [MAX_BODY_BYTES].
pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    let config = ForgeHttpConfig {
        max_body_bytes: MAX_BODY_BYTES,
        ..context.http.clone()
    };
    Some(backend(
        CursorOriginProvider::new(ClientPool::new(config)),
        Clock::default(),
    ))
}
