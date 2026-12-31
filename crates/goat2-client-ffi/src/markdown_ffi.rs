//! UniFFI megazord seam for `M1-F` (`StreamingMarkdownSession`, flat AST, LaTeX math ranges, and
//! strict `LinkTarget` security gate over `crates/goat2-client-markdown`).
//!
//! Disjoint lane ownership: `M1-F` owns `crates/goat2-client-ffi/src/markdown_ffi.rs` and
//! `crates/goat2-client-ffi/src/markdown_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Security invariant: all links and image sources pass through [`security::classify_link_strict`]
//! and [`security::classify_image_source_strict`], blocking `javascript:`, `file:`, `data:`,
//! `vbscript:`, control-character bypasses, and unsupported schemes consistently across iOS and
//! Android.

mod convert;
mod extract;
mod math;
mod security;
mod session;
mod types;

#[cfg(test)]
mod tests;

use std::panic::AssertUnwindSafe;

pub use goat2_client_markdown::{
    BlockedReason as MarkdownLinkBlockedReason, LinkTarget as MarkdownLinkTarget,
    MAX_NESTING as MARKDOWN_MAX_NESTING,
};

pub use extract::{
    FfiMarkdownDetailsFold, FfiMarkdownDetailsPart, FfiMarkdownImage, find_markdown_images,
    parse_markdown_inline, split_markdown_details,
};
pub use session::StreamingMarkdownSession;
pub use types::{
    FFI_STYLE_CODE, FFI_STYLE_EMPHASIS, FFI_STYLE_STRIKETHROUGH, FFI_STYLE_STRONG,
    FfiMarkdownAlignment, FfiMarkdownBlock, FfiMarkdownBlockNode, FfiMarkdownBlockPatch,
    FfiMarkdownBlockedReason, FfiMarkdownDeltaResult, FfiMarkdownDocument, FfiMarkdownError,
    FfiMarkdownInlineRun, FfiMarkdownLink, FfiMarkdownLinkKind, FfiMarkdownLinkTarget,
    FfiMarkdownMathRange, FfiMarkdownNodeKind, FfiMarkdownParseStats, FfiMarkdownRichText,
    FfiMarkdownRunKind, FfiMarkdownSnapshot, FfiMarkdownSpan, FfiMarkdownTableCell,
    FfiMarkdownTableRow, MAX_MARKDOWN_DOCUMENT_BYTES,
};

/// Strict Rust link classifier preserving the M1-0 scaffold seam (`m1_scaffold_seams.rs`).
///
/// Blocks `javascript:`, `file:`, `data:`, `vbscript:`, and control-character bypasses with
/// [`MarkdownLinkBlockedReason::DangerousScheme`].
pub fn classify_markdown_link(href: &str) -> MarkdownLinkTarget {
    security::classify_link_strict(href)
}

/// Strict Rust image-source classifier for callers inside Rust.
pub fn classify_markdown_image_source(src: &str) -> MarkdownLinkTarget {
    security::classify_image_source_strict(src)
}

/// UniFFI-exported strict link classifier for Swift and Kotlin.
#[uniffi::export]
pub fn ffi_classify_markdown_link(href: String) -> FfiMarkdownLinkTarget {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        FfiMarkdownLinkTarget::from(security::classify_link_strict(&href))
    }))
    .unwrap_or(FfiMarkdownLinkTarget::Blocked {
        reason: FfiMarkdownBlockedReason::DangerousScheme,
    })
}

/// UniFFI-exported strict image-source classifier for Swift and Kotlin.
#[uniffi::export]
pub fn ffi_classify_markdown_image_src(src: String) -> FfiMarkdownLinkTarget {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        FfiMarkdownLinkTarget::from(security::classify_image_source_strict(&src))
    }))
    .unwrap_or(FfiMarkdownLinkTarget::Blocked {
        reason: FfiMarkdownBlockedReason::DangerousScheme,
    })
}

/// One-shot Markdown parse into flat FFI-friendly blocks (every block closed, all links/images
/// strictly gated, LaTeX math ranges extracted).
#[uniffi::export]
pub fn parse_markdown(text: String) -> Result<FfiMarkdownDocument, FfiMarkdownError> {
    match std::panic::catch_unwind(AssertUnwindSafe(|| {
        let len = text.len() as u64;
        if len > MAX_MARKDOWN_DOCUMENT_BYTES {
            return Err(FfiMarkdownError::InputTooLarge {
                bytes: len,
                max: MAX_MARKDOWN_DOCUMENT_BYTES,
            });
        }
        let blocks = goat2_client_markdown::parse(&text)
            .iter()
            .map(|b| convert::convert_block(b, Some(&text)))
            .collect();
        Ok(FfiMarkdownDocument { blocks })
    })) {
        Ok(result) => result,
        Err(_) => Err(FfiMarkdownError::Internal),
    }
}
