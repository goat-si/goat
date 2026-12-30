use super::*;

/// Block host, window, DevTools, app switching, launch and screenshot shortcuts before dispatch.
/// Normalize key, code and key_code to catch padding, embedded combinations, aliases and macOS Alt
/// glyphs. GOAT 1 serverBrowserStream.ts:206-209 uses Alt=1, Ctrl=2, Meta=4, Shift=8.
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
    // System security / task manager / lock screen (Ctrl+Alt+Delete, Ctrl+Shift+Esc), Start menu (Ctrl+Esc)
    if (ctrl && alt && is_delete) || (ctrl && is_escape && (shift || cfg!(windows))) {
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
pub(super) struct PendingMousePress {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) button: LiveViewMouseButton,
    pub(super) modifiers: u8,
    pub(super) click_count: u8,
}

/// Translated window-scoped `cua-driver` tool call ready to dispatch.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedDesktopCall {
    pub tool: &'static str,
    pub args: Value,
}

pub(super) fn modifier_names(modifiers: u8) -> Vec<&'static str> {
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

pub(super) fn is_bare_modifier_key(key: &str) -> bool {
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
pub(super) fn map_web_key_to_driver(key: &str) -> Option<String> {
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
        // The Windows driver has no key named plus and looks a single character up in the layout.
        "+" if cfg!(windows) => "+",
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

/// Whether a key event goes out as the character it names. Without a modifier a key works in more
/// windows, but the Windows driver presses "A" as "a", which Caps Lock can send. With Alt, an ASCII
/// letter or digit is a shortcut. Any other character comes from Option on a Mac, or with Ctrl from AltGr.
fn types_character(key: &str, modifiers: u8) -> bool {
    let mut chars = key.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return false;
    };
    !ch.is_control()
        && match modifiers {
            0 => ch.is_ascii_uppercase(),
            8 => true,
            1 | 3 | 9 | 11 => !ch.is_ascii_alphanumeric(),
            _ => false,
        }
}

fn type_text(target: Value, text: &str) -> PlannedDesktopCall {
    let mut args = delivery(None);
    args.insert("target".into(), target);
    args.insert("literal".into(), json!(true));
    args.insert("text".into(), json!(text));
    PlannedDesktopCall {
        tool: "type_text",
        args: Value::Object(args),
    }
}

pub(super) fn window_basis_json(bounds: Rect) -> Value {
    json!({
        "x": bounds.x,
        "y": bounds.y,
        "w": bounds.w,
        "h": bounds.h,
    })
}

/// The delivery part of every planned input, with the bounds a point counts in. The macOS driver
/// checks those bounds itself. The Windows and Linux drivers refuse them and the window watch
/// switch: they scale a point from the given size to their last screenshot of the window, which
/// `dispatch_live_input` takes and checks right before the input.
fn delivery(bounds: Option<Rect>) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("delivery_mode".into(), json!("background"));
    if cfg!(target_os = "macos") {
        args.insert("post_action_wait".into(), json!("none"));
    }
    if let Some(bounds) = bounds {
        if cfg!(target_os = "macos") {
            args.insert("coordinate_space".into(), json!("window_points"));
            args.insert("window_basis".into(), window_basis_json(bounds));
        } else {
            let size = json!({"width": bounds.w, "height": bounds.h});
            args.insert("coordinate_space".into(), size);
        }
    }
    args
}

pub(super) fn require_window_bounds(
    target: &AdmittedDesktopTarget,
) -> Result<Rect, LiveViewControlError> {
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

pub(super) fn clamp_point(x: f64, y: f64, bounds: Rect) -> (f64, f64) {
    let last = |size: f64| (size - 1.0).max(0.0);
    (x.clamp(0.0, last(bounds.w)), y.clamp(0.0, last(bounds.h)))
}

pub(super) fn click_button_str(button: LiveViewMouseButton) -> &'static str {
    match button {
        LiveViewMouseButton::Right => "right",
        LiveViewMouseButton::Middle => "middle",
        LiveViewMouseButton::Left | LiveViewMouseButton::None => "left",
    }
}

/// Pure translation from a paired-person `LiveViewInputEvent` into an exact window-scoped
/// `cua-driver` call (or `Ok(None)` for buffered/no-op transitions).
pub(super) fn plan_desktop_live_input(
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
                        let mut args = delivery(Some(bounds));
                        args.insert("target".into(), window_target);
                        args.insert("from_x".into(), json!(down.x));
                        args.insert("from_y".into(), json!(down.y));
                        args.insert("to_x".into(), json!(ux));
                        args.insert("to_y".into(), json!(uy));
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
                    let mut args = delivery(Some(bounds));
                    args.insert("pid".into(), json!(target.pid));
                    args.insert("window_id".into(), json!(target.window_id));
                    args.insert("x".into(), json!(ux));
                    args.insert("y".into(), json!(uy));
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
                let mut args = delivery(Some(bounds));
                args.insert("target".into(), window_target);
                args.insert("x".into(), json!(ux));
                args.insert("y".into(), json!(uy));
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
            // The Windows driver turns the wheel one full notch per unit. A browser counts one as 100 px.
            let units = if cfg!(windows) {
                (u64::from(dominant) + 50) / 100
            } else {
                u64::from(dominant).saturating_add(29) / 30
            };
            let amount = units.clamp(1, 20);
            let mut args = delivery(Some(bounds));
            args.insert("target".into(), window_target);
            args.insert("x".into(), json!(cx));
            args.insert("y".into(), json!(cy));
            args.insert("direction".into(), json!(direction));
            args.insert("by".into(), json!("line"));
            args.insert("amount".into(), json!(amount));
            Ok(Some(PlannedDesktopCall {
                tool: "scroll",
                args: Value::Object(args),
            }))
        }
        LiveViewInputEvent::Text { text } => Ok(Some(type_text(window_target, text.as_str()))),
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
            // With a modifier held, the layout of the Windows computer would choose the character.
            if cfg!(windows) && types_character(key, *modifiers) {
                return Ok(Some(type_text(window_target, key)));
            }
            let Some(driver_key) = map_web_key_to_driver(key) else {
                return Ok(None);
            };
            let mods = modifier_names(*modifiers);
            let mut args = delivery(None);
            args.insert("target".into(), window_target);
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
