//! Keys of the terminal's key bar and the text size a pinch leads to. Both phone apps ask here, so they show the same
//! keys in the same order and answer the same gesture with the same size.

/// Smallest text size of the terminal, in points.
pub const MIN_TERMINAL_FONT_PT: f64 = 6.0;
/// Largest text size of the terminal, in points.
pub const MAX_TERMINAL_FONT_PT: f64 = 14.0;
/// Sizes are kept in steps of this many points.
pub const TERMINAL_FONT_STEP_PT: f64 = 0.5;

/// One key of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalBarKey {
    /// Stable name. The apps choose the label for it.
    pub id: &'static str,
    /// What the key sends. `None` for a key that acts in the app, such as a modifier or paste.
    pub bytes: Option<&'static str>,
}

const fn sends(id: &'static str, bytes: &'static str) -> TerminalBarKey {
    TerminalBarKey {
        id,
        bytes: Some(bytes),
    }
}

const fn acts(id: &'static str) -> TerminalBarKey {
    TerminalBarKey { id, bytes: None }
}

const BEFORE_MODIFIERS: [TerminalBarKey; 5] = [
    sends("up", "\u{1b}[A"),
    sends("down", "\u{1b}[B"),
    sends("left", "\u{1b}[D"),
    sends("right", "\u{1b}[C"),
    sends("escape", "\u{1b}"),
];

const AFTER_MODIFIERS: [TerminalBarKey; 16] = [
    sends("tab", "\t"),
    sends("ctrl_c", "\u{3}"),
    acts("paste"),
    acts("clear"),
    sends("tilde", "~"),
    sends("pipe", "|"),
    sends("slash", "/"),
    sends("dash", "-"),
    sends("home", "\u{1b}[H"),
    sends("end", "\u{1b}[F"),
    sends("page_up", "\u{1b}[5~"),
    sends("page_down", "\u{1b}[6~"),
    sends("shift_tab", "\u{1b}[Z"),
    sends("shift_left", "\u{1b}[1;2D"),
    acts("compose"),
    acts("browse"),
];

/// The keys of the bar from left to right. A Mac has Command in front of Control, every other computer Alt behind it.
pub fn terminal_key_bar(is_mac: bool) -> Vec<TerminalBarKey> {
    let modifiers = if is_mac {
        [acts("cmd"), acts("ctrl")]
    } else {
        [acts("ctrl"), acts("alt")]
    };
    [&BEFORE_MODIFIERS[..], &modifiers[..], &AFTER_MODIFIERS[..]].concat()
}

/// The text size after a pinch that began at `start_pt` and spread the fingers by `scale`. A scale that is not a positive
/// number changes nothing.
pub fn terminal_pinch_font_size(start_pt: f64, scale: f64) -> f64 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let snapped = (start_pt * scale / TERMINAL_FONT_STEP_PT).round() * TERMINAL_FONT_STEP_PT;
    if snapped.is_nan() {
        return MIN_TERMINAL_FONT_PT;
    }
    snapped.clamp(MIN_TERMINAL_FONT_PT, MAX_TERMINAL_FONT_PT)
}
