//! Per-cell bookkeeping of screen calls: the opened-windows tracker and the call record each screen call leaves.

use super::*;

#[derive(Default)]
pub(super) struct OpenedWindowsTracker {
    pub(super) entries: Vec<Value>,
    pub(super) seen: std::collections::BTreeSet<String>,
    pub(super) truncated: bool,
    pub(super) unverified: bool,
}

impl OpenedWindowsTracker {
    pub(super) fn collect(&mut self, value: &Value) {
        if value.get("windowsOpenedTruncated") == Some(&Value::Bool(true)) {
            self.truncated = true;
        }
        if value.get("windowsOpenedUnverified") == Some(&Value::Bool(true)) {
            self.unverified = true;
        }
        if let Some(items) = value.get("windowsOpened").and_then(Value::as_array) {
            for item in items {
                let key = item
                    .get("window_id")
                    .or_else(|| item.get("windowId"))
                    .and_then(|v| {
                        v.as_u64()
                            .map(|n| n.to_string())
                            .or_else(|| v.as_str().map(str::to_owned))
                    })
                    .or_else(|| item.as_u64().map(|n| n.to_string()))
                    .or_else(|| item.as_str().map(str::to_owned))
                    .unwrap_or_else(|| item.to_string());
                self.push(key, item.clone());
            }
        }
        for field in ["_observed", "e"] {
            if let Some(lines) = value.get(field).and_then(Value::as_array) {
                for line in lines.iter().filter_map(Value::as_str) {
                    if let Some(id_str) = line.strip_prefix("observed:window_opened:")
                        && !id_str.is_empty()
                        && id_str.len() <= 16
                        && id_str.bytes().all(|b| b.is_ascii_digit())
                    {
                        let entry = match id_str.parse::<u64>() {
                            Ok(wid) => json!({"window_id": wid}),
                            Err(_) => json!({"window_id": id_str}),
                        };
                        self.push(id_str.to_owned(), entry);
                    }
                }
            }
        }
    }

    pub(super) fn push(&mut self, key: String, item: Value) {
        if self.seen.contains(&key) {
            return;
        }
        if self.entries.len() >= MAX_WINDOWS_OPENED {
            self.truncated = true;
            return;
        }
        self.seen.insert(key);
        self.entries.push(item);
    }

    pub(super) fn apply_to_frame(&self, frame: &mut Value) {
        if let Some(obj) = frame.as_object_mut() {
            if !self.entries.is_empty() {
                obj.insert("windowsOpened".into(), json!(self.entries));
            }
            if self.truncated {
                obj.insert("windowsOpenedTruncated".into(), json!(true));
            }
            if self.unverified {
                obj.insert("windowsOpenedUnverified".into(), json!(true));
            }
        }
    }
}

pub(super) fn record_screen_call(
    actions: &std::sync::Mutex<crate::screen::supervisor::CellActions>,
    frame: &Value,
    response: &Value,
    started: std::time::Instant,
) {
    let method = frame["method"].as_str().unwrap_or_default();
    let Some(verb) = goat2_contracts::screen_call_verb(method) else {
        return;
    };
    let error = response.get("error");
    let hoisted_category = response
        .get("result")
        .and_then(|r| r.get("c"))
        .and_then(Value::as_str);
    let outcome = if let Some(error) = error {
        if error.get("effectStarted").and_then(Value::as_bool) == Some(false) {
            "refused"
        } else {
            "unknown_outcome"
        }
    } else {
        let v = &response["result"]["v"];
        match hoisted_category.or_else(|| {
            v.get("category")
                .or_else(|| v.get("verdict"))
                .and_then(Value::as_str)
        }) {
            Some("confirmed") => "confirmed",
            Some("suspected_noop") => "suspected_noop",
            Some("refused") => "refused",
            Some("partial") => "partial",
            Some("unverifiable") | Some("delivered") => "unverifiable",
            _ => {
                if matches!(verb, "observe") || method.starts_with("phone_") {
                    "confirmed"
                } else {
                    "unverifiable"
                }
            }
        }
    };
    let mut actions = actions.lock().unwrap();
    if actions.calls.len() >= 32 {
        return;
    }
    let shortcut = if method == "press_key" {
        let args = frame["args"].as_array().and_then(|a| a.first());
        args.and_then(|a| {
            let key = a.get("key")?.as_str()?;
            let key = match key.to_ascii_lowercase().as_str() {
                "esc" | "escape" => "Escape".to_owned(),
                "enter" => "Enter".to_owned(),
                "return" => "Return".to_owned(),
                "tab" => "Tab".to_owned(),
                " " | "space" => "Space".to_owned(),
                "backspace" => "Backspace".to_owned(),
                "delete" => "Delete".to_owned(),
                "home" => "Home".to_owned(),
                "end" => "End".to_owned(),
                "pageup" => "PageUp".to_owned(),
                "pagedown" => "PageDown".to_owned(),
                "arrowup" | "up" => "Up".to_owned(),
                "arrowdown" | "down" => "Down".to_owned(),
                "arrowleft" | "left" => "Left".to_owned(),
                "arrowright" | "right" => "Right".to_owned(),
                k if k.starts_with('f') && k[1..].parse::<u8>().is_ok() => k.to_ascii_uppercase(),
                _ => key.to_ascii_lowercase(),
            };
            let mut mods = Vec::new();
            for m in a
                .get("modifiers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let m = match m.as_str()?.to_ascii_lowercase().as_str() {
                    "meta" | "command" | "cmd" => "cmd",
                    "control" | "ctrl" => "ctrl",
                    "alt" | "option" => "alt",
                    "shift" => "shift",
                    _ => return None,
                };
                if !mods.contains(&m) {
                    mods.push(m);
                }
            }
            mods.sort_by_key(|m| match *m {
                "cmd" => 0,
                "ctrl" => 1,
                "alt" => 2,
                _ => 3,
            });
            let label = mods
                .into_iter()
                .chain(std::iter::once(key.as_str()))
                .collect::<Vec<_>>()
                .join("+");
            goat2_contracts::safe_screen_shortcut(&label)
        })
    } else {
        None
    };
    // The aggregate target list is not keyed by target ref; avoid misattributing a call.
    let subject = None;
    actions.calls.push(goat2_contracts::ScreenCallMeta {
        method: method.to_owned(),
        verb: verb.to_owned(),
        subject,
        shortcut,
        outcome: outcome.to_owned(),
        error_code: error
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str)
            .or_else(|| {
                (outcome == "refused")
                    .then(|| {
                        response
                            .get("result")
                            .and_then(|r| r.get("r"))
                            .and_then(|r| r.get("refusalCode").or_else(|| r.get("code")))
                            .and_then(Value::as_str)
                    })
                    .flatten()
            })
            .map(str::to_owned),
        duration_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
    });
}
