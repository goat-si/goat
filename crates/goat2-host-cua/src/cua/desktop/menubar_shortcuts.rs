//! macOS Menubar AX shortcut decoding, per-window caching, and destructive shortcut guard matching.
//!
//! Uses public macOS `AXMenuItemCmdModifiers` bitmask semantics:
//! - Bit 0 (1): `shift`
//! - Bit 1 (2): `option`
//! - Bit 2 (4): `ctrl`
//! - Bit 3 (8): `kAXMenuItemModifierNoCommand` (INVERTED: Command is present whenever bit 3 is 0!)
//!
//! Cached per `BoundWindow` from the TCC-granted macOS helper so synchronous input guards
//! (`guards::shortcuts`) never perform live AX IPC on the keystroke hot path.

use std::collections::{BTreeSet, HashMap};

use serde_json::{Map, Value, json};

use super::guards::shortcuts::{HostOs, destructive_action_on};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenubarShortcut {
    pub path: Vec<String>,
    pub title: String,
    pub shortcut: Option<String>,
    pub modifiers: Vec<String>,
    pub key: Option<String>,
    pub enabled: bool,
}

/// Decodes public macOS `AXMenuItemCmdModifiers` bitmask into canonical modifier tokens.
/// Bit 3 (`kAXMenuItemModifierNoCommand`) is inverted: when unset, `"cmd"` is present.
pub fn decode_ax_menu_modifiers(bits: u32) -> Vec<String> {
    let mut mods = Vec::new();
    if (bits & 8) == 0 {
        mods.push("cmd".to_owned());
    }
    if (bits & 4) != 0 {
        mods.push("ctrl".to_owned());
    }
    if (bits & 2) != 0 {
        mods.push("option".to_owned());
    }
    if (bits & 1) != 0 {
        mods.push("shift".to_owned());
    }
    mods
}

/// Maps common macOS `AXMenuItemCmdVirtualKey` codes to canonical key names.
pub fn ax_virtual_key_name(code: u32) -> Option<&'static str> {
    match code {
        36 => Some("return"),
        48 => Some("tab"),
        49 => Some("space"),
        51 => Some("backspace"),
        53 => Some("escape"),
        115 => Some("home"),
        116 => Some("pageup"),
        117 => Some("delete"),
        119 => Some("end"),
        121 => Some("pagedown"),
        123 => Some("left"),
        124 => Some("right"),
        125 => Some("down"),
        126 => Some("up"),
        122 => Some("f1"),
        120 => Some("f2"),
        99 => Some("f3"),
        118 => Some("f4"),
        96 => Some("f5"),
        97 => Some("f6"),
        98 => Some("f7"),
        100 => Some("f8"),
        101 => Some("f9"),
        109 => Some("f10"),
        103 => Some("f11"),
        111 => Some("f12"),
        _ => None,
    }
}

/// Returns true when the decoded menubar shortcut matches a destructive OS/system action.
pub fn is_destructive_menubar_shortcut(modifiers: &[String], key: Option<&str>) -> bool {
    let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
        return false;
    };
    let mut args = Map::new();
    args.insert("key".into(), json!(key.to_ascii_lowercase()));
    args.insert(
        "modifiers".into(),
        Value::Array(
            modifiers
                .iter()
                .map(|m| Value::String(m.to_ascii_lowercase()))
                .collect(),
        ),
    );
    destructive_action_on(HostOs::MacOs, &args).is_some()
}

/// Returns true when a menubar item title names an irreversible/destructive app action
/// (e.g. `Quit`, `Empty Trash`, `Delete All`, `Erase`, `Log Out`, `Sign Out`, `Shut Down`).
pub fn is_destructive_menu_title(title: &str) -> bool {
    let norm = title
        .trim()
        .trim_end_matches('…')
        .trim_end_matches("...")
        .to_ascii_lowercase();
    const PREFIXES: [&str; 10] = [
        "quit",
        "force quit",
        "empty trash",
        "delete",
        "erase",
        "log out",
        "sign out",
        "shut down",
        "restart",
        "reset all",
    ];
    PREFIXES.iter().any(|p| {
        norm == *p
            || norm
                .strip_prefix(p)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

/// Parses `menubarShortcuts` helper JSON into all valid [MenubarShortcut] entries (including
/// destructive items) so `MenubarShortcutCache` can guard destructive app-specific chords.
pub fn parse_helper_menubar_items_unfiltered(value: &Value) -> Vec<MenubarShortcut> {
    let Some(items) = value.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let title = obj.get("title")?.as_str()?.trim().to_owned();
            if title.is_empty() {
                return None;
            }
            let path: Vec<String> = obj
                .get("path")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .collect();
            if path.is_empty() {
                return None;
            }
            let modifiers: Vec<String> = obj
                .get("modifiers")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.trim().to_ascii_lowercase()))
                        .collect()
                })
                .unwrap_or_default();
            let key = obj
                .get("key")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            Some(MenubarShortcut {
                path,
                title,
                shortcut: obj
                    .get("shortcut")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                modifiers,
                key,
                enabled: obj.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            })
        })
        .collect()
}

/// Parses `menubarShortcuts` helper JSON into filtered non-destructive [MenubarShortcut] entries.
pub fn parse_helper_menubar_shortcuts(value: &Value) -> Vec<MenubarShortcut> {
    parse_helper_menubar_items_unfiltered(value)
        .into_iter()
        .filter(|item| {
            !is_destructive_menubar_shortcut(&item.modifiers, item.key.as_deref())
                && !is_destructive_menu_title(&item.title)
        })
        .collect()
}

/// Per-bound-window cached index of menubar AX shortcuts for O(1) lookup by chord or menu path.
#[derive(Debug, Clone, Default)]
pub struct MenubarShortcutCache {
    items: Vec<MenubarShortcut>,
    by_chord: HashMap<String, usize>,
}

impl MenubarShortcutCache {
    pub fn from_items(items: Vec<MenubarShortcut>) -> Self {
        let mut by_chord = HashMap::new();
        for (idx, item) in items.iter().enumerate() {
            if let Some(key) = item.key.as_deref() {
                let canonical = canonical_chord(&item.modifiers, key);
                by_chord.entry(canonical).or_insert(idx);
            }
        }
        Self { items, by_chord }
    }

    pub fn from_helper_json(value: &Value) -> Option<Self> {
        let items = parse_helper_menubar_items_unfiltered(value);
        Some(Self::from_items(items))
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns the matching enabled menubar shortcut when the chord maps to a destructive item
    /// (either via OS destructive chord semantics or destructive menu title).
    pub fn matches_destructive(&self, key: &str, modifiers: &[String]) -> Option<&MenubarShortcut> {
        self.find_by_chord(modifiers, key).filter(|item| {
            is_destructive_menubar_shortcut(&item.modifiers, item.key.as_deref())
                || is_destructive_menu_title(&item.title)
        })
    }

    pub fn items(&self) -> &[MenubarShortcut] {
        &self.items
    }

    /// Finds an enabled menubar item matching the given `(modifiers, key)` chord.
    pub fn find_by_chord(&self, modifiers: &[String], key: &str) -> Option<&MenubarShortcut> {
        let canonical = canonical_chord(modifiers, key);
        self.by_chord
            .get(&canonical)
            .and_then(|&idx| self.items.get(idx))
            .filter(|item| item.enabled)
    }

    /// Finds an enabled menubar item matching `path` (case-insensitive, stripping trailing ellipsis).
    pub fn find_by_path(&self, path: &[String]) -> Option<&MenubarShortcut> {
        if path.is_empty() {
            return None;
        }
        let norm = |s: &str| {
            let t = s.trim();
            t.strip_suffix('…')
                .or_else(|| t.strip_suffix("..."))
                .unwrap_or(t)
                .to_ascii_lowercase()
        };
        let want: Vec<String> = path.iter().map(|s| norm(s)).collect();
        self.items.iter().find(|item| {
            item.enabled
                && item.path.len() == want.len()
                && item
                    .path
                    .iter()
                    .zip(want.iter())
                    .all(|(a, b)| norm(a) == *b)
        })
    }
}

fn canonical_chord(modifiers: &[String], key: &str) -> String {
    let mut args = Map::new();
    let trimmed = key.trim();
    // Normalize Swift AXMenuItemCmdVirtualKey names (`Return`/`Delete`/`ForwardDelete`) and all
    // driver key spellings through `resolve_key_press` so stored chords match `prepare_desktop_input`.
    let lower = trimmed.to_ascii_lowercase();
    let mapped_key = match lower.as_str() {
        "return" => "enter",
        "forwarddelete" => "forward_delete",
        other => other,
    };
    args.insert("key".into(), json!(mapped_key));
    args.insert(
        "modifiers".into(),
        Value::Array(
            modifiers
                .iter()
                .map(|m| Value::String(m.trim().to_ascii_lowercase()))
                .filter(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                .collect(),
        ),
    );
    let (resolved_key, resolved_mods) = super::guards::resolve_key_press(&args);
    let mut set: BTreeSet<String> = resolved_mods.into_iter().collect();
    let mut parts: Vec<String> = Vec::with_capacity(set.len() + 1);
    for ordered in ["cmd", "ctrl", "option", "shift"] {
        if set.remove(ordered) {
            parts.push(ordered.to_owned());
        }
    }
    parts.extend(set);
    parts.push(resolved_key);
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_inverted_no_command_bit_and_blocks_destructive_shortcuts() {
        assert_eq!(decode_ax_menu_modifiers(0), vec!["cmd"]);
        assert_eq!(decode_ax_menu_modifiers(1), vec!["cmd", "shift"]);
        assert!(decode_ax_menu_modifiers(8).is_empty());
        assert_eq!(decode_ax_menu_modifiers(12), vec!["ctrl"]);
        assert_eq!(ax_virtual_key_name(53), Some("escape"));

        // Cmd+Q (mods=0) must be classified destructive on macOS.
        assert!(is_destructive_menubar_shortcut(
            &decode_ax_menu_modifiers(0),
            Some("Q")
        ));
        // Cmd+Shift+S is safe.
        assert!(!is_destructive_menubar_shortcut(
            &decode_ax_menu_modifiers(1),
            Some("S")
        ));
    }

    #[test]
    fn parses_filters_destructive_and_indexes_by_chord_and_path() {
        let payload = json!({
            "pid": 42,
            "items": [
                {
                    "path": ["Notes", "Quit Notes"],
                    "title": "Quit Notes",
                    "shortcut": "Cmd+Q",
                    "modifiers": ["cmd"],
                    "key": "Q",
                    "enabled": true
                },
                {
                    "path": ["File", "Export as PDF…"],
                    "title": "Export as PDF…",
                    "shortcut": "Cmd+Shift+E",
                    "modifiers": ["cmd", "shift"],
                    "key": "E",
                    "enabled": true
                }
            ]
        });
        let items = parse_helper_menubar_shortcuts(&payload);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Export as PDF…");

        let cache = MenubarShortcutCache::from_items(items);
        let by_chord = cache
            .find_by_chord(&["shift".into(), "cmd".into()], "e")
            .expect("finds Cmd+Shift+E regardless of modifier order");
        assert_eq!(by_chord.path, vec!["File", "Export as PDF…"]);

        let by_path = cache
            .find_by_path(&["file".into(), "Export as PDF".into()])
            .expect("matches path ignoring ellipsis and case");
        assert_eq!(by_path.shortcut.as_deref(), Some("Cmd+Shift+E"));
    }
}
