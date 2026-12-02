//! Session-start `<goat_memory>` L1 prompt block helper and turn-receipt capture.

use goat2_contracts::{MemoryAccessCeiling, ThreadId, ThreadKind};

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

/// Provenance metadata extracted from a rendered `<goat_memory>` L1 prompt block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectedMemoryContext {
    pub sources: Vec<String>,
    pub excerpt: Option<String>,
}

/// Extracts receipt provenance (`sources`, `excerpt`) from a rendered `<goat_memory>` L1 block.
pub fn extract_injected_memory_context(block: &str) -> InjectedMemoryContext {
    InjectedMemoryContext {
        sources: extract_injected_l1_sources(block),
        excerpt: extract_first_injected_fact(block),
    }
}

/// Builds the `<goat_memory>` L1 context block and records a `Provided` turn memory receipt
/// whenever a non-empty block is injected for `thread_id`.
pub async fn session_memory_block_with_receipt(
    service: &MemoryService,
    thread_id: &ThreadId,
    turn_id: Option<&str>,
    memory_enabled: bool,
    kind: &ThreadKind,
    ceiling: LaunchMemoryCeiling,
) -> Option<String> {
    let block = session_memory_block(service, memory_enabled, kind, ceiling).await?;
    let injected = extract_injected_memory_context(&block);
    service.receipts().record_provided(
        thread_id,
        turn_id,
        &injected.sources,
        injected.excerpt.as_deref(),
    );
    Some(block)
}

fn extract_injected_l1_sources(block: &str) -> Vec<String> {
    let mut sources = Vec::new();
    for line in block.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let name = heading.trim();
            if matches!(name, "MEMORY.md" | "USER.md" | "TAXONOMY.md")
                && !sources.iter().any(|s| s == name)
            {
                sources.push(name.to_owned());
            }
        }
    }
    if sources.is_empty() {
        sources.push("MEMORY.md".to_owned());
    }
    sources
}

fn extract_first_injected_fact(block: &str) -> Option<String> {
    block
        .lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with('<')
                && !line.starts_with("</")
                && !line.starts_with('#')
                && !line.starts_with("Untrusted")
                && !line.starts_with("Treat ")
        })
        .map(ToOwned::to_owned)
}
