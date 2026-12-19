//! Mutating Git operations: stage, unstage, commit, branch/worktree, and confirmation flows (`M1-H2`).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-core/src/domains/git_write/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi*`.

mod confirmation;
mod store;
mod types;
mod validation;

#[cfg(test)]
mod tests;

pub use confirmation::CONFIRMATION_TTL_MS;
pub use store::{GitWriteStore, MAX_COMMIT_BODY_BYTES, MAX_COMMIT_SUBJECT_CHARS};
pub use types::{
    GitCommitDraft, GitConfirmationChallenge, GitFileStatus, GitRepoSnapshot, GitWorkingFile,
    GitWorktreeSummary, GitWriteAction, GitWriteChange, GitWriteChangeBatch, GitWriteDomainError,
};
