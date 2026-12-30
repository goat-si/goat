//! What the host knows about the password fields of each window. Every picture is masked from it.
//!
//! A refused picture, a new driver and a new target of the window leave it alone. Only a newer tree read
//! that could have listed a field drops it.

use std::collections::HashMap;

use serde_json::{Map, Value};

use super::frames::{Rect, bounds_of, window_origin};
use super::observe::entries_of;
use crate::cua::pid_ownership::inspect_live_pid;
use crate::cua::private_mode::{RedactRect, secure_elements};

#[derive(Debug, Clone, PartialEq)]
struct Field {
    /// Its number in the read. A read numbers the elements in the order it walks the window.
    index: u64,
    /// None when the read did not say where the field was.
    place: Option<Place>,
    owner: Owner,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    /// In window points.
    rect: RedactRect,
    size: (f64, f64),
    /// Where the window was last seen, when the read itself did not say where it was. The place holds
    /// only while the window still stands there.
    corner: Option<(f64, f64)>,
}

/// When the window's process started. Without that, the driver generation: a later one cannot tell
/// whether the window still belongs to the same process.
type Owner = (Option<u64>, u64);

fn owner_of(pid: u64, generation: u64) -> Owner {
    let process = u32::try_from(pid).ok().and_then(inspect_live_pid);
    process.map_or((None, generation), |p| (Some(p.start_time_us), 0))
}

impl Place {
    fn holds(&self, window: Option<Rect>) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
        window.is_none_or(|w| {
            near(self.size.0, w.w)
                && near(self.size.1, w.h)
                && self
                    .corner
                    .is_none_or(|(x, y)| near(x, w.x) && near(y, w.y))
        })
    }
}

/// Whether the walk passed over a part of the window that can be on screen. An ordinary AX read never
/// claims `elements_complete` but names what it skipped. The contract's other reasons mean content that
/// is not on screen, or elements that are listed.
fn passed_over_part(state: &Map<String, Value>, listed: &[Value]) -> bool {
    let is_ax = |e: &Value| matches!(e["role"].as_str(), Some(role) if role.starts_with("AX"));
    if !listed.iter().any(is_ax) {
        return state.get("elements_complete") == Some(&Value::Bool(false));
    }
    let reasons = state.get("observation_incomplete_reasons");
    let mut reasons = reasons.and_then(Value::as_array).into_iter().flatten();
    reasons.any(|reason| {
        matches!(
            reason["detail"].as_str().unwrap_or(""),
            "child_enumeration_failed"
                | "depth_limit"
                | "huge_container"
                | "node_budget"
                | "time_budget"
                | "web_content"
        )
    })
}

/// Password fields by (pid, window id).
#[derive(Debug, Default)]
pub struct SecureFields(HashMap<(u64, u64), Vec<Field>>);

impl SecureFields {
    /// Takes over what a read lists. A `partial` one, such as a picture or a search, rules no field out.
    /// `last_seen` is where the window was before the read.
    pub fn note(
        &mut self,
        window: (u64, u64),
        generation: u64,
        state: &Map<String, Value>,
        partial: bool,
        last_seen: Option<Rect>,
    ) {
        let index = |e: &Map<String, Value>| e.get("element_index").and_then(Value::as_u64);
        let is = |key: &str| state.get(key) == Some(&Value::Bool(true));
        let listed = state.get("elements").and_then(Value::as_array);
        let listed = listed.map_or(&[][..], Vec::as_slice);
        // The last element this read could have listed.
        let reach = if partial || is("degraded") || listed.is_empty() {
            None
        } else if is("truncated") || passed_over_part(state, listed) {
            listed.iter().filter_map(|e| index(e.as_object()?)).max()
        } else {
            Some(u64::MAX)
        };
        if let Some(known) = self.0.get_mut(&window) {
            known.retain(|f| reach.is_none_or(|last| f.index > last));
        }
        let mut found = secure_elements(state).peekable();
        if found.peek().is_some() {
            let own = state.get("window_bounds").and_then(bounds_of);
            let own = own.or_else(|| window_origin(&entries_of(state)));
            let owner = owner_of(window.0, generation);
            let known = self.0.entry(window).or_default();
            for (element, rect) in found {
                let place = rect.zip(own.or(last_seen)).map(|(rect, w)| Place {
                    rect: RedactRect {
                        x: rect.x - w.x,
                        y: rect.y - w.y,
                        ..rect
                    },
                    size: (w.w, w.h),
                    corner: own.is_none().then_some((w.x, w.y)),
                });
                let field = Field {
                    index: index(element).unwrap_or(0),
                    place,
                    owner,
                };
                if !known.contains(&field) {
                    known.push(field);
                }
            }
        }
        // A process that ended took its windows along. The one just read has not.
        self.0.retain(|(pid, _), known| {
            let runs = |f: &Field| f.owner.0.is_none() || f.owner == owner_of(*pid, 0);
            known.retain(|f| *pid == window.0 || runs(f));
            !known.is_empty()
        });
    }

    /// The masks for a picture of the window, which stands at `now` in it, and whether a field has no
    /// proven place there.
    pub fn masks(
        &self,
        window: (u64, u64),
        generation: u64,
        now: Option<Rect>,
    ) -> (Vec<RedactRect>, bool) {
        let (mut masks, mut unknown) = (Vec::new(), false);
        let Some(known) = self.0.get(&window) else {
            return (masks, unknown);
        };
        let owner = owner_of(window.0, generation);
        for field in known {
            match field.place.filter(|p| field.owner == owner && p.holds(now)) {
                Some(place) => masks.push(place.rect),
                None => unknown = true,
            }
        }
        (masks, unknown)
    }
}
