//! Closure proof from v1 apps/server/src/screenCode/DesktopWindowClosure.ts @ 916b5ccc1b2.
//! Absence from a PID-scoped WindowServer snapshot includes process exit. The caller must rule
//! out PID reuse or later reopening.

use serde_json::{Map, Value};

fn record(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}
fn safe_integer(value: &Value) -> Option<f64> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0).then_some(n)
}
fn window_id(value: &Value) -> Option<u64> {
    safe_integer(value).filter(|n| *n > 0.0).map(|n| n as u64)
}
/// (entry.pid ?? pid) === pid, with JavaScript's strict equality.
fn same_pid(entry: &Map<String, Value>, pid: i64) -> bool {
    match entry.get("pid") {
        None | Some(Value::Null) => true,
        Some(value) => value.as_f64() == Some(pid as f64),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowClosure {
    Closed,
    Present,
    Unproven,
}

impl WindowClosure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Present => "present",
            Self::Unproven => "unproven",
        }
    }
}

/// Every window id WindowServer gave a pid at snapshot time, when the reply is a complete
/// enumeration whose listing agrees with its ids; otherwise nothing, since a missing id proves
/// nothing. In insertion order, as v1's Set.
pub fn authoritative_ids(value: Option<&Value>, pid: i64) -> Option<Vec<u64>> {
    authoritative_ids_for_platform(value, pid, cfg!(windows))
}

fn authoritative_ids_for_platform(
    value: Option<&Value>,
    pid: i64,
    allow_windows_listing_fallback: bool,
) -> Option<Vec<u64>> {
    let reply = record(value)?;
    let has_explicit_authority = reply.get("enumeration_complete").is_some()
        || reply.get("authoritative_window_ids").is_some();
    if has_explicit_authority {
        if reply.get("enumeration_complete") != Some(&Value::Bool(true)) {
            return None;
        }
        let ids: Vec<u64> = reply
            .get("authoritative_window_ids")?
            .as_array()?
            .iter()
            .map(window_id)
            .collect::<Option<_>>()?;
        // The listing and the id snapshot are read separately; an entry the listing cannot be read
        // from could be the window, and a listed window the ids omit is a contradiction.
        for item in reply.get("windows")?.as_array()? {
            let entry = item.as_object()?;
            let id = window_id(entry.get("window_id")?)?;
            if let Some(entry_pid) = entry.get("pid")
                && safe_integer(entry_pid).is_none()
            {
                return None;
            }
            if same_pid(entry, pid) && !ids.contains(&id) {
                return None;
            }
        }
        let mut unique = Vec::with_capacity(ids.len());
        for id in ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        return Some(unique);
    }
    if !allow_windows_listing_fallback {
        return None;
    }
    if reply.get("truncated") == Some(&Value::Bool(true))
        || reply.get("degraded") == Some(&Value::Bool(true))
        || reply.get("degraded_reason").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    let mut unique = Vec::new();
    for item in reply.get("windows")?.as_array()? {
        let entry = item.as_object()?;
        let id = window_id(entry.get("window_id")?)?;
        if let Some(entry_pid) = entry.get("pid")
            && safe_integer(entry_pid).is_none()
        {
            return None;
        }
        if same_pid(entry, pid) && !unique.contains(&id) {
            unique.push(id);
        }
    }
    Some(unique)
}

pub fn window_closure(value: Option<&Value>, pid: i64, target: u64) -> WindowClosure {
    match authoritative_ids(value, pid) {
        None => WindowClosure::Unproven,
        Some(ids) if ids.contains(&target) => WindowClosure::Present,
        Some(_) => WindowClosure::Closed,
    }
}

/// Windows that entered a pid's complete id snapshot between two listings. A menu or other
/// non-zero layer a click can show, as the listing names it, is not a window it opened.
pub fn opened_window_ids(before: Option<&Value>, after: Option<&Value>, pid: i64) -> Vec<u64> {
    let (Some(pre), Some(post)) = (
        authoritative_ids(before, pid),
        authoritative_ids(after, pid),
    ) else {
        return Vec::new();
    };
    let Some(listed) = record(after)
        .and_then(|a| a.get("windows"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let layered: Vec<&Value> = listed
        .iter()
        .filter_map(Value::as_object)
        .filter(|entry| same_pid(entry, pid))
        .filter(|entry| {
            entry
                .get("layer")
                .is_some_and(|layer| layer.as_f64() != Some(0.0))
        })
        .filter_map(|entry| entry.get("window_id"))
        .collect();
    post.into_iter()
        .filter(|id| !pre.contains(id) && !layered.iter().any(|w| w.as_f64() == Some(*id as f64)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listing(ids: Value, windows: Value) -> Value {
        json!({"enumeration_complete": true, "authoritative_window_ids": ids, "windows": windows})
    }

    #[test]
    fn closure_needs_a_complete_listing_that_agrees_with_its_ids() {
        let ok = listing(json!([5, 7]), json!([{"window_id": 5, "pid": 10}]));
        assert_eq!(window_closure(Some(&ok), 10, 9), WindowClosure::Closed);
        assert_eq!(window_closure(Some(&ok), 10, 7), WindowClosure::Present);
        let incomplete =
            json!({"enumeration_complete": false, "authoritative_window_ids": [5], "windows": []});
        assert_eq!(
            window_closure(Some(&incomplete), 10, 9),
            WindowClosure::Unproven
        );
        // A listed window of this pid that the ids omit is a contradiction.
        let contradicts = listing(json!([5]), json!([{"window_id": 6}]));
        assert_eq!(
            window_closure(Some(&contradicts), 10, 9),
            WindowClosure::Unproven
        );
        // Another pid's window may be missing from this pid's ids.
        let other = listing(json!([5]), json!([{"window_id": 6, "pid": 11}]));
        assert_eq!(window_closure(Some(&other), 10, 9), WindowClosure::Closed);
        for bad in [json!(null), json!(1.5), json!("5")] {
            let entry = listing(json!([5]), json!([{"window_id": 5, "pid": bad}]));
            assert_eq!(authoritative_ids(Some(&entry), 10), None);
        }
        assert_eq!(
            authoritative_ids(Some(&listing(json!([0]), json!([]))), 10),
            None
        );
        assert_eq!(
            authoritative_ids(Some(&listing(json!([5, 5, 3]), json!([]))), 10),
            Some(vec![5, 3])
        );
    }

    #[test]
    fn windows_listing_fallback_only_accepts_complete_unmarked_listings() {
        let win_empty =
            json!({"windows": [], "current_space_id": Value::Null, "_legacy_windows": []});
        let win_present = json!({
            "windows": [
                {"window_id": 77, "pid": 42, "title": "Untitled - Notepad"},
                {"window_id": 99, "pid": 55, "title": "Other"}
            ],
            "current_space_id": Value::Null
        });
        assert_eq!(
            authoritative_ids_for_platform(Some(&win_empty), 42, true),
            Some(vec![])
        );
        assert_eq!(
            authoritative_ids_for_platform(Some(&win_present), 42, true),
            Some(vec![77])
        );
        assert_eq!(
            authoritative_ids_for_platform(Some(&win_present), 99, true),
            Some(vec![])
        );
        // Non-Windows platforms stay strictly fail-closed without explicit authority fields.
        assert_eq!(
            authoritative_ids_for_platform(Some(&win_empty), 42, false),
            None
        );
        assert_eq!(
            authoritative_ids_for_platform(Some(&win_present), 42, false),
            None
        );
        // Explicit incomplete, truncated, degraded, or malformed payloads always fail closed.
        for bad in [
            json!({"enumeration_complete": false, "windows": []}),
            json!({"windows": [], "truncated": true}),
            json!({"windows": [], "degraded": true}),
            json!({"windows": [], "degraded_reason": "screen_locked:desktop"}),
            json!({"windows": [{"window_id": 0, "pid": 42}]}),
            json!({"windows": [{"window_id": 77, "pid": "42"}]}),
        ] {
            assert_eq!(
                authoritative_ids_for_platform(Some(&bad), 42, true),
                None,
                "{bad}"
            );
        }
    }

    #[test]
    fn opened_windows_leave_out_menus_and_other_layers() {
        let before = listing(json!([5]), json!([{"window_id": 5}]));
        let after = listing(
            json!([5, 8, 9, 12]),
            json!([
                {"window_id": 5}, {"window_id": 8, "layer": 0}, {"window_id": 9, "layer": 101},
                {"window_id": 12, "layer": null}
            ]),
        );
        assert_eq!(opened_window_ids(Some(&before), Some(&after), 1), vec![8]);
        assert!(opened_window_ids(None, Some(&after), 1).is_empty());
    }
}
