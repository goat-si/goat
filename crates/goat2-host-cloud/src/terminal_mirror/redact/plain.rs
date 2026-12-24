//! Terminal output without its escape sequences.

/// The text, and the addresses of its OSC 8 links.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Plain {
    pub(super) text: String,
    pub(super) links: Vec<String>,
    /// The cursor was moved between two characters, or cells were shifted: nobody can tell from the text alone what stands
    /// beside what on the screen.
    pub(super) moved: bool,
}

/// Characters that show nothing: Unicode's `Default_Ignorable_Code_Point`, the empty braille cell, the line and paragraph
/// separators, the annotation marks and the noncharacters. A command or a secret with one inside looks whole to a person and is not.
fn shows_nothing(c: char) -> bool {
    matches!(
        u32::from(c),
        0x00AD | 0x034F | 0x061C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F
            | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0x2800 | 0x3164
            | 0xFDD0..=0xFDEF | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF
    )
}

/// Whether `c` after `before` hides something. The emoji style and the joiner are part of a picture when they follow one.
fn is_invisible(before: Option<char>, c: char) -> bool {
    let in_picture = matches!(c, '\u{FE0F}' | '\u{200D}')
        && before.is_some_and(|before| {
            matches!(u32::from(before), 0x2190..=0x27BF | 0x2900..=0x2BFF | 0x1F000..=0x1FAFF | 0xFE0F)
        });
    shows_nothing(c) && !in_picture
}

/// Whether the text holds characters that make it look like something else.
pub(super) fn is_disguised(raw: &str) -> bool {
    let mut before = None;
    raw.chars().any(|c| {
        let hides = (c.is_control() && !matches!(c, '\n' | '\t'))
            // Looks like a space, and a shell does not take it for one.
            || (c.is_whitespace() && !c.is_ascii())
            || is_invisible(before, c);
        before = Some(c);
        hides
    })
}

#[derive(Clone, Copy)]
enum State {
    Text,
    Escape,
    /// After an escape's intermediate characters.
    Intermediate,
    Csi,
    /// OSC, DCS, SOS, PM or APC.
    Str {
        osc: bool,
    },
}

/// Drops escape sequences, control characters and invisible characters. An escape inside a sequence starts a new one, as in a
/// terminal. A sequence that is cut off at the end is dropped with everything after its start.
pub(super) fn parse(raw: &str) -> Plain {
    let mut out = Plain::default();
    let mut state = State::Text;
    let mut body = String::new();
    let mut moves = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let starts = match c {
            '\x1b' => Some(State::Escape),
            '\u{9b}' => Some(State::Csi),
            '\u{9d}' => Some(State::Str { osc: true }),
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => Some(State::Str { osc: false }),
            _ => None,
        };
        if let State::Str { osc } = state
            && (starts.is_some() || matches!(c, '\x07' | '\u{9c}'))
        {
            // OSC 8 ; parameters ; address
            if osc
                && let Some((_, link)) = body
                    .strip_prefix("8;")
                    .and_then(|rest| rest.split_once(';'))
                && !link.is_empty()
            {
                out.links.push(link.to_owned());
            }
            body.clear();
            state = State::Text;
            if starts.is_none() {
                continue;
            }
        }
        if let Some(started) = starts {
            state = started;
            continue;
        }
        if matches!(c, '\x18' | '\x1a') {
            state = State::Text;
            continue;
        }
        state = match state {
            State::Text => {
                match c {
                    // A bare return starts the row again: what follows is another row of text.
                    '\r' if chars.peek() == Some(&'\n') => {}
                    '\r' | '\n' | '\u{2028}' | '\u{2029}' => out.text.push('\n'),
                    '\t' => out.text.push(c),
                    '\x08' => moves = !out.text.is_empty(),
                    c if c.is_control() || is_invisible(out.text.chars().next_back(), c) => {}
                    c => {
                        out.moved |= moves;
                        out.text.push(c);
                    }
                }
                State::Text
            }
            State::Escape => match c {
                '[' => State::Csi,
                ']' => State::Str { osc: true },
                'P' | 'X' | '^' | '_' => State::Str { osc: false },
                ' '..='/' => State::Intermediate,
                _ => {
                    moves |= matches!(c, 'D' | 'E' | 'M' | '8' | 'c') && !out.text.is_empty();
                    State::Text
                }
            },
            State::Intermediate => match c {
                ' '..='/' => State::Intermediate,
                _ => State::Text,
            },
            State::Csi => match c {
                '\x40'..='\x7e' => {
                    // Colors, erasing, modes and reports leave the text in its order.
                    let keeps_order = matches!(
                        c,
                        'm' | 'K' | 'J' | 'h' | 'l' | 'n' | 'c' | 'p' | 'q' | 's' | 't'
                    );
                    moves |= !keeps_order && !out.text.is_empty();
                    State::Text
                }
                _ => State::Csi,
            },
            State::Str { osc } => {
                body.push(c);
                State::Str { osc }
            }
        };
    }
    out
}
