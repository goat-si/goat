//! A Windows PC's list_apps over the cell's return limit (DESKTOP-7ITA50E): bounded by
//! with_holders, and screen.app() still finds Google Chrome through the real cell prelude.

use std::sync::Arc;

use goat2_contracts::ThreadId;
use goat2_host_screen::screen::app_port::{AppMethod, Effect, fake::FakeApp};
use goat2_host_screen::screen::child::CellRequest;
use goat2_host_screen::screen::supervisor::Supervisor;
use serde_json::{Value, json};

use super::*;
use crate::cua::leases::AppHolder;

const CHROME: &str = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";

fn holder(thread: &str, app: Option<&str>, pids: &[u32]) -> AppHolder {
    AppHolder {
        holder: ThreadId::new(thread),
        app: app.map(str::to_owned),
        pids: pids.to_vec(),
    }
}

/// A Windows PC: `running` processes (each 13th, and Google Chrome at row 437, with three window
/// rows) and then `installed` apps that do not run (pid 0).
fn pc_apps(running: u32, installed: u32) -> Value {
    let apps: Vec<Value> = (0..running + installed)
        .map(|i| {
            let (name, exe) = if i == 437 {
                ("Google Chrome".to_owned(), CHROME.to_owned())
            } else {
                (
                    format!("Background Service {i}"),
                    format!("C:\\Program Files\\Vendor {i}\\Component\\service{i}.exe"),
                )
            };
            let live = i < running;
            let windows: Vec<Value> = if live && (i == 437 || i % 13 == 0) {
                (0..3)
                    .map(|w| json!({"window_id": i * 10 + w, "title": format!("{name} window {w} - a long document title"), "bounds": {"x": 0, "y": 0, "width": 1280, "height": 800}, "layer": 0, "is_on_screen": true}))
                    .collect()
            } else {
                Vec::new()
            };
            json!({"pid": if live { 1000 + i } else { 0 }, "name": name, "bundle_id": exe, "executable": exe, "launch_path": exe, "running": live, "active": false, "windows": windows})
        })
        .collect();
    json!({"apps": apps})
}

/// A real Windows PC: 500 processes, 40 of them with windows; Google Chrome is row 437.
fn windows_pc_apps() -> Value {
    pc_apps(500, 0)
}

const LIMIT: usize = goat2_contracts::screen_run::SCREEN_RETURN_BYTES as usize;

/// The cell checks its limit on the value as it wraps it (`child/replies.rs`).
fn fits_cell(value: &Value) -> bool {
    fits_return(&json!({"result": {"v": value}}), LIMIT)
}

/// What screen.app() reads as a running row (`prelude.js` live: pid > 0, running !== false).
fn running_rows(rows: &[Value]) -> usize {
    rows.iter()
        .filter(|r| r["pid"].as_u64() > Some(0) && r["running"] != false)
        .count()
}

/// DESKTOP-7ITA50E: screen.app({ name: 'Google Chrome' }) failed reply_too_large on its
/// list_apps. The list fits the cell's limit with its wrapper, every running row and Chrome's are
/// kept, in a form screen.app() reads the same.
#[test]
fn a_windows_app_list_over_the_return_limit_is_bounded_and_keeps_chrome() {
    let apps = windows_pc_apps();
    assert!(!fits_cell(&apps), "the fixture is over the limit");
    let held = [holder("other", Some("C:\\Other\\other.exe"), &[])];
    for holders in [None, Some(&[][..]), Some(&held[..])] {
        let out = with_holders(Some(&apps), ListKey::Apps, holders, None, LIMIT);
        assert!(out.listed);
        let value = out.value.unwrap();
        assert!(fits_cell(&value), "{holders:?}");
        let rows = value["apps"].as_array().unwrap();
        assert_eq!(rows.len(), 500, "{holders:?}");
        assert_eq!(running_rows(rows), 500, "{holders:?}");
        assert!(value.get("truncated").is_none(), "{holders:?}");
        let chrome: Vec<&Value> = rows
            .iter()
            .filter(|row| row["name"] == "Google Chrome")
            .collect();
        assert_eq!(chrome.len(), 1, "{holders:?}");
        assert_eq!(chrome[0]["pid"], 1437);
        assert_eq!(chrome[0]["bundle_id"], CHROME);
        assert_ne!(chrome[0]["running"], false);
        assert_eq!(chrome[0]["window_count"], 3);
        assert!(chrome[0].get("windows").is_none());
    }
    // Room for every row once its windows are counted: only the windows go.
    let compact = bound_app_list(apps.as_object().unwrap(), usize::MAX).unwrap();
    let room = serde_json::to_vec(&json!({"result": {"v": compact}}))
        .unwrap()
        .len();
    let value = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, room)
        .value
        .unwrap();
    assert_eq!(value, compact);
    assert_eq!(value["apps"][437]["launch_path"], CHROME);
    assert_eq!(value["apps"][437]["executable"], CHROME);
    assert_eq!(value["apps"][437]["window_count"], 3);
    // The same list gives the same answer.
    assert_eq!(
        with_holders(Some(&apps), ListKey::Apps, None, None, LIMIT).value,
        with_holders(Some(&apps), ListKey::Apps, None, None, LIMIT).value
    );
}

/// A cut never drops a running row (screen.app() would launch that app again): it drops apps
/// that do not run, and says so.
#[test]
fn a_cut_keeps_every_running_app_and_drops_only_apps_that_do_not_run() {
    let apps = pc_apps(300, 3000);
    let value = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, LIMIT)
        .value
        .unwrap();
    assert!(fits_cell(&value));
    let rows = value["apps"].as_array().unwrap();
    assert!(rows.len() < 3300);
    assert_eq!(running_rows(rows), 300);
    assert_eq!(value["truncated"], true);
    assert_eq!(value["totalCount"], 3300);
    assert!(rows.iter().any(|r| r["name"] == "Google Chrome"));
}

/// More running processes than fit: no `apps` (screen.app() reads an incomplete list and
/// launches nothing), the rows that fit under `items` for screen.discover(), windowed ones first.
#[test]
fn running_apps_that_cannot_all_fit_are_listed_as_incomplete() {
    let apps = pc_apps(1500, 0);
    let value = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, LIMIT)
        .value
        .unwrap();
    assert!(fits_cell(&value));
    assert!(value.get("apps").is_none());
    let items = value["items"].as_array().unwrap();
    assert!(!items.is_empty() && items.len() < 1500);
    assert_eq!(value["truncated"], true);
    assert_eq!(value["totalCount"], 1500);
    let windowed = items
        .iter()
        .take_while(|r| r["window_count"].as_u64() > Some(0))
        .count();
    assert_eq!(
        windowed,
        1500 / 13 + 1 + 1,
        "every windowed row comes first"
    );
}

fn request<'a>(id: &'a str, code: &'a str) -> CellRequest<'a> {
    CellRequest {
        brain_deadline: None,
        binding_hints: goat2_host_screen::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        run_id: "run",
        turn_id: "turn",
        cell_id: id,
        code,
        reset: false,
        limits: json!({}),
        wall_ms: 60_000,
        mode: goat2_host_screen::screen::goat_port::CellMode::Screen,
        code_ctx: None,
    }
}

/// screen.app({ name: 'Google Chrome' }) through the real cell prelude: the driver's whole list
/// is refused reply_too_large (the live failure); the list with_holders answers now binds
/// Chrome's one window and launches nothing.
#[tokio::test]
async fn screen_app_finds_google_chrome_on_a_windows_pc_with_500_apps() {
    const CODE: &str = "try { const app = await screen.app({ name: 'Google Chrome' }); return { ok: true, target: app.targetRef !== undefined } } catch (e) { return { code: e.code, message: String(e.message) } }";
    let apps = windows_pc_apps();

    let chrome_window = json!({"windows": [{"pid": 1437, "window_id": 4370, "title": "New Tab - Google Chrome", "layer": 0, "is_on_screen": true, "bounds": {"x": 0, "y": 0, "width": 1280, "height": 800}}]});

    // Before: the driver's list as it is.
    let raw = Arc::new(FakeApp::new());
    raw.reply(AppMethod::ListApps, apps.clone(), Effect::NotSent);
    let s = Supervisor::with_app_engine(
        goat2_host_screen::screen::test_support::ensure_helper(),
        Some(raw.clone()),
    );
    let before = s
        .run(s.admit("t").unwrap(), request("before", CODE))
        .await
        .unwrap();
    assert_eq!(
        before.frame["value"]["code"], "reply_too_large",
        "{}",
        before.frame
    );

    // Now: the answer with_holders gives the cell.
    let bounded = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, LIMIT)
        .value
        .unwrap();
    let app = Arc::new(FakeApp::new());
    app.reply(AppMethod::ListApps, bounded, Effect::NotSent);
    app.reply(AppMethod::ListWindows, chrome_window, Effect::NotSent);
    app.reply(
        AppMethod::BindApp,
        json!({"binding": {"pid": 1437, "windowId": 4370}, "app_name": "Google Chrome", "bundle_id": CHROME}),
        Effect::NotSent,
    );
    let s = Supervisor::with_app_engine(
        goat2_host_screen::screen::test_support::ensure_helper(),
        Some(app.clone()),
    );
    let after = s
        .run(s.admit("t").unwrap(), request("after", CODE))
        .await
        .unwrap();
    assert_eq!(
        after.frame["value"],
        json!({"ok": true, "target": true}),
        "{}",
        after.frame
    );
    let calls: Vec<(AppMethod, Value)> = app
        .calls()
        .into_iter()
        .map(|c| (c.method, c.args))
        .collect();
    assert_eq!(calls[0].0, AppMethod::ListApps);
    assert_eq!(calls[1], (AppMethod::ListWindows, json!({"pid": 1437})));
    assert_eq!(calls[2].0, AppMethod::BindApp);
    assert_eq!(calls[2].1["bundle_id"], CHROME);
    assert_eq!(calls[2].1["window_id"], 4370);
    assert!(
        calls.iter().all(|(m, _)| *m != AppMethod::LaunchApp),
        "{calls:?}"
    );
}

/// More running processes than the cell can hold: screen.app({ bundleId }) launches nothing (a
/// cut that dropped the app's running row would have started a second copy).
#[tokio::test]
async fn screen_app_launches_nothing_when_running_apps_cannot_all_be_listed() {
    let code = format!(
        "try {{ await screen.app({{ bundleId: {CHROME:?} }}); return {{ ok: true }} }} catch (e) {{ return {{ code: e.code }} }}"
    );
    let apps = pc_apps(1500, 0);
    let bounded = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, LIMIT)
        .value
        .unwrap();
    let app = Arc::new(FakeApp::new());
    app.reply(AppMethod::ListApps, bounded, Effect::NotSent);
    let s = Supervisor::with_app_engine(
        goat2_host_screen::screen::test_support::ensure_helper(),
        Some(app.clone()),
    );
    let result = s
        .run(s.admit("t").unwrap(), request("incomplete", &code))
        .await
        .unwrap();
    assert_eq!(
        result.frame["value"],
        json!({"code": "target_missing"}),
        "{}",
        result.frame
    );
    let methods: Vec<AppMethod> = app.calls().into_iter().map(|c| c.method).collect();
    assert_eq!(methods, [AppMethod::ListApps]);
}
