//! UniFFI megazord seam for `M1-G2` (Parity domains: PRs, files, Git writes, notes, memory,
//! Media Studio, and Browser/Device Live View).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::domains::files::FilesDomainError;
pub use goat2_client_core::domains::git_write::GitWriteDomainError;
pub use goat2_client_core::domains::live_view::LiveViewDomainError;
pub use goat2_client_core::domains::media_studio::MediaStudioDomainError;
pub use goat2_client_core::domains::memory::MemoryDomainError;
pub use goat2_client_core::domains::notes::NotesDomainError;
pub use goat2_client_core::domains::prs::PullRequestDomainError;
