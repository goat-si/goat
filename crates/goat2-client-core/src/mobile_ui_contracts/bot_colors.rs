// Parity-Pair: packages/bot-face/src/engine/colors.ts

use serde::{Deserialize, Serialize};

use super::wcag_contrast_ratio;
use crate::indexes::js_trim;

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

pub const ZINC: BotPaletteColor = color("zinc", "Zinc", "#18181B");

const LEGACY_MAIN_HEX: &str = "#0169CC";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotColorSource {
    Palette,
    Custom,
    #[default]
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedBotColor {
    pub palette_id: Option<String>,
    pub hex: String,
    pub foreground_hex: String,
    pub neutral: bool,
    pub source: BotColorSource,
}

impl Default for ResolvedBotColor {
    fn default() -> Self {
        resolve_bot_color("")
    }
}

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

pub fn bot_color_foreground(background_hex: &str) -> &'static str {
    let black = wcag_contrast_ratio("#000000", background_hex).unwrap_or(0.0);
    let white = wcag_contrast_ratio("#FFFFFF", background_hex).unwrap_or(0.0);
    if black >= white { "#000000" } else { "#FFFFFF" }
}
