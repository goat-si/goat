//! Native GitHub backend, owned by Forge-to-Rust Track B Step 2 (GitHub lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/github*.ts`. Talk HTTP only
//! through `ForgeHttpClient` (with a `QuotaGuard` on `QuotaHeaders::GITHUB`) and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/github/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
