//! Exports for callers that need inline text, images or folds without a whole document.

use std::panic::AssertUnwindSafe;

use goat2_client_markdown::{find_images, parse_inline_text, split_details_parts};

use super::convert::convert_rich_inline_text;
use super::security::classify_image_source_strict;
use super::types::{
    FfiMarkdownLinkTarget, FfiMarkdownSpan, FfiRichMarkdownText, MAX_MARKDOWN_DOCUMENT_BYTES,
};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownImage {
    pub source: String,
    pub alt: String,
    pub title: Option<String>,
    /// The strict verdict on [Self::source]. Only a web address passes.
    pub target: FfiMarkdownLinkTarget,
    pub span: FfiMarkdownSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownDetailsFold {
    pub summary: Option<String>,
    pub open: bool,
    pub closed: bool,
    pub body: FfiMarkdownSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMarkdownDetailsPart {
    pub span: FfiMarkdownSpan,
    pub fold: Option<FfiMarkdownDetailsFold>,
}

fn guarded<T>(text: &str, read: impl FnOnce(&str) -> T) -> Option<T> {
    if text.len() as u64 > MAX_MARKDOWN_DOCUMENT_BYTES {
        return None;
    }
    std::panic::catch_unwind(AssertUnwindSafe(|| read(text))).ok()
}

/// Reads all of text as inline Markdown. A text over the limit comes back plain, without links.
#[uniffi::export]
pub fn parse_markdown_inline(text: String, enable_math: bool) -> FfiRichMarkdownText {
    guarded(&text, |t| {
        convert_rich_inline_text(&parse_inline_text(t, enable_math))
    })
    .unwrap_or_else(|| FfiRichMarkdownText {
        text,
        ..Default::default()
    })
}

/// Every image outside code, in order. None for a text over the limit.
#[uniffi::export]
pub fn find_markdown_images(text: String) -> Vec<FfiMarkdownImage> {
    guarded(&text, |t| {
        find_images(t)
            .into_iter()
            .map(|image| FfiMarkdownImage {
                target: classify_image_source_strict(&image.source).into(),
                source: image.source,
                alt: image.alt,
                title: image.title,
                span: image.span.into(),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Splits the top-level folds out of text. A text over the limit is one part without a fold.
#[uniffi::export]
pub fn split_markdown_details(text: String) -> Vec<FfiMarkdownDetailsPart> {
    guarded(&text, |t| {
        split_details_parts(t)
            .into_iter()
            .map(|part| FfiMarkdownDetailsPart {
                span: part.span.into(),
                fold: part.fold.map(|fold| FfiMarkdownDetailsFold {
                    summary: fold.summary,
                    open: fold.open,
                    closed: fold.closed,
                    body: fold.body.into(),
                }),
            })
            .collect()
    })
    .unwrap_or_else(|| {
        vec![FfiMarkdownDetailsPart {
            span: FfiMarkdownSpan {
                byte_end: text.len() as u64,
                utf16_end: text.encode_utf16().count() as u64,
                ..Default::default()
            },
            fold: None,
        }]
    })
}
