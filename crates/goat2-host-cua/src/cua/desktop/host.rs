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

/// A list_apps row's app id: its bundle id, executable, or normalized Windows `launch_path`.
pub fn bundle_of(row: &Map<String, Value>) -> Option<String> {
    crate::cua::windows_identity::bundle_of_row(row)
}

/// Resolves a list_apps row's app id from its fields first, falling back to `resolve_pid` for
/// live running rows that lack `bundle_id`/`executable`/`launch_path`.
fn row_app_id_with_resolver(
    row: &Map<String, Value>,
    resolve_pid: &dyn Fn(u32) -> Option<String>,
) -> Option<String> {
    if let Some(id) = bundle_of(row) {
        return Some(id);
    }
    if row.get("running") == Some(&Value::Bool(false)) {
        return None;
    }
    let pid = natural(row.get("pid"))
        .and_then(|p| u32::try_from(p).ok())
        .filter(|&p| p > 0)?;
    resolve_pid(pid)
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
            let pid_holder = holders
                .iter()
                .find(|h| pid.is_some_and(|p| h.pids.iter().any(|x| u64::from(*x) == p)));
            if let Some(holder) = pid_holder {
                let mut rec = rec.clone();
                rec.insert("inUse".into(), json!(true));
                rec.insert("holderThreadId".into(), json!(holder.holder.as_str()));
                return Value::Object(rec);
            }
            if !named {
                return row.clone();
            }
            let app = app_of(rec);
            if let Some(holder) = holders
                .iter()
                .find(|h| same_app(h.app.as_deref(), app.as_deref()))
            {
                let mut rec = rec.clone();
                rec.insert("inUse".into(), json!(true));
                rec.insert("holderThreadId".into(), json!(holder.holder.as_str()));
                return Value::Object(rec);
            }
            if app.is_none() {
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

/// The bytes the cell adds around an app reply's value before it checks the return limit:
/// `{"result":{"v":<value>}}` (goat2-host-screen `child/replies.rs` format_app_reply_response).
const CELL_REPLY_WRAPPER_BYTES: usize = r#"{"result":{"v":}}"#.len();

/// The fields of a list_apps row screen.app() reads (`prelude.js` __app), with the in-use marks
/// and the window count.
const PRELUDE_APP_KEYS: [&str; 8] = [
    "pid",
    "name",
    "bundle_id",
    "launch_path",
    "running",
    "window_count",
    "inUse",
    "holderThreadId",
];

/// A list_apps row in its small form: its scalar fields as they are, its `windows` (on a Windows
/// PC most of the list's bytes) as `window_count` (list_windows lists the windows), any other
/// nested value left out.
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

/// A row in the smallest form screen.app() still reads the same: [PRELUDE_APP_KEYS] only, without
/// the values the prelude reads the same when absent (`running: true`, it tests `!== false`; a
/// zero `window_count`). `lean` also drops a `launch_path` equal to the row's `bundle_id` (on
/// Windows both are the executable): a `screen.app({ path })` that then finds no row refuses,
/// nothing launches.
fn minimal_app_row(row: &Value, lean: bool) -> Value {
    let Value::Object(rec) = compact_app_row(row) else {
        return row.clone();
    };
    let bundle = rec.get("bundle_id").cloned();
    let out: Map<String, Value> = rec
        .into_iter()
        .filter(|(key, value)| {
            PRELUDE_APP_KEYS.contains(&key.as_str())
                && !(key == "running" && value == &json!(true))
                && !(key == "window_count" && value == &json!(0))
                && !(lean && key == "launch_path" && Some(value) == bundle.as_ref())
        })
        .collect();
    Value::Object(out)
}

/// Whether a row is a running process: screen.app() binds it and never launches it again.
fn live_app(row: &Value) -> bool {
    natural(row.get("pid")).is_some_and(|pid| pid > 0)
        && row.get("running").and_then(Value::as_bool) != Some(false)
}

/// Which rows a cut keeps first: a running app with a window, then any running one, then the rest.
fn app_rank(row: &Value) -> u8 {
    let windowed = row
        .get("window_count")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > 0);
    match (live_app(row), windowed) {
        (true, true) => 0,
        (true, false) => 1,
        _ => 2,
    }
}

/// The largest `n` in `0..=len` with `fits(n)`, for a `fits` that holds up to some `n` and
/// not after; None when not even 0 fits.
fn largest_fitting(len: usize, fits: impl Fn(usize) -> bool) -> Option<usize> {
    if !fits(0) {
        return None;
    }
    if fits(len) {
        return Some(len);
    }
    let (mut yes, mut no) = (0, len);
    while no - yes > 1 {
        let mid = yes + (no - yes) / 2;
        if fits(mid) {
            yes = mid;
        } else {
            no = mid;
        }
    }
    Some(yes)
}

/// A list_apps answer over `return_bytes` (the cell's wrapper counted), bounded instead of refused
/// (DESKTOP-7ITA50E: a real Windows PC lists hundreds of processes and screen.app() failed
/// reply_too_large). Smallest change first, every row kept: [compact_app_row], then
/// [minimal_app_row], then its lean form. Then a cut that keeps every running row (screen.app()
/// launches an app no row lists as running, so a running row is never cut) and the other rows
/// [app_rank] puts first, as many as fit, with `truncated` and `totalCount`. When not even the
/// running rows fit, the rows that fit go under `items` with no `apps`: screen.app() reads that
/// as an incomplete list and launches nothing, screen.discover() still shows them. Deterministic
/// for one list. None when not even an empty list fits.
pub fn bound_app_list(listed: &Map<String, Value>, return_bytes: usize) -> Option<Value> {
    let key = ListKey::Apps.as_str();
    let rows = listed.get(key)?.as_array()?;
    let budget = return_bytes.saturating_sub(CELL_REPLY_WRAPPER_BYTES);
    let answer = |under: &str, rows_out: &[Value], cut: bool| {
        let mut next = listed.clone();
        next.remove(key);
        next.insert(under.into(), Value::Array(rows_out.to_vec()));
        if cut {
            next.insert("truncated".into(), json!(true));
            next.insert("totalCount".into(), json!(rows.len()));
        }
        Value::Object(next)
    };
    let forms: [&dyn Fn(&Value) -> Value; 3] = [
        &compact_app_row,
        &|row| minimal_app_row(row, false),
        &|row| minimal_app_row(row, true),
    ];
    let mut smallest = Vec::new();
    for form in forms {
        smallest = rows.iter().map(form).collect();
        let whole = answer(key, &smallest, false);
        if fits_return(&whole, budget) {
            return Some(whole);
        }
    }
    let mut ranked = smallest;
    ranked.sort_by_key(app_rank);
    let live = ranked.iter().filter(|row| live_app(row)).count();
    let kept = largest_fitting(ranked.len(), |n| {
        fits_return(&answer(key, &ranked[..n], true), budget)
    })?;
    if kept >= live {
        return Some(answer(key, &ranked[..kept], true));
    }
    let shown = largest_fitting(ranked.len(), |n| {
        fits_return(&answer("items", &ranked[..n], true), budget)
    })?;
    Some(answer("items", &ranked[..shown], true))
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
    with_holders_with_resolver(
        value,
        key,
        holders,
        app_rows,
        return_bytes,
        &crate::cua::windows_identity::query_non_elevated_process_image_path,
    )
}

/// Injectable variant of [with_holders] allowing deterministic unit tests of live PID-to-image
/// fallback on Windows rows lacking `bundle_id` and `launch_path`.
pub fn with_holders_with_resolver(
    value: Option<&Value>,
    key: ListKey,
    holders: Option<&[AppHolder]>,
    app_rows: Option<&[Value]>,
    return_bytes: usize,
    resolve_pid: &dyn Fn(u32) -> Option<String>,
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
    // The answer as it is when it fits (the cell's wrapper counted); an app list over the budget
    // bounded.
    let fitted = |value: &Value| {
        if fits_return(value, return_bytes.saturating_sub(CELL_REPLY_WRAPPER_BYTES)) {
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
        ListKey::Apps => mark_held_rows(rows, holders, |rec| {
            row_app_id_with_resolver(rec, resolve_pid)
        }),
        ListKey::Windows => {
            let has_app_rows = app_rows.is_some();
            // Store field-only `bundle_of` + live flag here so we never probe background
            // windowless processes; `resolve_pid` runs lazily inside `mark_held_rows` only for
            // window PIDs that need app-name holder matching.
            let by_pid: std::collections::HashMap<u64, (Option<String>, bool)> = app_rows
                .unwrap_or(&[])
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|rec| {
                    let pid = natural(rec.get("pid"))?;
                    let running = rec.get("running") != Some(&Value::Bool(false));
                    Some((pid, (bundle_of(rec), running)))
                })
                .collect();
            mark_held_rows(rows, holders, |row| {
                let pid = natural(row.get("pid"))?;
                if let Some((found, running)) = by_pid.get(&pid) {
                    if found.is_some() {
                        found.clone()
                    } else if *running {
                        u32::try_from(pid)
                            .ok()
                            .filter(|&p| p > 0)
                            .and_then(resolve_pid)
                    } else {
                        None
                    }
                } else if has_app_rows {
                    u32::try_from(pid)
                        .ok()
                        .filter(|&p| p > 0)
                        .and_then(resolve_pid)
                } else {
                    None
                }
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

    #[test]
    fn windows_launch_path_without_bundle_id_yields_stable_identity_for_holders() {
        let row = json!({
            "pid": 40332,
            "name": "electron.exe",
            "bundle_id": null,
            "launch_path": r"C:\Users\dev\app\node_modules\electron\dist\electron.exe"
        });
        assert_eq!(
            bundle_of(row.as_object().unwrap()).as_deref(),
            Some(r"c:\users\dev\app\node_modules\electron\dist\electron.exe")
        );
        let apps = json!({"apps": [row]});
        let held = [holder(
            "other",
            Some(r"\\?\C:\Users\dev\app\node_modules\electron\dist\electron.exe"),
            &[],
        )];
        let out = with_holders(Some(&apps), ListKey::Apps, Some(&held), None, 64 * 1024);
        let v = out.value.unwrap();
        assert_eq!(v["apps"][0]["inUse"], true);
        assert_eq!(v["apps"][0]["holderThreadId"], "other");
        assert!(v.get("holdersUnknown").is_none());
    }
}

#[cfg(test)]
#[path = "host_list_apps_tests.rs"]
mod list_apps_tests;
