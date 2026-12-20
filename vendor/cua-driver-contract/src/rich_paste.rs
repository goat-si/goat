// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Platform-neutral contract types for bounded rich text paste (HTML / Markdown).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Hard payload size limit for rich paste HTML/Markdown content (1 MiB).
pub const MAX_RICH_PASTE_BYTES: usize = 1024 * 1024;

/// Stable refusal code returned when a rich paste payload exceeds [`MAX_RICH_PASTE_BYTES`].
pub const RICH_PASTE_TOO_LARGE_CODE: &str = "rich_paste_payload_too_large";

/// Rich content input format accepted by the rich paste pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RichPasteFormat {
    /// Raw HTML fragment or document.
    Html,
    /// Markdown source converted to HTML plus plain-text fallback.
    Markdown,
}

/// Request payload for rich HTML/Markdown clipboard paste.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RichPasteRequest {
    /// Source markup format (`html` or `markdown`).
    pub format: RichPasteFormat,
    /// Markup payload, bounded to [`MAX_RICH_PASTE_BYTES`] UTF-8 bytes.
    pub content: String,
    /// Optional explicit plain-text fallback written alongside HTML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain_fallback: Option<String>,
    /// When true, snapshot and restore the previous clipboard after paste.
    #[serde(default)]
    pub restore_clipboard: bool,
}

/// Structured validation failure for [`RichPasteRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichPasteValidationError {
    pub code: String,
    pub message: String,
    pub byte_len: usize,
    pub max_bytes: usize,
}

impl RichPasteRequest {
    /// Validate payload byte limits before any clipboard mutation.
    pub fn validate(&self) -> Result<(), RichPasteValidationError> {
        let content_len = self.content.len();
        if content_len > MAX_RICH_PASTE_BYTES {
            return Err(RichPasteValidationError {
                code: RICH_PASTE_TOO_LARGE_CODE.to_owned(),
                message: format!(
                    "rich paste payload is {content_len} bytes, exceeding the {MAX_RICH_PASTE_BYTES}-byte (1 MiB) limit"
                ),
                byte_len: content_len,
                max_bytes: MAX_RICH_PASTE_BYTES,
            });
        }
        if let Some(plain) = &self.plain_fallback {
            if plain.len() > MAX_RICH_PASTE_BYTES {
                return Err(RichPasteValidationError {
                    code: RICH_PASTE_TOO_LARGE_CODE.to_owned(),
                    message: format!(
                        "rich paste plain_fallback is {} bytes, exceeding the {MAX_RICH_PASTE_BYTES}-byte (1 MiB) limit",
                        plain.len()
                    ),
                    byte_len: plain.len(),
                    max_bytes: MAX_RICH_PASTE_BYTES,
                });
            }
        }
        Ok(())
    }
}

/// Result summary emitted after a rich paste operation completes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RichPasteOutcome {
    /// Whether HTML representation was written (false if backend fell back to plain text).
    pub html_written: bool,
    /// Whether plain-text fallback was written alongside HTML.
    pub plain_fallback_written: bool,
    /// UTF-8 byte length of the prepared HTML payload.
    pub html_bytes: usize,
    /// UTF-8 byte length of the plain-text fallback payload.
    pub plain_bytes: usize,
    /// Whether the prior clipboard snapshot was restored after pasting.
    pub restored: bool,
}

impl crate::ToolOutput for RichPasteOutcome {}

/// Additive typed tool input for `clipboard_write_rich` (HTML or Markdown up to 1 MiB).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClipboardWriteRichInput {
    /// Optional HTML fragment or document (up to 1 MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// Optional Markdown source converted to HTML + plain text fallback (up to 1 MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    /// Optional explicit plain-text fallback written alongside HTML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain_fallback: Option<String>,
    /// For multi-call work, prefer a short public session label and repeat it on every call that
    /// accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl crate::ToolInput for ClipboardWriteRichInput {
    const TOOL_NAME: &'static str = "clipboard_write_rich";
}
