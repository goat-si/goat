//! Agent cursor placement for tab calls: viewport geometry, target points and the cursor event a tab action emits.

use crate::cursor::CursorPointMeta;
use goat2_contracts::{AgentCursorAction, AgentCursorBounds, AgentCursorTrail};

use super::*;

/// Maps a browser tab method to its live-mirroring cursor verb (`Looking`, `Clicking`, `Typing`,
/// `Scrolling`, `Swiping`, `Navigating`). Returns `None` for management/housekeeping calls.
pub(super) fn tab_call_action(method: TabMethod) -> Option<AgentCursorAction> {
    match method {
        TabMethod::Observe
        | TabMethod::Screenshot
        | TabMethod::ReadPage
        | TabMethod::Analyze
        | TabMethod::WaitFor
        | TabMethod::WaitForFunction
        | TabMethod::WaitForDownload
        | TabMethod::DomSettle
        | TabMethod::VerifyState
        | TabMethod::Status
        | TabMethod::Logs
        | TabMethod::Network
        | TabMethod::WsFrames => Some(AgentCursorAction::Looking),
        TabMethod::Open
        | TabMethod::Navigate
        | TabMethod::Back
        | TabMethod::Forward
        | TabMethod::Reload => Some(AgentCursorAction::Navigating),
        TabMethod::Click | TabMethod::RightClick => Some(AgentCursorAction::Clicking),
        TabMethod::TypeText
        | TabMethod::Paste
        | TabMethod::PressKey
        | TabMethod::SetValue
        | TabMethod::Select
        | TabMethod::SelectText
        | TabMethod::Upload
        | TabMethod::FillSecret
        | TabMethod::FillLogin
        | TabMethod::FillCard
        | TabMethod::FillOneTimeCode => Some(AgentCursorAction::Typing),
        TabMethod::Scroll => Some(AgentCursorAction::Scrolling),
        TabMethod::Drag => Some(AgentCursorAction::Swiping),
        _ => None,
    }
}

/// How clients know a tab by its cursor: they read any id they have no rule for as a desktop app. GOAT browser's ids have
/// one, and `tab:` is the rule for the rest (packages/goat2-client/src/agentCursor.ts).
fn cursor_target_id(tab_id: &str) -> String {
    if tab_id.starts_with("chrome:") || tab_id.starts_with("aside:") {
        format!("tab:{tab_id}")
    } else {
        tab_id.to_owned()
    }
}

pub(super) fn tab_cursor_ref(ctx: &TabCallCtx<'_>, tab_ref: &ScreenTabRef) -> ScreenTargetRef {
    ScreenTargetRef {
        thread_id: goat2_contracts::ThreadId::new(ctx.thread),
        id: cursor_target_id(tab_ref.tab_id.as_str()),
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
                stored.element_bounds.clear();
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
                        stored.element_centers.insert(
                            (frame_id.clone(), backend_node_id),
                            (x + w / 2.0, y + h / 2.0),
                        );
                        if w > 0.0 && h > 0.0 {
                            stored
                                .element_bounds
                                .insert((frame_id, backend_node_id), (x, y, w, h));
                        }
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

/// Resolves a normalized target bounding box ONLY on an exact `(frame_id, backend_node_id)` match
/// against observed element bounds, clipped to the tab's CSS viewport. Never falls back to another
/// frame's element so an OOPIF or stale ref never highlights the wrong element.
pub(super) fn resolve_target_cursor_bounds(
    target: Option<&ScreenTabTarget>,
    stored: Option<&StoredTab>,
) -> Option<AgentCursorBounds> {
    let ScreenTabTarget::Ref { element_ref } = target? else {
        return None;
    };
    let stored = stored?;
    let (vp_w, vp_h) = stored
        .viewport
        .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0)
        .unwrap_or(DEFAULT_CURSOR_VIEWPORT);
    let exact_key = (
        element_ref.frame_id.as_ref().map(|f| f.as_str().to_owned()),
        element_ref.backend_node_id,
    );
    let (x, y, w, h) = stored.element_bounds.get(&exact_key).copied()?;
    AgentCursorBounds::from_viewport_rect(x, y, w, h, vp_w, vp_h)
}

pub(super) fn emit_tab_action_cursor(
    phases: &ScreenCursorPhases,
    cursor_ref: &ScreenTargetRef,
    method: TabMethod,
    request: &ScreenTabRequest,
    tabs: &Mutex<crate::screen::child::Bindings>,
    minted_id: Option<&str>,
) {
    let action = tab_call_action(method);
    let emissions: Vec<(AgentCursorPoint, bool, CursorPointMeta)> = {
        let mut table = tabs.lock().unwrap();
        let stored = minted_id.and_then(|id| table.tabs.get_mut(id));
        let mut out = Vec::new();
        match request {
            ScreenTabRequest::Click { target, .. } => {
                let bounds = resolve_target_cursor_bounds(Some(target), stored.as_deref());
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        true,
                        CursorPointMeta {
                            action: action.clone().or(Some(AgentCursorAction::Clicking)),
                            target_bounds: bounds,
                            swipe_trail: None,
                        },
                    ));
                }
            }
            ScreenTabRequest::Hover { target, .. } => {
                let bounds = resolve_target_cursor_bounds(Some(target), stored.as_deref());
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        false,
                        CursorPointMeta {
                            action: action.clone(),
                            target_bounds: bounds,
                            swipe_trail: None,
                        },
                    ));
                }
            }
            ScreenTabRequest::Drag { from, to, .. } => {
                let from_pt = resolve_target_cursor_point(Some(from), stored.as_deref(), true);
                let to_pt = resolve_target_cursor_point(Some(to), stored.as_deref(), true);
                let to_bounds = resolve_target_cursor_bounds(Some(to), stored.as_deref());
                let trail = match (from_pt, to_pt) {
                    (Some(from_p), Some(to_p)) => Some(AgentCursorTrail {
                        from: from_p,
                        to: to_p,
                    }),
                    _ => None,
                };
                if let Some(pt) = from_pt {
                    out.push((
                        pt,
                        false,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Swiping),
                            target_bounds: None,
                            swipe_trail: trail,
                        },
                    ));
                }
                if let Some(pt) = to_pt {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Swiping),
                            target_bounds: to_bounds,
                            swipe_trail: trail,
                        },
                    ));
                }
            }
            ScreenTabRequest::Scroll { target, .. } => {
                let bounds = resolve_target_cursor_bounds(target.as_ref(), stored.as_deref());
                if let Some(pt) =
                    resolve_target_cursor_point(target.as_ref(), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Scrolling),
                            target_bounds: bounds,
                            swipe_trail: None,
                        },
                    ));
                }
            }
            ScreenTabRequest::TypeText { target, .. }
            | ScreenTabRequest::Paste(goat2_contracts::screen_relay::ScreenTabPaste {
                target,
                ..
            }) => {
                let bounds = resolve_target_cursor_bounds(target.as_ref(), stored.as_deref());
                if let Some(pt) =
                    resolve_target_cursor_point(target.as_ref(), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Typing),
                            target_bounds: bounds,
                            swipe_trail: None,
                        },
                    ));
                }
            }
            // Privacy invariant: secret/credential fills never emit field coordinates or target bounds.
            ScreenTabRequest::FillSecret { .. }
            | ScreenTabRequest::FillLogin { .. }
            | ScreenTabRequest::FillCard { .. } => {}
            ScreenTabRequest::SetValue { target, .. }
            | ScreenTabRequest::Select { target, .. }
            | ScreenTabRequest::SelectText { target, .. }
            | ScreenTabRequest::Upload { target, .. } => {
                let bounds = resolve_target_cursor_bounds(Some(target), stored.as_deref());
                if let Some(pt) = resolve_target_cursor_point(Some(target), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Typing),
                            target_bounds: bounds,
                            swipe_trail: None,
                        },
                    ));
                }
            }
            ScreenTabRequest::PressKey { target, .. } => {
                let bounds = resolve_target_cursor_bounds(target.as_ref(), stored.as_deref());
                if let Some(pt) =
                    resolve_target_cursor_point(target.as_ref(), stored.as_deref(), true)
                {
                    if let Some(s) = stored {
                        s.last_point = Some(pt);
                    }
                    out.push((
                        pt,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Typing),
                            target_bounds: bounds,
                            swipe_trail: None,
                        },
                    ));
                }
            }
            _ => {}
        }
        out
    };
    for (pt, acting, meta) in emissions {
        phases.pointed_with_meta(cursor_ref, pt, acting, meta);
    }
}

#[cfg(test)]
mod cursor_meta_tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};

    #[test]
    fn a_tab_in_the_persons_chrome_is_named_as_a_tab_and_goat_browsers_keep_their_ids() {
        assert_eq!(cursor_target_id("chrome:work:7"), "tab:chrome:work:7");
        assert_eq!(cursor_target_id("aside:22222222:7"), "tab:aside:22222222:7");
        let runtime_id = r#"["env","t1",null,"uuid"]"#;
        assert_eq!(cursor_target_id(runtime_id), runtime_id);
    }

    fn sample_tab_ref() -> ScreenTabRef {
        ScreenTabRef {
            thread_id: goat2_contracts::ThreadId::new("t-1"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-1").unwrap(),
            generation: 1,
        }
    }

    fn seed_observed_tab() -> (Mutex<crate::screen::child::Bindings>, String) {
        let bindings = Mutex::new(crate::screen::child::Bindings::default());
        let id = "minted-1".to_owned();
        bindings.lock().unwrap().tabs.insert(
            id.clone(),
            StoredTab {
                minted: json!({}),
                tab: sample_tab_ref(),
                last_url: None,
                url_stale: false,
                viewport: None,
                screenshot_viewport: None,
                shots: std::collections::VecDeque::new(),
                element_centers: HashMap::new(),
                element_bounds: HashMap::new(),
                last_point: None,
                last_observation: None,
                staged_uploads: Vec::new(),
            },
        );
        let obs = json!({
            "viewport": { "width": 1000.0, "height": 500.0 },
            "elements": [
                {
                    "backendNodeId": 10,
                    "frameId": "frame-a",
                    "bounds": { "x": 100.0, "y": 50.0, "width": 200.0, "height": 100.0 }
                },
                {
                    "backendNodeId": 20,
                    "frameId": "frame-a",
                    "bounds": { "x": 800.0, "y": 400.0, "width": 400.0, "height": 200.0 }
                }
            ]
        });
        update_stored_tab_geometry(&bindings, &id, &obs, TabGeometrySource::Observe);
        (bindings, id)
    }

    #[test]
    fn exact_frame_bounds_match_and_cross_frame_omits_bounds() {
        let (bindings, id) = seed_observed_tab();
        let table = bindings.lock().unwrap();
        let stored = table.tabs.get(&id).unwrap();

        let exact = ScreenTabTarget::Ref {
            element_ref: goat2_contracts::screen_relay::ScreenTabElementRef {
                frame_id: Some(
                    goat2_contracts::screen_relay::ScreenRelayShortText::new("frame-a").unwrap(),
                ),
                backend_node_id: 10,
            },
        };
        let bounds = resolve_target_cursor_bounds(Some(&exact), Some(stored)).unwrap();
        assert!((bounds.fx - 0.1).abs() < 1e-12);
        assert!((bounds.fy - 0.1).abs() < 1e-12);
        assert!((bounds.fw - 0.2).abs() < 1e-12);
        assert!((bounds.fh - 0.2).abs() < 1e-12);

        // Overhanging element is clipped to the viewport.
        let clipped_target = ScreenTabTarget::Ref {
            element_ref: goat2_contracts::screen_relay::ScreenTabElementRef {
                frame_id: Some(
                    goat2_contracts::screen_relay::ScreenRelayShortText::new("frame-a").unwrap(),
                ),
                backend_node_id: 20,
            },
        };
        let clipped = resolve_target_cursor_bounds(Some(&clipped_target), Some(stored)).unwrap();
        assert!((clipped.fx - 0.8).abs() < 1e-12);
        assert!((clipped.fy - 0.8).abs() < 1e-12);
        assert!((clipped.fw - 0.2).abs() < 1e-12);
        assert!((clipped.fh - 0.2).abs() < 1e-12);

        // Wrong frame never emits another frame's bounds.
        let wrong_frame = ScreenTabTarget::Ref {
            element_ref: goat2_contracts::screen_relay::ScreenTabElementRef {
                frame_id: Some(
                    goat2_contracts::screen_relay::ScreenRelayShortText::new("frame-b").unwrap(),
                ),
                backend_node_id: 10,
            },
        };
        assert!(resolve_target_cursor_bounds(Some(&wrong_frame), Some(stored)).is_none());
    }

    #[test]
    fn drag_emits_swiping_trail_and_secret_fill_emits_no_coordinates() {
        let (bindings, id) = seed_observed_tab();
        let events = Arc::new(StdMutex::new(Vec::new()));
        let sink_events = events.clone();
        let phases = ScreenCursorPhases::new(move |ev| {
            sink_events.lock().unwrap().push(ev);
        });
        let cursor_ref = ScreenTargetRef {
            thread_id: goat2_contracts::ThreadId::new("t-1"),
            id: "tab-1".into(),
            kind: ScreenTargetKind::Tab,
            environment_id: "t-1".into(),
            run_id: "run-1".into(),
            turn_id: "turn-1".into(),
            generation: 1,
        };
        let _guard = phases.track_with_action(
            &cursor_ref,
            CallKey::Num(1),
            tab_call_action(TabMethod::Drag),
        );
        let drag_req = ScreenTabRequest::Drag {
            tab_ref: sample_tab_ref(),
            from: ScreenTabTarget::Point {
                point: goat2_contracts::screen_relay::ScreenTabPoint {
                    x: 100,
                    y: 250,
                    coordinate_space: Some(ScreenTabCoordinateSpace::Css),
                },
            },
            to: ScreenTabTarget::Point {
                point: goat2_contracts::screen_relay::ScreenTabPoint {
                    x: 700,
                    y: 250,
                    coordinate_space: Some(ScreenTabCoordinateSpace::Css),
                },
            },
            steps: None,
            path: None,
        };
        emit_tab_action_cursor(
            &phases,
            &cursor_ref,
            TabMethod::Drag,
            &drag_req,
            &bindings,
            Some(&id),
        );
        let count_after_drag = events.lock().unwrap().len();
        let last_drag = events.lock().unwrap().last().unwrap().snapshot.clone();
        assert_eq!(last_drag.action, Some(AgentCursorAction::Swiping));
        let trail = last_drag.swipe_trail.expect("drag emits swipe_trail");
        assert!((trail.from.fx - 0.1).abs() < 1e-12);
        assert!((trail.to.fx - 0.7).abs() < 1e-12);

        // Secret fill must emit zero coordinate/bounds updates.
        let secret_req = ScreenTabRequest::FillSecret {
            tab_ref: sample_tab_ref(),
            target: Some(ScreenTabTarget::Ref {
                element_ref: goat2_contracts::screen_relay::ScreenTabElementRef {
                    frame_id: Some(
                        goat2_contracts::screen_relay::ScreenRelayShortText::new("frame-a")
                            .unwrap(),
                    ),
                    backend_node_id: 10,
                },
            }),
            origin: goat2_contracts::screen_relay::ScreenRelayUrl::new("https://example.com")
                .unwrap(),
            kind: goat2_contracts::screen_relay::ScreenTabSecretFillKind::Secret,
            value: goat2_contracts::screen_relay::ScreenRelaySecretValue::new("redacted").unwrap(),
        };
        emit_tab_action_cursor(
            &phases,
            &cursor_ref,
            TabMethod::FillSecret,
            &secret_req,
            &bindings,
            Some(&id),
        );
        assert_eq!(events.lock().unwrap().len(), count_after_drag);
        assert_eq!(
            tab_call_action(TabMethod::Click),
            Some(AgentCursorAction::Clicking)
        );
        assert_eq!(tab_call_action(TabMethod::Hover), None);
        assert_eq!(tab_call_action(TabMethod::Dialog), None);

        // Hover emits Moving with no Clicking action label.
        let hover_req = ScreenTabRequest::Hover {
            tab_ref: sample_tab_ref(),
            target: ScreenTabTarget::Point {
                point: goat2_contracts::screen_relay::ScreenTabPoint {
                    x: 300,
                    y: 200,
                    coordinate_space: Some(ScreenTabCoordinateSpace::Css),
                },
            },
            timeout_ms: None,
        };
        emit_tab_action_cursor(
            &phases,
            &cursor_ref,
            TabMethod::Hover,
            &hover_req,
            &bindings,
            Some(&id),
        );
        let last_hover = events.lock().unwrap().last().unwrap().snapshot.clone();
        assert_eq!(last_hover.phase, goat2_contracts::AgentCursorPhase::Moving);
        assert_eq!(last_hover.action, None);
    }
}
