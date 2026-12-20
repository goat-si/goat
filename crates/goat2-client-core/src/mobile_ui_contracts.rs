//! Canonical mobile UI contracts shared across Native iOS (SwiftUI) and Native Android (Compose).
//!
//! Eliminates cross-platform drift found in BlindSpot-Audit-4 (R-2: P0-08, P0-16, P1-06, P1-09,
//! P2-14) by providing one pure, deterministic Rust source of truth for:
//! 1. Host-relative bot avatar path validation (`/api/bots/avatars/...` and `/api/media-gen/file/...`).
//! 2. Deterministic bot face derivation (`derive_bot_face(bot_id)`) matching
//!    `packages/bot-face/src/shapes.ts` (`faceFromId`).
//! 3. Canonical 6-palette Light/Dark WCAG 2.2 AA Recessed Precision color token registry matching
//!    `apps/mobile/src/lib/mobileThemePaletteColors.ts` and `generated-uniwind-themes.css`.
//! 4. Canonical feed projection helpers: `is_no_reply_suppressed` (matching
//!    `packages/goat2-client/src/botNotifyDedup.ts`), `resolve_latest_read_user_row_id`, and
//!    `join_assistant_turn_segments`.

mod feed_rules;
mod theme_registry;

#[cfg(test)]
mod tests;

pub use feed_rules::{
    BOT_NO_REPLY_HOLD_MAX_BYTES, FeedReadReceiptRow, FeedRowDeliveryState,
    could_be_no_reply_suppressed_prefix, is_no_reply_suppressed, join_assistant_turn_segments,
    resolve_latest_read_user_row_id,
};
pub use theme_registry::{
    MobileThemePaletteId, MobileThemePaletteTokens, all_mobile_theme_palettes,
    mobile_theme_palette_tokens, normalize_mobile_theme_id, relative_luminance_hex,
    resolve_mobile_theme_palette, wcag_contrast_ratio,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum accepted byte length for a host-relative bot avatar path.
pub const MAX_BOT_AVATAR_PATH_BYTES: usize = 2048;

const ALLOWED_AVATAR_PREFIXES: [&str; 2] = ["/api/bots/avatars/", "/api/media-gen/file/"];
const ALLOWED_AVATAR_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];

/// Validation failures for host-relative bot avatar image paths.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAvatarPathError {
    #[error("avatar path is empty")]
    Empty,
    #[error("avatar path exceeds maximum allowed length")]
    TooLong,
    #[error("avatar path must start with /api/bots/avatars/ or /api/media-gen/file/")]
    UnsupportedPrefix,
    #[error(
        "avatar path contains a forbidden sequence (traversal, scheme, backslash, fragment, or control character)"
    )]
    ForbiddenSequence,
    #[error("avatar path contains an invalid path segment")]
    InvalidSegment,
    #[error("avatar path must end with .png, .jpg, .jpeg, .webp, or .gif")]
    UnsupportedExtension,
    #[error("avatar path contains an invalid query string")]
    InvalidQuery,
}

/// Validates a host-relative bot avatar image path.
///
/// Accepts `/api/bots/avatars/...` and `/api/media-gen/file/...` paths ending in `.png`, `.jpg`,
/// `.jpeg`, `.webp`, or `.gif` (ASCII case-insensitive), optionally followed by a safe query string
/// such as `?machine=<nodeId>` or `?thumb=1`. Rejects path traversal (`..`), backslashes, schemes,
/// fragments, control characters, percent-encoded traversal, and non-image extensions.
pub fn validate_bot_avatar_path(path: &str) -> Result<String, BotAvatarPathError> {
    if path.len() > MAX_BOT_AVATAR_PATH_BYTES {
        return Err(BotAvatarPathError::TooLong);
    }
    if path.bytes().any(|b| !b.is_ascii() || b < 0x20 || b == 0x7F) {
        return Err(BotAvatarPathError::ForbiddenSequence);
    }
    let trimmed = path.trim_matches(' ');
    if trimmed.is_empty() {
        return Err(BotAvatarPathError::Empty);
    }
    if trimmed.bytes().any(|b| b <= 0x20) {
        return Err(BotAvatarPathError::ForbiddenSequence);
    }
    if trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains("://")
        || trimmed.contains('#')
        || trimmed.contains("//")
    {
        return Err(BotAvatarPathError::ForbiddenSequence);
    }

    let (path_part, query_part) = match trimmed.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (trimmed, None),
    };

    let remainder = ALLOWED_AVATAR_PREFIXES
        .iter()
        .find_map(|prefix| path_part.strip_prefix(prefix))
        .ok_or(BotAvatarPathError::UnsupportedPrefix)?;

    if remainder.is_empty() || remainder.starts_with('/') || remainder.ends_with('/') {
        return Err(BotAvatarPathError::InvalidSegment);
    }

    let mut last_segment = "";
    for segment in remainder.split('/') {
        if segment.is_empty() || segment.starts_with('.') || segment.ends_with('.') {
            return Err(BotAvatarPathError::InvalidSegment);
        }
        if !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err(BotAvatarPathError::InvalidSegment);
        }
        last_segment = segment;
    }

    let (stem, ext) = last_segment
        .rsplit_once('.')
        .ok_or(BotAvatarPathError::UnsupportedExtension)?;
    if stem.is_empty() || stem.starts_with('.') || stem.ends_with('.') {
        return Err(BotAvatarPathError::InvalidSegment);
    }
    if !ALLOWED_AVATAR_EXTENSIONS
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
    {
        return Err(BotAvatarPathError::UnsupportedExtension);
    }

    if let Some(query) = query_part {
        validate_avatar_query(query)?;
    }

    Ok(trimmed.to_owned())
}

fn validate_avatar_query(query: &str) -> Result<(), BotAvatarPathError> {
    if query.is_empty() || query.contains('?') {
        return Err(BotAvatarPathError::InvalidQuery);
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            return Err(BotAvatarPathError::InvalidQuery);
        }
        let key = pair.split_once('=').map_or(pair, |(k, _)| k);
        if key.is_empty() {
            return Err(BotAvatarPathError::InvalidQuery);
        }
        let bytes = pair.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'%' {
                let Some(h1) = bytes.get(i + 1).copied() else {
                    return Err(BotAvatarPathError::InvalidQuery);
                };
                let Some(h2) = bytes.get(i + 2).copied() else {
                    return Err(BotAvatarPathError::InvalidQuery);
                };
                if !h1.is_ascii_hexdigit() || !h2.is_ascii_hexdigit() {
                    return Err(BotAvatarPathError::InvalidQuery);
                }
                let decoded = (hex_nibble(h1) << 4) | hex_nibble(h2);
                // Reject percent-encoded control/whitespace/non-ASCII bytes, traversal, path
                // separators, fragments, query delimiters, and double-encoding.
                if decoded <= 0x20
                    || decoded >= 0x7F
                    || matches!(decoded, b'.' | b'/' | b'\\' | b'#' | b'%' | b'?')
                {
                    return Err(BotAvatarPathError::ForbiddenSequence);
                }
                i += 3;
                continue;
            }
            if !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'~' | b'=')) {
                return Err(BotAvatarPathError::InvalidQuery);
            }
            i += 1;
        }
    }
    Ok(())
}

pub(crate) fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Convenience boolean check over [validate_bot_avatar_path].
pub fn is_valid_bot_avatar_path(path: &str) -> bool {
    validate_bot_avatar_path(path).is_ok()
}

// ---------------------------------------------------------------------------
// Deterministic Bot Face Derivation (packages/bot-face/src/shapes.ts)
// ---------------------------------------------------------------------------

/// Canonical ordered bot face preset shape keys (`packages/bot-face/src/shapes.ts`).
pub const BOT_FACE_SHAPES: [&str; 16] = [
    "round", "squircle", "bean", "pebble", "hex", "tri", "cloud", "flower", "drop", "diamond",
    "shield", "tall", "cat", "star", "clover", "ghost",
];

/// Canonical ordered bot face palette keys and hex colors (`packages/bot-face/src/shapes.ts`).
pub const BOT_FACE_COLORS: [(&str, &str); 11] = [
    ("zinc", "#18181B"),
    ("slate", "#5F6672"),
    ("stone", "#8C8279"),
    ("clay", "#B4644A"),
    ("ember", "#E9782F"),
    ("wheat", "#D6A23F"),
    ("moss", "#5C9A57"),
    ("glacier", "#3E9DA0"),
    ("goat", "#1B4ED8"),
    ("dusk", "#7259D6"),
    ("heather", "#BE5A97"),
];

/// Deterministic fallback bot face derived strictly from `bot_id` (FNV-1a over UTF-16).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DerivedBotFace {
    pub shape: String,
    pub shape_index: u32,
    pub palette_id: String,
    pub palette_index: u32,
    pub accent_hex: String,
    pub accent_foreground_hex: String,
    pub is_goat: bool,
}

/// Derives a deterministic shape, palette key, and accent hex strictly from `bot_id`.
///
/// Uses 32-bit FNV-1a over UTF-16 code units matching `faceFromId` in
/// `packages/bot-face/src/shapes.ts` so iOS, Android, and RN never diverge or hash `botName`.
pub fn derive_bot_face(bot_id: &str) -> DerivedBotFace {
    let mut hash: u32 = 2_166_136_261;
    for unit in bot_id.encode_utf16() {
        hash = (hash ^ u32::from(unit)).wrapping_mul(16_777_619);
    }
    let shape_count = BOT_FACE_SHAPES.len() as u32;
    let color_count = BOT_FACE_COLORS.len() as u32;
    let shape_index = hash % shape_count;
    let palette_index = (hash / shape_count) % color_count;
    let shape = BOT_FACE_SHAPES
        .get(shape_index as usize)
        .copied()
        .unwrap_or("squircle");
    let (palette_id, accent_hex) = BOT_FACE_COLORS
        .get(palette_index as usize)
        .copied()
        .unwrap_or(("zinc", "#18181B"));
    let accent_foreground_hex = contrast_foreground_for_hex(accent_hex);

    DerivedBotFace {
        shape: shape.to_owned(),
        shape_index,
        palette_id: palette_id.to_owned(),
        palette_index,
        accent_hex: accent_hex.to_owned(),
        accent_foreground_hex: accent_foreground_hex.to_owned(),
        is_goat: false,
    }
}

fn contrast_foreground_for_hex(background_hex: &str) -> &'static str {
    let black = wcag_contrast_ratio("#000000", background_hex).unwrap_or(0.0);
    let white = wcag_contrast_ratio("#FFFFFF", background_hex).unwrap_or(0.0);
    if black >= white { "#000000" } else { "#FFFFFF" }
}
