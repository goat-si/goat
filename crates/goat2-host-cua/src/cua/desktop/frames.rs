//! Port of v1 apps/server/src/screenCode/DesktopFrames.ts @ 916b5ccc1b2
//! Where a desktop element sits: element frames from a tree read, a window's bounds from
//! list_windows or a screenshot, and an element's center as a fraction of its window for the cursor.
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

type Entry = Map<String, Value>;
fn string(v: Option<&Value>) -> Option<&str> {
    v?.as_str().filter(|s| !s.is_empty())
}
fn natural(v: Option<&Value>) -> Option<u64> {
    let n = v?.as_f64()?;
    (n.is_finite() && (0.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0)
        .then_some(n as u64)
}
fn finite(v: Option<&Value>) -> Option<f64> {
    v?.as_f64().filter(|n| n.is_finite())
}
fn frame_of(entry: Option<&Entry>) -> Option<Rect> {
    let f = entry?.get("frame")?.as_object()?;
    Some(Rect {
        x: finite(f.get("x"))?,
        y: finite(f.get("y"))?,
        w: finite(f.get("w"))?,
        h: finite(f.get("h"))?,
    })
}
/// A rectangle in the driver's screen space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
/// A framed element and, when the tree indexed it, the window it sits in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub frame: Rect,
    /// The top-level window. Points, the cursor and the masks over secret fields are measured from it.
    pub window: Option<Rect>,
    /// The nearest sheet around the element. It can reach beyond the window, so its controls are visible there too.
    pub sheet: Option<Rect>,
}
/// Local representation of v1 `ComputerUseOverlayPoint`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComputerUseOverlayPoint {
    pub fx: f64,
    pub fy: f64,
}
/// Where a parent chain ends, after how many parent steps, and the first sheet on the way; `usize::MAX` for a cycle.
#[derive(Clone, Copy)]
struct Chain<'a> {
    steps: usize,
    root: Option<&'a Entry>,
    sheet: Option<&'a Entry>,
}
/// A root more than this many parent steps above an element is not looked for.
const MAX_PARENT_STEPS: usize = 64;
fn is_window(entry: Option<&Entry>) -> bool {
    matches!(
        entry
            .and_then(|e| string(e.get("role")))
            .map(str::to_lowercase)
            .as_deref(),
        Some("axwindow" | "window" | "frame" | "dialog" | "alert" | "file chooser")
    )
}
fn is_sheet(entry: &Entry) -> bool {
    string(entry.get("role")).is_some_and(|role| role.eq_ignore_ascii_case("AXSheet"))
}
/// Placed elements by driver token in JavaScript Map order: a token set again keeps its first place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ElementFrames {
    order: Vec<String>,
    by_token: HashMap<String, Placed>,
}

impl ElementFrames {
    pub fn get(&self, token: &str) -> Option<&Placed> {
        self.by_token.get(token)
    }
    pub fn insert(&mut self, token: String, placed: Placed) {
        if !self.by_token.contains_key(&token) {
            self.order.push(token.clone());
        }
        self.by_token.insert(token, placed);
    }
    /// In insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Placed)> {
        self.order
            .iter()
            .filter_map(|token| Some((token.as_str(), self.by_token.get(token)?)))
    }
    pub fn len(&self) -> usize {
        self.order.len()
    }
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

impl std::ops::Index<&str> for ElementFrames {
    type Output = Placed;
    fn index(&self, token: &str) -> &Placed {
        &self.by_token[token]
    }
}

/// Each framed element by driver token, with its window when the tree has one. Frames share the
/// driver's screen space; the fraction is taken at action time (aim_of), against the window's
/// bounds as they are then when the tree left the window out.
pub fn element_frames(entries: &[Entry]) -> ElementFrames {
    let mut by_index = HashMap::new();
    for entry in entries {
        if let Some(index) = natural(entry.get("element_index")) {
            by_index.insert(index, entry);
        }
    }
    let mut chains: HashMap<u64, Chain<'_>> = HashMap::new();
    let mut placed = ElementFrames::default();
    for entry in entries {
        let (Some(token), Some(frame)) =
            (string(entry.get("element_token")), frame_of(Some(entry)))
        else {
            continue;
        };
        let (root, sheet) = if let Some(mut next) = natural(entry.get("parent_index")) {
            let mut path = Vec::new();
            let mut on_path = HashSet::new();
            let mut tail = loop {
                if let Some(chain) = chains.get(&next) {
                    break *chain;
                }
                if !on_path.insert(next) {
                    break Chain {
                        steps: usize::MAX,
                        root: None,
                        sheet: None,
                    };
                }
                let node = by_index.get(&next).copied();
                let parent = node.and_then(|n| natural(n.get("parent_index")));
                if let Some(parent) = parent {
                    path.push(next);
                    next = parent;
                } else {
                    let chain = Chain {
                        steps: 0,
                        root: node,
                        sheet: node.filter(|n| is_sheet(n)),
                    };
                    chains.insert(next, chain);
                    break chain;
                }
            };
            for index in path.into_iter().rev() {
                tail.steps = tail.steps.saturating_add(1);
                if let Some(node) = by_index.get(&index).copied().filter(|n| is_sheet(n)) {
                    tail.sheet = Some(node);
                }
                chains.insert(index, tail);
            }
            if tail.steps < MAX_PARENT_STEPS {
                (tail.root, tail.sheet)
            } else {
                (None, None)
            }
        } else {
            (Some(entry), None)
        };
        let window = if is_window(root) {
            frame_of(root)
        } else {
            None
        };
        placed.insert(
            token.to_owned(),
            Placed {
                frame,
                window,
                sheet: frame_of(sheet).filter(|s| s.w > 0.0 && s.h > 0.0),
            },
        );
    }
    placed
}
/// Whether two rectangles have equal coordinates and dimensions.
pub fn same_rect(a: Rect, b: Rect) -> bool {
    a == b
}
/// Where agent-facing frames are measured from: the read's one top-level window, when it has a
/// positive frame. A second top-level window, even one with the same bounds, cannot be told apart
/// from the bound one, so then there is none.
pub fn window_origin(entries: &[Entry]) -> Option<Rect> {
    let mut origin = None;
    for entry in entries {
        if natural(entry.get("parent_index")).is_some() || !is_window(Some(entry)) {
            continue;
        }
        let frame = frame_of(Some(entry))?;
        if origin.is_some() || frame.w <= 0.0 || frame.h <= 0.0 {
            return None;
        }
        origin = Some(frame);
    }
    origin
}
/// An element's center as a fraction of its window; a center outside the window gives none. A
/// tree that left its window out is measured against the bounds held when it was read, while no
/// screenshot has shown them wrong: the host cannot tell a move before the read from one after.
pub fn aim_of(placed: Option<Placed>, basis: Option<Rect>) -> Option<ComputerUseOverlayPoint> {
    let placed = placed?;
    let window = placed.window.or(basis)?;
    if window.w <= 0.0 || window.h <= 0.0 {
        return None;
    }
    let fx = (placed.frame.x + placed.frame.w / 2.0 - window.x) / window.w;
    let fy = (placed.frame.y + placed.frame.h / 2.0 - window.y) / window.h;
    if (0.0..=1.0).contains(&fx) && (0.0..=1.0).contains(&fy) {
        Some(ComputerUseOverlayPoint { fx, fy })
    } else {
        None
    }
}
/// Window bounds as list_windows and screenshots report them, in the shape element frames use.
pub fn bounds_of(value: &Value) -> Option<Rect> {
    let b = value.as_object()?;
    Some(Rect {
        x: finite(b.get("x"))?,
        y: finite(b.get("y"))?,
        w: finite(b.get("width"))?,
        h: finite(b.get("height"))?,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn entries(v: Value) -> Vec<Entry> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_object().unwrap().clone())
            .collect()
    }
    #[test]
    fn parent_steps_cycles_and_duplicate_indices() {
        let frame = json!({"x":0,"y":0,"w":10,"h":10});
        let chain = |depth: usize| {
            let mut v = vec![json!({"role":"AXWindow","element_index":0,"frame":frame})];
            for step in 0..depth {
                v.push(json!({"element_index":step+1,"parent_index":step,"frame":frame,"element_token":if step == depth-1 {"leaf"} else {""}}));
            }
            entries(json!(v))
        };
        assert!(element_frames(&chain(64))["leaf"].window.is_some());
        assert!(element_frames(&chain(65))["leaf"].window.is_none());
        let cycle = entries(
            json!([{"element_index":1,"parent_index":2,"frame":frame,"element_token":"a"},{"element_index":2,"parent_index":1,"frame":frame}]),
        );
        assert!(element_frames(&cycle)["a"].window.is_none());
        let duplicate = entries(
            json!([{"role":"AXWindow","element_index":0,"frame":frame},{"element_index":9,"frame":frame},{"element_index":5,"parent_index":0,"frame":frame,"element_token":"first"},{"element_index":5,"parent_index":9,"frame":frame,"element_token":"second"},{"element_index":6,"parent_index":5,"frame":frame,"element_token":"child"}]),
        );
        let p = element_frames(&duplicate);
        assert!(p["first"].window.is_some());
        assert!(p["second"].window.is_none());
        assert!(p["child"].window.is_none());
    }
    /// A sheet can be wider than the window it hangs from, so its controls are visible beyond that window. An open
    /// list of the sheet can in turn reach beyond the sheet, over the window.
    #[test]
    fn a_control_of_an_attached_sheet_is_visible_where_the_sheet_is() {
        use crate::cua::desktop::guards::has_visible_click_bounds;
        let at = |x: i32, y: i32, w: i32, h: i32| json!({"x":x,"y":y,"w":w,"h":h});
        let placed = element_frames(&entries(json!([
            {"role":"AXWindow","element_index":0,"frame":at(200, 100, 610, 700)},
            {"role":"AXButton","element_index":1,"parent_index":0,"frame":at(900, 120, 60, 20),"element_token":"beside window"},
            {"role":"AXSheet","element_index":2,"parent_index":0,"frame":at(65, 130, 880, 400),"element_token":"sheet"},
            {"role":"AXGroup","element_index":3,"parent_index":2,"frame":at(65, 130, 880, 400)},
            {"role":"AXButton","element_index":4,"parent_index":3,"frame":at(850, 490, 80, 24),"element_token":"save"},
            {"role":"AXPopover","element_index":5,"parent_index":3,"frame":at(300, 540, 200, 200)},
            {"role":"AXRow","element_index":6,"parent_index":5,"frame":at(300, 600, 200, 20),"element_token":"open list row"},
            {"role":"AXRow","element_index":7,"parent_index":3,"frame":at(300, 900, 200, 20),"element_token":"scrolled row"},
        ])));
        let visible =
            |token: &str| has_visible_click_bounds(placed.get(token).copied(), None, None);
        assert!(visible("save"));
        assert!(visible("sheet"));
        assert!(visible("open list row"));
        assert!(!visible("scrolled row"));
        assert!(!visible("beside window"));
        // Points and the cursor are still measured against the window the picture shows.
        let window = placed["save"].window.unwrap();
        assert_eq!((window.x, window.w), (200.0, 610.0));
    }
    #[test]
    fn origin_aim_bounds_and_equality_edges() {
        let r = Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert!(same_rect(r, r));
        assert!(!same_rect(r, Rect { x: 1.0, ..r }));
        let w = json!({"role":"WINDOW","frame":{"x":0,"y":0,"w":10,"h":10}});
        assert_eq!(window_origin(&entries(json!([w]))), Some(r));
        assert_eq!(window_origin(&entries(json!([w, w]))), None);
        assert_eq!(
            window_origin(&entries(
                json!([{"role":"window","frame":{"x":0,"y":0,"w":0,"h":10}}])
            )),
            None
        );
        assert_eq!(
            bounds_of(&json!({"x":0,"y":0,"width":10,"height":10})),
            Some(r)
        );
        assert_eq!(bounds_of(&json!({"x":0})), None);
        assert_eq!(
            aim_of(
                Some(Placed {
                    frame: r,
                    window: None,
                    sheet: None,
                }),
                Some(r)
            ),
            Some(ComputerUseOverlayPoint { fx: 0.5, fy: 0.5 })
        );
        assert_eq!(
            aim_of(
                Some(Placed {
                    frame: Rect { x: 20.0, ..r },
                    window: Some(r),
                    sheet: None,
                }),
                Some(r)
            ),
            None
        );
        assert_eq!(aim_of(None, Some(r)), None);
        assert_eq!(
            aim_of(
                Some(Placed {
                    frame: r,
                    window: Some(Rect { w: 0.0, ..r }),
                    sheet: None,
                }),
                Some(r)
            ),
            None
        );
    }
}
