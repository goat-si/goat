//! Agent cursor placement for tab calls: viewport geometry, target points and the cursor event a tab action emits.

use super::*;

pub(super) fn tab_cursor_ref(ctx: &TabCallCtx<'_>, tab_ref: &ScreenTabRef) -> ScreenTargetRef {
    ScreenTargetRef {
        thread_id: goat2_contracts::ThreadId::new(ctx.thread),
        id: tab_ref.tab_id.as_str().to_owned(),
        kind: ScreenTargetKind::Tab,
        environment_id: ctx.thread.to_owned(),
        run_id: ctx.run_id.to_owned(),
        turn_id: ctx.turn_id.to_owned(),
        generation: tab_ref.generation.max(1),
    }
}

pub(super) fn tab_call_key(ctx: &TabCallCtx<'_>) -> CallKey {
    CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id))
}

pub(super) fn normalize_tab_point(
    x: f64,
    y: f64,
    viewport: Option<(f64, f64)>,
) -> Option<AgentCursorPoint> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let (width, height) = viewport
        .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)
        .unwrap_or(DEFAULT_CURSOR_VIEWPORT);
    Some(AgentCursorPoint {
        fx: (x / width).clamp(0.0, 1.0),
        fy: (y / height).clamp(0.0, 1.0),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabGeometrySource {
    Observe,
    FullScreenshot,
}

fn positive_pair(obj: &Value, width_key: &str, height_key: &str) -> Option<(f64, f64)> {
    let w = obj.get(width_key)?.as_f64()?;
    let h = obj.get(height_key)?.as_f64()?;
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

fn extract_explicit_css_viewport(value: &Value) -> Option<(f64, f64)> {
    value
        .get("viewport")
        .and_then(|vp| positive_pair(vp, "width", "height"))
        .or_else(|| positive_pair(value, "cssWidth", "cssHeight"))
}

fn extract_image_viewport_from_value(value: &Value) -> Option<(f64, f64)> {
    positive_pair(value, "width", "height")
        .or_else(|| positive_pair(value, "pixelWidth", "pixelHeight"))
}

pub(super) fn extract_viewport_from_value(value: &Value) -> Option<(f64, f64)> {
    if let Some(vp) = extract_explicit_css_viewport(value) {
        return Some(vp);
    }
    if let Some(vp) = positive_pair(value, "width", "height") {
        return Some(vp);
    }
    let elements = value.get("elements").and_then(Value::as_array)?;
    let mut max_x = 0.0_f64;
    let mut max_y = 0.0_f64;
    for el in elements {
        let Some(bounds) = el.get("bounds").and_then(Value::as_object) else {
            continue;
        };
        let (Some(x), Some(y), Some(w), Some(h)) = (
            bounds.get("x").and_then(Value::as_f64),
            bounds.get("y").and_then(Value::as_f64),
            bounds.get("width").and_then(Value::as_f64),
            bounds.get("height").and_then(Value::as_f64),
        ) else {
            continue;
        };
        if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
            max_x = max_x.max(x + w);
            max_y = max_y.max(y + h);
        }
    }
    if max_x > 0.0 && max_y > 0.0 {
        Some((
            max_x.max(DEFAULT_CURSOR_VIEWPORT.0),
            max_y.max(DEFAULT_CURSOR_VIEWPORT.1),
        ))
    } else {
        None
    }
}

pub(super) fn update_stored_tab_geometry(
    tabs: &Mutex<crate::screen::child::Bindings>,
    minted_id: &str,
    value: &Value,
    source: TabGeometrySource,
) {
    let mut table = tabs.lock().unwrap();
    let Some(stored) = table.tabs.get_mut(minted_id) else {
        return;
    };
    match source {
        TabGeometrySource::Observe => {
            if let Some(vp) = extract_viewport_from_value(value) {
                stored.viewport = Some(vp);
            }
            if let Some(elements) = value.get("elements").and_then(Value::as_array) {
                stored.element_centers.clear();
                for el in elements {
                    let Some(backend_node_id) = el.get("backendNodeId").and_then(Value::as_u64)
                    else {
                        continue;
                    };
                    let Some(bounds) = el.get("bounds").and_then(Value::as_object) else {
                        continue;
                    };
                    let (Some(x), Some(y), Some(w), Some(h)) = (
                        bounds.get("x").and_then(Value::as_f64),
                        bounds.get("y").and_then(Value::as_f64),
                        bounds.get("width").and_then(Value::as_f64),
                        bounds.get("height").and_then(Value::as_f64),
                    ) else {
                        continue;
                    };
                    if x.is_finite()
                        && y.is_finite()
                        && w.is_finite()
                        && h.is_finite()
                        && w >= 0.0
                        && h >= 0.0
                    {
                        let frame_id = el.get("frameId").and_then(Value::as_str).map(str::to_owned);
                        stored
                            .element_centers
                            .insert((frame_id, backend_node_id), (x + w / 2.0, y + h / 2.0));
                    }
                }
            }
        }
        TabGeometrySource::FullScreenshot => {
            if let Some(css_vp) = extract_explicit_css_viewport(value) {
                stored.viewport = Some(css_vp);
            } else if stored.viewport.is_none()
                && let Some(vp) = extract_viewport_from_value(value)
            {
                stored.viewport = Some(vp);
            }
            if let Some((img_w, img_h)) = extract_image_viewport_from_value(value) {
                stored.screenshot_viewport = Some((stored.tab.generation, img_w, img_h));
            }
        }
    }
}

pub(super) fn resolve_target_cursor_point(
    target: Option<&ScreenTabTarget>,
    stored: Option<&StoredTab>,
    fallback_center: bool,
) -> Option<AgentCursorPoint> {
    let viewport = stored.and_then(|s| s.viewport);
    let point_viewport = stored
        .and_then(|s| {
            s.screenshot_viewport
                .filter(|(generation, _, _)| *generation == s.tab.generation)
                .map(|(_, w, h)| (w, h))
        })
        .or(viewport);
    match target {
        Some(ScreenTabTarget::Point { point }) => {
            let dims = match point.coordinate_space {
                Some(ScreenTabCoordinateSpace::Css) => viewport,
                Some(ScreenTabCoordinateSpace::Screenshot) | None => point_viewport,
            };
            normalize_tab_point(f64::from(point.x), f64::from(point.y), dims)
        }
        Some(ScreenTabTarget::Ref { element_ref }) => {
            let center = stored.and_then(|s| {
                let exact_key = (
                    element_ref.frame_id.as_ref().map(|f| f.as_str().to_owned()),
                    element_ref.backend_node_id,
                );
                s.element_centers.get(&exact_key).copied().or_else(|| {
                    s.element_centers
                        .iter()
                        .find(|((_, node_id), _)| *node_id == element_ref.backend_node_id)
                        .map(|(_, pt)| *pt)
                })
            });
            center
                .and_then(|(x, y)| normalize_tab_point(x, y, viewport))
                .or_else(|| stored.and_then(|s| s.last_point))
                .or_else(|| fallback_center.then_some(AgentCursorPoint { fx: 0.5, fy: 0.5 }))
        }
        Some(ScreenTabTarget::Selector { .. }) | None => stored
            .and_then(|s| s.last_point)
            .or_else(|| fallback_center.then_some(AgentCursorPoint { fx: 0.5, fy: 0.5 })),
    }
}

pub(super) fn extract_reply_cursor_point(
    value: &Value,
    viewport: Option<(f64, f64)>,
) -> Option<AgentCursorPoint> {
    let parse_obj = |obj: &Value| -> Option<AgentCursorPoint> {
        if let (Some(fx), Some(fy)) = (
            obj.get("fx").and_then(Value::as_f64),
            obj.get("fy").and_then(Value::as_f64),
        ) && fx.is_finite()
            && fy.is_finite()
        {
            return Some(AgentCursorPoint {
                fx: fx.clamp(0.0, 1.0),
                fy: fy.clamp(0.0, 1.0),
            });
        }
        let x = obj.get("x").and_then(Value::as_f64)?;
        let y = obj.get("y").and_then(Value::as_f64)?;
        normalize_tab_point(x, y, viewport)
    };
    value
        .get("point")
        .and_then(parse_obj)
        .or_else(|| parse_obj(value))
}

pub(super) fn emit_tab_action_cursor(
    phases: &ScreenCursorPhases,
    cursor_ref: &ScreenTargetRef,
    method: TabMethod,
    request: &ScreenTabRequest,
    tabs: &Mutex<crate::screen::child::Bindings>,
    minted_id: Option<&str>,
) {
    let emissions: Vec<(AgentCursorPoint, bool)> = {
        let mut table = tabs.lock().unwrap();
        let stored = minted_id.and_then(|id| table.tabs.get_mut(id));
        let mut out = Vec::new();
        match request {
            ScreenTabRequest::Click { target, .. } => {
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::Hover { target, .. } => {
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, false));
                }
            }
            ScreenTabRequest::Drag { from, to, .. } => {
                let from_pt = resolve_target_cursor_point(Some(from), stored.as_deref(), true);
                let to_pt = resolve_target_cursor_point(Some(to), stored.as_deref(), true);
                if let Some(pt) = from_pt {
                    out.push((pt, false));
                }
                if let Some(pt) = to_pt {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::Scroll { target, .. }
            | ScreenTabRequest::TypeText { target, .. }
            | ScreenTabRequest::FillSecret { target, .. }
            | ScreenTabRequest::FillLogin { target, .. }
            | ScreenTabRequest::FillCard { target, .. } => {
                if let Some(pt) =
                    resolve_target_cursor_point(target.as_ref(), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::SetValue { target, .. }
            | ScreenTabRequest::Select { target, .. }
            | ScreenTabRequest::SelectText { target, .. }
            | ScreenTabRequest::Upload { target, .. } => {
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            ScreenTabRequest::PressKey { .. } => {
                if let Some(pt) = resolve_target_cursor_point(None, stored.as_deref(), true) {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((pt, true));
                }
            }
            _ => {
                let _ = method;
            }
        }
        out
    };
    for (pt, acting) in emissions {
        phases.pointed(cursor_ref, pt, acting);
    }
}
