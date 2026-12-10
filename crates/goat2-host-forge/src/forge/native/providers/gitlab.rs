//! Native GitLab backend, owned by Forge-to-Rust Track B Step 3 (GitLab lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/gitlab*.ts`. Talk HTTP only
//! through `ForgeHttpClient` (with a `QuotaGuard` on `QuotaHeaders::GITLAB`) and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/gitlab/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
