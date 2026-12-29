//! One input as the guards see it: its element, its drag ends and where they were drawn.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::GuardElement;
use crate::cua::desktop::frames::{ElementFrames, Placed, Rect};

#[derive(Debug, Clone)]
pub struct DragEndpointGuard<'a> {
    pub element_token: Option<String>,
    pub element: Option<&'a GuardElement>,
    pub placed: Option<Placed>,
    pub aimed: bool,
}

pub struct GuardBound<'a> {
    pub app_id: &'a str,
    pub bundle_id: Option<&'a str>,
    pub elements_by_token: Option<&'a HashMap<String, GuardElement>>,
    /// The bound window's element frames, in v1's Map insertion order.
    pub frames: Option<&'a ElementFrames>,
    pub frames_basis: Option<Rect>,
    pub window_bounds: Option<Rect>,
    pub last_clicked_table_cell: Option<&'a Value>,
    pub strict_input_guards: Option<bool>,
    /// True when the cell owns the clipboard (`clipboard_owner::CellClipboard::grants_paste`).
    pub clipboard_owned_by_cell: bool,
}

pub struct GuardInput<'a> {
    pub method: &'a str,
    pub args: &'a Map<String, Value>,
    pub app_id: &'a str,
    pub bundle_id: Option<&'a str>,
    pub element_token: Option<&'a str>,
    pub element: Option<&'a GuardElement>,
    pub placed: Option<Placed>,
    pub window_bounds: Option<Rect>,
    pub last_clicked_table_cell: Option<&'a Value>,
    pub drag_endpoints: Option<Vec<DragEndpointGuard<'a>>>,
    pub strict: Option<bool>,
    /// A paste is admitted only when this cell's own copy wrote the clipboard and nothing else
    /// has written it since; everything else keeps `clipboard_paste_blocked`.
    pub clipboard_owned_by_cell: bool,
}

/// Error codes match the v1 drag endpoint resolver.
#[derive(Debug, PartialEq, Eq)]
pub enum GuardInputError {
    InvalidArgument,
    StaleReference,
}

pub fn build_guard_input<'a>(
    method: &'a str,
    args: &'a Map<String, Value>,
    bound: &'a GuardBound<'a>,
    element_token: Option<&'a str>,
    resolve_token: impl Fn(&Map<String, Value>) -> Option<String>,
) -> Result<GuardInput<'a>, GuardInputError> {
    let mut endpoints = None;
    if method == "drag" && (args.contains_key("fromEnd") || args.contains_key("toEnd")) {
        let mut resolved = Vec::new();
        for raw in [args.get("fromEnd"), args.get("toEnd")] {
            let end = raw
                .and_then(Value::as_object)
                .ok_or(GuardInputError::InvalidArgument)?;
            if let Some(el) = end.get("elementRef").and_then(Value::as_object) {
                let token = resolve_token(el)
                    .filter(|s| !s.is_empty())
                    .ok_or(GuardInputError::StaleReference)?;
                let element = bound.elements_by_token.and_then(|m| m.get(&token));
                let placed = bound.frames.and_then(|m| m.get(&token)).copied();
                resolved.push(DragEndpointGuard {
                    element_token: Some(token.clone()),
                    element,
                    placed,
                    aimed: false,
                });
                if let (Some(placed), Some(frames), Some(elements)) =
                    (placed, bound.frames, bound.elements_by_token)
                {
                    let cx = placed.frame.x + placed.frame.w / 2.0;
                    let cy = placed.frame.y + placed.frame.h / 2.0;
                    for (other_token, other_placed) in frames.iter() {
                        let f = other_placed.frame;
                        if other_token != token
                            && f.w > 0.0
                            && f.h > 0.0
                            && cx >= f.x
                            && cx <= f.x + f.w
                            && cy >= f.y
                            && cy <= f.y + f.h
                            && let Some(other) = elements.get(other_token)
                        {
                            resolved.push(DragEndpointGuard {
                                element_token: Some(other_token.to_owned()),
                                element: Some(other),
                                placed: Some(*other_placed),
                                aimed: false,
                            });
                        }
                    }
                }
            } else {
                resolved.push(DragEndpointGuard {
                    element_token: None,
                    element: None,
                    placed: None,
                    aimed: end.contains_key("x") || end.contains_key("y"),
                });
            }
        }
        endpoints = Some(resolved);
    }
    Ok(GuardInput {
        method,
        args,
        app_id: bound.app_id,
        bundle_id: bound.bundle_id,
        element_token,
        element: element_token.and_then(|t| bound.elements_by_token.and_then(|m| m.get(t))),
        placed: element_token
            .and_then(|t| bound.frames.and_then(|m| m.get(t)))
            .copied(),
        window_bounds: bound.frames_basis.or(bound.window_bounds),
        last_clicked_table_cell: bound.last_clicked_table_cell,
        drag_endpoints: endpoints,
        strict: bound.strict_input_guards,
        clipboard_owned_by_cell: bound.clipboard_owned_by_cell,
    })
}

/// v1 DesktopInputGuards.ts: visible bounds permit menu popups outside the window.
pub fn has_visible_click_bounds(
    placed: Option<Placed>,
    window: Option<Rect>,
    element: Option<&GuardElement>,
) -> bool {
    let Some(p) = placed else { return true };
    let f = p.frame;
    if f.w <= 0.0 || f.h <= 0.0 {
        return false;
    }
    if element.is_some_and(|e| e.menu_surface) {
        return true;
    }
    let Some(w) = p.window.or(window) else {
        return true;
    };
    let touches = |w: Rect| {
        w.w <= 0.0
            || w.h <= 0.0
            || (f.x + f.w > w.x && f.x < w.x + w.w && f.y + f.h > w.y && f.y < w.y + w.h)
    };
    touches(w) || p.sheet.is_some_and(touches)
}
