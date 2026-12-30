//! Canonical 6-palette Light/Dark WCAG 2.2 AA Recessed Precision token registry.

use serde::{Deserialize, Serialize};

use super::hex_nibble;

/// Canonical 6 built-in Recessed Precision mobile theme identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MobileThemePaletteId {
    GoatCode,
    GoatChat,
    Grove,
    Ocean,
    Ember,
    Iris,
}

impl MobileThemePaletteId {
    pub const ALL: [Self; 6] = [
        Self::GoatCode,
        Self::GoatChat,
        Self::Grove,
        Self::Ocean,
        Self::Ember,
        Self::Iris,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoatCode => "goat-code",
            Self::GoatChat => "goat-chat",
            Self::Grove => "grove",
            Self::Ocean => "ocean",
            Self::Ember => "ember",
            Self::Iris => "iris",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::GoatCode => "GOAT",
            Self::GoatChat => "GOAT Chat",
            Self::Grove => "Grove",
            Self::Ocean => "Ocean",
            Self::Ember => "Ember",
            Self::Iris => "Iris",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PaletteVariantSpec {
    canvas: &'static str,
    surface: &'static str,
    surface_raised: &'static str,
    accent: &'static str,
    goat_person_message: &'static str,
    goat_person_message_foreground: &'static str,
    goat_bot_message: &'static str,
    goat_bot_message_border: &'static str,
}

/// Full opaque WCAG 2.2 AA Recessed Precision color token set for one mobile theme appearance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileThemePaletteTokens {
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

/// Normalizes a raw or legacy mobile theme identifier to one of the 6 canonical palette IDs.
pub fn normalize_mobile_theme_id(raw_id: &str) -> MobileThemePaletteId {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return MobileThemePaletteId::GoatCode;
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "goat-code" | "goat-code-light" | "goat-code-dark" | "stock" | "default" | "goat" => {
            MobileThemePaletteId::GoatCode
        }
        "goat-chat" | "goat-chat-light" | "goat-chat-dark" => MobileThemePaletteId::GoatChat,
        "grove" | "grove-light" | "grove-dark" => MobileThemePaletteId::Grove,
        "ocean" | "ocean-light" | "ocean-dark" => MobileThemePaletteId::Ocean,
        "ember" | "ember-light" | "ember-dark" => MobileThemePaletteId::Ember,
        "iris" | "iris-light" | "iris-dark" => MobileThemePaletteId::Iris,
        _ => MobileThemePaletteId::GoatCode,
    }
}

fn palette_variant_spec(id: MobileThemePaletteId, is_dark: bool) -> PaletteVariantSpec {
    match (id, is_dark) {
        (MobileThemePaletteId::GoatCode, false) => PaletteVariantSpec {
            canvas: "#FBFCFD",
            surface: "#EFF1F5",
            surface_raised: "#FDFDFE",
            accent: "#115EA6",
            goat_person_message: "#15171B",
            goat_person_message_foreground: "#FBFCFD",
            goat_bot_message: "#EBECEE",
            goat_bot_message_border: "#DCDDDE",
        },
        (MobileThemePaletteId::GoatCode, true) => PaletteVariantSpec {
            canvas: "#16171A",
            surface: "#24262C",
            surface_raised: "#2B2E35",
            accent: "#83C1FF",
            goat_person_message: "#3B3C3F",
            goat_person_message_foreground: "#F1F2F5",
            goat_bot_message: "#212225",
            goat_bot_message_border: "#2C2D30",
        },
        (MobileThemePaletteId::GoatChat, false) => PaletteVariantSpec {
            canvas: "#FDFBFC",
            surface: "#F3EEF2",
            surface_raised: "#FEFCFD",
            accent: "#9E315C",
            goat_person_message: "#15171B",
            goat_person_message_foreground: "#FDFBFC",
            goat_bot_message: "#EDEBED",
            goat_bot_message_border: "#DDDCDD",
        },
        (MobileThemePaletteId::GoatChat, true) => PaletteVariantSpec {
            canvas: "#19161A",
            surface: "#28242C",
            surface_raised: "#302B34",
            accent: "#F3A1C5",
            goat_person_message: "#3E3B3F",
            goat_person_message_foreground: "#F1F2F5",
            goat_bot_message: "#232125",
            goat_bot_message_border: "#2F2D31",
        },
        (MobileThemePaletteId::Grove, false) => PaletteVariantSpec {
            canvas: "#F9FCFA",
            surface: "#ECF2EE",
            surface_raised: "#FCFEFD",
            accent: "#126847",
            goat_person_message: "#15171B",
            goat_person_message_foreground: "#F9FCFA",
            goat_bot_message: "#E9ECEB",
            goat_bot_message_border: "#DADDDC",
        },
        (MobileThemePaletteId::Grove, true) => PaletteVariantSpec {
            canvas: "#141916",
            surface: "#222924",
            surface_raised: "#29322C",
            accent: "#80D6A1",
            goat_person_message: "#393E3C",
            goat_person_message_foreground: "#F1F2F5",
            goat_bot_message: "#1F2421",
            goat_bot_message_border: "#2A2F2C",
        },
        (MobileThemePaletteId::Ocean, false) => PaletteVariantSpec {
            canvas: "#F9FBFE",
            surface: "#ECF1F6",
            surface_raised: "#FCFDFD",
            accent: "#105E9C",
            goat_person_message: "#15171B",
            goat_person_message_foreground: "#F9FBFE",
            goat_bot_message: "#E9EBEE",
            goat_bot_message_border: "#DADCDF",
        },
        (MobileThemePaletteId::Ocean, true) => PaletteVariantSpec {
            canvas: "#14181D",
            surface: "#222831",
            surface_raised: "#29303B",
            accent: "#84C5FF",
            goat_person_message: "#393D42",
            goat_person_message_foreground: "#F1F2F5",
            goat_bot_message: "#1F2328",
            goat_bot_message_border: "#2A2E33",
        },
        (MobileThemePaletteId::Ember, false) => PaletteVariantSpec {
            canvas: "#FDFBF9",
            surface: "#F4EFEB",
            surface_raised: "#FEFDFC",
            accent: "#99421C",
            goat_person_message: "#15171B",
            goat_person_message_foreground: "#FDFBF9",
            goat_bot_message: "#EDEBEA",
            goat_bot_message_border: "#DDDCDB",
        },
        (MobileThemePaletteId::Ember, true) => PaletteVariantSpec {
            canvas: "#1B1614",
            surface: "#2B2521",
            surface_raised: "#342D28",
            accent: "#F8B08A",
            goat_person_message: "#403B3A",
            goat_person_message_foreground: "#F1F2F5",
            goat_bot_message: "#25211F",
            goat_bot_message_border: "#312D2B",
        },
        (MobileThemePaletteId::Iris, false) => PaletteVariantSpec {
            canvas: "#FBFAFE",
            surface: "#F0EEF7",
            surface_raised: "#FDFCFF",
            accent: "#6242A6",
            goat_person_message: "#15171B",
            goat_person_message_foreground: "#FBFAFE",
            goat_bot_message: "#EBEAEE",
            goat_bot_message_border: "#DCDBDF",
        },
        (MobileThemePaletteId::Iris, true) => PaletteVariantSpec {
            canvas: "#18161E",
            surface: "#272431",
            surface_raised: "#302C3A",
            accent: "#C1AFFF",
            goat_person_message: "#3D3B43",
            goat_person_message_foreground: "#F1F2F5",
            goat_bot_message: "#222129",
            goat_bot_message_border: "#2E2D34",
        },
    }
}

/// Resolves the canonical WCAG 2.2 AA Recessed Precision palette for a typed palette ID.
pub fn mobile_theme_palette_tokens(
    id: MobileThemePaletteId,
    is_dark: bool,
) -> MobileThemePaletteTokens {
    let spec = palette_variant_spec(id, is_dark);
    if is_dark {
        MobileThemePaletteTokens {
            id: id.as_str().to_owned(),
            label: id.label().to_owned(),
            is_dark: true,
            screen: "#0B0B0D".to_owned(),
            canvas: spec.canvas.to_owned(),
            surface: spec.surface.to_owned(),
            surface_raised: spec.surface_raised.to_owned(),
            surface_overlay: "#363940".to_owned(),
            card: spec.surface.to_owned(),
            grouped_card: spec.surface_raised.to_owned(),
            sidebar: "#101013".to_owned(),
            recessed_tray: "#23262D".to_owned(),
            row_selected: "#2C3038".to_owned(),
            border: "#2D3038".to_owned(),
            input_border: "#424651".to_owned(),
            foreground: "#F1F2F5".to_owned(),
            foreground_muted: "#BCC2CF".to_owned(),
            foreground_tertiary: "#9BA3B3".to_owned(),
            primary: "#F1F2F5".to_owned(),
            primary_foreground: "#15171B".to_owned(),
            accent: spec.accent.to_owned(),
            accent_foreground: "#15171B".to_owned(),
            focus: spec.accent.to_owned(),
            user_bubble: spec.surface.to_owned(),
            user_bubble_foreground: "#F1F2F5".to_owned(),
            goat_person_message: spec.goat_person_message.to_owned(),
            goat_person_message_foreground: spec.goat_person_message_foreground.to_owned(),
            goat_bot_message: spec.goat_bot_message.to_owned(),
            goat_bot_message_border: spec.goat_bot_message_border.to_owned(),
            status_online: "#6EE7B7".to_owned(),
            error: "#FF7B86".to_owned(),
            error_surface: "#3A1E22".to_owned(),
            warning: "#FCD34D".to_owned(),
            warning_surface: "#382C16".to_owned(),
            update: spec.accent.to_owned(),
            update_surface: "#1D2A3A".to_owned(),
            pr_open: "#6EE7B7".to_owned(),
            pr_open_surface: "#132A22".to_owned(),
            pr_merged: "#C1AFFF".to_owned(),
            pr_merged_surface: "#261F38".to_owned(),
            pr_closed: "#FF7B86".to_owned(),
            pr_closed_surface: "#3A1E22".to_owned(),
            pr_draft: "#BCC2CF".to_owned(),
            pr_draft_surface: "#282C34".to_owned(),
            code_background: "#101114".to_owned(),
            code_foreground: "#F1F2F5".to_owned(),
            terminal_background: "#101114".to_owned(),
            terminal_foreground: "#F1F2F5".to_owned(),
            terminal_muted: "#9BA3B3".to_owned(),
        }
    } else {
        MobileThemePaletteTokens {
            id: id.as_str().to_owned(),
            label: id.label().to_owned(),
            is_dark: false,
            screen: "#F1F2F4".to_owned(),
            canvas: spec.canvas.to_owned(),
            surface: spec.surface.to_owned(),
            surface_raised: spec.surface_raised.to_owned(),
            surface_overlay: "#FFFFFF".to_owned(),
            card: spec.surface_raised.to_owned(),
            grouped_card: spec.surface.to_owned(),
            sidebar: "#F6F6F8".to_owned(),
            recessed_tray: "#E0E4EB".to_owned(),
            row_selected: "#E0E4EB".to_owned(),
            border: "#DCDFE5".to_owned(),
            input_border: "#CFD4DC".to_owned(),
            foreground: "#15171B".to_owned(),
            foreground_muted: "#363E49".to_owned(),
            foreground_tertiary: "#555E6B".to_owned(),
            primary: "#15171B".to_owned(),
            primary_foreground: "#FFFFFF".to_owned(),
            accent: spec.accent.to_owned(),
            accent_foreground: "#FFFFFF".to_owned(),
            focus: spec.accent.to_owned(),
            user_bubble: spec.surface.to_owned(),
            user_bubble_foreground: "#15171B".to_owned(),
            goat_person_message: spec.goat_person_message.to_owned(),
            goat_person_message_foreground: spec.goat_person_message_foreground.to_owned(),
            goat_bot_message: spec.goat_bot_message.to_owned(),
            goat_bot_message_border: spec.goat_bot_message_border.to_owned(),
            status_online: "#0F6D43".to_owned(),
            error: "#B51D2B".to_owned(),
            error_surface: "#FBECEF".to_owned(),
            warning: "#9A4708".to_owned(),
            warning_surface: "#FBF3E6".to_owned(),
            update: spec.accent.to_owned(),
            update_surface: "#E4EEF9".to_owned(),
            pr_open: "#0F6D43".to_owned(),
            pr_open_surface: "#E9F5EF".to_owned(),
            pr_merged: "#6242A6".to_owned(),
            pr_merged_surface: "#F2EEF9".to_owned(),
            pr_closed: "#B51D2B".to_owned(),
            pr_closed_surface: "#FBECEF".to_owned(),
            pr_draft: "#555E6B".to_owned(),
            pr_draft_surface: "#EFF1F5".to_owned(),
            code_background: "#F5F6F8".to_owned(),
            code_foreground: "#15171B".to_owned(),
            terminal_background: "#F5F6F8".to_owned(),
            terminal_foreground: "#15171B".to_owned(),
            terminal_muted: "#555E6B".to_owned(),
        }
    }
}

/// Resolves the canonical WCAG 2.2 AA Recessed Precision palette for `(theme_id, is_dark)`.
pub fn resolve_mobile_theme_palette(theme_id: &str, is_dark: bool) -> MobileThemePaletteTokens {
    mobile_theme_palette_tokens(normalize_mobile_theme_id(theme_id), is_dark)
}

/// Returns all 12 canonical mobile theme palettes (6 themes x Light/Dark).
pub fn all_mobile_theme_palettes() -> Vec<MobileThemePaletteTokens> {
    let mut out = Vec::with_capacity(MobileThemePaletteId::ALL.len() * 2);
    for id in MobileThemePaletteId::ALL {
        out.push(mobile_theme_palette_tokens(id, false));
        out.push(mobile_theme_palette_tokens(id, true));
    }
    out
}

fn parse_rgb_hex(hex: &str) -> Option<(u8, u8, u8)> {
    let digits = hex.trim().strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = digits.as_bytes();
    let r = (hex_nibble(bytes[0]) << 4) | hex_nibble(bytes[1]);
    let g = (hex_nibble(bytes[2]) << 4) | hex_nibble(bytes[3]);
    let b = (hex_nibble(bytes[4]) << 4) | hex_nibble(bytes[5]);
    Some((r, g, b))
}

fn srgb_channel_to_linear(channel: u8) -> f64 {
    let s = f64::from(channel) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Computes the WCAG 2.2 relative luminance (0.0..=1.0) of an opaque `#RRGGBB` color.
pub fn relative_luminance_hex(hex: &str) -> Option<f64> {
    let (r, g, b) = parse_rgb_hex(hex)?;
    Some(
        0.2126 * srgb_channel_to_linear(r)
            + 0.7152 * srgb_channel_to_linear(g)
            + 0.0722 * srgb_channel_to_linear(b),
    )
}

/// Computes the WCAG 2.2 relative luminance contrast ratio between two opaque `#RRGGBB` colors.
pub fn wcag_contrast_ratio(foreground_hex: &str, background_hex: &str) -> Option<f64> {
    let l1 = relative_luminance_hex(foreground_hex)?;
    let l2 = relative_luminance_hex(background_hex)?;
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    Some((lighter + 0.05) / (darker + 0.05))
}
