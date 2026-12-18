//! UniFFI megazord seam for `M1-F` (`MarkdownEngineHandle` & `MarkdownStreamHandle` over
//! `crates/goat2-client-markdown`).
//!
//! Disjoint lane ownership: `M1-F` owns `crates/goat2-client-ffi/src/markdown_ffi.rs` (plus
//! spill/progress extensions in `pen_http_media_ffi.rs` / `pen_http_media_ffi/**`).
//! Re-exported at the crate root via `pub use markdown_ffi::*;` in `lib.rs`.
//!
//! Security invariant: `M1-F` exposes `goat2_client_markdown::classify_link` / `LinkTarget` as the
//! single Rust link classifier across iOS and Android, enforcing blocking of `javascript:`,
//! `data:`, `vbscript:`, and unknown schemes.

pub use goat2_client_markdown::{
    BlockedReason as MarkdownLinkBlockedReason, LinkTarget as MarkdownLinkTarget,
    MAX_NESTING as MARKDOWN_MAX_NESTING, classify_link as classify_markdown_link,
};
