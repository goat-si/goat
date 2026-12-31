//! UniFFI megazord seam for `M1-H2` (Full-Parity Domain Stores: Git write, Notes, Memory,
//! Media Studio, and Live View).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-ffi/src/domains_parity_ffi.rs` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub mod agent_approvals;
pub mod artifacts;
mod bot_roster;
pub mod bot_session;
mod cloud_agents;
mod connectors;
mod conversation_find;
mod git_write;
mod live_view;
mod live_view_input;
mod live_view_types;
pub mod live_voice;
mod media_studio;
mod media_studio_types;
mod memory;
mod notes;
mod secret_scan;
mod settings_suite;
pub mod usage_queue;
mod wake;

#[cfg(test)]
mod tests;

pub use goat2_client_core::domains::files::FilesDomainError;
pub use goat2_client_core::domains::git_write::GitWriteDomainError;
pub use goat2_client_core::domains::live_view::LiveViewDomainError;
pub use goat2_client_core::domains::media_studio::MediaStudioDomainError;
pub use goat2_client_core::domains::memory::MemoryDomainError;
pub use goat2_client_core::domains::notes::NotesDomainError;
pub use goat2_client_core::domains::prs::PullRequestDomainError;
pub use goat2_client_core::domains::settings_suite::SettingsSuiteDomainError;

pub use artifacts::{
    ArtifactStoreHandle, FfiArtifactCacheLimits, FfiArtifactEnvelope, FfiArtifactError,
    FfiArtifactExportSpec, FfiArtifactWireFrame, artifact_default_cache_limits,
    artifact_resolve_export_spec, artifact_validate_wire_frame,
};
pub use bot_session::{BotSessionStoreHandle, FfiBotSessionEnvelope, FfiBotSessionError};
pub use connectors::project_connect_apps_json;
pub use conversation_find::{ConversationFindHandle, FfiConversationFindError};
pub use git_write::{
    FfiGitCommitDraft, FfiGitConfirmationChallenge, FfiGitFileStatus, FfiGitRepoSnapshot,
    FfiGitWorkingFile, FfiGitWorktreeSummary, FfiGitWriteAction, FfiGitWriteChange,
    FfiGitWriteChangeBatch, GitWriteStoreHandle,
};
pub use live_view::{
    FfiControlLease, FfiControlLeaseHolder, FfiLiveViewAccessMode, FfiLiveViewChange,
    FfiLiveViewChangeBatch, FfiLiveViewFrameTelemetryInput, FfiLiveViewInputAction,
    FfiLiveViewPointerButton, FfiLiveViewSession, FfiLiveViewSessionStatus, FfiLiveViewTargetKind,
    FfiLiveViewTelemetry, FfiPrivacyCurtainReason, FfiPrivacyCurtainState,
    FfiValidatedLiveViewInput, LiveViewStoreHandle,
};
pub use media_studio::{
    FfiEnqueuedMediaJob, FfiMediaAsset, FfiMediaAssetKind, FfiMediaAssetSource, FfiMediaDeletePlan,
    FfiMediaExportState, FfiMediaGalleryFilter, FfiMediaGenerationJob, FfiMediaJobStatus,
    FfiMediaPreviewCacheEntry, FfiMediaPreviewCacheStats, FfiMediaStudioChange,
    FfiMediaStudioChangeBatch, MediaStudioStoreHandle,
};
pub use memory::{
    FfiMemoryBucket, FfiMemoryChange, FfiMemoryChangeBatch, FfiMemoryEntry, FfiMemoryEntryKind,
    FfiMemoryMutationKind, FfiMemoryMutationStatus, FfiMemoryScope, FfiMemorySearchState,
    FfiPendingMemoryMutation, MemoryStoreHandle,
};
pub use notes::{
    FfiNoteConflict, FfiNoteConflictOutcome, FfiNoteConflictResolution, FfiNoteDraft,
    FfiNoteFilter, FfiNoteItemKind, FfiNoteRecord, FfiNotesChange, FfiNotesChangeBatch,
    NotesStoreHandle,
};
pub use secret_scan::{
    FfiComposerSecret, FfiSecretReference, FfiSecretReferenceKind, is_one_password_reference,
    is_valid_composer_secret_name, read_secret_references, scan_composer_secrets,
};
pub use settings_suite::{
    FfiSettingsFrameEnvelope, FfiSettingsMachineRef, FfiSettingsSection,
    FfiSettingsSnapshotEnvelope, FfiSettingsSuiteError, SettingsSuiteStoreHandle,
};
pub use wake::{
    FfiParityChangeSignal, FfiParityDomain, FfiParityListenerError, FfiParityRpcRequest,
    FfiParityStoreError, MAX_PARITY_DRAIN_BYTES, MIN_PARITY_DRAIN_BYTES, ParityChangeListener,
    default_parity_drain_batch_bytes,
};
