//! Key definitions for `Input.dispatchKeyEvent` (the subset of US-keyboard keys agents press) and
//! the CDP modifier bitmask.

/// One key: its `key` value, physical `code`, Windows virtual key code and typed text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyDef {
    pub(crate) key: String,
    pub(crate) code: String,
    pub(crate) key_code: u32,
    pub(crate) text: Option<String>,
}

fn named(key: &str, code: &str, key_code: u32, text: Option<&str>) -> KeyDef {
    KeyDef {
        key: key.to_owned(),
        code: code.to_owned(),
        key_code,
        text: text.map(str::to_owned),
    }
}

/// The definition of a key name (`Enter`, `ArrowLeft`, `F5`, `a`, `7`, `?`), or None.
pub(crate) fn key_def(key: &str) -> Option<KeyDef> {
    let def = match key {
        "Enter" => named("Enter", "Enter", 13, Some("\r")),
        "Tab" => named("Tab", "Tab", 9, None),
        "Escape" => named("Escape", "Escape", 27, None),
        "Backspace" => named("Backspace", "Backspace", 8, None),
        "Delete" => named("Delete", "Delete", 46, None),
        "Insert" => named("Insert", "Insert", 45, None),
        " " | "Space" => named(" ", "Space", 32, Some(" ")),
        "ArrowLeft" => named("ArrowLeft", "ArrowLeft", 37, None),
        "ArrowUp" => named("ArrowUp", "ArrowUp", 38, None),
        "ArrowRight" => named("ArrowRight", "ArrowRight", 39, None),
        "ArrowDown" => named("ArrowDown", "ArrowDown", 40, None),
        "Home" => named("Home", "Home", 36, None),
        "End" => named("End", "End", 35, None),
        "PageUp" => named("PageUp", "PageUp", 33, None),
        "PageDown" => named("PageDown", "PageDown", 34, None),
        "Shift" => named("Shift", "ShiftLeft", 16, None),
        "Control" => named("Control", "ControlLeft", 17, None),
        "Alt" => named("Alt", "AltLeft", 18, None),
        "Meta" => named("Meta", "MetaLeft", 91, None),
        _ => {
            if let Some(n) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
                && (1..=12).contains(&n)
            {
                return Some(named(key, key, 111 + n, None));
            }
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            return printable(c);
        }
    };
    Some(def)
}

fn printable(c: char) -> Option<KeyDef> {
    let text = Some(c.to_string());
    if c.is_ascii_alphabetic() {
        let upper = c.to_ascii_uppercase();
        return Some(KeyDef {
            key: c.to_string(),
            code: format!("Key{upper}"),
            key_code: u32::from(upper),
            text,
        });
    }
    if c.is_ascii_digit() {
        return Some(KeyDef {
            key: c.to_string(),
            code: format!("Digit{c}"),
            key_code: u32::from(c),
            text,
        });
    }
    let (code, key_code) = match c {
        '-' | '_' => ("Minus", 189),
        '=' | '+' => ("Equal", 187),
        '[' | '{' => ("BracketLeft", 219),
        ']' | '}' => ("BracketRight", 221),
        '\\' | '|' => ("Backslash", 220),
        ';' | ':' => ("Semicolon", 186),
        '\'' | '"' => ("Quote", 222),
        ',' | '<' => ("Comma", 188),
        '.' | '>' => ("Period", 190),
        '/' | '?' => ("Slash", 191),
        '\u{60}' | '~' => ("Backquote", 192),
        '!' => ("Digit1", 49),
        '@' => ("Digit2", 50),
        '#' => ("Digit3", 51),
        '$' => ("Digit4", 52),
        '%' => ("Digit5", 53),
        '^' => ("Digit6", 54),
        '&' => ("Digit7", 55),
        '*' => ("Digit8", 56),
        '(' => ("Digit9", 57),
        ')' => ("Digit0", 48),
        // Any other single character: typed text with no physical key.
        _ => ("", 0),
    };
    Some(KeyDef {
        key: c.to_string(),
        code: code.to_owned(),
        key_code,
        text,
    })
}

/// The CDP modifier bitmask (Alt=1, Ctrl=2, Meta=4, Shift=8) of the request's modifier names.
pub(crate) fn modifier_mask(modifiers: &[String]) -> i64 {
    modifiers.iter().fold(0, |mask, m| {
        mask | match m.as_str() {
            "alt" => 1,
            "ctrl" => 2,
            "meta" => 4,
            "shift" => 8,
            _ => 0,
        }
    })
}

/// The key name a modifier is pressed as.
pub(crate) fn modifier_key(modifier: &str) -> Option<&'static str> {
    match modifier {
        "alt" => Some("Alt"),
        "ctrl" => Some("Control"),
        "meta" => Some("Meta"),
        "shift" => Some("Shift"),
        _ => None,
    }
}

/// The editing command of a Ctrl or Meta chord. Chromium runs a synthesized shortcut by its command: the
/// key alone does nothing where the platform binds the chord outside the page (Cmd on macOS).
pub(crate) fn editing_command(key: &str, mask: i64) -> Option<&'static str> {
    let (alt, ctrl, meta, shift) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0);
    if alt || ctrl == meta {
        return None;
    }
    match (key.to_ascii_lowercase().as_str(), shift) {
        ("a", false) => Some("selectAll"),
        ("c", false) => Some("copy"),
        ("x", false) => Some("cut"),
        ("v", false) => Some("paste"),
        ("z", false) => Some("undo"),
        ("z", true) | ("y", false) => Some("redo"),
        _ => None,
    }
}
