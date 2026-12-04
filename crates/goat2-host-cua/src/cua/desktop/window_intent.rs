//! Port of v1 apps/server/src/screenCode/DesktopWindowIntent.ts @ 916b5ccc1b2: inputs whose usual
//! effect is to open or close a window: their window read waits briefly for that effect, and a
//! close is confirmed by the bound window leaving its process's id snapshot.

use serde_json::{Map, Value};

use super::observe_read::DesktopRow;
use crate::cua::js::{js_trim, utf16_len};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowIntent {
    Open,
    Close,
}

const COMMAND: [&str; 3] = ["command", "cmd", "meta"];
const OPEN_KEYS: [&str; 4] = ["n", "t", "o", ","];
const CLOSE_KEYS: [&str; 2] = ["w", "q"];

/// /^(close button|닫기 버튼)$/i (ASCII case folding, as without the u flag).
fn close_button(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "close button" || lower == "닫기 버튼"
}
fn starts_with_any(label: &str, words: &[&str]) -> bool {
    let lower = label.to_ascii_lowercase();
    words.iter().any(|w| lower.starts_with(w))
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect()
}

/// The key and modifiers of a press, also when the key names them as "cmd+w".
fn chord(forwarded: &Map<String, Value>) -> (String, Vec<String>) {
    let raw = forwarded
        .get("key")
        .and_then(Value::as_str)
        .map(str::to_lowercase)
        .unwrap_or_default();
    let parts: Vec<String> = if utf16_len(&raw) > 1 && raw.contains('+') {
        raw.split('+')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        vec![raw]
    };
    let key = parts.last().cloned().unwrap_or_default();
    let mut modifiers: Vec<String> = parts[..parts.len().saturating_sub(1)].to_vec();
    modifiers.extend(strings(forwarded.get("modifiers")));
    (key, modifiers)
}

pub fn window_intent_of(
    tool: &str,
    forwarded: &Map<String, Value>,
    acted: Option<&DesktopRow>,
) -> Option<WindowIntent> {
    if tool == "press_key" {
        let (key, modifiers) = chord(forwarded);
        if !modifiers.iter().any(|m| COMMAND.contains(&m.as_str())) {
            return None;
        }
        return if CLOSE_KEYS.contains(&key.as_str()) {
            Some(WindowIntent::Close)
        } else if OPEN_KEYS.contains(&key.as_str()) {
            Some(WindowIntent::Open)
        } else {
            None
        };
    }
    if tool == "invoke_menu" {
        let path = strings(forwarded.get("path"));
        let label = js_trim(path.last().map_or("", String::as_str));
        return if starts_with_any(label, &["close", "quit", "닫기", "종료"]) {
            Some(WindowIntent::Close)
        } else if starts_with_any(label, &["new", "open", "새로운", "새 ", "열기"]) {
            Some(WindowIntent::Open)
        } else {
            None
        };
    }
    (tool == "click" && acted.is_some_and(|row| close_button(js_trim(&row.name))))
        .then_some(WindowIntent::Close)
}

/// A pointer click the driver says landed on a window's close button, as its result's hit names it.
pub fn hit_close_button(tool: &str, value: Option<&Value>) -> bool {
    tool == "click"
        && value
            .and_then(|v| v.get("hit"))
            .filter(|hit| hit.is_object())
            .and_then(|hit| hit.get("name"))
            .and_then(Value::as_str)
            .is_some_and(|name| close_button(js_trim(name)))
}
