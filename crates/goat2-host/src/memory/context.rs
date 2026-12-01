//! Session-start `<goat_memory>` L1 prompt block helper.

use goat2_contracts::{MemoryAccessCeiling, ThreadKind};

use super::access::LaunchMemoryCeiling;
use super::service::MemoryService;

/// Builds the `<goat_memory>` L1 context block for a newly started engine session when memory is
/// enabled and the thread's resolved ceiling permits reading.
///
/// Runs the store read on a blocking worker thread so the actor loop never blocks on disk I/O.
pub async fn session_memory_block(
    service: &MemoryService,
    memory_enabled: bool,
    kind: &ThreadKind,
    ceiling: LaunchMemoryCeiling,
) -> Option<String> {
    let effective = ceiling.resolve(memory_enabled, kind);
    if effective == MemoryAccessCeiling::None {
        return None;
    }
    match service.build_l1_context_block().await {
        Ok(block) => block,
        Err(err) => {
            tracing::warn!(%err, "failed to render session <goat_memory> L1 block");
            None
        }
    }
}
