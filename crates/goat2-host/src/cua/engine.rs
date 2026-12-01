//! The desktop app engine behind screen.app (P3-S's AppEngine port, screen/app_port.rs) over
//! goat-cu's cua-driver (cua-driver-rs-v0.69.0-goat.1): one driver per host, started with a
//! capability manifest that admits exactly the apps a person allowed, the approval / pause /
//! lease gates before any app call, and v1's desktop engine (cua::desktop, ported line by line
//! from v1 apps/server/src/screenCode/DesktopTargetHost.ts @ 916b5ccc1b2) for each method.
//!
//! What this part covers, and what is refused (typed, NotSent) until the next parts land:
//! - list_apps, list_windows (with other threads' use marked), bind_app (v1 bindApp's window
//!   matching), get_window_state / get_accessibility_tree (v1 runDesktopObserve), and the
//!   inputs click, right_click, scroll, drag, type_text, press_key, set_value, bring_to_front
//!   (v1 prepareDesktopInput + the driver's own outcome, as v1 runInputAlone without verify).
//! - Refused for now: launch_app, select_text, invoke_menu, verify_state, hover (no
//!   move_cursor in the pinned driver), list_menu_bar_extras (the manifest excludes it, owner
//!   ruling), and screenshot (the no-image-under-secure-input rule needs its test first, owner
//!   ruling on AppImage).
//! - Approvals: an app with no answer gets one needs-you decision (Allow once / Always allow /
//!   Deny) through [ApprovalDesk] and the call is refused app_needs_approval, nothing sent; the
//!   next call reads the answer. Always allow lives in memory for now (persisted later).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId};
use serde_json::{Map, Value, json};

use super::approvals::{AppAnswer, AppApprovals, AppVerdict};
use super::desktop::bound::BoundWindow;
use super::desktop::driver_replies::{DispatchCategory, driver_error, driver_result, driver_value};
use super::desktop::host::{ListKey, with_holders};
use super::desktop::input_plan::{DriverVersions, prepare_desktop_input};
use super::desktop::observations::ScreenObservations;
use super::desktop::observe::{ObserveCall, ObserveDeps, ObserveDriver, run_observe};
use super::desktop::windows::{listing_proves_absent, match_bind_window};
use super::driver::{CuaDriver, DriverLaunch, EnvelopeReply};
use super::leases::{AppLeases, Refusal, ScreenPause, admit, need_for};
use super::manifest::{AdmittedApp, app_key, capability_manifest};
use super::screen_error::{ScreenRunError, fail};
use crate::screen::app_port::{
    AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply, Effect,
};

/// Where a person answers an app approval: the host's needs-you requests.
#[async_trait]
pub trait ApprovalDesk: Send + Sync {
    /// Open the Allow once / Always allow / Deny request for `app` in `thread`'s `run`, once
    /// (a second call for the same thread, run and app finds the first).
    async fn ask(&self, thread: &ThreadId, run: &RunId, app: &str) -> Result<(), ()>;
    /// The person's answer to that request, once they gave one.
    async fn answer(&self, thread: &ThreadId, run: &RunId, app: &str) -> Option<AppAnswer>;
}

/// How long a readiness answer is reused (the probe starts a driver).
const READY_FOR: Duration = Duration::from_secs(10);

struct Inner {
    driver: Option<CuaDriver>,
    generation: u64,
    /// Bundle ids the running driver's manifest admits.
    admitted: BTreeSet<String>,
    approvals: AppApprovals,
    leases: AppLeases,
    pause: ScreenPause,
    /// bind_app's answers: (thread, pid, window) -> (app id, bundle id).
    bindings: HashMap<(ThreadId, u64, u64), (String, Option<String>)>,
    /// Bound windows by (thread, targetRef id).
    bound: HashMap<(ThreadId, String), BoundWindow>,
    observations: HashMap<ThreadId, ScreenObservations>,
    epoch: u64,
}

pub struct CuaAppEngine {
    launch: Option<DriverLaunch>,
    probe: Option<DriverLaunch>,
    desk: Arc<dyn ApprovalDesk>,
    inner: tokio::sync::Mutex<Inner>,
    ready: std::sync::Mutex<Option<(std::time::Instant, AppReadiness)>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn deadline_ms(deadline: tokio::time::Instant) -> i64 {
    now_ms()
        + deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .as_millis() as i64
}

fn instant_of(deadline_ms: i64) -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_millis((deadline_ms - now_ms()).max(0) as u64)
}

/// The static text the port allows for each v1 ScreenRunError code (dynamic detail stays in the
/// host's own log; owner ruling on AppError).
fn static_text(code: &str) -> (&'static str, &'static str) {
    match code {
        "invalid_argument" => (
            "The call's arguments are not valid.",
            "Check the arguments against the screen API and call again.",
        ),
        "stale_reference" => (
            "The target or element is from an older read.",
            "Observe the window again and use the new references.",
        ),
        "target_missing" => (
            "The window or element is gone.",
            "Call screen.discover() and bind a window that exists.",
        ),
        "target_ambiguous" => (
            "More than one window or element matches.",
            "Call screen.discover() and bind by window_id.",
        ),
        "unsupported" => (
            "This is not supported here.",
            "Use another screen method for this step.",
        ),
        "permission_denied" => (
            "The driver refused the input.",
            "Observe the window; the input was refused before it reached the app.",
        ),
        "unknown_outcome" => (
            "The input may have reached the app; its outcome is unknown.",
            "Observe the window before doing anything else; do not resend it unchanged.",
        ),
        "user_interacting" => (
            "A person is using the screen.",
            "Wait until the person is done, then observe and call again.",
        ),
        "screen_locked" => (
            "The screen is locked.",
            "Ask the person to unlock the screen, then observe and call again.",
        ),
        "stopped_by_person" => (
            "A person stopped computer use.",
            "Wait for the person, then make a new request.",
        ),
        "timeout" => (
            "The call ran out of time.",
            "Observe the window, then call again with fewer steps.",
        ),
        _ => (
            "The app call did not complete.",
            "Observe the desktop and try again.",
        ),
    }
}

/// A v1 ScreenRunError as the port's static AppError; an effect that may have started stays
/// possibly started (Unknown), never nothing sent.
pub fn app_error(error: &ScreenRunError) -> AppError {
    let (message, next_step) = static_text(error.code);
    let effect = if error.effect_started {
        Effect::Unknown
    } else {
        Effect::NotSent
    };
    tracing::debug!(target: "goat2_host::cua::engine", code = error.code, detail = %error.next_step, "app call refused or failed");
    #[cfg(test)]
    eprintln!(
        "app_error: {} | {} | {:?}",
        error.code, error.next_step, error.evidence
    );
    AppError::new(error.code, message, effect).with_next_step(next_step)
}

fn not_sent(code: &'static str, message: &'static str, next_step: &'static str) -> AppError {
    AppError::new(code, message, Effect::NotSent).with_next_step(next_step)
}

/// The driver as the observe path reads it.
struct ObserveVia<'a> {
    driver: &'a CuaDriver,
}

#[async_trait]
impl ObserveDriver for ObserveVia<'_> {
    async fn read(
        &self,
        _bound: &mut BoundWindow,
        args: Value,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        Ok(self
            .driver
            .call_envelope("get_window_state", args, instant_of(deadline_ms))
            .await)
    }
    async fn list_windows(
        &self,
        pid: u64,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        Ok(self
            .driver
            .call_envelope("list_windows", json!({"pid": pid}), instant_of(deadline_ms))
            .await)
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The inputs this part sends (v1 tool names; right_click stays right_click).
fn input_tool(method: AppMethod) -> Option<&'static str> {
    Some(match method {
        AppMethod::Click => "click",
        AppMethod::RightClick => "right_click",
        AppMethod::Scroll => "scroll",
        AppMethod::Drag => "drag",
        AppMethod::TypeText => "type_text",
        AppMethod::PressKey => "press_key",
        AppMethod::SetValue => "set_value",
        AppMethod::BringToFront => "bring_to_front",
        _ => return None,
    })
}

impl CuaAppEngine {
    /// The engine for a host whose data dir is `data_dir`: its driver beside goat2-host (or
    /// GOAT2_CUA_DRIVER outside an app bundle), its own state dir.
    pub fn for_host(data_dir: &std::path::Path, desk: Arc<dyn ApprovalDesk>) -> Self {
        Self::new(
            DriverLaunch::for_host(data_dir.join("cua")),
            super::status::launch_for(data_dir),
            desk,
        )
    }

    pub fn new(
        launch: Option<DriverLaunch>,
        probe: Option<DriverLaunch>,
        desk: Arc<dyn ApprovalDesk>,
    ) -> Self {
        Self {
            launch,
            probe,
            desk,
            inner: tokio::sync::Mutex::new(Inner {
                driver: None,
                generation: 0,
                admitted: BTreeSet::new(),
                approvals: AppApprovals::default(),
                leases: AppLeases::default(),
                pause: ScreenPause::default(),
                bindings: HashMap::new(),
                bound: HashMap::new(),
                observations: HashMap::new(),
                epoch: 0,
            }),
            ready: std::sync::Mutex::new(None),
        }
    }

    /// The running driver, restarted when the apps it must admit changed (v1 restarted its
    /// driver with a new manifest too). A restart retires every bound window's driver-held reads.
    async fn driver<'a>(
        &self,
        inner: &'a mut Inner,
        admit_app: Option<&str>,
        deadline: tokio::time::Instant,
    ) -> Result<&'a CuaDriver, AppError> {
        let Some(launch) = &self.launch else {
            return Err(not_sent(
                "computer_use_driver_missing",
                "This build has no computer use driver.",
                "Install a GOAT 2 build that includes computer use.",
            ));
        };
        let mut wanted = inner.admitted.clone();
        if let Some(app) = admit_app {
            wanted.insert(app.to_owned());
        }
        // `if let Some(d) = inner.driver.as_ref() { return Ok(d) }` is refused by today's borrow
        // checker (the driver is replaced below), hence the checked expect.
        #[allow(clippy::unnecessary_unwrap)]
        if inner.driver.is_some() && wanted == inner.admitted {
            return Ok(inner.driver.as_ref().expect("checked"));
        }
        // Bounded by the call's deadline (5a review P2): a driver that hangs while stopping or
        // starting refuses this call instead of holding every app call behind it.
        let late = || {
            not_sent(
                "computer_use_unavailable",
                "The computer use driver did not start in time.",
                "Quit and reopen GOAT 2, then make a new request.",
            )
        };
        if let Some(old) = inner.driver.take() {
            tokio::time::timeout_at(deadline, old.shutdown())
                .await
                .map_err(|_| late())?;
        }
        let apps: Vec<AdmittedApp> = wanted.iter().cloned().map(AdmittedApp::BundleId).collect();
        let manifest = capability_manifest(&apps, None);
        let started = tokio::time::timeout_at(deadline, CuaDriver::start(launch, &manifest))
            .await
            .map_err(|_| late())?;
        let driver = started.map_err(|e| {
            tracing::warn!(target: "goat2_host::cua::engine", "driver start: {e}");
            not_sent(
                "computer_use_unavailable",
                "The computer use driver did not start.",
                "Quit and reopen GOAT 2, then make a new request.",
            )
        })?;
        inner.generation += 1;
        inner.admitted = wanted;
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
            bound.connection_generation = inner.generation;
        }
        for observations in inner.observations.values_mut() {
            *observations = ScreenObservations::default();
        }
        Ok(inner.driver.insert(driver))
    }

    /// The approval gate for one app (v1's per-session admission, GOAT 2 scopes).
    async fn approved(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        app: &str,
    ) -> Result<(), AppError> {
        match inner.approvals.verdict(&ctx.thread, &ctx.run_id, app) {
            AppVerdict::Allowed => return Ok(()),
            AppVerdict::Denied => {
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            AppVerdict::Excluded => {
                return Err(not_sent(
                    "app_excluded",
                    "GOAT never controls this app.",
                    "Do this step another way, or ask the person to do it.",
                ));
            }
            AppVerdict::Ask => {}
        }
        if let Some(answer) = self.desk.answer(&ctx.thread, &ctx.run_id, app).await
            && inner
                .approvals
                .answer(&ctx.thread, &ctx.run_id, app, answer)
                .is_ok()
        {
            return Box::pin(self.approved(inner, ctx, app)).await;
        }
        if self.desk.ask(&ctx.thread, &ctx.run_id, app).await.is_err() {
            return Err(not_sent(
                "app_needs_approval",
                "This app needs the person's approval, and the request could not be opened.",
                "Ask the person in the conversation to allow the app, then make a new request.",
            ));
        }
        Err(not_sent(
            "app_needs_approval",
            "The person has not allowed this app yet.",
            "Tell the person GOAT is asking to use the app (Allow once, Always allow or Deny), wait for the answer, then call again.",
        ))
    }

    fn bound_key(ctx: &AppCallCtx) -> Option<(ThreadId, String)> {
        let id = ctx.target_ref.as_ref()?.get("id")?.as_str()?;
        Some((ctx.thread.clone(), id.to_owned()))
    }

    /// The bound window for this call, created from bind_app's answer on its first use.
    fn bound_window<'a>(
        inner: &'a mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<&'a mut BoundWindow, AppError> {
        let stale = || {
            not_sent(
                "stale_reference",
                "The target is not bound on this host.",
                "Bind the window again with screen.app(...).",
            )
        };
        let (binding, key) = match (ctx.binding, Self::bound_key(ctx)) {
            (Some(b), Some(k)) => (b, k),
            _ => return Err(stale()),
        };
        let pid = u64::try_from(binding.pid).map_err(|_| stale())?;
        if !inner.bound.contains_key(&key) {
            let (app_id, bundle_id) = inner
                .bindings
                .get(&(ctx.thread.clone(), pid, binding.window_id))
                .cloned()
                .ok_or_else(stale)?;
            let target_ref = ctx.target_ref.clone().expect("keyed above");
            let mut bound = BoundWindow::new(target_ref, pid, binding.window_id, app_id);
            bound.bundle_id = bundle_id;
            bound.connection_generation = inner.generation;
            inner.bound.insert(key.clone(), bound);
        }
        let bound = inner.bound.get_mut(&key).expect("inserted");
        if bound.pid != pid || bound.window_id != binding.window_id {
            return Err(stale());
        }
        if let Some(target_ref) = &ctx.target_ref {
            bound.target_ref = target_ref.clone();
        }
        Ok(bound)
    }

    async fn list(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        method: AppMethod,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let (tool, key) = if method == AppMethod::ListApps {
            ("list_apps", ListKey::Apps)
        } else {
            ("list_windows", ListKey::Windows)
        };
        let filter = match args.get("pid").and_then(Value::as_u64) {
            Some(pid) if tool == "list_windows" && pid > 0 => json!({"pid": pid}),
            _ => json!({}),
        };
        let driver = self.driver(inner, None, ctx.deadline).await?;
        let reply = driver
            .call_envelope(tool, filter.clone(), ctx.deadline)
            .await;
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&filter)) {
            return Err(app_error(&error));
        }
        let holders = inner.leases.app_holders(&ctx.thread, now_ms());
        let discovered = with_holders(
            driver_value(&reply.envelope),
            key,
            Some(&holders),
            None,
            ctx.limits.return_bytes as usize,
        );
        Ok(AppReply {
            value: discovered.value.unwrap_or(Value::Null),
            effect: Effect::NotSent,
            image: None,
        })
    }

    /// v1 bindApp (DesktopTargetHost.ts:400-640): the window the cell named, checked against the
    /// driver's own lists; the dispatcher mints the targetRef from the binding answered here.
    async fn bind(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let string = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let bundle_id = string("bundle_id").or_else(|| string("bundleId"));
        let name = string("name");
        let requested = args
            .get("window_id")
            .or_else(|| args.get("windowId"))
            .and_then(Value::as_u64)
            .filter(|w| *w > 0)
            .ok_or_else(|| {
                not_sent(
                    "invalid_argument",
                    "bind_app needs a window_id.",
                    "Pass window_id from screen.discover(), with or without a name.",
                )
            })?;
        let apps = self
            .driver(inner, None, ctx.deadline)
            .await?
            .call_envelope("list_apps", json!({}), ctx.deadline)
            .await;
        if let Some(error) = driver_error(&apps.envelope, Some("list_apps"), None) {
            return Err(app_error(&error));
        }
        let listed = driver_value(&apps.envelope)
            .and_then(|v| v.get("apps"))
            .cloned();
        // The driver reads an app's windows only once the manifest admits it, so the app is
        // approved (and admitted) before its own windows are listed, as v1 admitted apps before
        // any use. Its bundle id is the cell's, or the one list_apps gives the named app.
        let app_bundle = bundle_id.clone().or_else(|| {
            listed
                .as_ref()?
                .as_array()?
                .iter()
                .find(|app| {
                    name.is_some() && app.get("name").and_then(Value::as_str) == name.as_deref()
                })?
                .get("bundle_id")?
                .as_str()
                .map(str::to_owned)
        });
        if let Some(app) = &app_bundle {
            self.approved(inner, ctx, app).await?;
        }
        let driver = self
            .driver(inner, app_bundle.as_deref(), ctx.deadline)
            .await?;
        let pids: BTreeSet<u64> = listed
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|app| match &bundle_id {
                Some(b) => app.get("bundle_id").and_then(Value::as_str) == Some(b.as_str()),
                None => {
                    name.is_some() && app.get("name").and_then(Value::as_str) == name.as_deref()
                }
            })
            .filter_map(|app| app.get("pid").and_then(Value::as_u64))
            .collect();
        if bundle_id.is_some() && listed.as_ref().is_some_and(Value::is_array) && pids.is_empty() {
            return Err(app_error(&fail("target_missing", "")));
        }
        let only_pid = (listed.as_ref().is_some_and(Value::is_array) && pids.len() == 1)
            .then(|| *pids.iter().next().expect("one"));
        let filter = match (only_pid, &bundle_id) {
            (Some(pid), _) => Some(json!({"pid": pid})),
            (None, Some(b)) if !listed.as_ref().is_some_and(Value::is_array) => {
                Some(json!({"app": b}))
            }
            _ => None,
        };
        let mut bundle_filtered =
            cfg!(target_os = "macos") && filter.as_ref().is_some_and(|f| f.get("app").is_some());
        let mut windows = driver
            .call_envelope(
                "list_windows",
                filter.clone().unwrap_or_else(|| json!({})),
                ctx.deadline,
            )
            .await;
        let mut absence_unproven = false;
        let has_window = |reply: &EnvelopeReply| {
            driver_value(&reply.envelope)
                .and_then(|v| v.get("windows"))
                .and_then(Value::as_array)
                .is_some_and(|w| {
                    w.iter()
                        .any(|w| w.get("window_id") == Some(&json!(requested)))
                })
        };
        if filter.is_some()
            && driver_value(&windows.envelope)
                .and_then(|v| v.get("windows"))
                .is_some_and(Value::is_array)
            && !has_window(&windows)
        {
            absence_unproven = !listing_proves_absent(driver_value(&windows.envelope), requested);
            windows = driver
                .call_envelope("list_windows", json!({}), ctx.deadline)
                .await;
            bundle_filtered = false;
        }
        if let Some(error) = driver_error(&windows.envelope, Some("list_windows"), None) {
            return Err(app_error(&error));
        }
        let listed_windows = driver_value(&windows.envelope)
            .and_then(|v| v.get("windows"))
            .filter(|w| w.is_array());
        let Some(listed_windows) = listed_windows else {
            return Err(not_sent(
                "downstream_failure",
                "The window list came back incomplete, so nothing was bound.",
                "Try again.",
            ));
        };
        let matched = match_bind_window(
            listed.as_ref(),
            Some(listed_windows),
            bundle_id.as_deref(),
            name.as_deref(),
            requested,
            bundle_filtered,
        );
        let (pid, app_row, value) = match matched {
            Ok(found) => found,
            Err(error)
                if error.detail.as_deref() == Some("window_gone")
                    && (absence_unproven
                        || !listing_proves_absent(driver_value(&windows.envelope), requested)) =>
            {
                return Err(not_sent(
                    "downstream_failure",
                    "The driver's window list may be incomplete, so nothing was bound.",
                    "Try again.",
                ));
            }
            Err(error) => return Err(app_error(&error)),
        };
        let row_bundle = app_row
            .as_ref()
            .and_then(|r| r.get("bundle_id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or(bundle_id.clone());
        let app_id = row_bundle
            .clone()
            .or(name.clone())
            .unwrap_or_else(|| format!("pid {pid}"));
        inner
            .bindings
            .insert((ctx.thread.clone(), pid, requested), (app_id, row_bundle));
        let mut value = match value {
            Value::Object(map) => map,
            other => Map::from_iter([("window".to_owned(), other)]),
        };
        value.insert("binding".into(), json!({"pid": pid, "windowId": requested}));
        Ok(AppReply {
            value: Value::Object(value),
            effect: Effect::NotSent,
            image: None,
        })
    }

    async fn observe(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let app = {
            let bound = Self::bound_window(inner, ctx)?;
            bound
                .bundle_id
                .clone()
                .unwrap_or_else(|| bound.app_id.clone())
        };
        self.approved(inner, ctx, &app).await?;
        let generation = inner.generation;
        self.driver(inner, Some(&app), ctx.deadline).await?;
        let Inner {
            driver,
            bound,
            observations,
            epoch,
            ..
        } = inner;
        let driver = driver.as_ref().expect("started above");
        let key = Self::bound_key(ctx).expect("bound above");
        let bound = bound.get_mut(&key).expect("bound above");
        if bound.connection_generation != generation {
            bound.connection_generation = generation;
        }
        let call = ObserveCall {
            capture: false,
            call_id: ctx.call_id,
            cell_id: ctx.cell_id.clone(),
            deadline_ms: deadline_ms(ctx.deadline),
            tree_bytes: ctx.limits.tree_bytes as usize,
            return_bytes: ctx.limits.return_bytes as usize,
            jpeg: true,
            model_fit: false,
        };
        let empty = Map::new();
        let args = args.as_object().unwrap_or(&empty);
        let mut deps = ObserveDeps {
            observations: observations.entry(ctx.thread.clone()).or_default(),
            known_windows: None,
            epoch,
        };
        match run_observe(&ObserveVia { driver }, &mut deps, bound, &call, args).await {
            Ok(outcome) => Ok(AppReply {
                value: outcome.value,
                effect: Effect::NotSent,
                image: None,
            }),
            Err(error) => {
                if error.evict_target {
                    observations
                        .entry(ctx.thread.clone())
                        .or_default()
                        .evict_target(&key.1);
                    inner.bound.remove(&key);
                }
                Err(app_error(&error.error))
            }
        }
    }

    async fn input(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        tool: &'static str,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let app = {
            let bound = Self::bound_window(inner, ctx)?;
            bound
                .bundle_id
                .clone()
                .unwrap_or_else(|| bound.app_id.clone())
        };
        self.approved(inner, ctx, &app).await?;
        self.driver(inner, Some(&app), ctx.deadline).await?;
        let key = Self::bound_key(ctx).expect("bound above");
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        let observations = inner.observations.entry(ctx.thread.clone()).or_default();
        // v1 tokenOf: the driver token behind an element ref of the bound window's latest
        // observation; a ref of another target or surface generation resolves to nothing.
        let resolve = |el: &Map<String, Value>, b: &BoundWindow| {
            let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            let element = super::desktop::observations::ElementRef {
                id: text("id"),
                target_id: text("targetId"),
                observation_id: text("observationId"),
                surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
            };
            if element.target_id != b.target_id || element.surface_generation != b.epoch {
                return None;
            }
            observations
                .index
                .resolve_element(&element)
                .map(str::to_owned)
        };
        let bound = inner.bound.get_mut(&key).expect("bound above");
        let prepared = prepare_desktop_input(
            tool,
            args_map,
            bound,
            &resolve,
            None,
            DriverVersions::default(),
        )
        .map_err(|e| app_error(&e))?;
        let forwarded = Value::Object(prepared.forwarded.clone());
        let need = need_for(tool, &forwarded, Some(&app));
        let now = now_ms();
        match admit(&inner.pause, &inner.leases, &ctx.thread, &need, now) {
            Ok(()) => {}
            Err(Refusal::Paused) => {
                return Err(not_sent(
                    "screen_paused",
                    "Paused: a person used the screen.",
                    "Wait until the person resumes computer use, then observe and call again.",
                ));
            }
            Err(Refusal::Busy(_)) => {
                return Err(not_sent(
                    "app_busy",
                    "Another conversation is using this app.",
                    "Wait for it to finish, or work in another app.",
                ));
            }
            Err(Refusal::Invalid) => {
                return Err(not_sent(
                    "invalid_target",
                    "The input's target is not valid.",
                    "Observe the window again and use its current references.",
                ));
            }
        }
        inner.leases.record_use(&ctx.thread, &need, now);
        let owner = ctx.thread.as_str().to_owned();
        let call_key = format!("{}:{}", ctx.cell_id, ctx.call_id);
        let kinds = super::input_log::input_kinds(tool, &forwarded);
        inner
            .pause
            .agent_input_started(&owner, &call_key, now, &kinds);
        if let Some(clicked) = prepared.admission.clicked_table_cell.clone() {
            bound.last_clicked_table_cell = Some(clicked);
        } else if prepared.admission.clear_clicked_table_cell {
            bound.last_clicked_table_cell = None;
        }
        bound.points_stale = Some(super::desktop::target_points::PointsStale::Input);
        bound.needs_settle_before_capture = true;
        let driver = inner.driver.as_ref().expect("started above");
        let reply = driver
            .call_envelope(tool, forwarded.clone(), ctx.deadline)
            .await;
        inner.pause.agent_input_ended(&owner, &call_key, now_ms());
        if let Some(bound) = inner.bound.get_mut(&key) {
            bound.input_driven_at = Some(now_ms());
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&forwarded)) {
            return Err(app_error(&error));
        }
        let result = driver_result(tool, &reply.envelope);
        let effect = match result.category {
            DispatchCategory::Refused => Effect::NotSent,
            DispatchCategory::Unverifiable => Effect::Unknown,
            _ => Effect::Started,
        };
        Ok(AppReply {
            value: json!({
                "category": category_name(result.category),
                "result": result.value.unwrap_or(Value::Null),
                "warnings": result.warnings,
                "evidence": result.evidence,
            }),
            effect,
            image: None,
        })
    }
}

/// v1 boundRequest after a driver replacement: the new driver holds none of the old one's
/// snapshots, screenshots or element tokens.
fn retire_driver_reads(bound: &mut BoundWindow) {
    bound.observation_id = None;
    bound.snapshot_id = None;
    bound.diff_baseline = false;
    bound.full_observation_id = None;
    bound.structural_diff = false;
    bound.last_read_cut = false;
    bound.pages = None;
    bound.within_pages = None;
    bound.last_tree = None;
    bound.elements_by_token = None;
    bound.screenshots.clear();
    bound.latest_screenshot = None;
    bound.points_stale = Some(super::desktop::target_points::PointsStale::Restart);
}

fn category_name(category: DispatchCategory) -> &'static str {
    match category {
        DispatchCategory::Confirmed => "confirmed",
        DispatchCategory::Partial => "partial",
        DispatchCategory::Refused => "refused",
        DispatchCategory::SuspectedNoop => "suspected_noop",
        DispatchCategory::Unverifiable => "unverifiable",
    }
}

#[async_trait]
impl AppEngine for CuaAppEngine {
    async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
        if !super::status::serves() {
            return AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Computer use runs on macOS for now.",
            };
        }
        if self.launch.is_none() {
            return AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                next_step: "Install a GOAT 2 build that includes computer use.",
            };
        }
        if let Some((at, ready)) = self.ready.lock().expect("ready cache").clone()
            && at.elapsed() < READY_FOR
        {
            return ready;
        }
        let answer = super::status::read(self.probe.clone()).await;
        use goat2_contracts::ComputerUseReadiness as R;
        let ready = match answer.state {
            R::Ready => AppReadiness::Ready,
            R::PermissionMissing => AppReadiness::NotReady {
                code: "computer_use_permission_missing",
                next_step: "Open System Settings > Privacy & Security, turn on Accessibility and Screen Recording for GOAT 2, quit and reopen it, then make a new request.",
            },
            R::IdentityUnverified => AppReadiness::NotReady {
                code: "computer_use_identity_unverified",
                next_step: "Use computer use from the GOAT 2 app itself (not from a terminal), then make a new request.",
            },
            _ => AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Quit and reopen GOAT 2, then make a new request.",
            },
        };
        *self.ready.lock().expect("ready cache") = Some((std::time::Instant::now(), ready.clone()));
        ready
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        // One app call at a time on this host: the driver serves one input at a time, and the
        // gates read and update shared state.
        let Ok(mut inner) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Observe the window, then call again.",
            ));
        };
        let inner = &mut *inner;
        match method {
            AppMethod::ListApps | AppMethod::ListWindows => {
                self.list(inner, &ctx, method, &args).await
            }
            AppMethod::BindApp => self.bind(inner, &ctx, &args).await,
            AppMethod::GetWindowState | AppMethod::GetAccessibilityTree => {
                self.observe(inner, &ctx, &args).await
            }
            AppMethod::EndForeground => Ok(AppReply {
                value: json!({"ended": true}),
                effect: Effect::NotSent,
                image: None,
            }),
            AppMethod::ListMenuBarExtras => Err(not_sent(
                "unsupported",
                "Menu bar extras are outside GOAT's computer use.",
                "Use the app's own window or menu instead.",
            )),
            AppMethod::Hover => Err(not_sent(
                "unsupported",
                "The pinned driver cannot move the pointer without clicking.",
                "Observe the window and click or read instead.",
            )),
            AppMethod::Screenshot => Err(not_sent(
                "unsupported",
                "Screenshots are not available in this build yet.",
                "Observe the window's accessibility tree instead.",
            )),
            AppMethod::LaunchApp
            | AppMethod::SelectText
            | AppMethod::InvokeMenu
            | AppMethod::VerifyState => Err(not_sent(
                "unsupported",
                "This app method is not available in this build yet.",
                "Use observe and the basic inputs (click, type, press) instead.",
            )),
            other => match input_tool(other) {
                Some(tool) => self.input(inner, &ctx, tool, &args).await,
                None => Err(not_sent(
                    "unsupported",
                    "This app method is not available in this build yet.",
                    "Use observe and the basic inputs instead.",
                )),
            },
        }
    }
}

#[allow(dead_code)]
fn _assert_send() {
    fn is_send<T: Send + Sync>() {}
    is_send::<CuaAppEngine>();
    let _ = HashSet::<u8>::new();
    let _ = app_key("x");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::app_port::{AppBinding, AppLimits};

    #[derive(Default)]
    struct Desk {
        asked: std::sync::Mutex<Vec<String>>,
        answer: std::sync::Mutex<Option<AppAnswer>>,
    }

    #[async_trait]
    impl ApprovalDesk for Desk {
        async fn ask(&self, _: &ThreadId, _: &RunId, app: &str) -> Result<(), ()> {
            self.asked.lock().unwrap().push(app.to_owned());
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            *self.answer.lock().unwrap()
        }
    }

    fn ctx(binding: Option<AppBinding>, target: Option<Value>) -> AppCallCtx {
        AppCallCtx {
            thread: ThreadId::new("thread-a"),
            run_id: RunId::new("run-1"),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding,
            target_ref: target,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        }
    }

    fn bound_ctx() -> AppCallCtx {
        ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            Some(
                json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
            ),
        )
    }

    async fn engine_with_binding(desk: Arc<Desk>) -> CuaAppEngine {
        let engine = CuaAppEngine::new(None, None, desk);
        engine.inner.lock().await.bindings.insert(
            (ThreadId::new("thread-a"), 42, 7),
            (
                "com.apple.TextEdit".into(),
                Some("com.apple.TextEdit".into()),
            ),
        );
        engine
    }

    #[tokio::test]
    async fn without_a_driver_nothing_is_sent_and_readiness_says_so() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        let ready = engine.readiness(&ThreadId::new("t")).await;
        if cfg!(target_os = "macos") {
            assert_eq!(
                ready,
                AppReadiness::NotReady {
                    code: "computer_use_driver_missing",
                    next_step: "Install a GOAT 2 build that includes computer use."
                }
            );
        } else {
            assert!(matches!(
                ready,
                AppReadiness::NotReady {
                    code: "computer_use_unavailable",
                    ..
                }
            ));
        }
        let error = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_use_driver_missing");
        assert!(error.nothing_sent());
    }

    #[tokio::test]
    async fn methods_this_build_does_not_send_are_refused_as_not_sent() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        for method in [
            AppMethod::ListMenuBarExtras,
            AppMethod::Hover,
            AppMethod::Screenshot,
            AppMethod::LaunchApp,
            AppMethod::SelectText,
            AppMethod::InvokeMenu,
            AppMethod::VerifyState,
        ] {
            let error = engine
                .call(bound_ctx(), method, json!({}))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "unsupported", "{method:?}");
            assert!(error.nothing_sent(), "{method:?}");
        }
        let ended = engine
            .call(bound_ctx(), AppMethod::EndForeground, json!({}))
            .await
            .unwrap();
        assert_eq!(ended.effect, Effect::NotSent);
    }

    #[tokio::test]
    async fn a_target_the_engine_never_bound_is_stale() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        for method in [AppMethod::GetWindowState, AppMethod::Click] {
            let error = engine
                .call(bound_ctx(), method, json!({"x": 1, "y": 1}))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "stale_reference", "{method:?}");
            assert!(error.nothing_sent());
        }
    }

    #[tokio::test]
    async fn an_unanswered_app_opens_one_request_and_sends_nothing() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        for method in [AppMethod::Click, AppMethod::GetWindowState] {
            let error = engine
                .call(bound_ctx(), method, json!({"x": 1, "y": 1}))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "app_needs_approval", "{method:?}");
            assert!(error.nothing_sent());
        }
        assert_eq!(
            *desk.asked.lock().unwrap(),
            vec![
                "com.apple.TextEdit".to_owned(),
                "com.apple.TextEdit".to_owned()
            ]
        );
    }

    #[tokio::test]
    async fn the_persons_answer_decides_the_next_call() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
        let denied = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(denied.code(), "app_denied");
        assert!(denied.nothing_sent());

        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        // Allowed: the call reaches the driver, which this test has none of.
        let next = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(next.code(), "computer_use_driver_missing");
        assert!(desk.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_binding_of_another_window_is_stale() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk).await;
        let other = ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 8,
            }),
            bound_ctx().target_ref,
        );
        let error = engine
            .call(other, AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "stale_reference");
    }

    #[test]
    fn a_possibly_started_error_is_never_reported_as_not_sent() {
        let mut started = fail("downstream_failure", "x");
        started.effect_started = true;
        assert_eq!(app_error(&started).effect(), Effect::Unknown);
        assert!(!app_error(&started).nothing_sent());
        assert!(app_error(&fail("invalid_argument", "x")).nothing_sent());
    }

    /// The real driver through the engine: TextEdit bound, observed and typed into. Needs
    /// GOAT2_CUA_DRIVER and Accessibility for the app running the test; TextEdit is opened with
    /// a new document first (open -n, goat-cu #338).
    #[tokio::test]
    #[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
    async fn textedit_through_the_engine() {
        let state = tempfile::tempdir().unwrap();
        let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        let textedit_pids = |value: &Value| -> BTreeSet<u64> {
            value["apps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["bundle_id"] == "com.apple.TextEdit")
                .filter_map(|a| a["pid"].as_u64())
                .collect()
        };
        let list_apps = || engine.call(ctx(None, None), AppMethod::ListApps, json!({}));
        let before = textedit_pids(&list_apps().await.expect("list_apps").value);
        std::process::Command::new("open")
            .args(["-n", "-a", "TextEdit"])
            .status()
            .unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        // The process this test opened (TextEdit lists under its localized name; other
        // instances are left alone).
        let pid = *textedit_pids(&list_apps().await.expect("list_apps").value)
            .difference(&before)
            .next()
            .expect("the TextEdit this test opened");
        let windows = engine
            .call(ctx(None, None), AppMethod::ListWindows, json!({}))
            .await
            .expect("list_windows");
        let window_id = windows.value["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["pid"].as_u64() == Some(pid) && w["layer"] == 0)
            .and_then(|w| w["window_id"].as_u64())
            .expect("a window of the TextEdit this test opened");
        let result = async {
            let bound = engine
                .call(
                    ctx(None, None),
                    AppMethod::BindApp,
                    json!({"bundle_id": "com.apple.TextEdit", "window_id": window_id}),
                )
                .await
                .expect("bind_app");
            assert_eq!(bound.value["binding"]["pid"].as_u64(), Some(pid));
            let target = json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
            let at = |call_id| {
                let mut c = ctx(
                    Some(AppBinding { pid: pid as i64, window_id }),
                    Some(target.clone()),
                );
                c.call_id = call_id;
                c
            };
            let observed = engine
                .call(at(2), AppMethod::GetWindowState, json!({}))
                .await
                .expect("observe");
            assert!(observed.value.is_object());
            let typed = engine
                .call(at(3), AppMethod::TypeText, json!({"text": "GOAT engine"}))
                .await
                .expect("type_text");
            eprintln!("typed: {} ({:?})", typed.value, typed.effect);
            assert_ne!(typed.effect, Effect::NotSent, "{:?}", typed.value);
        }
        .await;
        // Close only the instance this test opened (its unsaved document included).
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status();
        result
    }
}
