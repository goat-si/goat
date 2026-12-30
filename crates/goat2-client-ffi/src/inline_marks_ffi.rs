//! Inline marks (`:mark[text]{rank=1 tone=good}`) for Swift and Kotlin: [goat2_client_core::inline_marks], so both
//! feeds read marks as the host does and paint them by one table. Synchronous and panic-contained: a failure reads as
//! text without marks.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::inline_marks as core;
use goat2_contracts::inline_marks::{
    InlineMarkRank, InlineMarkShape, InlineMarkTone, InlineMarksThemeConfig, feed,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiInlineMarkTone {
    Neutral,
    Good,
    Warn,
    Danger,
}

impl From<InlineMarkTone> for FfiInlineMarkTone {
    fn from(tone: InlineMarkTone) -> Self {
        match tone {
            InlineMarkTone::Neutral => Self::Neutral,
            InlineMarkTone::Good => Self::Good,
            InlineMarkTone::Warn => Self::Warn,
            InlineMarkTone::Danger => Self::Danger,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiInlineMarkShape {
    Highlighter,
    Plate,
    Band,
    Underline,
    Pill,
    None,
}

impl From<InlineMarkShape> for FfiInlineMarkShape {
    fn from(shape: InlineMarkShape) -> Self {
        match shape {
            InlineMarkShape::Highlighter => Self::Highlighter,
            InlineMarkShape::Plate => Self::Plate,
            InlineMarkShape::Band => Self::Band,
            InlineMarkShape::Underline => Self::Underline,
            InlineMarkShape::Pill => Self::Pill,
            InlineMarkShape::None => Self::None,
        }
    }
}

/// What a mark says about its text. Rank 1 is the conclusion, 2 a key point, 3 a supporting detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiInlineMark {
    pub rank: u8,
    pub tone: FfiInlineMarkTone,
}

/// A piece of [FfiInlineMarkedText::text]. The offsets count its UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInlineMarkSegment {
    pub text: String,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub mark: Option<FfiInlineMark>,
}

impl From<(InlineMarkRank, InlineMarkTone)> for FfiInlineMark {
    fn from((rank, tone): (InlineMarkRank, InlineMarkTone)) -> Self {
        Self {
            rank: rank.number(),
            tone: tone.into(),
        }
    }
}

/// A part of a parsed text that stays, by its UTF-8 bytes and its UTF-16 units there.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInlineMarkPiece {
    pub utf8_start: u32,
    pub utf8_end: u32,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub mark: Option<FfiInlineMark>,
}

/// What opens and closes marks around one part of a paragraph.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInlineMarkWrap {
    pub before: String,
    pub after: String,
}

/// A message without mark syntax. The segments cover all of it, in order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInlineMarkedText {
    pub text: String,
    pub segments: Vec<FfiInlineMarkSegment>,
}

/// How marks of one rank and tone look. Not painted is plain text. Colors are `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInlineMarkStyle {
    pub rank: u8,
    pub tone: FfiInlineMarkTone,
    pub painted: bool,
    pub shape: FfiInlineMarkShape,
    pub bold: bool,
    /// Points of the underline, the outline of a pill or the margin bar of a band. 0 draws none.
    pub line_width: u8,
    pub background: Option<String>,
    /// The text on the background. Absent keeps the color of the text around it.
    pub foreground: Option<String>,
    pub line: Option<String>,
}

/// The marks of a complete message.
#[uniffi::export]
pub fn parse_inline_marks(text: String) -> FfiInlineMarkedText {
    marked(text, core::parse_inline_marks)
}

/// The marks of a message that is still being written: syntax cut off at its end is held back.
#[uniffi::export]
pub fn parse_inline_marks_streaming(text: String) -> FfiInlineMarkedText {
    marked(text, core::parse_inline_marks_streaming)
}

/// A complete message without mark syntax, for copy, share and accessibility.
#[uniffi::export]
pub fn strip_inline_marks(text: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::strip_inline_marks(&text).into_owned()
    }))
    .unwrap_or(text)
}

/// [strip_inline_marks] for a feed: an excerpt may start inside a mark and end in one before its "…".
#[uniffi::export]
pub fn strip_feed_marks(text: String, excerpt: bool) -> String {
    contained(text, |text| feed::strip_feed_marks(text, excerpt))
}

/// The source of a message that is still being written, without the start of a mark at its end.
#[uniffi::export]
pub fn hold_back_unfinished_mark(text: String) -> String {
    contained(text, feed::hold_back_unfinished_mark)
}

/// The source for the Markdown parser, with U+0001 for each backslash that [parsed_mark_pieces] needs.
#[uniffi::export]
pub fn keep_mark_escapes(text: String) -> String {
    contained(text, feed::keep_mark_escapes)
}

/// Code or a formula of the Markdown parser with those backslashes back.
#[uniffi::export]
pub fn restore_mark_escapes(text: String) -> String {
    contained(text, feed::restore_mark_escapes)
}

/// What stays of parsed text and the marks on it. U+0000 stands for code, a formula or a link. None without mark syntax.
#[uniffi::export]
pub fn parsed_mark_pieces(text: String) -> Option<Vec<FfiInlineMarkPiece>> {
    let pieces = catch_unwind(AssertUnwindSafe(|| feed::parsed_mark_pieces(&text))).ok()??;
    Some(
        pieces
            .into_iter()
            .map(|piece| FfiInlineMarkPiece {
                utf8_start: units(piece.bytes.start),
                utf8_end: units(piece.bytes.end),
                utf16_start: units(piece.utf16.start),
                utf16_end: units(piece.utf16.end),
                mark: piece.mark.map(Into::into),
            })
            .collect(),
    )
}

/// What goes around the texts between the images of a paragraph, so each has whole marks. None when they nest too deep.
#[uniffi::export]
pub fn wrap_marks_around_parts(parts: Vec<String>, parsed: bool) -> Option<Vec<FfiInlineMarkWrap>> {
    let wraps = catch_unwind(AssertUnwindSafe(|| {
        feed::wrap_marks_around_parts(&parts, parsed)
    }))
    .ok()??;
    Some(
        wraps
            .into_iter()
            .map(|wrap| FfiInlineMarkWrap {
                before: wrap.before,
                after: wrap.after,
            })
            .collect(),
    )
}

/// The style of every rank and tone, rank by rank (1, 2, 3 with neutral, good, warn, danger). `marks_json` is the `marks`
/// of the theme, `variant_marks_json` the one of its variant for the appearance on screen. JSON that cannot be read counts
/// as absent. Resolve once per theme and keep the result.
#[uniffi::export]
pub fn resolve_mark_palette(
    marks_json: Option<String>,
    variant_marks_json: Option<String>,
    dark: bool,
) -> Vec<FfiInlineMarkStyle> {
    catch_unwind(AssertUnwindSafe(|| {
        let config = |json: Option<String>| {
            json.and_then(|json| serde_json::from_str::<InlineMarksThemeConfig>(&json).ok())
        };
        let (theme, variant) = (config(marks_json), config(variant_marks_json));
        core::resolve_mark_palette(theme.as_ref(), variant.as_ref(), dark)
            .into_iter()
            .map(|style| FfiInlineMarkStyle {
                rank: style.rank.number(),
                tone: style.tone.into(),
                painted: style.painted,
                shape: style.shape.into(),
                bold: style.bold,
                line_width: style.line_width,
                background: style.background,
                foreground: style.foreground,
                line: style.line,
            })
            .collect()
    }))
    .unwrap_or_default()
}

fn contained(text: String, read: impl Fn(&str) -> Cow<'_, str>) -> String {
    catch_unwind(AssertUnwindSafe(|| read(&text).into_owned())).unwrap_or(text)
}

fn marked(text: String, parse: fn(&str) -> core::InlineMarkedText<'_>) -> FfiInlineMarkedText {
    let read = catch_unwind(AssertUnwindSafe(|| {
        let marked = parse(&text);
        let segments = core::inline_mark_segments(&marked)
            .into_iter()
            .map(|segment| FfiInlineMarkSegment {
                text: segment.text.to_owned(),
                utf16_start: units(segment.utf16_start),
                utf16_end: units(segment.utf16_end),
                mark: segment.mark.map(|mark| FfiInlineMark {
                    rank: mark.rank.number(),
                    tone: mark.tone.into(),
                }),
            })
            .collect();
        FfiInlineMarkedText {
            text: marked.text.into_owned(),
            segments,
        }
    }));
    read.unwrap_or_else(|_| FfiInlineMarkedText {
        segments: vec![FfiInlineMarkSegment {
            utf16_start: 0,
            utf16_end: units(text.encode_utf16().count()),
            text: text.clone(),
            mark: None,
        }],
        text,
    })
}

fn units(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_crosses_as_segments_of_its_plain_text() {
        let read = parse_inline_marks("🎉 :mark[좋아]{rank=1 tone=good}.".into());
        assert_eq!(read.text, "🎉 좋아.");
        let marks: Vec<_> = read
            .segments
            .iter()
            .map(|s| (s.text.as_str(), s.utf16_start, s.utf16_end, s.mark))
            .collect();
        let good = FfiInlineMark {
            rank: 1,
            tone: FfiInlineMarkTone::Good,
        };
        assert_eq!(
            marks,
            [
                ("🎉 ", 0, 3, None),
                ("좋아", 3, 5, Some(good)),
                (".", 5, 6, None)
            ]
        );
        assert_eq!(parse_inline_marks_streaming("a :ma".into()).text, "a ");
        assert_eq!(strip_inline_marks(":mark[a]{rank=3} b".into()), "a b");
        assert_eq!(parse_inline_marks(String::new()).segments, []);
    }

    #[test]
    fn a_palette_has_twelve_styles_and_ignores_json_it_cannot_read() {
        let on = resolve_mark_palette(Some(r#"{"shape":"band"}"#.into()), None, true);
        assert_eq!(on.len(), 12);
        assert!(on[0].painted && on[0].shape == FfiInlineMarkShape::Band);
        for unread in [
            None,
            Some("{".to_owned()),
            Some(r#"{"shape":"glow"}"#.into()),
        ] {
            let off = resolve_mark_palette(unread, None, true);
            assert!(off.len() == 12 && off.iter().all(|style| !style.painted));
        }
    }
}
