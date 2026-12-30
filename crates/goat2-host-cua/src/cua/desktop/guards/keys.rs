//! Key and modifier canonicalization for the v1 desktop input guard.

use std::collections::HashSet;

use serde_json::{Map, Value};
use unicode_general_category::{GeneralCategory, get_general_category};

use crate::cua::js::js_trim;

/// A key named by one control character means that key (the driver presses it).
fn control_key(c: char) -> Option<&'static str> {
    match c {
        '\r' | '\n' => Some("enter"),
        '\t' => Some("tab"),
        '\u{8}' => Some("backspace"),
        '\u{1b}' => Some("escape"),
        '\u{7f}' => Some("delete"),
        _ => None,
    }
}

/// One key or modifier token as the guard matches it: Unicode control (Cc) and format (Cf)
/// characters are invisible, so a zero-width or bidi mark cannot make a chord look different
/// from the one the driver presses. A token that is a single control key keeps its meaning.
fn clean_key_token(raw: &str) -> String {
    let mut chars = raw.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && let Some(name) = control_key(c)
    {
        return name.to_owned();
    }
    let visible: String = raw
        .chars()
        .filter(|c| {
            !matches!(
                get_general_category(*c),
                GeneralCategory::Control | GeneralCategory::Format
            )
        })
        .collect();
    let trimmed = js_trim(&visible);
    if trimmed.is_empty() && !visible.is_empty() {
        // Only spaces were left: the Space key, as a bare " " is.
        " ".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn modifier_family(token: &str) -> Option<&'static str> {
    match token {
        "cmd" | "command" | "super" | "meta" | "win" | "windows" | "mod4" | "logo" => Some("cmd"),
        "shift" => Some("shift"),
        "option" | "opt" | "alt" | "menu" | "mod1" => Some("option"),
        "ctrl" | "control" => Some("ctrl"),
        "fn" => Some("fn"),
        _ => None,
    }
}

/// Every modifier spelling the driver accepts, side-specific ones included (`lcmd`, `rctrl`,
/// `left_alt`, `Control_L`, `RightMeta`): a spelling the guard did not know was dropped here
/// while the driver still held the key down.
fn canonical_modifier(name: &str) -> Option<&'static str> {
    let token = clean_key_token(name)
        .to_lowercase()
        .replace(['-', ' '], "_");
    modifier_family(&token).or_else(|| {
        token
            .strip_suffix("_l")
            .or_else(|| token.strip_suffix("_r"))
            .or_else(|| {
                ["left_", "right_", "left", "right", "l_", "r_", "l", "r"]
                    .iter()
                    .find_map(|side| token.strip_prefix(side))
            })
            .and_then(modifier_family)
    })
}

/// The key a numeric keysym names (`keysym:0xff15`, `0xFF15`, `U+0071`, `U0071`), which the
/// Linux drivers press as written, so `keysym:0x71` with cmd is cmd+q to the guard as well.
fn numeric_keysym(token: &str) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    let value = if let Some(hex) = lower
        .strip_prefix("keysym:0x")
        .or_else(|| lower.strip_prefix("0x"))
    {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        let hex = lower
            .strip_prefix("u+")
            .or_else(|| lower.strip_prefix('u'))
            .filter(|hex| {
                (4..=6).contains(&hex.len()) && hex.chars().all(|c| c.is_ascii_hexdigit())
            })?;
        0x0100_0000 + u32::from_str_radix(hex, 16).ok()?
    };
    let named = match value {
        0x0020 => "space",
        0xff08 => "backspace",
        0xff09 => "tab",
        0xff0d | 0xff8d => "enter",
        0xff13 => "pause",
        0xff15 => "sysrq",
        0xff1b => "escape",
        0xff61 => "print",
        0xff9f => "kpdelete",
        0xffff => "delete",
        0xfed5 => "terminateserver",
        0x1008_ff2a => "power",
        0x1008_ff10 | 0x1008_ff2f | 0x1008_ffa7 | 0x1008_ffa8 => "sleep",
        0x1008_ff2d => "screensaver",
        0x1008_ff61 => "logoff",
        0xffbe..=0xffe0 => return Some(format!("f{}", value - 0xffbd)),
        0x1008_fe01..=0x1008_fe0c => return Some(format!("xf86switchvt{}", value - 0x1008_fe00)),
        0x21..=0x7e | 0xa0..=0xff => {
            return char::from_u32(value).map(|c| c.to_lowercase().collect());
        }
        // Unicode keysyms name a character: a space or control character names its key.
        0x0100_0000..=0x0110_ffff => {
            let c = char::from_u32(value - 0x0100_0000)?;
            return Some(match (c, control_key(c)) {
                (_, Some(name)) => name.to_owned(),
                (' ', None) => "space".to_owned(),
                (c, None) => c.to_lowercase().collect(),
            });
        }
        _ => return None,
    };
    Some(named.to_owned())
}

fn keysym_character(key: &str) -> String {
    let lower = js_trim(key).to_lowercase();
    let named = [
        ("exclam", "!"),
        ("at", "@"),
        ("numbersign", "#"),
        ("dollar", "$"),
        ("percent", "%"),
        ("asciicircum", "^"),
        ("ampersand", "&"),
        ("asterisk", "*"),
        ("parenleft", "("),
        ("parenright", ")"),
        ("underscore", "_"),
        ("plus", "+"),
        ("braceleft", "{"),
        ("braceright", "}"),
        ("bar", "|"),
        ("colon", ":"),
        ("quotedbl", "\""),
        ("less", "<"),
        ("greater", ">"),
        ("question", "?"),
        ("asciitilde", "~"),
        ("minus", "-"),
        ("equal", "="),
        ("bracketleft", "["),
        ("bracketright", "]"),
        ("backslash", "\\"),
        ("semicolon", ";"),
        ("apostrophe", "'"),
        ("comma", ","),
        ("period", "."),
        ("slash", "/"),
        ("grave", "`"),
    ];
    named
        .iter()
        .find(|(name, _)| *name == lower)
        .map_or_else(|| key.to_owned(), |(_, value)| (*value).to_owned())
}

fn canonical_key_name(key: &str) -> String {
    if key == "\r" || key == "\n" {
        return "enter".into();
    }
    if key == " " {
        return "space".into();
    }
    let lower = js_trim(key).to_lowercase();
    if lower.chars().count() < 2 {
        return lower;
    }
    let compact = lower.replace([' ', '_', '-'], "");
    match compact.as_str() {
        "pgdn" | "pgdown" | "next" => "pagedown",
        "pgup" | "prior" => "pageup",
        "arrowleft" | "leftarrow" => "left",
        "arrowright" | "rightarrow" => "right",
        "arrowup" | "uparrow" => "up",
        "arrowdown" | "downarrow" => "down",
        "forwarddelete" | "fwddelete" | "deleteforward" => "forward_delete",
        "bksp" => "backspace",
        "escape" | "esc" => "escape",
        "return" | "enter" | "kpenter" | "numpadenter" | "keypadenter" => "enter",
        "sysrq" | "sysreq" | "sysrequest" => "sysrq",
        "printscreen" | "prtsc" | "prtscr" | "prtscn" | "printscrn" | "snapshot" => "print",
        "xf86poweroff" | "poweroff" => "power",
        "xf86sleep" | "xf86suspend" | "xf86hibernate" | "xf86standby" | "suspend" | "hibernate"
        | "standby" => "sleep",
        "xf86logoff" | "logout" => "logoff",
        "xf86screensaver" => "screensaver",
        _ => return compact,
    }
    .to_owned()
}

/// Whether an input presses or holds the cmd key, which is the Windows key on Windows. A driver call
/// names held keys modifiers for a key press and modifier for the pointer.
pub(crate) fn names_cmd_key(input: &Map<String, Value>) -> bool {
    let cmd = |name: &str| canonical_modifier(name) == Some("cmd");
    let held = ["modifiers", "modifier"].map(|list| input.get(list).and_then(Value::as_array));
    let key = input.get("key").and_then(Value::as_str).unwrap_or("");
    key.split('+').any(cmd)
        || held
            .into_iter()
            .flatten()
            .flatten()
            .any(|name| name.as_str().is_some_and(cmd))
}

/// Canonicalize keys and modifiers as the v1 desktop input guard does, after removing hidden
/// characters and resolving numeric keysyms and every driver modifier spelling.
pub fn resolve_key_press(args: &Map<String, Value>) -> (String, HashSet<String>) {
    let mut modifiers = HashSet::new();
    let raw_list = args
        .get("modifiers")
        .and_then(Value::as_array)
        .or_else(|| args.get("modifier").and_then(Value::as_array));
    if let Some(list) = raw_list {
        for item in list {
            if let Some(m) = item.as_str().and_then(canonical_modifier) {
                modifiers.insert(m.to_owned());
            }
        }
    }
    let raw = args.get("key").and_then(Value::as_str).unwrap_or("");
    if raw == "\r" || raw == "\n" {
        return ("enter".into(), modifiers);
    }
    if raw == " " {
        return ("space".into(), modifiers);
    }
    // Split a driver chord (`ctrl+alt+delete`) before cleaning each part, so a control character
    // that names the final key (`ctrl+alt+\u{7f}`) is read as that key.
    let mut name = clean_key_token(raw);
    let parts: Vec<&str> = raw.split('+').collect();
    if let Some((last, chord)) = parts.split_last()
        && !chord.is_empty()
    {
        let key = clean_key_token(last);
        if !key.is_empty() && chord.iter().all(|part| canonical_modifier(part).is_some()) {
            modifiers.extend(
                chord
                    .iter()
                    .filter_map(|part| canonical_modifier(part))
                    .map(str::to_owned),
            );
            name = key;
        }
    }
    let name = numeric_keysym(&name).unwrap_or(name);
    let character = keysym_character(&name);
    let shifted = [
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
        ('~', '`'),
    ];
    if let Some((_, base)) = shifted
        .iter()
        .find(|(symbol, _)| character == symbol.to_string())
    {
        modifiers.insert("shift".into());
        return (canonical_key_name(&base.to_string()), modifiers);
    }
    (canonical_key_name(&character), modifiers)
}
