//! Media Studio gallery, aspect/model job progress tracker, bounded preview cache, and export/delete (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/domains/media_studio/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi*`.

mod store;
mod types;
mod validation;

#[cfg(test)]
mod tests;

pub use store::{
    DEFAULT_PREVIEW_CACHE_MAX_BYTES, DEFAULT_PREVIEW_CACHE_MAX_ENTRIES, MediaStudioStore,
};
pub use types::{
    MediaAsset, MediaAssetKind, MediaAssetSource, MediaDeletePlan, MediaExportState,
    MediaGalleryFilter, MediaGenerationJob, MediaJobStatus, MediaPreviewCacheEntry,
    MediaPreviewCacheStats, MediaStudioChange, MediaStudioChangeBatch, MediaStudioDomainError,
};
pub use validation::MAX_MEDIA_PROMPT_CHARS;
