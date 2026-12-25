//! UniFFI megazord facade for `M1-H1` (MVP domains: `diff_read`, `terminal`, `prs`, and `files`).
//!
//! Disjoint lane ownership: `M1-H1` owns `crates/goat2-client-ffi/src/domains_mvp_ffi.rs` and
//! `crates/goat2-client-ffi/src/domains_mvp_ffi/**`.
//! Registered via `pub mod domains_mvp_ffi;` in `lib.rs` (UniFFI exports items directly without
//! root glob re-exports).
//!
//! All exported methods are strictly synchronous, panic-contained, lock-safe, and follow the
//! 1-wake-per-drain-cycle `64 KiB` pull-drain contract.

mod diff_read;
mod files;
mod prs;
mod prs_types;
mod terminal;
mod terminal_ergonomics;
mod terminal_types;
#[cfg(test)]
mod tests;
mod wake;

// Preserve M1-0 scaffold seam re-exports expected by integration tests.
pub use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES as DEFAULT_MVP_DRAIN_BATCH_BYTES;
pub use goat2_client_core::domains::diff_read::DiffReadError;
pub use goat2_client_core::domains::files::FilesDomainError;
pub use goat2_client_core::domains::prs::PullRequestDomainError;
pub use goat2_client_core::domains::terminal::TerminalDomainError;

pub use diff_read::{
    DiffReadStoreHandle, FfiDiffChange, FfiDiffChangeBatch, FfiDiffFile, FfiDiffFileStatus,
    FfiDiffFileSummary, FfiDiffHunk, FfiDiffLine, FfiDiffLineKind, FfiDiffParseConfig,
    FfiDiffScope, FfiDiffSnapshot, default_diff_parse_config,
};
pub use files::{
    FfiFileEntryKind, FfiFileLine, FfiFileLineSlice, FfiFilePreviewMeta, FfiFileSearchMatch,
    FfiFileTreeEntry, FfiFileTreeEntryInput, FfiFilesChange, FfiFilesChangeBatch, FfiFilesSnapshot,
    FilesStoreHandle,
};
pub use prs::PrStoreHandle;
pub use prs_types::{
    FfiPrChange, FfiPrChangeBatch, FfiPrCheckConclusion, FfiPrCheckRollup, FfiPrCheckRollupState,
    FfiPrCheckRun, FfiPrCheckStatus, FfiPrDetail, FfiPrDetailInput, FfiPrFilter,
    FfiPrMergeableState, FfiPrReviewComment, FfiPrReviewEvent, FfiPrSnapshot, FfiPrState,
    FfiPrSummary,
};
pub use terminal::TerminalStoreHandle;
pub use terminal_ergonomics::{FfiTerminalBarKey, terminal_key_bar, terminal_pinch_font_size};
pub use terminal_types::{
    FfiTerminalChange, FfiTerminalChangeBatch, FfiTerminalCursor, FfiTerminalDimensions,
    FfiTerminalMetadata, FfiTerminalMetadataPatch, FfiTerminalResizeCommit,
    FfiTerminalResizeOutcome, FfiTerminalResizeState, FfiTerminalSession, FfiTerminalSessionInput,
    FfiTerminalSnapshot, FfiTerminalStatus,
};
pub use wake::{
    MAX_MVP_DRAIN_BATCH_BYTES, MIN_MVP_DRAIN_BATCH_BYTES, MvpChangeListener, MvpDomainError,
    MvpDomainKind, MvpListenerError, MvpWakeSignal,
};

/// Default pull-drain batch budget (`64 KiB`) for all `M1-H1` domain store handles.
#[uniffi::export]
pub fn mvp_default_drain_batch_bytes() -> u64 {
    DEFAULT_MVP_DRAIN_BATCH_BYTES
}
