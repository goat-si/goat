//! Fits an input to the arguments the running driver takes. A driver refuses the whole call over
//! one argument it does not know, and which ones it knows differs by tool and OS.

use super::*;
use crate::cua::driver::ToolParamSupport;

impl CuaAppEngine {
    /// The arguments to send. An option this driver lacks is refused by name with nothing sent.
    pub(super) async fn fit_driver_args(
        &self,
        driver: &CuaDriver,
        bound: Option<&BoundWindow>,
        tool: &'static str,
        forwarded: &Value,
        deadline: tokio::time::Instant,
    ) -> Result<Value, AppError> {
        let (Some(bound), Some(mut args)) = (bound, forwarded.as_object().cloned()) else {
            return Ok(forwarded.clone());
        };
        for name in ["action", "count", "replace", "snapshot_id"] {
            if !args.contains_key(name)
                || driver.tool_param_support(tool, name).await != ToolParamSupport::Unsupported
            {
                continue;
            }
            let value = args.remove(name).unwrap_or_default();
            if name == "count" && value == 1 {
                continue;
            }
            if name != "snapshot_id" {
                let instead = match name {
                    "replace" => "To replace a field's whole value, use setValue(target, value).",
                    "action" => "Leave the action out, or use another control from observe().",
                    _ => "Leave the count out.",
                };
                return Err(app_error(&fail(
                    "unsupported",
                    format!(
                        "This computer's driver has no \"{name}\" for {tool}; nothing was sent. {instead}"
                    ),
                )));
            }
            // This tool cannot check that the window still is where the screenshot showed it, so
            // the host does, and the driver only scales the pixels.
            let shot = bound
                .screenshots
                .values()
                .chain(&bound.latest_screenshot)
                .find(|shot| shot.point_basis.as_deref() == value.as_str());
            let reply = driver
                .call_envelope("list_windows", json!({"pid": bound.pid}), deadline)
                .await;
            if self.dispatch_embedded_daemon_signals_for_driver(driver, &reply.envelope) {
                return Err(Self::emergency_stopped_error());
            }
            let now = parse_window_list(driver_value(&reply.envelope), bound.pid, None)
                .unwrap_or_default()
                .into_iter()
                .find(|window| window.window_id == bound.window_id)
                .and_then(|window| window.bounds);
            let Some(shot) = shot.filter(|shot| now == Some(shot.basis)) else {
                return Err(app_error(&fail(
                    "stale_reference",
                    "The window is not proven to be where that screenshot showed it; take a new screenshot and use its [x, y] pixels. Nothing was sent.",
                )));
            };
            args.insert(
                "coordinate_space".into(),
                json!({"width": shot.pixel_width, "height": shot.pixel_height}),
            );
        }
        Ok(Value::Object(args))
    }
}
