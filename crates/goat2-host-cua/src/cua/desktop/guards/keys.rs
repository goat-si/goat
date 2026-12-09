//! Key and modifier canonicalization for the v1 desktop input guard.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::cua::js::js_trim;

fn canonical_modifier(name: &str) -> Option<&'static str> {
    match js_trim(name).to_lowercase().as_str() {
        "cmd" | "command" | "super" | "meta" | "win" => Some("cmd"),
        "shift" => Some("shift"),
        "option" | "alt" => Some("option"),
        "ctrl" | "control" => Some("ctrl"),
        "fn" => Some("fn"),
        _ => None,
    }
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
        _ => return compact,
    }
    .to_owned()
}

/// Canonicalize keys and modifiers as the v1 desktop input guard does.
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
    let trimmed = js_trim(raw);
    let mut name = trimmed;
    if trimmed.chars().count() > 1 && trimmed.contains('+') && !trimmed.ends_with('+') {
        let parts: Vec<_> = trimmed.split('+').collect();
        if parts[..parts.len() - 1]
            .iter()
            .all(|part| canonical_modifier(part).is_some())
        {
            for part in &parts[..parts.len() - 1] {
                if let Some(m) = canonical_modifier(part) {
                    modifiers.insert(m.to_owned());
                }
            }
            name = parts[parts.len() - 1];
        }
    }
    let character = keysym_character(name);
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
