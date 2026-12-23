//! UniFFI megazord facade for `goat2_client_core::mobile_ui_contracts` (LANE-RS-8).
//!
//! Strictly synchronous, panic-contained exports for Swift (iOS) and Kotlin (Android):
//! - Host-relative bot avatar path validation (`validate_bot_avatar_path`, `is_valid_bot_avatar_path`)
//! - Deterministic bot face derivation (`derive_bot_face`)
//! - The bot palette and stored bot colors (`bot_color_palette`, `resolve_bot_color`)
//! - Canonical 6-palette Light/Dark WCAG 2.2 AA theme registry (`normalize_mobile_theme_id`,
//!   `resolve_mobile_theme_palette`, `all_mobile_theme_palettes`, `wcag_contrast_ratio_hex`)
//! - Canonical feed projection helpers (`is_no_reply_suppressed`,
//!   `could_be_no_reply_suppressed_prefix`, `resolve_latest_read_user_row_id`,
//!   `join_assistant_turn_segments`)

use std::panic::AssertUnwindSafe;

use goat2_client_core::mobile_ui_contracts::{
    self as core, BotAvatarPathError, BotColorSource, BotPaletteColor, DerivedBotFace,
    FeedReadReceiptRow, FeedRowDeliveryState, MobileThemePaletteId, MobileThemePaletteTokens,
    ResolvedBotColor,
};
use thiserror::Error;

/// Error returned when a host-relative bot avatar image path fails validation.
#[derive(Debug, Clone, PartialEq, Eq, Error, uniffi::Error)]
pub enum FfiBotAvatarPathError {
    #[error("avatar path is empty")]
    Empty,
    #[error("avatar path exceeds maximum allowed length")]
    TooLong,
    #[error("avatar path must start with /api/bots/avatars/ or /api/media-gen/file/")]
    UnsupportedPrefix,
    #[error("avatar path contains a forbidden sequence")]
    ForbiddenSequence,
    #[error("avatar path contains an invalid path segment")]
    InvalidSegment,
    #[error("avatar path must end with .png, .jpg, .jpeg, .webp, or .gif")]
    UnsupportedExtension,
    #[error("avatar path contains an invalid query string")]
    InvalidQuery,
    #[error("internal panic contained at FFI boundary")]
    InternalError,
}

impl From<BotAvatarPathError> for FfiBotAvatarPathError {
    fn from(value: BotAvatarPathError) -> Self {
        match value {
            BotAvatarPathError::Empty => Self::Empty,
            BotAvatarPathError::TooLong => Self::TooLong,
            BotAvatarPathError::UnsupportedPrefix => Self::UnsupportedPrefix,
            BotAvatarPathError::ForbiddenSequence => Self::ForbiddenSequence,
            BotAvatarPathError::InvalidSegment => Self::InvalidSegment,
            BotAvatarPathError::UnsupportedExtension => Self::UnsupportedExtension,
            BotAvatarPathError::InvalidQuery => Self::InvalidQuery,
        }
    }
}

/// Deterministic fallback bot face derived strictly from `bot_id`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDerivedBotFace {
    pub shape: String,
    pub shape_index: u32,
    pub palette_id: String,
    pub palette_index: u32,
    pub accent_hex: String,
    pub accent_foreground_hex: String,
    pub is_goat: bool,
}

impl From<DerivedBotFace> for FfiDerivedBotFace {
    fn from(value: DerivedBotFace) -> Self {
        Self {
            shape: value.shape,
            shape_index: value.shape_index,
            palette_id: value.palette_id,
            palette_index: value.palette_index,
            accent_hex: value.accent_hex,
            accent_foreground_hex: value.accent_foreground_hex,
            is_goat: value.is_goat,
        }
    }
}

/// One named bot color for a picker, in picker order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotPaletteColor {
    pub id: String,
    pub label: String,
    pub hex: String,
    pub foreground_hex: String,
}

impl From<BotPaletteColor> for FfiBotPaletteColor {
    fn from(value: BotPaletteColor) -> Self {
        Self {
            id: value.id.to_owned(),
            label: value.label.to_owned(),
            hex: value.hex.to_owned(),
            foreground_hex: core::bot_color_foreground(value.hex).to_owned(),
        }
    }
}

/// Where a resolved bot color came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBotColorSource {
    Palette,
    Custom,
    Fallback,
}

/// A stored bot color (a palette name or a hex) as every client draws it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiResolvedBotColor {
    /// The palette color this is. None for a custom or unreadable color.
    pub palette_id: Option<String>,
    /// Always #RRGGBB in upper case.
    pub hex: String,
    pub foreground_hex: String,
    /// No color was chosen: draw the GOAT head in the theme's own ink. Other shapes use hex.
    pub neutral: bool,
    pub source: FfiBotColorSource,
}

impl From<ResolvedBotColor> for FfiResolvedBotColor {
    fn from(value: ResolvedBotColor) -> Self {
        Self {
            palette_id: value.palette_id,
            hex: value.hex,
            foreground_hex: value.foreground_hex,
            neutral: value.neutral,
            source: match value.source {
                BotColorSource::Palette => FfiBotColorSource::Palette,
                BotColorSource::Custom => FfiBotColorSource::Custom,
                BotColorSource::Fallback => FfiBotColorSource::Fallback,
            },
        }
    }
}

/// Canonical 6 built-in Recessed Precision mobile theme identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMobileThemePaletteId {
    GoatCode,
    GoatChat,
    Grove,
    Ocean,
    Ember,
    Iris,
}

impl From<MobileThemePaletteId> for FfiMobileThemePaletteId {
    fn from(value: MobileThemePaletteId) -> Self {
        match value {
            MobileThemePaletteId::GoatCode => Self::GoatCode,
            MobileThemePaletteId::GoatChat => Self::GoatChat,
            MobileThemePaletteId::Grove => Self::Grove,
            MobileThemePaletteId::Ocean => Self::Ocean,
            MobileThemePaletteId::Ember => Self::Ember,
            MobileThemePaletteId::Iris => Self::Iris,
        }
    }
}

/// Full opaque WCAG 2.2 AA Recessed Precision color token set for one mobile theme appearance.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMobileThemePaletteTokens {
    pub id: String,
    pub label: String,
    pub is_dark: bool,
    pub screen: String,
    pub canvas: String,
    pub surface: String,
    pub surface_raised: String,
    pub surface_overlay: String,
    pub card: String,
    pub grouped_card: String,
    pub sidebar: String,
    pub recessed_tray: String,
    pub row_selected: String,
    pub border: String,
    pub input_border: String,
    pub foreground: String,
    pub foreground_muted: String,
    pub foreground_tertiary: String,
    pub primary: String,
    pub primary_foreground: String,
    pub accent: String,
    pub accent_foreground: String,
    pub focus: String,
    pub user_bubble: String,
    pub user_bubble_foreground: String,
    pub goat_person_message: String,
    pub goat_person_message_foreground: String,
    pub goat_bot_message: String,
    pub goat_bot_message_border: String,
    pub status_online: String,
    pub error: String,
    pub error_surface: String,
    pub warning: String,
    pub warning_surface: String,
    pub update: String,
    pub update_surface: String,
    pub pr_open: String,
    pub pr_open_surface: String,
    pub pr_merged: String,
    pub pr_merged_surface: String,
    pub pr_closed: String,
    pub pr_closed_surface: String,
    pub pr_draft: String,
    pub pr_draft_surface: String,
    pub code_background: String,
    pub code_foreground: String,
    pub terminal_background: String,
    pub terminal_foreground: String,
    pub terminal_muted: String,
}

impl From<MobileThemePaletteTokens> for FfiMobileThemePaletteTokens {
    fn from(value: MobileThemePaletteTokens) -> Self {
        Self {
            id: value.id,
            label: value.label,
            is_dark: value.is_dark,
            screen: value.screen,
            canvas: value.canvas,
            surface: value.surface,
            surface_raised: value.surface_raised,
            surface_overlay: value.surface_overlay,
            card: value.card,
            grouped_card: value.grouped_card,
            sidebar: value.sidebar,
            recessed_tray: value.recessed_tray,
            row_selected: value.row_selected,
            border: value.border,
            input_border: value.input_border,
            foreground: value.foreground,
            foreground_muted: value.foreground_muted,
            foreground_tertiary: value.foreground_tertiary,
            primary: value.primary,
            primary_foreground: value.primary_foreground,
            accent: value.accent,
            accent_foreground: value.accent_foreground,
            focus: value.focus,
            user_bubble: value.user_bubble,
            user_bubble_foreground: value.user_bubble_foreground,
            goat_person_message: value.goat_person_message,
            goat_person_message_foreground: value.goat_person_message_foreground,
            goat_bot_message: value.goat_bot_message,
            goat_bot_message_border: value.goat_bot_message_border,
            status_online: value.status_online,
            error: value.error,
            error_surface: value.error_surface,
            warning: value.warning,
            warning_surface: value.warning_surface,
            update: value.update,
            update_surface: value.update_surface,
            pr_open: value.pr_open,
            pr_open_surface: value.pr_open_surface,
            pr_merged: value.pr_merged,
            pr_merged_surface: value.pr_merged_surface,
            pr_closed: value.pr_closed,
            pr_closed_surface: value.pr_closed_surface,
            pr_draft: value.pr_draft,
            pr_draft_surface: value.pr_draft_surface,
            code_background: value.code_background,
            code_foreground: value.code_foreground,
            terminal_background: value.terminal_background,
            terminal_foreground: value.terminal_foreground,
            terminal_muted: value.terminal_muted,
        }
    }
}

/// Delivery state of a user message row in a bot or thread feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFeedRowDeliveryState {
    Queued,
    Sending,
    Sent,
    Delivered,
    Read,
    Failed,
}

impl From<FfiFeedRowDeliveryState> for FeedRowDeliveryState {
    fn from(value: FfiFeedRowDeliveryState) -> Self {
        match value {
            FfiFeedRowDeliveryState::Queued => Self::Queued,
            FfiFeedRowDeliveryState::Sending => Self::Sending,
            FfiFeedRowDeliveryState::Sent => Self::Sent,
            FfiFeedRowDeliveryState::Delivered => Self::Delivered,
            FfiFeedRowDeliveryState::Read => Self::Read,
            FfiFeedRowDeliveryState::Failed => Self::Failed,
        }
    }
}

/// Minimal row input for [resolve_latest_read_user_row_id].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFeedReadReceiptRow {
    pub id: String,
    pub is_user: bool,
    pub delivery: FfiFeedRowDeliveryState,
}

impl From<FfiFeedReadReceiptRow> for FeedReadReceiptRow {
    fn from(value: FfiFeedReadReceiptRow) -> Self {
        Self {
            id: value.id,
            is_user: value.is_user,
            delivery: value.delivery.into(),
        }
    }
}

/// Validates a host-relative bot avatar image path and returns the canonical trimmed path.
#[uniffi::export]
pub fn validate_bot_avatar_path(path: String) -> Result<String, FfiBotAvatarPathError> {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::validate_bot_avatar_path(&path).map_err(Into::into)
    }))
    .unwrap_or(Err(FfiBotAvatarPathError::InternalError))
}

/// Returns true when `path` is a valid host-relative bot avatar image path.
#[uniffi::export]
pub fn is_valid_bot_avatar_path(path: String) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| core::is_valid_bot_avatar_path(&path)))
        .unwrap_or(false)
}

/// Derives a deterministic shape, palette key, and accent hex strictly from `bot_id`.
#[uniffi::export]
pub fn derive_bot_face(bot_id: String) -> FfiDerivedBotFace {
    std::panic::catch_unwind(AssertUnwindSafe(|| core::derive_bot_face(&bot_id).into()))
        .unwrap_or_else(|_| FfiDerivedBotFace {
            shape: "squircle".to_owned(),
            shape_index: 1,
            palette_id: "zinc".to_owned(),
            palette_index: 0,
            accent_hex: "#18181B".to_owned(),
            accent_foreground_hex: "#FFFFFF".to_owned(),
            is_goat: false,
        })
}

/// Every named bot color, in picker order.
#[uniffi::export]
pub fn bot_color_palette() -> Vec<FfiBotPaletteColor> {
    core::BOT_PALETTE.into_iter().map(Into::into).collect()
}

/// Resolves a stored bot color: a palette name or a hex, in any case. A missing or unreadable color is zinc.
#[uniffi::export]
pub fn resolve_bot_color(raw: Option<String>) -> FfiResolvedBotColor {
    core::resolve_bot_color(raw.as_deref().unwrap_or_default()).into()
}

/// Normalizes a raw or legacy mobile theme identifier to one of the 6 canonical palette IDs.
#[uniffi::export]
pub fn normalize_mobile_theme_id(raw_id: String) -> FfiMobileThemePaletteId {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::normalize_mobile_theme_id(&raw_id).into()
    }))
    .unwrap_or(FfiMobileThemePaletteId::GoatCode)
}

/// Resolves the canonical WCAG 2.2 AA Recessed Precision palette for `(theme_id, is_dark)`.
#[uniffi::export]
pub fn resolve_mobile_theme_palette(
    theme_id: String,
    is_dark: bool,
) -> FfiMobileThemePaletteTokens {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::resolve_mobile_theme_palette(&theme_id, is_dark).into()
    }))
    .unwrap_or_else(|_| {
        core::mobile_theme_palette_tokens(MobileThemePaletteId::GoatCode, is_dark).into()
    })
}

/// Returns all 12 canonical mobile theme palettes (6 themes x Light/Dark).
#[uniffi::export]
pub fn all_mobile_theme_palettes() -> Vec<FfiMobileThemePaletteTokens> {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::all_mobile_theme_palettes()
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

/// Computes the WCAG 2.2 relative luminance contrast ratio between two opaque `#RRGGBB` colors.
#[uniffi::export]
pub fn wcag_contrast_ratio_hex(foreground_hex: String, background_hex: String) -> Option<f64> {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::wcag_contrast_ratio(&foreground_hex, &background_hex)
    }))
    .unwrap_or(None)
}

/// Returns true when a completed bot/assistant message is a silent/no-reply placeholder.
#[uniffi::export]
pub fn is_no_reply_suppressed(text: String) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| core::is_no_reply_suppressed(&text)))
        .unwrap_or(false)
}

/// Returns true when a streaming reply prefix could still complete as a suppressed no-reply marker.
#[uniffi::export]
pub fn could_be_no_reply_suppressed_prefix(text: String) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::could_be_no_reply_suppressed_prefix(&text)
    }))
    .unwrap_or(false)
}

/// Returns the row ID of the latest user message in `rows` whose delivery state is `Read`.
#[uniffi::export]
pub fn resolve_latest_read_user_row_id(rows: Vec<FfiFeedReadReceiptRow>) -> Option<String> {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        let converted: Vec<FeedReadReceiptRow> = rows.into_iter().map(Into::into).collect();
        core::resolve_latest_read_user_row_id(&converted)
    }))
    .unwrap_or(None)
}

/// Joins visible assistant turn segments with `\n\n`, trimming whitespace and omitting blank or
/// suppressed no-reply segments.
#[uniffi::export]
pub fn join_assistant_turn_segments(segments: Vec<String>) -> String {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        core::join_assistant_turn_segments(&segments)
    }))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_bot_avatar_path_and_face_roundtrip() {
        assert_eq!(
            validate_bot_avatar_path("/api/media-gen/file/render.webp?thumb=1".to_owned()),
            Ok("/api/media-gen/file/render.webp?thumb=1".to_owned())
        );
        assert!(is_valid_bot_avatar_path(
            "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png".to_owned()
        ));
        assert_eq!(
            validate_bot_avatar_path("/api/bots/avatars/../secret.png".to_owned()),
            Err(FfiBotAvatarPathError::ForbiddenSequence)
        );
        assert!(!is_valid_bot_avatar_path(
            "https://evil.test/api/bots/avatars/a.png".to_owned()
        ));

        let face = derive_bot_face("bot-1".to_owned());
        assert_eq!(face.shape, "drop");
        assert_eq!(face.palette_id, "dusk");
        assert_eq!(face.accent_hex, "#7259D6");
        assert!(!face.is_goat);
    }

    #[test]
    fn ffi_bot_colors_read_names_and_hex() {
        let palette = bot_color_palette();
        assert_eq!(palette.len(), 11);
        for entry in &palette {
            let named = resolve_bot_color(Some(entry.id.clone()));
            assert_eq!(named.palette_id.as_ref(), Some(&entry.id));
            assert_eq!(
                (&named.hex, &named.foreground_hex),
                (&entry.hex, &entry.foreground_hex)
            );
            assert_eq!(named, resolve_bot_color(Some(entry.hex.to_lowercase())));
        }
        assert_eq!(
            resolve_bot_color(Some("#12ab34".to_owned())).source,
            FfiBotColorSource::Custom
        );
        assert_eq!(resolve_bot_color(None).hex, "#18181B");
    }

    #[test]
    fn ffi_mobile_theme_palettes_and_wcag_ratio() {
        assert_eq!(
            normalize_mobile_theme_id("stock".to_owned()),
            FfiMobileThemePaletteId::GoatCode
        );
        let palettes = all_mobile_theme_palettes();
        assert_eq!(palettes.len(), 12);

        let dark_iris = resolve_mobile_theme_palette("iris".to_owned(), true);
        assert_eq!(dark_iris.id, "iris");
        assert!(dark_iris.is_dark);
        assert_eq!(dark_iris.screen, "#0B0B0D");
        assert_eq!(dark_iris.pr_draft, "#BCC2CF");

        let ratio = wcag_contrast_ratio_hex(dark_iris.pr_draft, dark_iris.pr_draft_surface)
            .expect("valid contrast ratio");
        assert!(ratio >= 4.50, "expected >= 4.50, got {ratio:.2}");
    }

    #[test]
    fn ffi_feed_projection_helpers_work_end_to_end() {
        assert!(is_no_reply_suppressed("NO_REPLY".to_owned()));
        assert!(is_no_reply_suppressed("[SILENT] quiet".to_owned()));
        assert!(!is_no_reply_suppressed("Real answer.".to_owned()));
        assert!(could_be_no_reply_suppressed_prefix("NO_REP".to_owned()));
        assert!(!could_be_no_reply_suppressed_prefix("Hello".to_owned()));

        let latest = resolve_latest_read_user_row_id(vec![
            FfiFeedReadReceiptRow {
                id: "u1".to_owned(),
                is_user: true,
                delivery: FfiFeedRowDeliveryState::Read,
            },
            FfiFeedReadReceiptRow {
                id: "u2".to_owned(),
                is_user: true,
                delivery: FfiFeedRowDeliveryState::Read,
            },
            FfiFeedReadReceiptRow {
                id: "u3".to_owned(),
                is_user: true,
                delivery: FfiFeedRowDeliveryState::Sending,
            },
        ]);
        assert_eq!(latest.as_deref(), Some("u2"));

        let joined = join_assistant_turn_segments(vec![
            "  Part one. ".to_owned(),
            "NO_REPLY".to_owned(),
            "   ".to_owned(),
            "Part two.".to_owned(),
        ]);
        assert_eq!(joined, "Part one.\n\nPart two.");
    }
}
