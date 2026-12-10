//! Native Forgejo / Gitea backend, owned by Forge-to-Rust Track B Step 5 (Forgejo + GitCafe + Cursor Origin lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/forgejo*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/forgejo/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

mod api;
mod branch;
mod candidates;
mod capabilities;
mod driver;
mod http;
mod json;
mod listing;
mod provider;
mod reads;
mod required_checks;
mod writes;

pub(crate) struct ForgejoProvider {
    pool: super::v1_bridge::ClientPool,
}

/// `requestFj`, `ForgejoCli.ts:423-428`: configure the client pool with this body limit.
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
