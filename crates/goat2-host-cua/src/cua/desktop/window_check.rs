//! What one read of a window says about a condition of app.waitFor or app.verify.
//!
//! The driver's own verify_state judged these until it left the driver (gone in 0.87.0). These are its rules
//! (cua-driver-core expectation.rs at 0.79.3), over the public list_windows and get_window_state answers. A read answers
//! [Check::Unknown] whenever it cannot tell, and unknown is never taken for either answer: web content is not trusted,
//! and an element is absent only from a whole tree whose display-only rows were all listed too.

use std::collections::HashMap;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Satisfied,
    Unsatisfied,
    Unknown,
}

impl Check {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Satisfied => "satisfied",
            Self::Unsatisfied => "unsatisfied",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Window { exists: bool },
    Element(ExpectedElement),
}

/// An element that is there, and what it holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpectedElement {
    pub role: Option<String>,
    pub label_contains: Option<String>,
    pub value: Option<String>,
    pub enabled: Option<bool>,
    pub selected: Option<bool>,
}

/// Judges a list_windows answer.
pub fn window_listed(reply: Option<&Value>, pid: u64, window_id: u64, exists: bool) -> Check {
    let Some(windows) = reply
        .and_then(|r| r.get("windows"))
        .and_then(Value::as_array)
    else {
        return Check::Unknown;
    };
    let same_id = || {
        windows
            .iter()
            .filter(|w| w.get("window_id").and_then(Value::as_u64) == Some(window_id))
    };
    let found = same_id().any(|w| w.get("pid").and_then(Value::as_u64) == Some(pid));
    if !found && same_id().any(|w| w.get("pid").is_none_or(Value::is_null)) {
        // Listed without its owner, so it may be this one.
        return Check::Unknown;
    }
    if found == exists {
        Check::Satisfied
    } else {
        Check::Unsatisfied
    }
}

/// Judges a get_window_state answer that carries its elements.
pub fn element_in(state: Option<&Value>, expected: &ExpectedElement) -> Check {
    let Some(state) = state else {
        return Check::Unknown;
    };
    // A role of no letters, or an empty name, would match nothing and so pass for an element that is gone.
    let unclear = match (&expected.role, &expected.label_contains) {
        (None, None) => true,
        (role, label) => {
            role.as_deref().is_some_and(|r| plain_role(r).is_empty())
                || label.as_deref().is_some_and(|l| l.trim().is_empty())
        }
    };
    let Some(elements) = state.get("elements").and_then(Value::as_array) else {
        return Check::Unknown;
    };
    if unclear || state.get("degraded") == Some(&Value::Bool(true)) {
        return Check::Unknown;
    }
    let observations = state.get("observations").and_then(Value::as_array);
    let by_index: HashMap<u64, &Value> = elements
        .iter()
        .filter_map(|e| Some((e.get("element_index")?.as_u64()?, e)))
        .collect();
    // A control's caption is often a row of its own beside it, so a control that matches is the one meant.
    let mut found = matching(expected, elements);
    if found.is_empty() {
        found = matching(expected, observations.map_or(&[], Vec::as_slice));
    }
    if found.is_empty() {
        let whole = state.get("elements_complete") == Some(&Value::Bool(true))
            && state.get("truncated") != Some(&Value::Bool(true))
            && observations.is_some()
            && state.get("observations_truncated") != Some(&Value::Bool(true));
        let web = elements
            .iter()
            .chain(observations.into_iter().flatten())
            .any(|row| in_web_content(row, &by_index));
        return if whole && !web {
            Check::Unsatisfied
        } else {
            Check::Unknown
        };
    }
    found.retain(|row| !in_web_content(row, &by_index));
    let asks_state =
        expected.value.is_some() || expected.enabled.is_some() || expected.selected.is_some();
    match found.as_slice() {
        [] => Check::Unknown,
        [only] => holds(only, expected),
        _ if asks_state => Check::Unknown,
        _ => Check::Satisfied,
    }
}

fn matching<'a>(expected: &ExpectedElement, rows: &'a [Value]) -> Vec<&'a Value> {
    rows.iter().filter(|row| matches(expected, row)).collect()
}

fn holds(row: &Value, expected: &ExpectedElement) -> Check {
    let wanted = [
        ("value", expected.value.clone().map(Value::String)),
        ("enabled", expected.enabled.map(Value::Bool)),
        ("selected", expected.selected.map(Value::Bool)),
    ];
    for (field, wanted) in wanted {
        let Some(wanted) = wanted else { continue };
        match row.get(field) {
            None => return Check::Unknown,
            Some(actual) if *actual != wanted => return Check::Unsatisfied,
            Some(_) => {}
        }
    }
    Check::Satisfied
}

fn matches(expected: &ExpectedElement, row: &Value) -> bool {
    let text = |key: &str| row.get(key).and_then(Value::as_str);
    expected.role.as_deref().is_none_or(|role| {
        text("role").is_some_and(|actual| plain_role(actual) == plain_role(role))
    }) && expected.label_contains.as_deref().is_none_or(|part| {
        text("label").is_some_and(|label| label.to_lowercase().contains(&part.to_lowercase()))
    })
}

/// AXPushButton, "push button" and button are one role.
fn plain_role(role: &str) -> String {
    let letters: String = role
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match letters.strip_prefix("ax").unwrap_or(&letters) {
        "pushbutton" => "button".to_owned(),
        "pagetab" | "tabitem" => "tab".to_owned(),
        role => role.to_owned(),
    }
}

/// Whether the row is, or sits in, a web page.
fn in_web_content(row: &Value, by_index: &HashMap<u64, &Value>) -> bool {
    let mut current = Some(row);
    for _ in 0..32 {
        let Some(row) = current else { break };
        let web_role = row.get("role").and_then(Value::as_str).is_some_and(|role| {
            let role = role.to_ascii_lowercase().replace(['_', ' '], "");
            role.contains("webarea") || role.contains("document") || role == "embedded"
        });
        if web_role || row.get("in_web_content") == Some(&Value::Bool(true)) {
            return true;
        }
        current = row
            .get("parent_index")
            .and_then(Value::as_u64)
            .and_then(|index| by_index.get(&index).copied());
    }
    false
}

#[cfg(test)]
#[path = "window_check_tests.rs"]
mod tests;
