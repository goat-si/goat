//! Paired-person exclusive live-view takeover leases and window-scoped input dispatch for admitted
//! desktop computer-use apps (S3 + S4-CUA).
//!
//! Security & privacy invariants:
//! - Structurally unreachable from MCP / `screen_run` / agent tools; invoked only by paired human
//!   UI / phone / authorized peer `/mesh/panel_stream` handlers via `LiveFramesHub`.
//! - Rule 1 & Rule 2: every takeover and every input re-checks computer-use enabled, not emergency
//!   stopped, not screen-locked, not paused, no secure input, not plan mode, app explicitly
//!   admitted (never GOAT, credential managers, System Settings, denied/revoked, or private-mode
//!   windows), and targets ONLY the exact bound `(pid, window_id)` with `coordinate_space: "window_points"`.
//! - Rule 3: agents calling `CuaAppEngine` are blocked with `user_in_control` while a paired person
//!   holds a live-view control lease on that thread or app process.
//! - Rule 4: local desktop keyboard/pointer input (`ScreenPause`) ALWAYS wins and synchronously
//!   revokes every active live-view lease, pushing `LiveViewControlChanged`; disconnect, phone
//!   revocation, `Unsubscribe`, emergency stop, lock, app revocation, or driver drop also
//!   synchronously drop leases.
//! - Lock order is strictly acyclic: `CuaAppEngine::inner` -> `DesktopLiveControlState::leases`
//!   (sync, never held across `.await`) -> `LiveStateSignal::bump()` (atomic); `on_revoked`
//!   callbacks are ALWAYS invoked outside `leases`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    LiveViewControlState, LiveViewController, LiveViewInputAck, LiveViewInputEvent,
    LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton, PreviewFrameSurface, ThreadId,
};
use goat2_host_screen::screen::live_control::{
    ControlAlive, ControlRevokedCallback, LiveViewControlError, is_forbidden_live_key,
};
use serde_json::{Map, Value, json};

use super::desktop::frames::Rect;
use super::live_frames::LiveStateSignal;
use super::manifest::app_key;

/// Drag distance threshold in logical window points matching GOAT 1 `TAP_SLOP_PX = 8`.
const DRAG_THRESHOLD_PTS: f64 = 8.0;

/// Verified admitted desktop app window bound to a thread.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmittedDesktopTarget {
    pub pid: u32,
    pub window_id: u64,
    /// Lowercased normalized app key for policy / approval / revocation comparisons.
    pub app_key: String,
    /// Original-case bundle/app identifier matching `CuaAppEngine`'s `inner.admitted` set so
    /// mixed-case macOS bundle IDs (e.g. `com.apple.TextEdit`) do not trigger a driver restart.
    pub driver_app_id: String,
    pub window_bounds: Option<Rect>,
}

impl AdmittedDesktopTarget {
    pub fn viewport_dimensions(&self) -> (Option<u32>, Option<u32>) {
        let Some(bounds) = self
            .window_bounds
            .filter(|b| b.w.is_finite() && b.h.is_finite() && b.w > 0.0 && b.h > 0.0)
        else {
            return (None, None);
        };
        let w = bounds.w.round().clamp(1.0, 16_384.0) as u32;
        let h = bounds.h.round().clamp(1.0, 16_384.0) as u32;
        (Some(w), Some(h))
    }
}

/// Rejects dangerous host/window/DevTools AND desktop OS app-switcher / launcher / screenshot
/// shortcuts before sending anything to `cua-driver` (Rule 2: prevents escaping an admitted app).
/// Checks normalized `key`, `code`, and `key_code` so whitespace padding, embedded `+` driver
/// combos, keysym aliases, or macOS Alt-composed glyphs cannot bypass the guard.
/// Modifier bits match GOAT 1 `serverBrowserStream.ts:206-209`: Alt=1, Ctrl=2, Meta=4, Shift=8.
pub fn is_forbidden_desktop_live_key(
    key: &str,
    code: &str,
    key_code: Option<u32>,
    modifiers: u8,
) -> bool {
    let trimmed_key = if key == " " { " " } else { key.trim() };
    let trimmed_code = code.trim();
    // Never allow embedded `+` chord syntax (`"cmd+tab"`, `"command+q"`, `"ctrl+alt+delete"`, etc.)
    // to slip past modifier checks into `cua-driver`'s combo splitter; literal single `"+"` with
    // no modifiers is handled separately in `map_web_key_to_driver`.
    if (trimmed_key.len() > 1 && trimmed_key.contains('+')) || trimmed_code.contains('+') {
        return true;
    }
    if is_forbidden_live_key(trimmed_key, trimmed_code, key_code, modifiers) {
        return true;
    }
    let lower = trimmed_key.to_ascii_lowercase();
    let norm_code = trimmed_code.to_ascii_lowercase();
    let alt = (modifiers & 1) != 0;
    let ctrl = (modifiers & 2) != 0;
    let meta = (modifiers & 4) != 0;
    let shift = (modifiers & 8) != 0;

    let is_tab = lower == "tab" || norm_code == "tab" || key_code == Some(9);
    let is_space = matches!(lower.as_str(), " " | "spacebar" | "space")
        || norm_code == "space"
        || key_code == Some(32);
    let is_backquote = matches!(lower.as_str(), "`" | "~" | "grave" | "asciitilde")
        || matches!(norm_code.as_str(), "backquote" | "grave")
        || key_code == Some(192);
    let is_escape =
        lower == "escape" || lower == "esc" || norm_code == "escape" || key_code == Some(27);
    let is_delete = matches!(
        lower.as_str(),
        "delete" | "backspace" | "del" | "bksp" | "forward_delete" | "forwarddelete"
    ) || matches!(norm_code.as_str(), "delete" | "backspace")
        || matches!(key_code, Some(8 | 46));
    let is_screenshot_digit = matches!(lower.as_str(), "3" | "4" | "5" | "6")
        || matches!(
            norm_code.as_str(),
            "digit3" | "digit4" | "digit5" | "digit6"
        )
        || matches!(key_code, Some(51..=54));
    // `cua-driver`'s `shifted_symbol_base` synthesizes `Shift` for `#`/`$`/`%`/`^`, so block them
    // under `meta` even when `shift` is false (prevents `Cmd+Shift+3/4/5/6` bypass).
    let is_shifted_screenshot_symbol = matches!(lower.as_str(), "#" | "$" | "%" | "^");
    let is_arrow = matches!(
        lower.as_str(),
        "arrowup" | "arrowdown" | "arrowleft" | "arrowright" | "up" | "down" | "left" | "right"
    ) || matches!(
        norm_code.as_str(),
        "arrowup" | "arrowdown" | "arrowleft" | "arrowright"
    ) || matches!(key_code, Some(37..=40));
    let is_print_screen =
        lower == "printscreen" || norm_code == "printscreen" || key_code == Some(44);
    let is_f11 = lower == "f11" || norm_code == "f11" || key_code == Some(122);

    // App/window switchers (Cmd+Tab, Cmd+`, Alt+Tab, Alt+Esc) and macOS Force Quit (Cmd+Opt+Esc)
    if (meta && (is_tab || is_backquote))
        || (alt && (is_tab || is_escape))
        || (meta && alt && is_escape)
    {
        return true;
    }
    // Spotlight / input launcher (Cmd+Space, Ctrl+Space, Alt+Space)
    if (meta || ctrl || alt) && is_space {
        return true;
    }
    // System security / task manager / lock screen (Ctrl+Alt+Delete, Ctrl+Shift+Esc)
    if (ctrl && alt && is_delete) || (ctrl && shift && is_escape) {
        return true;
    }
    // macOS Mission Control / Spaces (Ctrl+Arrow*)
    if ctrl && is_arrow {
        return true;
    }
    // macOS screenshot / Touch Bar capture (Cmd+Shift+3/4/5/6), PrintScreen, Show Desktop (F11)
    if (meta && ((shift && is_screenshot_digit) || is_shifted_screenshot_symbol))
        || is_print_screen
        || is_f11
    {
        return true;
    }
    false
}

#[derive(Debug, Clone, Copy)]
struct PendingMousePress {
    x: f64,
    y: f64,
    button: LiveViewMouseButton,
    modifiers: u8,
    click_count: u8,
}

/// Translated window-scoped `cua-driver` tool call ready to dispatch.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedDesktopCall {
    pub tool: &'static str,
    pub args: Value,
}

fn modifier_names(modifiers: u8) -> Vec<&'static str> {
    let mut out = Vec::with_capacity(4);
    if (modifiers & 1) != 0 {
        out.push("option");
    }
    if (modifiers & 2) != 0 {
        out.push("control");
    }
    if (modifiers & 4) != 0 {
        out.push("command");
    }
    if (modifiers & 8) != 0 {
        out.push("shift");
    }
    out
}

fn is_bare_modifier_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "shift"
            | "control"
            | "ctrl"
            | "alt"
            | "option"
            | "opt"
            | "meta"
            | "os"
            | "super"
            | "command"
            | "cmd"
            | "win"
            | "windows"
            | "altgraph"
            | "capslock"
            | "numlock"
            | "scrolllock"
            | "fn"
            | "hyper"
            | "dead"
            | "unidentified"
    )
}

/// Strictly allowlisted translation from Web `KeyboardEvent.key` values to macOS `cua-driver`
/// `press_key` names. Never passes arbitrary multi-character strings through to `cua-driver`,
/// preventing embedded `+` combo parsing or untrusted keysym aliases from bypassing key filters.
fn map_web_key_to_driver(key: &str) -> Option<String> {
    if key.is_empty() || is_bare_modifier_key(key) {
        return None;
    }
    // Reject whitespace-padded strings (e.g. `" q "`, `" tab "`) while keeping literal `" "`.
    if key != " " && key.trim() != key {
        return None;
    }
    let mapped = match key {
        "Enter" => "return",
        "Backspace" => "backspace",
        "Delete" => "forward_delete",
        "Tab" => "tab",
        "Escape" | "Esc" => "escape",
        " " | "Spacebar" => "space",
        "ArrowUp" | "Up" => "up",
        "ArrowDown" | "Down" => "down",
        "ArrowLeft" | "Left" => "left",
        "ArrowRight" | "Right" => "right",
        "Home" => "home",
        "End" => "end",
        "PageUp" => "pageup",
        "PageDown" => "pagedown",
        "F1" => "f1",
        "F2" => "f2",
        "F3" => "f3",
        "F4" => "f4",
        "F5" => "f5",
        "F6" => "f6",
        "F7" => "f7",
        "F8" => "f8",
        "F9" => "f9",
        "F10" => "f10",
        "+" => "plus",
        other => {
            // Allow ONLY a single non-control, non-whitespace Unicode scalar (never `+` or chords).
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) if !ch.is_control() && !ch.is_whitespace() && ch != '+' => {
                    return Some(ch.to_string());
                }
                _ => return None,
            }
        }
    };
    Some(mapped.to_owned())
}

fn window_basis_json(bounds: Rect) -> Value {
    json!({
        "x": bounds.x,
        "y": bounds.y,
        "w": bounds.w,
        "h": bounds.h,
    })
}

fn require_window_bounds(target: &AdmittedDesktopTarget) -> Result<Rect, LiveViewControlError> {
    target
        .window_bounds
        .filter(|b| b.w.is_finite() && b.h.is_finite() && b.w > 0.0 && b.h > 0.0)
        .ok_or_else(|| {
            LiveViewControlError::new(
                "stale_reference",
                "Window bounds are not available yet for pointer input.",
            )
        })
}

fn clamp_point(x: f64, y: f64, bounds: Rect) -> (f64, f64) {
    (x.clamp(0.0, bounds.w), y.clamp(0.0, bounds.h))
}

fn click_button_str(button: LiveViewMouseButton) -> &'static str {
    match button {
        LiveViewMouseButton::Right => "right",
        LiveViewMouseButton::Middle => "middle",
        LiveViewMouseButton::Left | LiveViewMouseButton::None => "left",
    }
}

/// Pure translation from a paired-person `LiveViewInputEvent` into an exact window-scoped
/// `cua-driver` call (or `Ok(None)` for buffered/no-op transitions).
fn plan_desktop_live_input(
    target: &AdmittedDesktopTarget,
    event: &LiveViewInputEvent,
    pending_press: &mut Option<PendingMousePress>,
) -> Result<Option<PlannedDesktopCall>, LiveViewControlError> {
    let window_target = json!({
        "kind": "window",
        "pid": target.pid,
        "window_id": target.window_id,
    });
    match event {
        LiveViewInputEvent::Mouse {
            action,
            x,
            y,
            button,
            click_count,
            modifiers,
            ..
        } => match action {
            LiveViewMouseAction::Down => {
                let bounds = require_window_bounds(target)?;
                let (cx, cy) = clamp_point(f64::from(*x), f64::from(*y), bounds);
                *pending_press = Some(PendingMousePress {
                    x: cx,
                    y: cy,
                    button: *button,
                    modifiers: *modifiers,
                    click_count: (*click_count).clamp(1, 3),
                });
                Ok(None)
            }
            LiveViewMouseAction::Move => Ok(None),
            LiveViewMouseAction::Up => {
                let bounds = require_window_bounds(target)?;
                let (ux, uy) = clamp_point(f64::from(*x), f64::from(*y), bounds);
                let press = pending_press.take();
                let effective_button = press
                    .map(|p| p.button)
                    .filter(|b| *b != LiveViewMouseButton::None)
                    .unwrap_or(*button);
                let effective_modifiers = press.map(|p| p.modifiers).unwrap_or(*modifiers);
                let mods = modifier_names(effective_modifiers);

                if let Some(down) = press {
                    let dist = (ux - down.x).hypot(uy - down.y);
                    if dist >= DRAG_THRESHOLD_PTS {
                        let mut args = Map::new();
                        args.insert("target".into(), window_target);
                        args.insert("delivery_mode".into(), json!("background"));
                        args.insert("post_action_wait".into(), json!("none"));
                        args.insert("from_x".into(), json!(down.x));
                        args.insert("from_y".into(), json!(down.y));
                        args.insert("to_x".into(), json!(ux));
                        args.insert("to_y".into(), json!(uy));
                        args.insert("coordinate_space".into(), json!("window_points"));
                        args.insert("window_basis".into(), window_basis_json(bounds));
                        args.insert("button".into(), json!(click_button_str(effective_button)));
                        if !mods.is_empty() {
                            args.insert("modifier".into(), json!(mods));
                        }
                        return Ok(Some(PlannedDesktopCall {
                            tool: "drag",
                            args: Value::Object(args),
                        }));
                    }
                }

                if effective_button == LiveViewMouseButton::Right {
                    let mut args = Map::new();
                    args.insert("pid".into(), json!(target.pid));
                    args.insert("window_id".into(), json!(target.window_id));
                    args.insert("delivery_mode".into(), json!("background"));
                    args.insert("post_action_wait".into(), json!("none"));
                    args.insert("x".into(), json!(ux));
                    args.insert("y".into(), json!(uy));
                    args.insert("coordinate_space".into(), json!("window_points"));
                    args.insert("window_basis".into(), window_basis_json(bounds));
                    if !mods.is_empty() {
                        args.insert("modifier".into(), json!(mods));
                    }
                    return Ok(Some(PlannedDesktopCall {
                        tool: "right_click",
                        args: Value::Object(args),
                    }));
                }

                let count = press
                    .map(|p| p.click_count)
                    .unwrap_or_else(|| (*click_count).clamp(1, 3));
                let mut args = Map::new();
                args.insert("target".into(), window_target);
                args.insert("delivery_mode".into(), json!("background"));
                args.insert("post_action_wait".into(), json!("none"));
                args.insert("x".into(), json!(ux));
                args.insert("y".into(), json!(uy));
                args.insert("coordinate_space".into(), json!("window_points"));
                args.insert("window_basis".into(), window_basis_json(bounds));
                args.insert("button".into(), json!(click_button_str(effective_button)));
                args.insert("count".into(), json!(u32::from(count)));
                if !mods.is_empty() {
                    args.insert("modifier".into(), json!(mods));
                }
                Ok(Some(PlannedDesktopCall {
                    tool: "click",
                    args: Value::Object(args),
                }))
            }
        },
        LiveViewInputEvent::Wheel {
            x,
            y,
            delta_x,
            delta_y,
            ..
        } => {
            if *delta_x == 0 && *delta_y == 0 {
                return Ok(None);
            }
            let bounds = require_window_bounds(target)?;
            let (cx, cy) = clamp_point(f64::from(*x), f64::from(*y), bounds);
            let (direction, dominant) = if delta_y.abs() >= delta_x.abs() {
                (
                    if *delta_y > 0 { "down" } else { "up" },
                    delta_y.unsigned_abs(),
                )
            } else {
                (
                    if *delta_x > 0 { "right" } else { "left" },
                    delta_x.unsigned_abs(),
                )
            };
            let amount = (u64::from(dominant).saturating_add(29) / 30).clamp(1, 20);
            Ok(Some(PlannedDesktopCall {
                tool: "scroll",
                args: json!({
                    "target": window_target,
                    "delivery_mode": "background",
                    "post_action_wait": "none",
                    "x": cx,
                    "y": cy,
                    "coordinate_space": "window_points",
                    "window_basis": window_basis_json(bounds),
                    "direction": direction,
                    "by": "line",
                    "amount": amount,
                }),
            }))
        }
        LiveViewInputEvent::Text { text } => Ok(Some(PlannedDesktopCall {
            tool: "type_text",
            args: json!({
                "target": window_target,
                "delivery_mode": "background",
                "post_action_wait": "none",
                "literal": true,
                "text": text.as_str(),
            }),
        })),
        LiveViewInputEvent::Key {
            action,
            key,
            code,
            key_code,
            modifiers,
            ..
        } => {
            if is_forbidden_desktop_live_key(key, code, *key_code, *modifiers) {
                return Err(LiveViewControlError::new(
                    "forbidden_shortcut",
                    "That shortcut is blocked in desktop live view.",
                ));
            }
            if *action != LiveViewKeyAction::Down {
                return Ok(None);
            }
            let Some(driver_key) = map_web_key_to_driver(key) else {
                return Ok(None);
            };
            let mods = modifier_names(*modifiers);
            let mut args = Map::new();
            args.insert("target".into(), window_target);
            args.insert("delivery_mode".into(), json!("background"));
            args.insert("post_action_wait".into(), json!("none"));
            args.insert("key".into(), json!(driver_key));
            if !mods.is_empty() {
                args.insert("modifiers".into(), json!(mods));
            }
            Ok(Some(PlannedDesktopCall {
                tool: "press_key",
                args: Value::Object(args),
            }))
        }
        LiveViewInputEvent::Probe { .. } => Ok(None),
        LiveViewInputEvent::History { .. } | LiveViewInputEvent::Reload { .. } => {
            Err(LiveViewControlError::new(
                "not_supported",
                "Browser navigation actions are not supported on desktop app live view.",
            ))
        }
    }
}

struct DesktopLease {
    conn_id: u64,
    /// Taken by the person at this host (local UI): their own keyboard and mouse never revoke it.
    local: bool,
    alive: ControlAlive,
    target: AdmittedDesktopTarget,
    on_revoked: ControlRevokedCallback,
    pending_press: Option<PendingMousePress>,
}

/// Shared synchronous lease table owned by `CuaAppEngine` and referenced by `DesktopLiveControl`
/// (acyclic: `CuaAppEngine` holds `Arc<DesktopLiveControlState>`, never `Arc<DesktopLiveControl>`).
pub struct DesktopLiveControlState {
    signal: Arc<LiveStateSignal>,
    generation: AtomicU64,
    leases: Mutex<HashMap<ThreadId, DesktopLease>>,
}

impl DesktopLiveControlState {
    pub fn new(signal: Arc<LiveStateSignal>) -> Arc<Self> {
        Arc::new(Self {
            signal,
            generation: AtomicU64::new(1),
            leases: Mutex::new(HashMap::new()),
        })
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel)
    }

    fn revoked_state(thread_id: &ThreadId, generation: u64) -> LiveViewControlState {
        LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Desktop,
            tab_id: None,
            controller: LiveViewController::None,
            can_operate: true,
            generation,
            viewport_width: None,
            viewport_height: None,
        }
    }

    fn notify_revoked(callbacks: Vec<(ControlRevokedCallback, LiveViewControlState)>) {
        for (cb, state) in callbacks {
            cb(state);
        }
    }

    pub fn has_any_lease(&self) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.values().any(|l| l.alive.is_alive())
    }

    pub fn has_thread_lease(&self, thread_id: &ThreadId) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases
            .get(thread_id)
            .is_some_and(|lease| lease.alive.is_alive())
    }

    /// True if `thread_id`, `pid`, or normalized `target_app_key` is currently controlled by a
    /// paired human viewer (Privacy Rule 3).
    pub fn is_thread_pid_or_app_controlled(
        &self,
        thread_id: &ThreadId,
        pid: Option<u32>,
        target_app_key: Option<&str>,
    ) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        if leases
            .get(thread_id)
            .is_some_and(|lease| lease.alive.is_alive())
        {
            return true;
        }
        let norm_app = target_app_key.map(app_key);
        leases.values().any(|lease| {
            lease.alive.is_alive()
                && (pid.is_some_and(|p| lease.target.pid == p)
                    || norm_app
                        .as_deref()
                        .is_some_and(|needle| lease.target.app_key == needle))
        })
    }

    /// True if `thread_id` OR any thread holding a desktop live-control lease on `pid` is
    /// currently controlled by a paired human viewer (Privacy Rule 3).
    pub fn is_thread_or_pid_controlled(&self, thread_id: &ThreadId, pid: Option<u32>) -> bool {
        self.is_thread_pid_or_app_controlled(thread_id, pid, None)
    }

    /// Verifies that `(conn_id, thread_id)` still holds a live lease for `(pid, window_id)`.
    pub fn holds_lease(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        pid: u32,
        window_id: u64,
    ) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.get(thread_id).is_some_and(|lease| {
            lease.conn_id == conn_id
                && lease.alive.is_alive()
                && lease.target.pid == pid
                && lease.target.window_id == window_id
        })
    }

    /// Synchronously releases a single thread's lease held by `conn_id` (no revocation callback
    /// fired to the releasing caller).
    pub fn release_thread_for_connection(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> LiveViewControlState {
        let mut released = false;
        let generation = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if leases
                .get(thread_id)
                .is_some_and(|lease| lease.conn_id == conn_id)
            {
                leases.remove(thread_id);
                released = true;
                self.next_generation()
            } else {
                self.generation.load(Ordering::Acquire)
            }
        };
        if released {
            self.signal.bump();
        }
        Self::revoked_state(thread_id, generation)
    }

    /// Synchronously drops every lease held by `conn_id` (disconnect / phone revocation / peer drop).
    pub fn release_all_for_connection(&self, conn_id: u64) {
        let removed = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let before = leases.len();
            leases.retain(|_, lease| lease.conn_id != conn_id);
            leases.len() != before
        };
        if removed {
            self.signal.bump();
        }
    }

    /// Externally revokes EVERY active desktop lease (local human pause, Esc stop, screen lock,
    /// driver drop, computer-use disabled) and pushes `LiveViewControlChanged` outside the lock.
    pub fn revoke_all(&self) {
        let callbacks = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if leases.is_empty() {
                return;
            }
            leases
                .drain()
                .map(|(tid, lease)| {
                    let generation = self.next_generation();
                    (lease.on_revoked, Self::revoked_state(&tid, generation))
                })
                .collect::<Vec<_>>()
        };
        self.signal.bump();
        Self::notify_revoked(callbacks);
    }

    /// A person used this machine's keyboard or mouse: every remote viewer's lease ends (the local
    /// human always wins), while a hold the person at this host took stays.
    pub fn revoke_remote(&self) {
        let callbacks = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let remote: Vec<ThreadId> = leases
                .iter()
                .filter(|(_, lease)| !lease.local)
                .map(|(tid, _)| tid.clone())
                .collect();
            if remote.is_empty() {
                return;
            }
            remote
                .into_iter()
                .filter_map(|tid| {
                    let lease = leases.remove(&tid)?;
                    let generation = self.next_generation();
                    Some((lease.on_revoked, Self::revoked_state(&tid, generation)))
                })
                .collect::<Vec<_>>()
        };
        self.signal.bump();
        Self::notify_revoked(callbacks);
    }

    /// Externally revokes one thread's active desktop lease and pushes `LiveViewControlChanged`.
    pub fn revoke_thread(&self, thread_id: &ThreadId) {
        let callback = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            leases.remove(thread_id).map(|lease| {
                let generation = self.next_generation();
                (lease.on_revoked, Self::revoked_state(thread_id, generation))
            })
        };
        if let Some((cb, state)) = callback {
            self.signal.bump();
            cb(state);
        }
    }

    /// Externally revokes active desktop leases targeting `app` (optional `thread_id` scope) on app
    /// permission revocation / denial.
    pub fn revoke_app(&self, thread_id: Option<&ThreadId>, app: &str) {
        let needle = app_key(app);
        let callbacks = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let matching: Vec<ThreadId> = leases
                .iter()
                .filter(|(tid, lease)| {
                    thread_id.is_none_or(|want| *tid == want) && lease.target.app_key == needle
                })
                .map(|(tid, _)| tid.clone())
                .collect();
            let mut out = Vec::with_capacity(matching.len());
            for tid in matching {
                if let Some(lease) = leases.remove(&tid) {
                    let generation = self.next_generation();
                    out.push((lease.on_revoked, Self::revoked_state(&tid, generation)));
                }
            }
            out
        };
        if !callbacks.is_empty() {
            self.signal.bump();
            Self::notify_revoked(callbacks);
        }
    }
}

/// Host engine bridge for desktop live-view takeover & input (implemented by `CuaAppEngine` and
/// mocked in unit tests).
#[async_trait]
pub trait DesktopLiveControlProvider: Send + Sync {
    /// Resolves and strictly validates the thread's bound admitted desktop app window (Rules 1 & 2).
    async fn resolve_admitted_target(
        &self,
        thread_id: &ThreadId,
    ) -> Result<AdmittedDesktopTarget, LiveViewControlError>;

    /// Synchronous gate re-check run immediately before committing a takeover lease so any
    /// concurrent stop/pause/lock/secure-input/revocation/target-change fails closed (TOCTOU fence).
    fn verify_sync_gates(
        &self,
        thread_id: &ThreadId,
        target: &AdmittedDesktopTarget,
    ) -> Result<(), LiveViewControlError>;

    /// Ensures the local human input monitor is armed while a remote/phone takeover lease is held.
    async fn ensure_input_monitor_armed(&self);

    /// Dispatches one window-scoped `cua-driver` tool call under `CallSpan` after re-verifying
    /// lease ownership and Rules 1 & 2 under the engine lock.
    async fn dispatch_live_input(
        &self,
        thread_id: &ThreadId,
        target: &AdmittedDesktopTarget,
        conn_id: u64,
        tool: &'static str,
        args: Value,
    ) -> Result<(), LiveViewControlError>;

    /// Checks whether `(x, y)` in logical window points hits an editable (non-password) AX field
    /// from the window's latest observation.
    async fn probe_editable(
        &self,
        thread_id: &ThreadId,
        target: &AdmittedDesktopTarget,
        x: f64,
        y: f64,
    ) -> bool;
}

/// Paired-person exclusive controller for desktop computer-use live view attached to `LiveFramesHub`.
pub struct DesktopLiveControl {
    state: Arc<DesktopLiveControlState>,
    provider: Arc<dyn DesktopLiveControlProvider>,
}

impl DesktopLiveControl {
    pub fn new(
        state: Arc<DesktopLiveControlState>,
        provider: Arc<dyn DesktopLiveControlProvider>,
    ) -> Self {
        Self { state, provider }
    }

    pub fn state(&self) -> &Arc<DesktopLiveControlState> {
        &self.state
    }

    pub async fn take_control(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        self.take_control_as(conn_id, alive, thread_id, on_revoked, false)
            .await
    }

    /// Explicit Take over by the person at this host (SOFT_PAUSE): the agent's input to the app is
    /// refused until the person hands it back, and the person's own local input keeps the hold.
    pub async fn take_control_local(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        self.take_control_as(conn_id, alive, thread_id, on_revoked, true)
            .await
    }

    async fn take_control_as(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
        local: bool,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        if !alive.is_alive() {
            return Err(LiveViewControlError::new(
                "not_available",
                "Live view connection is no longer active.",
            ));
        }
        let gen_before = self.state.signal.generation();
        let target = self.provider.resolve_admitted_target(thread_id).await?;
        // Arm the local human input monitor BEFORE committing the lease so local desktop input
        // can never slip past an unstarted monitor, and zero `.await` runs after commit.
        self.provider.ensure_input_monitor_armed().await;
        let (viewport_width, viewport_height) = target.viewport_dimensions();

        let generation = {
            let mut leases = self.state.leases.lock().unwrap_or_else(|e| e.into_inner());
            // Drop any dead leases first so disconnected viewers never block takeover.
            leases.retain(|_, lease| lease.alive.is_alive());
            if !alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Live view connection is no longer active.",
                ));
            }
            // Fail closed if any host/CUA gate changed while `take_control` was awaiting
            // (`stop`, `pause`, `lock`, `secure_input`, revocation, or turn end).
            self.provider.verify_sync_gates(thread_id, &target)?;
            if self.state.signal.generation() != gen_before {
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Desktop app state changed during takeover; try again.",
                ));
            }
            if let Some(existing) = leases.get(thread_id)
                && existing.conn_id != conn_id
            {
                return Err(LiveViewControlError::new(
                    "already_controlled",
                    "Another viewer is currently controlling this app.",
                ));
            }
            if leases
                .iter()
                .any(|(tid, lease)| tid != thread_id && lease.target.pid == target.pid)
            {
                return Err(LiveViewControlError::new(
                    "already_controlled",
                    "Another viewer is currently controlling this app.",
                ));
            }
            let generation = self.state.next_generation();
            leases.insert(
                thread_id.clone(),
                DesktopLease {
                    conn_id,
                    local,
                    alive,
                    target,
                    on_revoked,
                    pending_press: None,
                },
            );
            generation
        };
        self.state.signal.bump();

        Ok(LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Desktop,
            tab_id: None,
            controller: LiveViewController::You,
            can_operate: true,
            generation,
            viewport_width,
            viewport_height,
        })
    }

    pub async fn release_control(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        Ok(self.state.release_thread_for_connection(conn_id, thread_id))
    }

    pub fn release_thread_for_connection(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> LiveViewControlState {
        self.state.release_thread_for_connection(conn_id, thread_id)
    }

    pub fn release_all_for_connection(&self, conn_id: u64) {
        self.state.release_all_for_connection(conn_id);
    }

    pub async fn send_input(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        event: LiveViewInputEvent,
    ) -> Result<LiveViewInputAck, LiveViewControlError> {
        if matches!(
            event,
            LiveViewInputEvent::History { .. } | LiveViewInputEvent::Reload { .. }
        ) {
            return Err(LiveViewControlError::new(
                "not_supported",
                "Browser navigation actions are not supported on desktop app live view.",
            ));
        }
        if let LiveViewInputEvent::Key {
            ref key,
            ref code,
            key_code,
            modifiers,
            ..
        } = event
            && is_forbidden_desktop_live_key(key, code, key_code, modifiers)
        {
            return Err(LiveViewControlError::new(
                "forbidden_shortcut",
                "That shortcut is blocked in desktop live view.",
            ));
        }

        // Snapshot bound lease identity before async admission re-check (never hold `leases` across `.await`).
        let bound_target = {
            let leases = self.state.leases.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lease) = leases.get(thread_id) else {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            };
            if lease.conn_id != conn_id || !lease.alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            }
            lease.target.clone()
        };

        // Re-validate Rules 1 & 2 before dispatching ANY input; revoke immediately if invalidated.
        let live_target = match self.provider.resolve_admitted_target(thread_id).await {
            Ok(target)
                if target.pid == bound_target.pid && target.window_id == bound_target.window_id =>
            {
                target
            }
            Ok(_) => {
                self.state.revoke_thread(thread_id);
                return Err(LiveViewControlError::new(
                    "not_available",
                    "The admitted window changed; take control again to continue.",
                ));
            }
            Err(err) => {
                self.state.revoke_thread(thread_id);
                return Err(err);
            }
        };

        if let LiveViewInputEvent::Probe { x, y } = event {
            let editable = self
                .provider
                .probe_editable(thread_id, &live_target, f64::from(x), f64::from(y))
                .await;
            return Ok(LiveViewInputAck {
                editable: Some(editable),
            });
        }

        // Translate input & update pending mouse press under `leases.lock()`.
        let planned = {
            let mut leases = self.state.leases.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lease) = leases.get_mut(thread_id) else {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            };
            if lease.conn_id != conn_id || !lease.alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            }
            lease.target.window_bounds = live_target.window_bounds;
            plan_desktop_live_input(&live_target, &event, &mut lease.pending_press)?
        };

        let Some(call) = planned else {
            return Ok(LiveViewInputAck { editable: None });
        };

        self.provider
            .dispatch_live_input(thread_id, &live_target, conn_id, call.tool, call.args)
            .await?;
        Ok(LiveViewInputAck { editable: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::LiveViewInputText;
    use std::sync::atomic::AtomicBool;

    struct FakeProvider {
        target: Mutex<Result<AdmittedDesktopTarget, LiveViewControlError>>,
        sync_gate_err: Mutex<Option<LiveViewControlError>>,
        dispatched: Mutex<Vec<(&'static str, Value)>>,
        monitor_armed: AtomicU64,
        editable: AtomicBool,
        bump_on_arm: Option<Arc<LiveStateSignal>>,
    }

    impl FakeProvider {
        fn with_target(target: AdmittedDesktopTarget) -> Arc<Self> {
            Arc::new(Self {
                target: Mutex::new(Ok(target)),
                sync_gate_err: Mutex::new(None),
                dispatched: Mutex::new(Vec::new()),
                monitor_armed: AtomicU64::new(0),
                editable: AtomicBool::new(false),
                bump_on_arm: None,
            })
        }
    }

    #[async_trait]
    impl DesktopLiveControlProvider for FakeProvider {
        async fn resolve_admitted_target(
            &self,
            _thread_id: &ThreadId,
        ) -> Result<AdmittedDesktopTarget, LiveViewControlError> {
            self.target.lock().unwrap().clone()
        }

        fn verify_sync_gates(
            &self,
            _thread_id: &ThreadId,
            _target: &AdmittedDesktopTarget,
        ) -> Result<(), LiveViewControlError> {
            if let Some(err) = self.sync_gate_err.lock().unwrap().clone() {
                return Err(err);
            }
            Ok(())
        }

        async fn ensure_input_monitor_armed(&self) {
            self.monitor_armed.fetch_add(1, Ordering::Relaxed);
            if let Some(sig) = &self.bump_on_arm {
                sig.bump();
            }
        }

        async fn dispatch_live_input(
            &self,
            _thread_id: &ThreadId,
            _target: &AdmittedDesktopTarget,
            _conn_id: u64,
            tool: &'static str,
            args: Value,
        ) -> Result<(), LiveViewControlError> {
            self.dispatched.lock().unwrap().push((tool, args));
            Ok(())
        }

        async fn probe_editable(
            &self,
            _thread_id: &ThreadId,
            _target: &AdmittedDesktopTarget,
            _x: f64,
            _y: f64,
        ) -> bool {
            self.editable.load(Ordering::Relaxed)
        }
    }

    fn sample_target() -> AdmittedDesktopTarget {
        AdmittedDesktopTarget {
            pid: 4242,
            window_id: 9001,
            app_key: "com.apple.textedit".into(),
            driver_app_id: "com.apple.TextEdit".into(),
            window_bounds: Some(Rect {
                x: 100.0,
                y: 80.0,
                w: 800.0,
                h: 600.0,
            }),
        }
    }

    #[test]
    fn forbidden_desktop_keys_block_app_switchers_launchers_and_devtools() {
        // App switchers & Spotlight (Rule 2)
        assert!(is_forbidden_desktop_live_key("Tab", "Tab", Some(9), 4)); // Cmd+Tab
        assert!(is_forbidden_desktop_live_key(
            "`",
            "Backquote",
            Some(192),
            4
        )); // Cmd+`
        assert!(is_forbidden_desktop_live_key(" ", "Space", Some(32), 4)); // Cmd+Space
        assert!(is_forbidden_desktop_live_key(" ", "Space", Some(32), 2)); // Ctrl+Space
        assert!(is_forbidden_desktop_live_key("Tab", "Tab", Some(9), 1)); // Alt+Tab
        assert!(is_forbidden_desktop_live_key(
            "Delete",
            "Delete",
            Some(46),
            3
        )); // Ctrl+Alt+Del
        assert!(is_forbidden_desktop_live_key(
            "Escape",
            "Escape",
            Some(27),
            10
        )); // Ctrl+Shift+Esc
        assert!(is_forbidden_desktop_live_key("4", "Digit4", Some(52), 12)); // Cmd+Shift+4
        // Inherited browser/host guards (Cmd+Q/W/H/M, Alt+F4, F12)
        assert!(is_forbidden_desktop_live_key("q", "KeyQ", Some(81), 4));
        assert!(is_forbidden_desktop_live_key(
            "Unidentified",
            "KeyQ",
            Some(81),
            4
        ));
        assert!(is_forbidden_desktop_live_key("F12", "F12", Some(123), 0));
        // Ordinary editing keys allowed
        assert!(!is_forbidden_desktop_live_key(
            "Enter",
            "Enter",
            Some(13),
            0
        ));
        assert!(!is_forbidden_desktop_live_key("c", "KeyC", Some(67), 4)); // Cmd+C
        assert!(!is_forbidden_desktop_live_key("v", "KeyV", Some(86), 4)); // Cmd+V
    }

    /// A person's own keyboard and mouse end every remote viewer's lease but keep the hold the
    /// person at this host took (explicit Take over, SOFT_PAUSE); Give back ends it.
    #[tokio::test]
    async fn local_input_keeps_the_local_hold_and_revokes_remote_viewers() {
        let state = DesktopLiveControlState::new(LiveStateSignal::new());
        let local =
            DesktopLiveControl::new(state.clone(), FakeProvider::with_target(sample_target()));
        let mut other_target = sample_target();
        other_target.pid = 5151;
        other_target.window_id = 77;
        other_target.app_key = "com.apple.notes".into();
        let remote =
            DesktopLiveControl::new(state.clone(), FakeProvider::with_target(other_target));
        let held = ThreadId::new("thr_local_hold");
        let viewed = ThreadId::new("thr_remote_view");
        let revoked = Arc::new(Mutex::new(Vec::<ThreadId>::new()));
        let sink = |r: Arc<Mutex<Vec<ThreadId>>>| -> ControlRevokedCallback {
            Arc::new(move |st: LiveViewControlState| r.lock().unwrap().push(st.thread_id))
        };
        local
            .take_control_local(
                1,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &held,
                sink(revoked.clone()),
            )
            .await
            .expect("local hold");
        remote
            .take_control(
                2,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &viewed,
                sink(revoked.clone()),
            )
            .await
            .expect("remote viewer");

        state.revoke_remote();
        assert_eq!(*revoked.lock().unwrap(), vec![viewed.clone()]);
        assert!(state.has_thread_lease(&held), "the person's own hold stays");
        assert!(!state.has_thread_lease(&viewed));
        assert!(state.is_thread_or_pid_controlled(&held, Some(4242)));

        state.revoke_remote();
        assert_eq!(revoked.lock().unwrap().len(), 1, "nothing more to revoke");
        local.release_control(1, &held).await.expect("give back");
        assert!(!state.has_thread_lease(&held));
    }

    #[tokio::test]
    async fn take_input_drag_scroll_text_key_and_revocation_work_end_to_end() {
        let signal = LiveStateSignal::new();
        let state = DesktopLiveControlState::new(signal);
        let provider = FakeProvider::with_target(sample_target());
        let control = DesktopLiveControl::new(state.clone(), provider.clone());
        let tid = ThreadId::new("thr_cua_1");
        let alive = ControlAlive::from(Arc::new(AtomicBool::new(true)));
        let revoked_states = Arc::new(Mutex::new(Vec::<LiveViewControlState>::new()));
        let revoked_sink = revoked_states.clone();
        let on_revoked: ControlRevokedCallback = Arc::new(move |st| {
            revoked_sink.lock().unwrap().push(st);
        });

        let taken = control
            .take_control(10, alive.clone(), &tid, on_revoked)
            .await
            .expect("take_control");
        assert_eq!(taken.controller, LiveViewController::You);
        assert_eq!(taken.viewport_width, Some(800));
        assert_eq!(taken.viewport_height, Some(600));
        assert_eq!(provider.monitor_armed.load(Ordering::Relaxed), 1);
        assert!(state.is_thread_or_pid_controlled(&tid, Some(4242)));

        // Second viewer on same thread or same pid is refused `already_controlled`
        let other = control
            .take_control(
                11,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &ThreadId::new("thr_cua_2"),
                Arc::new(|_| {}),
            )
            .await
            .unwrap_err();
        assert_eq!(other.code, "already_controlled");

        // Click (down + up within drag threshold)
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Mouse {
                    action: LiveViewMouseAction::Down,
                    x: 120,
                    y: 240,
                    button: LiveViewMouseButton::Left,
                    buttons: 1,
                    click_count: 1,
                    modifiers: 0,
                },
            )
            .await
            .unwrap();
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Mouse {
                    action: LiveViewMouseAction::Up,
                    x: 122,
                    y: 241,
                    button: LiveViewMouseButton::Left,
                    buttons: 0,
                    click_count: 1,
                    modifiers: 0,
                },
            )
            .await
            .unwrap();

        // Drag (down + up >= 8 pts)
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Mouse {
                    action: LiveViewMouseAction::Down,
                    x: 10,
                    y: 20,
                    button: LiveViewMouseButton::Left,
                    buttons: 1,
                    click_count: 1,
                    modifiers: 0,
                },
            )
            .await
            .unwrap();
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Mouse {
                    action: LiveViewMouseAction::Up,
                    x: 200,
                    y: 300,
                    button: LiveViewMouseButton::Left,
                    buttons: 0,
                    click_count: 1,
                    modifiers: 0,
                },
            )
            .await
            .unwrap();

        // Scroll, Text, Key, and forbidden shortcut
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Wheel {
                    x: 50,
                    y: 60,
                    delta_x: 0,
                    delta_y: 90,
                    modifiers: 0,
                },
            )
            .await
            .unwrap();
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Text {
                    text: LiveViewInputText::new("hello").unwrap(),
                },
            )
            .await
            .unwrap();
        control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Key {
                    action: LiveViewKeyAction::Down,
                    key: "Enter".into(),
                    code: "Enter".into(),
                    key_code: Some(13),
                    text: None,
                    modifiers: 0,
                },
            )
            .await
            .unwrap();
        let blocked = control
            .send_input(
                10,
                &tid,
                LiveViewInputEvent::Key {
                    action: LiveViewKeyAction::Down,
                    key: "Tab".into(),
                    code: "Tab".into(),
                    key_code: Some(9),
                    text: None,
                    modifiers: 4,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(blocked.code, "forbidden_shortcut");

        let dispatched = provider.dispatched.lock().unwrap();
        assert_eq!(dispatched.len(), 5);
        assert_eq!(dispatched[0].0, "click");
        assert_eq!(dispatched[0].1["target"]["window_id"], 9001);
        assert_eq!(dispatched[0].1["coordinate_space"], "window_points");
        assert_eq!(dispatched[1].0, "drag");
        assert_eq!(dispatched[2].0, "scroll");
        assert_eq!(dispatched[2].1["direction"], "down");
        assert_eq!(dispatched[2].1["by"], "line");
        assert_eq!(dispatched[3].0, "type_text");
        assert_eq!(dispatched[3].1["literal"], true);
        assert_eq!(dispatched[4].0, "press_key");
        assert_eq!(dispatched[4].1["key"], "return");
        drop(dispatched);

        // Local desktop human wins -> revoke_all drops lease and notifies controlling viewer
        state.revoke_all();
        assert!(!state.has_any_lease());
        let notices = revoked_states.lock().unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].controller, LiveViewController::None);
        assert_eq!(notices[0].surface, PreviewFrameSurface::Desktop);
    }

    #[tokio::test]
    async fn admission_revocation_mid_control_revokes_lease_and_blocks_input() {
        let signal = LiveStateSignal::new();
        let state = DesktopLiveControlState::new(signal);
        let provider = FakeProvider::with_target(sample_target());
        let control = DesktopLiveControl::new(state.clone(), provider.clone());
        let tid = ThreadId::new("thr_cua_priv");
        let revoked = Arc::new(AtomicBool::new(false));
        let revoked_flag = revoked.clone();
        control
            .take_control(
                20,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &tid,
                Arc::new(move |_| {
                    revoked_flag.store(true, Ordering::SeqCst);
                }),
            )
            .await
            .unwrap();

        // Simulate window entering private mode / app revoked
        *provider.target.lock().unwrap() = Err(LiveViewControlError::new(
            "private",
            "Sensitive content is hidden in live view.",
        ));
        let err = control
            .send_input(
                20,
                &tid,
                LiveViewInputEvent::Text {
                    text: LiveViewInputText::new("secret").unwrap(),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "private");
        assert!(revoked.load(Ordering::SeqCst));
        assert!(!state.has_thread_lease(&tid));
        assert!(provider.dispatched.lock().unwrap().is_empty());
    }

    #[test]
    fn forbidden_key_filter_and_allowlist_block_driver_chords_padding_and_aliases() {
        // P0-2: embedded `+` combo bypasses with modifiers == 0
        for combo in [
            "cmd+tab",
            "command+q",
            "super+space",
            "meta+space",
            "cmd+shift+4",
            "cmd+grave",
            "alt+tab",
            "ctrl+alt+delete",
            "cmd+option+escape",
            "alt+f4",
        ] {
            assert!(
                is_forbidden_desktop_live_key(combo, "", None, 0),
                "expected embedded combo {combo:?} to be blocked"
            );
            assert_eq!(
                map_web_key_to_driver(combo),
                None,
                "expected allowlist to reject {combo:?}"
            );
        }
        // P0-2: whitespace padding bypasses
        assert!(is_forbidden_desktop_live_key(" q ", "", None, 4));
        assert!(is_forbidden_desktop_live_key(" tab ", "", None, 4));
        assert!(is_forbidden_desktop_live_key(" space ", "", None, 4));
        assert_eq!(map_web_key_to_driver(" q "), None);
        // P0-2: cua-driver keysym aliases
        assert!(is_forbidden_desktop_live_key("space", "", None, 4));
        assert!(is_forbidden_desktop_live_key("grave", "", None, 4));
        assert!(is_forbidden_desktop_live_key("asciitilde", "", None, 4));
        assert!(is_forbidden_desktop_live_key("del", "", None, 3));
        assert!(is_forbidden_desktop_live_key("bksp", "", None, 3));
        assert!(is_forbidden_desktop_live_key("forward_delete", "", None, 3));
        // Defense-in-depth OS shortcuts
        assert!(is_forbidden_desktop_live_key(
            "Escape",
            "Escape",
            Some(27),
            5
        )); // Cmd+Opt+Esc
        assert!(is_forbidden_desktop_live_key(
            "ArrowUp",
            "ArrowUp",
            Some(38),
            2
        )); // Ctrl+Up
        assert!(is_forbidden_desktop_live_key(
            "PrintScreen",
            "PrintScreen",
            Some(44),
            0
        ));
        assert!(is_forbidden_desktop_live_key("6", "Digit6", Some(54), 12)); // Cmd+Shift+6
        // P1-2: shifted screenshot symbols under Meta even with shift == false
        for sym in ["#", "$", "%", "^"] {
            assert!(
                is_forbidden_desktop_live_key(sym, "", None, 4),
                "expected shifted screenshot symbol {sym:?} under Meta to be blocked"
            );
        }
        assert!(is_forbidden_desktop_live_key("F11", "F11", Some(122), 0));
        // Case-insensitive bare modifiers rejected
        for bare in [
            "super", "win", "cmd", "command", "option", "ctrl", "Meta", "Shift",
        ] {
            assert_eq!(
                map_web_key_to_driver(bare),
                None,
                "expected bare modifier {bare:?} rejected"
            );
        }
        // Strict allowlist mappings (including P2-5 Delete -> forward_delete, + -> plus)
        assert_eq!(
            map_web_key_to_driver("Delete").as_deref(),
            Some("forward_delete")
        );
        assert_eq!(
            map_web_key_to_driver("Backspace").as_deref(),
            Some("backspace")
        );
        assert_eq!(map_web_key_to_driver("+").as_deref(), Some("plus"));
        assert_eq!(map_web_key_to_driver(" ").as_deref(), Some("space"));
        assert_eq!(map_web_key_to_driver("a").as_deref(), Some("a"));
        assert_eq!(map_web_key_to_driver("unknown_keysym"), None);
    }

    #[tokio::test]
    async fn take_control_fails_closed_if_host_state_changes_mid_flight() {
        let signal = LiveStateSignal::new();
        let state = DesktopLiveControlState::new(signal.clone());
        let provider = Arc::new(FakeProvider {
            target: Mutex::new(Ok(sample_target())),
            sync_gate_err: Mutex::new(None),
            dispatched: Mutex::new(Vec::new()),
            monitor_armed: AtomicU64::new(0),
            editable: AtomicBool::new(false),
            bump_on_arm: Some(signal),
        });
        let control = DesktopLiveControl::new(state.clone(), provider);
        let tid = ThreadId::new("thr_cua_race");
        let err = control
            .take_control(
                30,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &tid,
                Arc::new(|_| {}),
            )
            .await
            .expect_err("mid-flight state signal bump must fail closed");
        assert_eq!(err.code, "not_available");
        assert!(!state.has_any_lease());
    }
}
