//! Plan-mode checks and the agent cursor calls a cell makes.

use super::*;

pub(super) async fn cell_in_plan_mode(
    code_ctx: Option<&crate::screen::goat_port::CodeCellRunContext>,
    engine: Option<&dyn crate::screen::app_port::AppEngine>,
    thread: &str,
) -> bool {
    if let Some(ctx) = code_ctx
        && ctx.port.is_plan_mode().await
    {
        return true;
    }
    if let Some(engine) = engine {
        return engine
            .is_plan_mode(&goat2_contracts::ThreadId::new(thread))
            .await;
    }
    false
}

pub(super) async fn handle_cursor_call(
    method: &str,
    frame: &Value,
    run_id: &str,
    engine: Option<&dyn crate::screen::app_port::AppEngine>,
    cursor_phases: Option<&crate::cursor::ScreenCursorPhases>,
) -> Value {
    let invalid = |message: &str| {
        json!({
            "error": {
                "code": "invalid_argument",
                "message": message,
                "effectStarted": false,
                "safety": {"possibleCommit": false}
            }
        })
    };
    if frame.get("targetRef").is_some() {
        return invalid("screen.cursor calls do not take a target reference.");
    }
    let Some(args) = frame.get("args").and_then(Value::as_array) else {
        return invalid("screen.cursor call arguments must be an array.");
    };
    let host_allowed = engine.is_none_or(|e| e.host_cursor_allowed());
    match method {
        "cursor_state" => {
            if args.len() > 1 {
                return invalid("screen.cursor.state() takes no arguments.");
            }
            if let Some(first) = args.first() {
                match first.as_object() {
                    Some(map) if map.is_empty() => {}
                    _ => return invalid("screen.cursor.state() takes no arguments."),
                }
            }
            let view = cursor_phases.map(|phases| phases.view(run_id));
            let agent_enabled = view.is_none_or(|v| v.enabled);
            let overlay_enabled =
                cursor_phases.is_none_or(|phases| phases.native_overlay_enabled());
            let engine_effective = engine.is_none_or(|e| e.effective_cursor_enabled());
            let enabled = host_allowed && agent_enabled && overlay_enabled && engine_effective;
            let visible = enabled && view.is_some_and(|v| v.visible);
            json!({
                "result": {
                    "v": {
                        "enabled": enabled,
                        "visible": visible
                    }
                }
            })
        }
        "cursor_set_enabled" => {
            if args.len() != 1 {
                return invalid("screen.cursor.setEnabled(enabled) requires a boolean.");
            }
            let Some(map) = args[0].as_object() else {
                return invalid("screen.cursor.setEnabled(enabled) requires a boolean.");
            };
            if map.len() != 1 {
                return invalid(
                    "screen.cursor.setEnabled(enabled) only accepts the boolean enabled flag.",
                );
            }
            let Some(requested) = map.get("enabled").and_then(Value::as_bool) else {
                return invalid("screen.cursor.setEnabled(enabled) requires a boolean.");
            };
            if let Some(phases) = cursor_phases {
                phases.set_enabled(run_id, requested);
            }
            let overlay_enabled =
                cursor_phases.map_or(requested, |phases| phases.native_overlay_enabled());
            let engine_effective = if let Some(eng) = engine {
                eng.set_agent_cursor_enabled(overlay_enabled).await
            } else {
                overlay_enabled
            };
            let host_allowed = engine.is_none_or(|e| e.host_cursor_allowed());
            let view = cursor_phases.map(|phases| phases.view(run_id));
            let agent_enabled = view.map_or(requested, |v| v.enabled);
            let enabled = host_allowed && agent_enabled && overlay_enabled && engine_effective;
            let visible = enabled && view.is_some_and(|v| v.visible);
            json!({
                "result": {
                    "v": {
                        "enabled": enabled,
                        "visible": visible
                    }
                }
            })
        }
        _ => invalid("Unknown screen.cursor method."),
    }
}
