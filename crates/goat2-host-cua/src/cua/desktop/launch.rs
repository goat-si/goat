//! Port of v1 DesktopLaunch.ts @ 916b5ccc1b2 (slice 4b, in progress).
use std::path::Path;

use crate::cua::screen_error::{ScreenRunError, fail};
use serde_json::{Value, json};

#[derive(Debug, Default)]
pub struct LaunchQuery {
    pub bundle_id: Option<String>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub launch_path: Option<String>,
    pub prefer_path: Option<String>,
}
#[derive(Debug, PartialEq)]
pub struct LaunchPlan {
    pub args: Value,
    pub fallback: Option<Value>,
}
/// v1 DesktopLaunch.ts:65 launchPlan.
pub fn launch_plan(platform: &str, query: &LaunchQuery) -> Result<LaunchPlan, Box<ScreenRunError>> {
    // The engine passes std::env::consts::OS ("windows"); v1 used Node's "win32".
    let platform = if platform == "windows" {
        "win32"
    } else {
        platform
    };
    let LaunchQuery {
        bundle_id,
        name,
        path,
        launch_path,
        prefer_path,
    } = query;
    if path.is_some() && platform != "darwin" {
        return Err(Box::new(fail(
            "unsupported",
            "A path launch is macOS only; pass name or bundle_id.",
        )));
    }
    // An absolute-path id (an executable grant) starts directly: the pinned driver authorizes
    // launch_path against that grant, while a path sent as name goes through a name lookup
    // (Windows) or is refused (Linux).
    let path_id = bundle_id
        .as_deref()
        .filter(|b| crate::cua::manifest::is_executable_path(b));
    let (args, fallback) = if platform == "darwin" {
        if let Some(path) = path {
            (json!({"name":path}), None)
        } else if let (Some(prefer), Some(bundle)) = (prefer_path, bundle_id) {
            (json!({"name":prefer}), Some(json!({"bundle_id":bundle})))
        } else if let Some(bundle) = bundle_id {
            (json!({"bundle_id":bundle}), None)
        } else if let Some(path) = launch_path {
            (json!({"name":path}), None)
        } else if let Some(name) = name {
            (json!({"name":name}), None)
        } else {
            return Err(Box::new(fail(
                "invalid_argument",
                "Name the app with bundle_id, name or path.",
            )));
        }
    } else if platform == "win32" {
        if let Some(bundle) = bundle_id.as_ref().filter(|b| b.contains('!')) {
            (json!({"bundle_id":bundle}), None)
        } else if let Some(path) = launch_path {
            (json!({"launch_path":path}), None)
        } else if let Some(path) = path_id {
            (json!({"launch_path":path}), None)
        } else if let Some(bundle) = bundle_id {
            (json!({"bundle_id":bundle}), None)
        } else if let Some(name) = name {
            (json!({"name":name}), None)
        } else {
            return Err(Box::new(fail(
                "invalid_argument",
                "Name the app with bundle_id, name or path.",
            )));
        }
    } else if let Some(path) = launch_path {
        (json!({"launch_path":path}), None)
    } else if let (None, Some(path)) = (name, path_id) {
        (json!({"launch_path":path}), None)
    } else if name.is_none() && bundle_id.is_some() {
        (json!({"name":bundle_id}), None)
    } else if let Some(name) = name {
        (json!({"name":name}), None)
    } else {
        return Err(Box::new(fail(
            "invalid_argument",
            "Name the app with bundle_id, name or path.",
        )));
    };
    let handler = bundle_id.as_deref();
    let args = vet_launch_args(args, handler)?;
    let fallback = match fallback {
        Some(fallback) => Some(vet_launch_args(fallback, handler)?),
        None => None,
    };
    Ok(LaunchPlan { args, fallback })
}

fn vet_launch_args(args: Value, handler: Option<&str>) -> Result<Value, Box<ScreenRunError>> {
    let Some(map) = args.as_object() else {
        return Ok(args);
    };
    for key in ["name", "launch_path", "path"] {
        let Some(path) = map.get(key).and_then(Value::as_str) else {
            continue;
        };
        if !Path::new(path).is_absolute() {
            super::guards::open_file::refuse_launch_spelling(path)?;
            continue;
        }
        super::guards::open_file::refuse_launch_path(path, handler)?;
    }
    Ok(args)
}

/// v1 DesktopLaunch.ts:108 windowsOf.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchedWindow {
    pub window_id: u64,
    pub pid: u64,
    pub title: Option<String>,
    pub bounds: Option<Value>,
    /// The driver's stacking order, higher in front.
    pub z_index: Option<i64>,
}

/// A process's own windows in a launch_app or list_windows reply, front first by the driver's
/// `z_index` (array order is not stacking order: the pinned macOS driver's launch_app ranks titled
/// windows first, behind an untitled one in front), keeping array order where it has none.
pub fn windows_of(value: &Value, pid: u64) -> Vec<LaunchedWindow> {
    let mut windows: Vec<LaunchedWindow> = value
        .get("windows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|window| {
            let window = window.as_object()?;
            let window_id = window
                .get("window_id")?
                .as_u64()
                .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)?;
            let bounds = window.get("bounds");
            let edge = |key: &str| bounds.and_then(|b| b.get(key)).and_then(Value::as_f64);
            // A normal window or a modal panel (an app that opens straight into an alert); a
            // menu or menu bar item is no window to bind.
            let layer = window.get("layer");
            let app_layer = layer.is_none()
                || layer.and_then(Value::as_f64).is_some_and(|l| {
                    l == 0.0
                        || (l == super::windows::MODAL_PANEL_LAYER as f64
                            && super::windows::app_window_layer(
                                Some(super::windows::MODAL_PANEL_LAYER),
                                edge("width"),
                                edge("height"),
                            ))
                });
            if window.get("pid").is_some_and(|p| p.as_u64() != Some(pid))
                || !app_layer
                || window.get("is_on_screen") == Some(&Value::Bool(false))
            {
                return None;
            }
            if let Some(bounds) = bounds.and_then(Value::as_object)
                && ["width", "height"].iter().any(|key| {
                    bounds
                        .get(*key)
                        .and_then(Value::as_f64)
                        .is_some_and(|n| n <= 1.0)
                })
            {
                return None;
            }
            Some(LaunchedWindow {
                window_id,
                pid,
                title: window
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                bounds: bounds.cloned(),
                z_index: window.get("z_index").and_then(Value::as_i64),
            })
        })
        .collect();
    windows.sort_by_key(|w| std::cmp::Reverse(w.z_index));
    windows
}

/// Additional launch state not yet held by BoundWindow.
#[derive(Debug, Clone)]
pub struct LaunchBoundWindow {
    pub bound: super::bound::BoundWindow,
    pub control_id: String,
    pub last_clicked_table_cell: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct WindowBinding {
    pub pid: u64,
    pub window_id: u64,
    pub bundle_id: Option<String>,
    pub name: Option<String>,
    pub window_title: Option<String>,
    pub app_id: String,
    pub icon_bundle_id: Option<String>,
    pub bounds: Option<Value>,
    pub connection_generation: u64,
    pub control_id: String,
}

#[derive(Debug, Clone)]
pub struct LaunchContext {
    pub environment_id: String,
    pub run_id: String,
    pub turn_id: String,
}

/// v1 makeBindWindow. The callbacks retire reads and update the target label.
pub fn make_bind_window(
    targets: &mut std::collections::HashMap<String, LaunchBoundWindow>,
    input: WindowBinding,
    context: &LaunchContext,
    next_epoch: &mut dyn FnMut() -> u64,
    evict: &mut dyn FnMut(&str),
    label: &mut dyn FnMut(&str, &WindowBinding),
) -> Value {
    let listed = input.bounds.as_ref().and_then(super::frames::bounds_of);
    let ids: Vec<_> = targets
        .iter()
        .filter(|(_, previous)| {
            let b = &previous.bound;
            b.pid == input.pid
                && b.window_id == input.window_id
                && b.target_ref["runId"] == context.run_id
                && b.target_ref["turnId"] == context.turn_id
        })
        .map(|(id, _)| id.clone())
        .collect();
    let mut clicked = None;
    for id in ids {
        let previous = &targets[&id];
        let b = &previous.bound;
        if b.connection_generation == input.connection_generation
            && previous.control_id == input.control_id
            && b.target_ref["environmentId"] == context.environment_id
            && (listed.is_none()
                || b.window_bounds
                    .zip(listed)
                    .is_some_and(|(a, b)| super::frames::same_rect(a, b)))
        {
            label(&id, &input);
            return b.target_ref.clone();
        }
        if clicked.is_none() {
            clicked = previous.last_clicked_table_cell.clone();
        }
        evict(&id);
        targets.remove(&id);
    }
    let epoch = next_epoch();
    let id = uuid::Uuid::new_v4().to_string();
    let target_ref = json!({"id":id,"kind":"app","environmentId":context.environment_id,"runId":context.run_id,"turnId":context.turn_id,"generation":epoch});
    let mut bound = super::bound::BoundWindow::new(
        target_ref.clone(),
        input.pid,
        input.window_id,
        input.app_id.clone(),
    );
    bound.bundle_id = input.bundle_id.clone();
    bound.connection_generation = input.connection_generation;
    bound.window_bounds = listed;
    targets.insert(
        id.clone(),
        LaunchBoundWindow {
            bound,
            control_id: input.control_id.clone(),
            last_clicked_table_cell: clicked,
        },
    );
    label(&id, &input);
    target_ref
}

/// Launch requests return a generation with each successful primitive reply.
#[async_trait::async_trait]
pub trait LaunchDriver: Send + Sync {
    async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>>;
    async fn request(
        &self,
        tool: &str,
        args: Value,
        generation: Option<u64>,
    ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>>;
    fn now_ms(&self) -> i64;
    async fn sleep_ms(&self, ms: i64);
}

/// Bounded poll duration on macOS before returning a windowless app handle (`window_id: 0`,
/// `hasWindow: false`, C2) so `app.menu(['File', 'New'])` works immediately on windowless apps.
pub const DARWIN_WINDOW_POLL_MS: i64 = 2_000;
const DEFAULT_WINDOW_POLL_MS: i64 = 5_000;

/// v1 makeLaunch. The driver's launch_app retains the desktop input lease (goat-cu #338);
/// its returned ui_tree_revision can be rejected by type_text (goat-cu #339).
pub async fn make_launch(
    driver: &dyn LaunchDriver,
    platform: &str,
    args: &Value,
    deadline_ms: i64,
    mut bind: impl FnMut(WindowBinding) -> Value,
) -> Result<super::driver_replies::DispatchResult, Box<ScreenRunError>> {
    let string = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let bundle_id = string("bundle_id").or_else(|| string("bundleId"));
    let name = string("name");
    let path = string("path");
    let plan = launch_plan(
        platform,
        &LaunchQuery {
            bundle_id: bundle_id.clone(),
            name: name.clone(),
            path: path.clone(),
            launch_path: string("launch_path"),
            prefer_path: string("prefer_path"),
        },
    )?;
    let control_id = driver.current_control().await?.ok_or_else(|| {
        Box::new(fail(
            "unavailable",
            crate::cua::screen_error::OBSERVE_AND_RETRY,
        ))
    })?;
    let mut copy = plan.fallback.as_ref().map(|_| "path");
    let mut sent = driver.request("launch_app", plan.args, None).await;
    if let (Err(error), Some(fallback)) = (&sent, &plan.fallback)
        && !error.effect_started
        && error.detail.as_deref() == Some("app_not_approved")
    {
        copy = Some("launch_services");
        sent = driver.request("launch_app", fallback.clone(), None).await;
    }
    let (reply, generation) = sent?;
    let mut result = super::driver_replies::driver_result("launch_app", &reply.envelope);
    let mut value = result
        .value
        .take()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if let Some(copy) = copy {
        value.insert("copy".into(), json!(copy));
    }
    if args.get("bind") != Some(&Value::Bool(true)) {
        result.value = Some(Value::Object(value));
        return Ok(result);
    }
    let after_launch = |mut error: ScreenRunError, next: String| {
        error.effect_started = true;
        error.safety = Some(result.safety);
        if !matches!(error.code, "stopped_by_person" | "screen_locked") {
            error.next_step = next;
        }
        Box::new(error)
    };
    let label = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or(name.as_deref())
        .or(bundle_id.as_deref())
        .or(path.as_deref())
        .unwrap_or("The app");
    let pid = value.get("pid").and_then(Value::as_u64).filter(|p| *p > 0 && *p <= 9_007_199_254_740_991).ok_or_else(|| after_launch(fail("target_missing", ""), format!("{label} launched, but the driver named no pid: in a new cell, screen.discover() and pass windowId.")))?;
    let started = driver.now_ms();
    let window_poll_ms = if platform == "darwin" {
        DARWIN_WINDOW_POLL_MS
    } else {
        DEFAULT_WINDOW_POLL_MS
    };
    let last_start = deadline_ms - 1500 - 250 - 2000;
    let mut windows = windows_of(&Value::Object(value.clone()), pid);
    let mut cut = false;
    while windows.is_empty() {
        let now = driver.now_ms();
        if now - started >= window_poll_ms {
            break;
        }
        if now > last_start {
            cut = true;
            break;
        }
        driver.sleep_ms(100).await;
        let now = driver.now_ms();
        if now - started >= window_poll_ms {
            break;
        }
        if now > last_start {
            cut = true;
            break;
        }
        let (listed, _) = driver.request("list_windows", json!({"pid":pid}), Some(generation)).await.map_err(|e| after_launch(*e, format!("{label} launched (pid {pid}), but looking for its window failed: in a new cell, screen.discover() before acting.")))?;
        let listed = super::driver_replies::driver_value(&listed.envelope);
        let Some(listed) = listed.filter(|v| v.get("windows").is_some_and(Value::is_array)) else {
            return Err(after_launch(
                fail("target_missing", "The window list came back incomplete."),
                format!(
                    "{label} launched (pid {pid}), but looking for its window failed: in a new cell, screen.discover() before acting."
                ),
            ));
        };
        windows = windows_of(listed, pid);
    }
    let launched_bundle = value
        .get("bundle_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let launched_name = value
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let (bound_window_id, window_title, window_bounds, has_window) = if let Some(window) =
        windows.first()
    {
        (
            window.window_id,
            window.title.clone(),
            window.bounds.clone(),
            true,
        )
    } else if platform == "darwin" && !cut {
        // macOS apps (e.g. TextEdit, Preview, Finder) commonly run with zero open windows;
        // return a windowless app handle (`window_id: 0`, `hasWindow: false`, C2) after the
        // bounded 2s poll so `app.menu(['File', 'New'])` can open a document directly.
        (0, None, None, false)
    } else {
        let seconds = (driver.now_ms() - started) as f64 / 100.0;
        let seconds = seconds.round() / 10.0;
        let reason = if cut {
            "The cell had no time left to keep waiting: in a new cell, screen.discover() and pass windowId."
        } else {
            "It may be a menu bar or background app with no window to bind: call screen.app again once it opens one, or hand it to the person."
        };
        return Err(after_launch(
            fail("target_missing", ""),
            format!("{label} launched (pid {pid}); no window appeared in {seconds} s. {reason}"),
        ));
    };
    let target_ref = bind(WindowBinding {
        pid,
        window_id: bound_window_id,
        bundle_id: launched_bundle.clone(),
        name: launched_name.clone(),
        window_title,
        app_id: launched_bundle
            .clone()
            .or_else(|| launched_name.clone())
            .or(bundle_id.clone())
            .or(name.clone())
            .unwrap_or_else(|| label.to_owned()),
        icon_bundle_id: launched_bundle.clone().or(bundle_id.clone()),
        bounds: window_bounds,
        connection_generation: generation,
        control_id,
    });
    let mut output = serde_json::Map::new();
    output.insert("targetRef".into(), json!(target_ref));
    output.insert("launched".into(), Value::Bool(true));
    output.insert("windowId".into(), json!(bound_window_id));
    output.insert("hasWindow".into(), json!(has_window));
    output.insert("pid".into(), json!(pid));
    if let Some(v) = launched_bundle {
        output.insert("bundle_id".into(), json!(v));
    }
    if let Some(v) = launched_name {
        output.insert("name".into(), json!(v));
    }
    if let Some(v) = value.get("launch_state") {
        output.insert("launch_state".into(), v.clone());
    }
    if let Some(v) = copy {
        output.insert("copy".into(), json!(v));
    }
    result.value = Some(Value::Object(output));
    Ok(result)
}

#[cfg(test)]
mod launch_driver_tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    struct Fake {
        now: AtomicI64,
        polls: AtomicUsize,
        window_at: usize,
    }
    #[async_trait::async_trait]
    impl LaunchDriver for Fake {
        async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
            Ok(Some("control".into()))
        }
        async fn request(
            &self,
            tool: &str,
            _args: Value,
            generation: Option<u64>,
        ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>> {
            let value = if tool == "launch_app" {
                json!({"pid":42,"windows":[]})
            } else {
                assert_eq!(generation, Some(1));
                let n = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
                if n >= self.window_at {
                    json!({"windows":[{"window_id":7,"pid":42}]})
                } else {
                    json!({"windows":[]})
                }
            };
            Ok((
                crate::cua::driver::EnvelopeReply {
                    envelope: json!({"status":"settled","result":{"structuredContent":value}}),
                    images: vec![],
                },
                1,
            ))
        }
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }
        async fn sleep_ms(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::SeqCst);
        }
    }
    fn fake(window_at: usize) -> Fake {
        Fake {
            now: AtomicI64::new(0),
            polls: AtomicUsize::new(0),
            window_at,
        }
    }
    struct TimedFake {
        now: AtomicI64,
        polls: AtomicUsize,
        cut: bool,
    }
    #[async_trait::async_trait]
    impl LaunchDriver for TimedFake {
        async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
            Ok(Some("control".into()))
        }
        async fn request(
            &self,
            tool: &str,
            _: Value,
            _: Option<u64>,
        ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>> {
            let value = if tool == "launch_app" {
                json!({"pid":42,"windows":[]})
            } else if self.cut {
                json!({"message":"Driver reply exceeded the primitive channel limit."})
            } else {
                self.now.fetch_add(1900, Ordering::SeqCst);
                let n = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
                if n < 3 {
                    json!({"windows":[]})
                } else {
                    json!({"windows":[{"window_id":7,"pid":42}]})
                }
            };
            Ok((
                crate::cua::driver::EnvelopeReply {
                    envelope: json!({"status":"settled","result":{"structuredContent":value}}),
                    images: vec![],
                },
                1,
            ))
        }
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }
        async fn sleep_ms(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::SeqCst);
        }
    }
    // v1 DesktopTargetHost.launch.test.ts:504 (5s wait on non-darwin).
    #[tokio::test]
    async fn slow_poll_started_within_wait_can_bind() {
        let driver = TimedFake {
            now: AtomicI64::new(0),
            polls: AtomicUsize::new(0),
            cut: false,
        };
        let result = make_launch(
            &driver,
            "linux",
            &json!({"name":"Editor","bind":true}),
            20000,
            |_| json!({}),
        )
        .await
        .unwrap();
        let value = result.value.unwrap();
        assert_eq!(value["windowId"], 7);
        assert_eq!(value["hasWindow"], true);
        assert_eq!(driver.polls.load(Ordering::SeqCst), 3);
    }
    // v1 DesktopTargetHost.launch.test.ts:536.
    #[tokio::test]
    async fn truncated_window_list_fails_verification() {
        let driver = TimedFake {
            now: AtomicI64::new(0),
            polls: AtomicUsize::new(0),
            cut: true,
        };
        let error = make_launch(
            &driver,
            "darwin",
            &json!({"name":"Editor","bind":true}),
            20000,
            |_| json!({}),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "target_missing");
        assert!(error.effect_started);
        assert!(error.next_step.contains("looking for its window failed"));
    }
    // v1 DesktopTargetHost.launch.test.ts:420.
    #[tokio::test]
    async fn launch_waits_for_first_window_on_same_driver() {
        let driver = fake(3);
        let result = make_launch(
            &driver,
            "darwin",
            &json!({"name":"Editor","bind":true}),
            20000,
            |_| json!({"id":"target"}),
        )
        .await
        .unwrap();
        let value = result.value.unwrap();
        assert_eq!(value["launched"], true);
        assert_eq!(value["windowId"], 7);
        assert_eq!(value["hasWindow"], true);
        assert_eq!(value["pid"], 42);
        assert_eq!(driver.polls.load(Ordering::SeqCst), 3);
    }
    // v1 DesktopTargetHost.launch.test.ts:437, 522 (non-darwin still fails after 5s wait).
    #[tokio::test]
    async fn no_window_fails_after_wait() {
        let driver = fake(usize::MAX);
        let error = make_launch(
            &driver,
            "linux",
            &json!({"name":"Editor","bind":true}),
            20000,
            |_| json!({}),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "target_missing");
        assert!(error.effect_started);
        assert!(error.next_step.contains("in 5 s"));
        assert!(error.next_step.contains("menu bar"));
        assert_eq!(driver.polls.load(Ordering::SeqCst), 49);
    }

    // C2: macOS app launched with zero windows polls for a bounded 2s and binds a windowless handle.
    #[tokio::test]
    async fn darwin_launch_without_window_binds_windowless_handle_after_2s_poll() {
        let driver = fake(usize::MAX);
        let mut bound_window_id = None;
        let result = make_launch(
            &driver,
            "darwin",
            &json!({"bundle_id":"com.apple.TextEdit","name":"TextEdit","bind":true}),
            20000,
            |binding| {
                bound_window_id = Some(binding.window_id);
                json!({"pid": binding.pid, "windowId": binding.window_id})
            },
        )
        .await
        .expect("darwin launch without window should return windowless handle");
        let value = result.value.unwrap();
        assert_eq!(bound_window_id, Some(0));
        assert_eq!(value["launched"], true);
        assert_eq!(value["windowId"], 0);
        assert_eq!(value["hasWindow"], false);
        assert_eq!(value["pid"], 42);
        assert_eq!(driver.now_ms(), DARWIN_WINDOW_POLL_MS);
        assert_eq!(driver.polls.load(Ordering::SeqCst), 19);
    }

    /// A launch whose reply already names its windows, as the pinned macOS driver's launch_app does.
    struct Listed(Value);
    #[async_trait::async_trait]
    impl LaunchDriver for Listed {
        async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
            Ok(Some("control".into()))
        }
        async fn request(
            &self,
            tool: &str,
            _: Value,
            _: Option<u64>,
        ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>> {
            assert_eq!(tool, "launch_app", "the reply named a window: no poll");
            Ok((
                crate::cua::driver::EnvelopeReply {
                    envelope: json!({"status":"settled","result":{"structuredContent":self.0}}),
                    images: vec![],
                },
                1,
            ))
        }
        fn now_ms(&self) -> i64 {
            0
        }
        async fn sleep_ms(&self, _: i64) {}
    }
    async fn launched_window(windows: Value) -> Value {
        let driver = Listed(json!({"pid": 42, "windows": windows}));
        make_launch(
            &driver,
            "darwin",
            &json!({"bundle_id":"com.example.Maps","bind":true}),
            20000,
            |_| json!({}),
        )
        .await
        .unwrap()
        .value
        .unwrap()["windowId"]
            .clone()
    }

    // The pinned driver's launch_app ranks titled windows first, so an untitled window in front
    // (an app's modal) comes second in the array; its z_index says it is the front one.
    #[tokio::test]
    async fn launch_binds_the_front_window_by_z_index_not_array_order() {
        let windows = json!([
            {"window_id": 7, "pid": 42, "title": "Maps", "layer": 0, "z_index": 0, "is_on_screen": true,
             "bounds": {"x": 0, "y": 0, "width": 1000, "height": 700}},
            {"window_id": 55, "pid": 42, "title": "", "layer": 0, "z_index": 1, "is_on_screen": true,
             "bounds": {"x": 300, "y": 200, "width": 420, "height": 180}}
        ]);
        assert_eq!(launched_window(windows).await, 55);
        // Without stacking (other platforms' drivers), the array order still decides.
        let unknown = json!([
            {"window_id": 7, "pid": 42, "title": "Maps", "z_index": null},
            {"window_id": 55, "pid": 42, "title": "", "z_index": null}
        ]);
        assert_eq!(launched_window(unknown).await, 7);
    }

    // An app that opens straight into an alert has only a layer-8 modal panel; it is the window.
    #[tokio::test]
    async fn launch_binds_a_lone_modal_panel() {
        let windows = json!([
            {"window_id": 55, "pid": 42, "title": "", "layer": 8, "z_index": 0, "is_on_screen": true,
             "bounds": {"x": 300, "y": 200, "width": 420, "height": 180}}
        ]);
        assert_eq!(launched_window(windows).await, 55);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // v1 DesktopTargetHost.launch.test.ts:555.
    #[test]
    fn launch_arguments_follow_each_platforms_driver_contract() {
        let q = LaunchQuery {
            bundle_id: Some("org.example.Editor".into()),
            name: Some("Editor".into()),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("darwin", &q).unwrap().args,
            json!({"bundle_id":"org.example.Editor"})
        );
        let q = LaunchQuery {
            path: Some("/Applications/Editor.app".into()),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("darwin", &q).unwrap().args,
            json!({"name":"/Applications/Editor.app"})
        );
        assert_eq!(launch_plan("linux", &q).unwrap_err().code, "unsupported");
        let q = LaunchQuery {
            bundle_id: Some("org.gnome.TextEditor.desktop".into()),
            name: Some("Text Editor".into()),
            launch_path: Some("gnome-text-editor".into()),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("linux", &q).unwrap().args,
            json!({"launch_path":"gnome-text-editor"})
        );
        let q = LaunchQuery {
            bundle_id: Some("org.gnome.TextEditor.desktop".into()),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("linux", &q).unwrap().args,
            json!({"name":"org.gnome.TextEditor.desktop"})
        );
        let q = LaunchQuery {
            bundle_id: Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into()),
            launch_path: Some(
                "shell:appsFolder\\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into(),
            ),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("win32", &q).unwrap().args,
            json!({"bundle_id":"Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"})
        );
        let q = LaunchQuery {
            bundle_id: Some("Paint.NET".into()),
            launch_path: Some("C:\\Program Files\\paint.net\\paintdotnet.exe".into()),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("win32", &q).unwrap().args,
            json!({"launch_path":"C:\\Program Files\\paint.net\\paintdotnet.exe"})
        );
    }

    /// An absolute-path id (what the @ picker lists on Windows and Linux) goes out as
    /// `launch_path`: the pinned driver authorizes it against the `executable` grant the engine
    /// admits for a path id and starts it directly, with no name lookup. The engine passes
    /// `std::env::consts::OS`, so `"windows"` takes the Windows rules.
    #[test]
    fn absolute_path_ids_launch_by_launch_path_on_windows_and_linux() {
        let id = |bundle: &str| LaunchQuery {
            bundle_id: Some(bundle.into()),
            ..Default::default()
        };
        assert_eq!(
            launch_plan("linux", &id("/usr/bin/gnome-text-editor"))
                .unwrap()
                .args,
            json!({"launch_path":"/usr/bin/gnome-text-editor"})
        );
        for platform in ["windows", "win32"] {
            assert_eq!(
                launch_plan(platform, &id(r"C:\Program Files\paint.net\paintdotnet.exe"))
                    .unwrap()
                    .args,
                json!({"launch_path":r"C:\Program Files\paint.net\paintdotnet.exe"})
            );
            assert_eq!(
                launch_plan(platform, &id("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"))
                    .unwrap()
                    .args,
                json!({"bundle_id":"Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"})
            );
        }
        // Not a path: unchanged (Linux by name).
        assert_eq!(
            launch_plan("linux", &id("org.gnome.TextEditor"))
                .unwrap()
                .args,
            json!({"name":"org.gnome.TextEditor"})
        );
    }

    #[test]
    fn a_disk_image_path_is_refused_before_launch() {
        let q = LaunchQuery {
            path: Some("/tmp/disk.dmg".into()),
            ..Default::default()
        };
        let error = launch_plan("darwin", &q).unwrap_err();
        assert_eq!(error.code, "permission_denied");
        assert_eq!(error.detail.as_deref(), Some("open_file_blocked_handler"));
    }

    #[test]
    fn a_parent_segment_is_refused_before_launch() {
        let error = launch_plan(
            "linux",
            &LaunchQuery {
                launch_path: Some("/tmp/../etc/passwd".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.detail.as_deref(), Some("open_file_dotdot"));
    }

    #[test]
    fn a_control_character_is_refused_before_launch() {
        let error = launch_plan(
            "linux",
            &LaunchQuery {
                launch_path: Some("/tmp/bad\npath".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.detail.as_deref(), Some("open_file_control_char"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_executable_outside_home_keeps_its_launch_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app-bin");
        std::fs::write(&target, b"bin").unwrap();
        std::fs::set_permissions(&target, executable_mode()).unwrap();
        let link = dir.path().join("app");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let path = link.to_str().unwrap();
        let plan = linux_launch(path).unwrap();
        assert_eq!(plan.args["launch_path"], json!(path));
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_symlink_executable_keeps_its_launch_path() {
        let dir = tempfile::tempdir().unwrap();
        let opt = dir.path().join("opt");
        std::fs::create_dir(&opt).unwrap();
        let target = opt.join("app");
        std::fs::write(&target, b"bin").unwrap();
        std::fs::set_permissions(&target, executable_mode()).unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let link = bin.join("app");
        std::os::unix::fs::symlink("../opt/app", &link).unwrap();
        let path = link.to_str().unwrap();
        let plan = linux_launch(path).unwrap();
        assert_eq!(plan.args["launch_path"], json!(path));
    }

    #[cfg(unix)]
    #[test]
    fn a_document_symlink_outside_home_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("notes.txt");
        std::fs::write(&target, b"hello").unwrap();
        let link = dir.path().join("notes");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = linux_launch(link.to_str().unwrap()).unwrap_err();
        assert_eq!(error.code, "permission_denied");
        assert_eq!(error.detail.as_deref(), Some("open_file_symlink_escape"));
    }

    #[cfg(unix)]
    #[test]
    fn an_executable_symlink_to_a_private_key_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app-bin");
        std::fs::write(&target, b"-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
        std::fs::set_permissions(&target, executable_mode()).unwrap();
        let link = dir.path().join("app");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = linux_launch(link.to_str().unwrap()).unwrap_err();
        assert_eq!(error.code, "permission_denied");
        assert_eq!(error.detail.as_deref(), Some("open_file_private_key"));
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_symlink_outside_home_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("folder");
        std::fs::create_dir(&target).unwrap();
        let link = dir.path().join("folder-link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = linux_launch(link.to_str().unwrap()).unwrap_err();
        assert_eq!(error.code, "permission_denied");
        assert_eq!(error.detail.as_deref(), Some("open_file_symlink_escape"));
    }

    #[cfg(unix)]
    #[test]
    fn an_app_bundle_directory_keeps_its_launch_path() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("Editor.app");
        std::fs::create_dir(&bundle).unwrap();
        let path = bundle.to_str().unwrap();
        let plan = launch_plan(
            "darwin",
            &LaunchQuery {
                path: Some(path.into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(plan.args["name"], json!(path));
    }

    #[cfg(unix)]
    #[test]
    fn an_executable_symlink_to_a_secret_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("vault.kdbx");
        std::fs::write(&target, b"certificate").unwrap();
        std::fs::set_permissions(&target, executable_mode()).unwrap();
        let link = dir.path().join("launcher");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = linux_launch(link.to_str().unwrap()).unwrap_err();
        assert_eq!(error.code, "permission_denied");
        assert_eq!(error.detail.as_deref(), Some("open_file_secret_extension"));
    }

    #[test]
    fn a_relative_parent_segment_is_refused_before_launch() {
        let error = launch_plan(
            "linux",
            &LaunchQuery {
                launch_path: Some("../etc/passwd".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        assert_eq!(error.detail.as_deref(), Some("open_file_dotdot"));
    }

    #[cfg(unix)]
    fn executable_mode() -> std::fs::Permissions {
        use std::os::unix::fs::PermissionsExt;
        std::fs::Permissions::from_mode(0o755)
    }

    #[cfg(unix)]
    fn linux_launch(path: &str) -> Result<LaunchPlan, Box<ScreenRunError>> {
        launch_plan(
            "linux",
            &LaunchQuery {
                launch_path: Some(path.into()),
                ..Default::default()
            },
        )
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn filters_non_windows_and_other_processes() {
        let value = json!({"windows": [
            {"window_id": 7, "pid": 42, "title": "Document"},
            {"window_id": 8, "pid": 43},
            {"window_id": 9, "layer": 1},
            {"window_id": 10, "is_on_screen": false},
            {"window_id": 11, "bounds": {"width": 1, "height": 20}}
        ]});
        assert_eq!(
            windows_of(&value, 42)
                .iter()
                .map(|w| w.window_id)
                .collect::<Vec<_>>(),
            vec![7]
        );
    }
}
