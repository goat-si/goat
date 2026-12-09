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

/// A real Windows PC: 500 processes, 40 of them with windows, each windowed app's row
/// carrying its window rows; Google Chrome is row 437.
fn windows_pc_apps() -> Value {
    let apps: Vec<Value> = (0..500u32)
        .map(|i| {
            let (name, exe) = if i == 437 {
                (
                    "Google Chrome".to_owned(),
                    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".to_owned(),
                )
            } else {
                (
                    format!("Background Service {i}"),
                    format!("C:\\Program Files\\Vendor {i}\\Component\\service{i}.exe"),
                )
            };
            let windowed = i == 437 || i % 13 == 0;
            let windows: Vec<Value> = if windowed {
                (0..3)
                    .map(|w| json!({"window_id": i * 10 + w, "title": format!("{name} window {w} - a long document title"), "bounds": {"x": 0, "y": 0, "width": 1280, "height": 800}, "layer": 0, "is_on_screen": true}))
                    .collect()
            } else {
                Vec::new()
            };
            json!({"pid": 1000 + i, "name": name, "bundle_id": exe, "executable": exe, "launch_path": exe, "running": true, "active": false, "windows": windows})
        })
        .collect();
    json!({"apps": apps})
}

/// DESKTOP-7ITA50E: screen.app({ name: 'Google Chrome' }) failed reply_too_large on its
/// list_apps. The list is bounded to the cell's return limit, Chrome's row stays whole, and a
/// cut is marked.
#[test]
fn a_windows_app_list_over_the_return_limit_is_bounded_and_keeps_chrome() {
    let apps = windows_pc_apps();
    let limit = 64 * 1024;
    assert!(!fits_return(&apps, limit), "the fixture is over the limit");
    let held = [holder("other", Some("C:\\Other\\other.exe"), &[])];
    for holders in [None, Some(&[][..]), Some(&held[..])] {
        let out = with_holders(Some(&apps), ListKey::Apps, holders, None, limit);
        assert!(out.listed);
        let value = out.value.unwrap();
        assert!(fits_return(&value, limit), "{holders:?}");
        let rows = value["apps"].as_array().unwrap();
        let chrome: Vec<&Value> = rows
            .iter()
            .filter(|row| row["name"] == "Google Chrome")
            .collect();
        assert_eq!(chrome.len(), 1, "{holders:?}");
        assert_eq!(chrome[0]["pid"], 1437);
        assert_eq!(
            chrome[0]["bundle_id"],
            "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"
        );
        assert_eq!(chrome[0]["running"], true);
        assert_eq!(chrome[0]["window_count"], 3);
        // Every app with a window is listed; a cut says so and how many rows there were.
        let windowed = rows.iter().filter(|r| r["window_count"].as_u64() > Some(0));
        assert_eq!(windowed.count(), 40, "{holders:?}");
        assert!(rows.len() < 500, "{holders:?}");
        assert_eq!(value["truncated"], true);
        assert_eq!(value["totalCount"], 500);
    }
    // Room for every row once its windows are counted: nothing is cut.
    let compact = bound_app_list(apps.as_object().unwrap(), usize::MAX).unwrap();
    let room = serde_json::to_vec(&compact).unwrap().len();
    assert!(!fits_return(&apps, room));
    let roomy = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, room);
    let value = roomy.value.unwrap();
    assert_eq!(value["apps"].as_array().unwrap().len(), 500);
    assert!(value.get("truncated").is_none());
    assert!(value["apps"][437].get("windows").is_none());
    assert_eq!(value["apps"][437]["window_count"], 3);
    // The same list gives the same answer.
    assert_eq!(
        with_holders(Some(&apps), ListKey::Apps, None, None, limit).value,
        with_holders(Some(&apps), ListKey::Apps, None, None, limit).value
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
    let limit = goat2_contracts::screen_run::SCREEN_RETURN_BYTES as usize;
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
    let bounded = with_holders(Some(&apps), ListKey::Apps, Some(&[]), None, limit)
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
