//! Native Azure DevOps backend, owned by Forge-to-Rust Track B Step 4 (Azure DevOps + Bitbucket lane).
//!
//! The helper driver it replaces: `apps/forge-helper/src/drivers/azure-devops*.ts`. Talk HTTP only
//! through `ForgeHttpClient` and prove parity
//! with recorded fixtures in `tests/fixtures/forge-contract/azure-devops/` (see `native/replay.rs`).

use std::sync::Arc;

use super::super::{NativeContext, NativeForgeBackend};

/// No native backend yet: while this returns `None`, selecting the provider refuses its calls.
pub(super) fn build(_context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    None
}
