//! Durable artifacts domain store, bounded versioned cache, live invalidation, deterministic
//! projections, and phone-safe wire frame builders (`MIG-18` + `PAR-10`).
//!
//! Disjoint lane ownership: `Wave-Arch-Rust-Artifacts` owns
//! `crates/goat2-client-core/src/domains/artifacts/**`.

mod cache_rows;
mod export_and_validate;
mod persistent;
mod projection;
mod reply_cards;
mod store;
mod types;
mod wire;

#[cfg(test)]
mod persistent_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_tests;

pub use cache_rows::{
    ARTIFACT_CACHE_KEY_PREFIX, ARTIFACT_CACHE_NAMESPACE, ARTIFACT_CACHE_TTL_MS, ArtifactCacheBatch,
    ArtifactCacheKv, ArtifactCachePut,
};
pub use export_and_validate::{
    ArtifactTextPage, resolve_export_descriptor, slice_artifact_text_page, validate_artifact_id,
    validate_artifact_title, validate_artifact_wire_frame, validate_client_request_id,
};
pub use persistent::{
    ArtifactCacheRead, ArtifactCacheStatus, ArtifactCacheTier, PersistentArtifactStore,
};
pub use projection::{
    artifact_language, artifact_line_numbers, group_artifacts, has_pinned_version, pin_toggle,
    project_turn_artifact, sandbox_document, select_version, viewer_for,
};
pub use reply_cards::{
    MAX_LINKED_ARTIFACT_CARDS, ReplyArtifactCard, ReplyArtifactEntry, place_reply_artifacts,
};
pub use store::{ArtifactStore, EnvironmentCacheStats};
pub use types::{
    ARTIFACT_CACHE_MAX_DETAILS, ARTIFACT_CACHE_MAX_TEXT_BYTES, ARTIFACT_CACHE_MAX_TEXTS,
    ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES, ARTIFACT_ENVELOPE_SCHEMA_VERSION, ARTIFACT_LIST_MAX_PAGES,
    ARTIFACT_LIST_PAGE_LIMIT, ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN, ARTIFACT_MAX_PINNED_VERSIONS,
    ARTIFACT_MAX_TEXT_BYTES, ARTIFACT_MAX_TITLE_CHARS, ARTIFACT_READ_DEFAULT_BYTES,
    ARTIFACT_READ_MAX_BYTES, ArtifactApplyOutcome, ArtifactCacheLimits, ArtifactCachedText,
    ArtifactCapabilities, ArtifactChangedEvent, ArtifactDetail, ArtifactExportDescriptor,
    ArtifactListFilter, ArtifactListGroups, ArtifactListProjection, ArtifactPinAction,
    ArtifactPinDisableReason, ArtifactPinToggle, ArtifactRecord, ArtifactSource,
    ArtifactStoreError, ArtifactVersionRecord, ArtifactViewerMode, ArtifactWireFrame,
    TurnArtifactRef,
};
pub use wire::{
    ArtifactCreateInput, ArtifactDeleteInput, ArtifactListInput, ArtifactPagedReadInput,
    ArtifactPinInput, ArtifactPromoteInput, ArtifactReadTextInput, ArtifactRenameInput,
    ArtifactRestoreInput, ArtifactStarInput, ArtifactUpdateInput, build_artifact_create_frame,
    build_artifact_delete_frame, build_artifact_get_frame, build_artifact_list_frame,
    build_artifact_paged_read_rpc, build_artifact_promote_frame, build_artifact_read_text_frame,
    build_artifact_rename_frame, build_artifact_restore_frame, build_artifact_set_pinned_frame,
    build_artifact_set_starred_frame, build_artifact_update_frame, build_subscribe_artifacts_frame,
};
