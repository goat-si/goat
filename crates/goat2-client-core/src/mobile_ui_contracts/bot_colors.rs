// Parity-Pair: packages/bot-face/src/engine/colors.ts
//! The bot palette and the one rule that reads a stored bot color.
//!
//! A host stores `face.color` as a palette name (`zinc`), a palette hex or any other hex. Every client resolves it here,
//! so the same bot has the same color on the web, iOS and Android.

use serde::{Deserialize, Serialize};

use super::wcag_contrast_ratio;
use crate::indexes::js_trim;

/// One named color a person can pick for a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotPaletteColor {
    pub id: &'static str,
    pub label: &'static str,
    pub hex: &'static str,
}

const fn color(id: &'static str, label: &'static str, hex: &'static str) -> BotPaletteColor {
    BotPaletteColor { id, label, hex }
}

/// Every named color, in picker order. [super::derive_bot_face] picks by position, so the order is part of the contract.
pub const BOT_PALETTE: [BotPaletteColor; 11] = [
    ZINC,
    color("slate", "Slate", "#5F6672"),
    color("stone", "Stone", "#8C8279"),
    color("clay", "Clay", "#B4644A"),
    color("ember", "Ember", "#E9782F"),
    color("wheat", "Wheat", "#D6A23F"),
    color("moss", "Moss", "#5C9A57"),
    color("glacier", "Glacier", "#3E9DA0"),
    color("goat", "Goat", "#1B4ED8"),
    color("dusk", "Dusk", "#7259D6"),
    color("heather", "Heather", "#BE5A97"),
];

/// The default bot color, and the fill of a color no client can read.
pub const ZINC: BotPaletteColor = color("zinc", "Zinc", "#18181B");

/// The main bot's color before the palette existed. It still means "no color chosen".
const LEGACY_MAIN_HEX: &str = "#0169CC";

/// Where a resolved color came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotColorSource {
    /// A palette name, or the hex of a palette color.
    Palette,
    /// Another valid hex.
    Custom,
    /// Missing or unreadable, drawn as zinc.
    #[default]
    Fallback,
}

/// A stored bot color as every client draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedBotColor {
    /// The palette color this is, for the selected swatch. `None` for a custom or unreadable color.
    pub palette_id: Option<String>,
    /// Always `#RRGGBB` in upper case.
    pub hex: String,
    /// Black or white, whichever reads better on `hex`.
    pub foreground_hex: String,
    /// No color was chosen: the GOAT head is drawn in the theme's own ink. Other shapes use `hex`.
    pub neutral: bool,
    pub source: BotColorSource,
}

impl Default for ResolvedBotColor {
    fn default() -> Self {
        resolve_bot_color("")
    }
}

/// `#RGB` or `#RRGGBB` as upper case `#RRGGBB`.
fn normalize_hex(text: &str) -> Option<String> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digits = digits.to_ascii_uppercase();
    match digits.len() {
        3 => Some(digits.chars().fold("#".to_owned(), |mut out, digit| {
            out.push(digit);
            out.push(digit);
            out
        })),
        6 => Some(format!("#{digits}")),
        _ => None,
    }
}

/// Resolves a stored bot color. Names and hex ignore case and outer spaces. Anything else is zinc.
pub fn resolve_bot_color(raw: &str) -> ResolvedBotColor {
    let trimmed = js_trim(raw);
    let name = trimmed.to_lowercase();
    let custom_hex = normalize_hex(trimmed);
    let named = BOT_PALETTE
        .iter()
        .find(|entry| entry.id == name || custom_hex.as_deref() == Some(entry.hex));
    let (palette_id, hex, source) = match (named, custom_hex) {
        (Some(entry), _) => (
            Some(entry.id.to_owned()),
            entry.hex.to_owned(),
            BotColorSource::Palette,
        ),
        (None, Some(hex)) => (None, hex, BotColorSource::Custom),
        (None, None) => (None, ZINC.hex.to_owned(), BotColorSource::Fallback),
    };
    ResolvedBotColor {
        neutral: name.is_empty()
            || palette_id.as_deref() == Some(ZINC.id)
            || hex == LEGACY_MAIN_HEX,
        foreground_hex: bot_color_foreground(&hex).to_owned(),
        palette_id,
        hex,
        source,
    }
}

/// Black or white, whichever has the higher WCAG contrast on `background_hex`.
pub fn bot_color_foreground(background_hex: &str) -> &'static str {
    let black = wcag_contrast_ratio("#000000", background_hex).unwrap_or(0.0);
    let white = wcag_contrast_ratio("#FFFFFF", background_hex).unwrap_or(0.0);
    if black >= white { "#000000" } else { "#FFFFFF" }
}
