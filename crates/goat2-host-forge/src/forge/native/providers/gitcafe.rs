//! Native GitCafe backend, owned by Forge-to-Rust Track B Step 5 (Forgejo + GitCafe + Cursor Origin lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/gitcafe*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/gitcafe/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{ForgeHttpConfig, NativeContext, NativeForgeBackend};
use super::v1_bridge::{ClientPool, Clock, backend::backend};

mod action;
mod activity;
mod admission;
mod detail;
mod diff;
mod http;
mod json;
mod listed;
mod mapping;
mod provider;
mod read;
mod viewer;
mod write;

pub(crate) const MAX_BODY_BYTES: usize = http::MAX_BODY_BYTES;
pub(crate) type GitCafeProvider = provider::GitCafeProvider;

/// The native GitCafe backend, answers bounded at [MAX_BODY_BYTES].
pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    let config = ForgeHttpConfig {
        max_body_bytes: MAX_BODY_BYTES,
        ..context.http.clone()
    };
    Some(backend(
        GitCafeProvider::new(ClientPool::new(config)),
        Clock::default(),
    ))
}
