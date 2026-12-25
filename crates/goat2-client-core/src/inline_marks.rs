//! Inline marks (`:mark[text]{rank=1 tone=good}`) for native feeds: the text cut into marked and plain segments, and the
//! style a theme gives each rank and tone. The scanner is the host's own ([goat2_contracts::inline_marks]).

use goat2_contracts::inline_marks::{
    InlineMarkColor, InlineMarkRank, InlineMarkShape, InlineMarkTone, InlineMarksThemeConfig,
};
pub use goat2_contracts::inline_marks::{
    InlineMarkSpan, InlineMarkedText, parse_inline_marks, parse_inline_marks_streaming,
    strip_inline_marks,
};
use serde::Serialize;

/// What a mark says about its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineMark {
    pub rank: InlineMarkRank,
    pub tone: InlineMarkTone,
}

/// A piece of the message without mark syntax. The offsets count UTF-16 units of that message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineMarkSegment<'a> {
    pub text: &'a str,
    pub utf16_start: usize,
    pub utf16_end: usize,
    pub mark: Option<InlineMark>,
}

/// All of the message, in order: the marks and the plain text between them.
pub fn inline_mark_segments<'a>(marked: &'a InlineMarkedText<'_>) -> Vec<InlineMarkSegment<'a>> {
    let mut segments = Vec::with_capacity(marked.marks.len() * 2 + 1);
    let (mut at, mut utf16_at) = (0, 0);
    let mut push = |end: usize, utf16_end: usize, mark: Option<InlineMark>| {
        if at < end {
            segments.push(InlineMarkSegment {
                text: &marked.text[at..end],
                utf16_start: utf16_at,
                utf16_end,
                mark,
            });
        }
        (at, utf16_at) = (end, utf16_end);
    };
    let (mut last, mut utf16_last) = (0, 0);
    for span in &marked.marks {
        push(span.start, span.utf16_start, None);
        let mark = InlineMark {
            rank: span.rank,
            tone: span.tone,
        };
        push(span.end, span.utf16_end, Some(mark));
        (last, utf16_last) = (span.end, span.utf16_end);
    }
    utf16_last += marked.text[last..].encode_utf16().count();
    push(marked.text.len(), utf16_last, None);
    segments
}

/// How marks of one rank and tone look. Not painted is plain text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineMarkStyle {
    pub rank: InlineMarkRank,
    pub tone: InlineMarkTone,
    pub painted: bool,
    pub shape: InlineMarkShape,
    pub bold: bool,
    /// Points of the underline, the outline of a pill or the margin bar of a band. 0 draws none.
    pub line_width: u8,
    pub background: Option<String>,
    /// The text on the background. None keeps the color of the text around it.
    pub foreground: Option<String>,
    pub line: Option<String>,
}

/// The style of every rank and tone, rank by rank. `variant` is the `marks` of the theme's variant for the appearance
/// on screen: what it sets wins, color by color. Without either nothing is painted.
pub fn resolve_mark_palette(
    theme: Option<&InlineMarksThemeConfig>,
    variant: Option<&InlineMarksThemeConfig>,
    dark: bool,
) -> Vec<InlineMarkStyle> {
    // The winning config first.
    let configs: Vec<&InlineMarksThemeConfig> = [variant, theme].into_iter().flatten().collect();
    InlineMarkRank::ALL
        .into_iter()
        .flat_map(|rank| InlineMarkTone::ALL.map(|tone| style(&configs, rank, tone, dark)))
        .collect()
}

fn style(
    configs: &[&InlineMarksThemeConfig],
    rank: InlineMarkRank,
    tone: InlineMarkTone,
    dark: bool,
) -> InlineMarkStyle {
    let mut style = InlineMarkStyle {
        rank,
        tone,
        painted: false,
        shape: InlineMarkShape::None,
        bold: false,
        line_width: 0,
        background: None,
        foreground: None,
        line: None,
    };
    let intensity = configs.iter().find_map(|c| c.intensity).unwrap_or_default();
    let theme_shape = configs
        .iter()
        .find_map(|c| c.shape)
        .unwrap_or(InlineMarkShape::Highlighter);
    if configs.is_empty() || theme_shape == InlineMarkShape::None || !intensity.paints(rank) {
        return style;
    }
    style.painted = true;
    // Only the conclusion takes the theme's shape, so nothing outshines it.
    (style.shape, style.bold, style.line_width) = match rank {
        InlineMarkRank::Conclusion => (theme_shape, true, conclusion_line_width(theme_shape)),
        InlineMarkRank::KeyPoint => (InlineMarkShape::Underline, true, 2),
        InlineMarkRank::Detail => (InlineMarkShape::Underline, false, 1),
    };
    let color = color(configs, rank, tone, dark);
    if style.line_width > 0 {
        style.line = Some(color.clone());
    }
    if style.shape != InlineMarkShape::Underline {
        style.foreground = ink_on(&color).map(str::to_owned);
        style.background = Some(color);
    }
    style
}

fn conclusion_line_width(shape: InlineMarkShape) -> u8 {
    match shape {
        InlineMarkShape::Highlighter | InlineMarkShape::Plate | InlineMarkShape::None => 0,
        InlineMarkShape::Pill => 1,
        InlineMarkShape::Band | InlineMarkShape::Underline => 3,
    }
}

/// A tone other than neutral keeps its own color at every rank, because it carries the warning.
fn color(
    configs: &[&InlineMarksThemeConfig],
    rank: InlineMarkRank,
    tone: InlineMarkTone,
    dark: bool,
) -> String {
    let of_tone = || {
        let mut tones = configs.iter().filter_map(|c| c.tones.as_ref());
        tones.find_map(|tones| tones.get(tone))
    };
    let of_rank = || {
        let mut ranks = configs.iter().filter_map(|c| c.ranks.as_ref());
        ranks.find_map(|ranks| ranks.get(rank))
    };
    let set = match tone {
        InlineMarkTone::Neutral => of_rank().or_else(of_tone),
        _ => of_tone(),
    };
    set.map_or(built_in_color(tone, dark), InlineMarkColor::as_str)
        .to_owned()
}

fn built_in_color(tone: InlineMarkTone, dark: bool) -> &'static str {
    match (tone, dark) {
        (InlineMarkTone::Neutral, false) => "#b45309",
        (InlineMarkTone::Good, false) => "#15803d",
        (InlineMarkTone::Warn, false) => "#c2410c",
        (InlineMarkTone::Danger, false) => "#b91c1c",
        (InlineMarkTone::Neutral, true) => "#fbbf24",
        (InlineMarkTone::Good, true) => "#4ade80",
        (InlineMarkTone::Warn, true) => "#fb923c",
        (InlineMarkTone::Danger, true) => "#f87171",
    }
}

const DARK_INK: &str = "#111111";
const LIGHT_INK: &str = "#ffffff";

/// The ink that contrasts more with an opaque `#rrggbb` fill (WCAG 2.2). None for a see-through one, whose real color
/// depends on what is behind it.
fn ink_on(fill: &str) -> Option<&'static str> {
    let fill = match fill.len() {
        7 => luminance(fill)?,
        _ => return None,
    };
    let contrast = |ink: &str| {
        let ink = luminance(ink)?;
        Some((fill.max(ink) + 0.05) / (fill.min(ink) + 0.05))
    };
    Some(if contrast(DARK_INK)? >= contrast(LIGHT_INK)? {
        DARK_INK
    } else {
        LIGHT_INK
    })
}

fn luminance(color: &str) -> Option<f64> {
    let channel = |at: usize| {
        let byte = u8::from_str_radix(color.get(at..at + 2)?, 16).ok()?;
        let value = f64::from(byte) / 255.0;
        Some(if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        })
    };
    Some(0.2126 * channel(1)? + 0.7152 * channel(3)? + 0.0722 * channel(5)?)
}
