//! Workspace shell, Projects/Folders, Thread List, and Thread Detail Session projectors (`M1-D`).
//!
//! Disjoint lane ownership: `M1-D` owns `crates/goat2-client-core/src/workspace/**` and
//! `crates/goat2-client-ffi/src/workspace_ffi/**`.
//!
//! Pure deterministic state machines with zero FFI, I/O, clock, or async dependencies so the exact
//! same reducers run on iOS, Android, and Web/WASM.

pub mod core;
pub mod filters;
pub mod projects;
pub mod queue;
pub mod session_types;
pub mod streaming;
pub mod thread_list;
pub mod thread_session;
pub mod types;

#[cfg(test)]
mod tests_bounds;
#[cfg(test)]
mod tests_list;
#[cfg(test)]
mod tests_regressions;
#[cfg(test)]
mod tests_session;

pub use core::WorkspaceCore;
pub use filters::{
    compare_threads, derive_thread_section, effective_thread_status, matches_filter, priority_rank,
};
pub use projects::{ProjectRegistry, physical_project_key};
pub use queue::{MAX_PENDING_BYTES, MAX_PENDING_CHANGES, SessionBaseLookup, WorkspaceChangeQueue};
pub use session_types::{
    ApprovalResponseCapability, AskOption, AskQuestion, ConversationItem, ConversationItemKind,
    FocusState, PendingApprovalCard, PendingAskCard, StreamApplyOutcome, StreamApplyStatus,
    StreamingDelta, ThreadSessionKey, ThreadSessionSnapshot, TurnLifecycleStatus, WorkspaceStats,
};
pub use streaming::AppliedTextDelta;
pub use thread_list::WorkspaceProjection;
pub use thread_session::{MAX_SESSION_ITEMS, ThreadSessionStore};
pub use types::{
    OwnershipFilter, ProjectGroupView, ProjectGroupingMode, ProjectKey, ProjectRecord,
    ThreadListFilter, ThreadListSnapshot, ThreadSection, ThreadSortMode, ThreadStatus,
    ThreadSummary, WorkspaceChange, WorkspaceChangeBatch, WorkspaceError, WorkspaceTab,
};
