//! Port of v1 apps/server/src/screenCode/DesktopTargetHost.ts @ 916b5ccc1b2, the routes the read
//! path needs, and of DesktopWindows.ts withHolders: discover's rows with other threads' use
//! marked. The driver calls are the engine's (cua::engine); what is decided from their answers
//! lives here.

use serde_json::{Map, Value, json};

use crate::cua::leases::AppHolder;
use crate::cua::manifest::app_key;

fn natural(value: Option<&Value>) -> Option<u64> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as u64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    Apps,
    Windows,
}

impl ListKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Windows => "windows",
        }
    }
}

fn same_app(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if app_key(a) == app_key(b))
}

/// A list_apps row's app id: its bundle id.
pub fn bundle_of(row: &Map<String, Value>) -> Option<String> {
    row.get("bundle_id")
        .and_then(Value::as_str)
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
}

/// Marks rows another thread uses: its processes, and every row of an app id it names. A row
/// whose app id is unknown while a holder names one might be that app, so the answer is partial.
pub fn mark_held_rows(
    rows: &[Value],
    holders: &[AppHolder],
    app_of: impl Fn(&Map<String, Value>) -> Option<String>,
) -> (Vec<Value>, bool) {
    let named = holders.iter().any(|h| h.app.is_some());
    let mut unknown = false;
    let marked = rows
        .iter()
        .map(|row| {
            let Some(rec) = row.as_object() else {
                return row.clone();
            };
            let pid = natural(rec.get("pid"));
            let app = app_of(rec);
            let holder = holders
                .iter()
                .find(|h| pid.is_some_and(|p| h.pids.iter().any(|x| u64::from(*x) == p)))
                .or_else(|| {
                    holders
                        .iter()
                        .find(|h| same_app(h.app.as_deref(), app.as_deref()))
                });
            if let Some(holder) = holder {
                let mut rec = rec.clone();
                rec.insert("inUse".into(), json!(true));
                rec.insert("holderThreadId".into(), json!(holder.holder.as_str()));
                return Value::Object(rec);
            }
            if named && app.is_none() {
                unknown = true;
            }
            row.clone()
        })
        .collect();
    (marked, unknown)
}

fn fits_return(value: &Value, return_bytes: usize) -> bool {
    serde_json::to_vec(value).is_ok_and(|b| b.len() <= return_bytes)
}

/// A list_apps row in its small form: the scalar fields screen.app() and discover read (pid,
/// name, bundle_id, launch_path, running, the in-use marks) as they are, the row's `windows` (on a
/// Windows PC most of the list's bytes) as `window_count` (list_windows lists the windows), and
/// any other nested value left out.
fn compact_app_row(row: &Value) -> Value {
    let Some(rec) = row.as_object() else {
        return row.clone();
    };
    let mut out = Map::new();
    for (key, value) in rec {
        match value {
            Value::Array(items) if key == "windows" => {
                out.insert("window_count".into(), json!(items.len()));
            }
            Value::Array(_) | Value::Object(_) => {}
            _ => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    Value::Object(out)
}

/// Which rows a cut keeps first: a running app with a window (what screen.app() binds), then
/// any running one, then the rest.
fn app_rank(row: &Value) -> u8 {
    let live = natural(row.get("pid")).is_some_and(|pid| pid > 0)
        && row.get("running").and_then(Value::as_bool) != Some(false);
    let windowed = row
        .get("window_count")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > 0);
    match (live, windowed) {
        (true, true) => 0,
        (true, false) => 1,
        _ => 2,
    }
}

/// A list_apps answer over `return_bytes`, bounded instead of refused (DESKTOP-7ITA50E: a real
/// Windows PC lists hundreds of processes, so screen.app() failed reply_too_large). Its rows in
/// their small form ([compact_app_row]) when that fits; else the rows a cut keeps first
/// ([app_rank], the driver's order within a rank), as many as fit, with `truncated` and
/// `totalCount`. Deterministic for one list. None when not even an empty list fits.
pub fn bound_app_list(listed: &Map<String, Value>, return_bytes: usize) -> Option<Value> {
    let rows = listed.get(ListKey::Apps.as_str())?.as_array()?;
    let compact: Vec<Value> = rows.iter().map(compact_app_row).collect();
    let mut whole = listed.clone();
    whole.insert(ListKey::Apps.as_str().into(), Value::Array(compact.clone()));
    let whole = Value::Object(whole);
    if fits_return(&whole, return_bytes) {
        return Some(whole);
    }
    let mut ranked = compact;
    ranked.sort_by_key(app_rank);
    let cut = |n: usize| {
        let mut next = listed.clone();
        next.insert(
            ListKey::Apps.as_str().into(),
            Value::Array(ranked[..n].to_vec()),
        );
        next.insert("truncated".into(), json!(true));
        next.insert("totalCount".into(), json!(rows.len()));
        Value::Object(next)
    };
    // The largest prefix that fits: 0 fits, ranked.len() does not.
    let (mut fits, mut over) = (0, ranked.len());
    if !fits_return(&cut(0), return_bytes) {
        return None;
    }
    while over - fits > 1 {
        let mid = fits + (over - fits) / 2;
        if fits_return(&cut(mid), return_bytes) {
            fits = mid;
        } else {
            over = mid;
        }
    }
    Some(cut(fits))
}

/// Whether marking a window list needs the app ids of its processes (one list_apps), which the
/// engine reads only when a holder names an app and the cell can afford the call.
pub fn needs_app_listing(key: ListKey, holders: &[AppHolder], affordable: bool) -> bool {
    key == ListKey::Windows && holders.iter().any(|h| h.app.is_some()) && affordable
}

/// discover's answer: the value the cell sees and whether the driver listed anything.
#[derive(Debug, Clone, PartialEq)]
pub struct Discovered {
    pub value: Option<Value>,
    /// The driver answered with its list: a completed read, whether or not holders are known.
    pub listed: bool,
    pub evidence: Vec<String>,
}

/// discover's rows with other threads' use marked. Windows map to apps by the one list_apps the
/// engine read (app_rows) when needs_app_listing said so; a lookup that cannot answer (holders
/// None), a row it cannot place, or marks over the return budget give holdersUnknown, never a
/// silent "free". An app list over the return budget is bounded ([bound_app_list]).
pub fn with_holders(
    value: Option<&Value>,
    key: ListKey,
    holders: Option<&[AppHolder]>,
    app_rows: Option<&[Value]>,
    return_bytes: usize,
) -> Discovered {
    let listed = value.and_then(Value::as_object);
    let Some((listed, rows)) = listed.and_then(|l| Some((l, l.get(key.as_str())?.as_array()?)))
    else {
        return Discovered {
            value: value.cloned(),
            listed: false,
            evidence: Vec::new(),
        };
    };
    let answer = |next: Value| Discovered {
        value: Some(next),
        listed: true,
        evidence: vec![format!("The driver listed {} {}", rows.len(), key.as_str())],
    };
    let original = Value::Object(listed.clone());
    let mut unknown = listed.clone();
    unknown.insert("holdersUnknown".into(), json!(true));
    let unknown = Value::Object(unknown);
    // The answer as it is when it fits; an app list over the budget bounded.
    let fitted = |value: &Value| {
        if fits_return(value, return_bytes) {
            Some(value.clone())
        } else if key == ListKey::Apps {
            bound_app_list(value.as_object()?, return_bytes)
        } else {
            None
        }
    };
    let Some(holders) = holders else {
        return answer(fitted(&unknown).unwrap_or(original));
    };
    if holders.is_empty() {
        return answer(fitted(&original).unwrap_or(original));
    }
    let (marked, partial) = match key {
        ListKey::Apps => mark_held_rows(rows, holders, bundle_of),
        ListKey::Windows => {
            let by_pid: std::collections::HashMap<u64, Option<String>> = app_rows
                .unwrap_or(&[])
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|rec| Some((natural(rec.get("pid"))?, bundle_of(rec))))
                .collect();
            mark_held_rows(rows, holders, |row| {
                natural(row.get("pid")).and_then(|pid| by_pid.get(&pid).cloned().flatten())
            })
        }
    };
    let mut next = listed.clone();
    next.insert(key.as_str().into(), Value::Array(marked));
    if partial {
        next.insert("holdersUnknown".into(), json!(true));
    }
    let next = Value::Object(next);
    answer(
        fitted(&next)
            .or_else(|| fitted(&unknown))
            .unwrap_or(original),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ThreadId;

    fn holder(thread: &str, app: Option<&str>, pids: &[u32]) -> AppHolder {
        AppHolder {
            holder: ThreadId::new(thread),
            app: app.map(str::to_owned),
            pids: pids.to_vec(),
        }
    }

    // v1 DesktopWindows.ts withHolders / markHeldRows.
    #[test]
    fn rows_another_thread_uses_are_marked_and_unknown_apps_are_partial() {
        let apps = json!({"apps": [
            {"pid": 10, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"},
            {"pid": 11, "bundle_id": "com.apple.Notes"},
            {"pid": 12}
        ]});
        let held = [holder("other", Some("com.apple.textedit"), &[])];
        let out = with_holders(Some(&apps), ListKey::Apps, Some(&held), None, 64 * 1024);
        assert!(out.listed);
        let v = out.value.unwrap();
        assert_eq!(v["apps"][0]["inUse"], true);
        assert_eq!(v["apps"][0]["holderThreadId"], "other");
        assert!(v["apps"][1].get("inUse").is_none());
        // Row 12 has no app id while a holder names one: the answer is partial.
        assert_eq!(v["holdersUnknown"], true);
        assert_eq!(out.evidence, vec!["The driver listed 3 apps".to_owned()]);

        // Windows are placed by pid, and by app only through the one list_apps.
        let windows =
            json!({"windows": [{"pid": 10, "window_id": 1}, {"pid": 11, "window_id": 2}]});
        let by_pid = [holder("p", None, &[11])];
        let out = with_holders(
            Some(&windows),
            ListKey::Windows,
            Some(&by_pid),
            None,
            64 * 1024,
        );
        let v = out.value.unwrap();
        assert!(v["windows"][0].get("inUse").is_none());
        assert_eq!(v["windows"][1]["inUse"], true);
        assert!(v.get("holdersUnknown").is_none());
        let rows = apps["apps"].as_array().unwrap();
        let out = with_holders(
            Some(&windows),
            ListKey::Windows,
            Some(&held),
            Some(rows),
            64 * 1024,
        );
        assert_eq!(out.value.unwrap()["windows"][0]["inUse"], true);
        let out = with_holders(
            Some(&windows),
            ListKey::Windows,
            Some(&held),
            None,
            64 * 1024,
        );
        assert_eq!(out.value.unwrap()["holdersUnknown"], true);
        assert!(needs_app_listing(ListKey::Windows, &held, true));
        assert!(!needs_app_listing(ListKey::Windows, &by_pid, true));
        assert!(!needs_app_listing(ListKey::Apps, &held, true));

        // No holders: the list as the driver gave it. Unknown holders: marked unknown if it fits.
        let out = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, 64 * 1024);
        assert_eq!(out.value.unwrap(), apps);
        let out = with_holders(Some(&apps), ListKey::Apps, None, None, 64 * 1024);
        assert_eq!(out.value.unwrap()["holdersUnknown"], true);
        let out = with_holders(Some(&apps), ListKey::Apps, None, None, 20);
        assert_eq!(out.value.unwrap(), apps);
        // A reply without the list is not a completed read.
        let out = with_holders(
            Some(&json!({"x": 1})),
            ListKey::Apps,
            Some(&held),
            None,
            64 * 1024,
        );
        assert!(!out.listed);
    }
}

#[cfg(test)]
#[path = "host_list_apps_tests.rs"]
mod list_apps_tests;
