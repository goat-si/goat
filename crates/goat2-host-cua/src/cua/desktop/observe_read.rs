//! Port of v1 apps/server/src/screenCode/DesktopObserveRead.ts @ 916b5ccc1b2: desktop reads beyond
//! one whole tree: the elements a driver read names, a query's filter and what it could not
//! search, the pages of a read cut for budget, and the smaller walks a window too large for one
//! answer gets. A v1 DesktopRow is an observations::DraftElement (its extras included).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::frames::{ElementFrames, Rect, same_rect};
use super::observation_budget::Viewport;
use super::observations::{
    DraftElement, Mode, ObservationDraft, RenderError, RenderInput, ScreenObservations, js_number,
};
use super::tree_text::{
    Listed, action_name, clean_action_text, keep_tree_lines, names_from_tree, pair_tree_text,
    parse_tree, repeated_indexes, spans_lines, unmark_unverified,
};
use crate::cua::js::{js_trim, utf16_prefix};
use crate::cua::screen_error::{OBSERVE_AND_RETRY, ScreenRunError, fail};

pub type Entry = Map<String, Value>;
pub type DesktopRow = DraftElement;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopQuery {
    pub role: Option<String>,
    pub name: Option<String>,
    pub text: Option<String>,
    pub id: Option<String>,
}

/// Why a read was cut, kept for its pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopReadReason {
    Cut,
    Filtered,
    IncompleteSearch,
    Degraded,
}

/// The rest of a read cut for budget: its rows and text, and what earlier pages carried.
#[derive(Debug, Clone)]
pub struct DesktopPages {
    pub reason: Option<DesktopReadReason>,
    /// The observation the pages continue; a newer read of the window ends them.
    pub base: String,
    /// Rows with frames in window points from origin, as the read's observation gave them.
    pub rows: Vec<DesktopRow>,
    pub text: String,
    pub given: HashSet<usize>,
    pub ids: HashSet<String>,
    /// The window the frames were measured from; a page drops them once the window has moved.
    pub origin: Option<Rect>,
    /// Frames the read could not place in its window.
    pub dropped: usize,
    pub screen: ScreenPlacement,
    /// The window title the read these pages continue was taken under, so a page is admitted
    /// on the same title as the rows it serves.
    pub window_title: Option<String>,
}

/// A full read too large to carry walks fewer elements, in this order, before it gives up.
pub const READ_BOUNDS: [usize; 3] = [4096, 1024, 256];

fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}
fn string(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn natural(value: Option<&Value>) -> Option<usize> {
    let n = value?.as_f64()?;
    (n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n)).then_some(n as usize)
}
fn finite(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite())
}
fn frame_number(frame: &Value, key: &str) -> Option<f64> {
    frame.get(key).and_then(Value::as_f64)
}

/// Rows as the agent sees them: frames in window points from origin. A row keeps its frame only
/// when its own parents reach a window at origin. A read that repeats a token or an index cannot
/// say whose parents are whose, so it places none.
pub fn place_in_window(
    rows: &[DesktopRow],
    entries: &[Entry],
    frames: &ElementFrames,
    origin: Option<Rect>,
) -> (Vec<DesktopRow>, usize) {
    let mut tokens = HashSet::new();
    let mut indexes = HashSet::new();
    let mut repeated = false;
    for entry in entries {
        let token = string(entry.get("element_token"));
        let index = natural(entry.get("element_index"));
        if token.is_some_and(|t| tokens.contains(t)) || index.is_some_and(|i| indexes.contains(&i))
        {
            repeated = true;
        }
        if let Some(token) = token {
            tokens.insert(token);
        }
        if let Some(index) = index {
            indexes.insert(index);
        }
    }
    let from = if repeated { None } else { origin };
    let mut dropped = 0;
    let placed = rows
        .iter()
        .map(|row| {
            let Some(frame) = &row.frame else {
                return row.clone();
            };
            let window = frames.get(&row.driver_token).and_then(|p| p.window);
            if let (Some(from), Some(window)) = (from, window)
                && same_rect(window, from)
            {
                let mut frame = frame.clone();
                if let (Some(x), Some(y)) = (frame_number(&frame, "x"), frame_number(&frame, "y")) {
                    frame["x"] = js_number(x - from.x);
                    frame["y"] = js_number(y - from.y);
                }
                return DraftElement {
                    frame: Some(frame),
                    ..row.clone()
                };
            }
            dropped += 1;
            DraftElement {
                frame: None,
                ..row.clone()
            }
        })
        .collect();
    (placed, dropped)
}

/// Why frames are missing from an observation, when some are.
pub fn frames_omission(dropped: usize) -> Vec<Value> {
    if dropped == 0 {
        return Vec::new();
    }
    vec![json!({
        "kind": "frames",
        "detail": format!("Frames left out for {dropped} elements this read could not place in its window, so their window points are unknown."),
    })]
}

/// Where a read's window and elements sit on screen, for the budget's visible-first cut.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScreenPlacement {
    pub viewport: Option<Viewport>,
    pub screen_frames: HashMap<usize, Viewport>,
}

fn viewport_of(frame: &Value) -> Option<Viewport> {
    Some(Viewport {
        x: frame_number(frame, "x")?,
        y: frame_number(frame, "y")?,
        width: frame_number(frame, "width")?,
        height: frame_number(frame, "height")?,
    })
}

/// The read's rows (screen frames) and window bounds as the budget measures them.
pub fn screen_placement(rows: &[DesktopRow], bounds: Option<Rect>) -> ScreenPlacement {
    ScreenPlacement {
        viewport: bounds.map(|b| Viewport {
            x: b.x,
            y: b.y,
            width: b.w,
            height: b.h,
        }),
        screen_frames: rows
            .iter()
            .filter_map(|row| Some((row.index?, viewport_of(row.frame.as_ref()?)?)))
            .collect(),
    }
}

/// The driver's state and geometry for one element, in the observation's own names and screen
/// points, applied onto a row.
fn with_element_detail(mut row: DesktopRow, entry: &Entry) -> DesktopRow {
    let actions: Vec<String> = entry
        .get("actions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(Value::as_str)
        .map(action_name)
        .collect();
    if !actions.is_empty() {
        row.actions = Some(actions);
    }
    row.enabled = entry.get("enabled").and_then(Value::as_bool);
    // The driver's selected flag wins; a selected state token or AXSelected stands in for it.
    row.selected = entry
        .get("selected")
        .and_then(Value::as_bool)
        .or_else(|| {
            entry
                .get("states")
                .and_then(Value::as_array)
                .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("selected")))
                .then_some(true)
        })
        .or_else(|| entry.get("AXSelected").and_then(Value::as_bool));
    row.toggled = super::state_badges::toggled(entry);
    row.focused = entry.get("focused").and_then(Value::as_bool);
    // A caret selects "", which is a reading of its own.
    if let Some(text) = entry.get("selected_text").and_then(Value::as_str) {
        row.selected_text = Some(utf16_prefix(text, 4096).to_owned());
    }
    let selection = object(entry.get("selected_text_range"));
    if let (Some(location), Some(length)) = (
        natural(selection.and_then(|s| s.get("location"))),
        natural(selection.and_then(|s| s.get("length"))),
    ) && selection
        .and_then(|s| s.get("units"))
        .is_none_or(|u| u.as_str() == Some("utf16"))
    {
        row.selected_text_range = Some((location as f64, length as f64));
    }
    if let Some(text) = string(entry.get("value_description")) {
        row.value_description = Some(utf16_prefix(text, 1024).to_owned());
    }
    if let Some(url) = string(entry.get("url")) {
        row.url = Some(utf16_prefix(url, 8192).to_owned());
    }
    let frame = object(entry.get("frame"));
    if let (Some(x), Some(y), Some(w), Some(h)) = (
        finite(frame.and_then(|f| f.get("x"))),
        finite(frame.and_then(|f| f.get("y"))),
        finite(frame.and_then(|f| f.get("w"))),
        finite(frame.and_then(|f| f.get("h"))),
    ) {
        row.frame = Some(json!({
            "x": js_number(x), "y": js_number(y), "width": js_number(w), "height": js_number(h)
        }));
    }
    if let (Some(min), Some(max)) = (finite(entry.get("min")), finite(entry.get("max"))) {
        row.range = Some(json!({"min": js_number(min), "max": js_number(max)}));
    }
    if let Some(parent) = natural(entry.get("parent_index")) {
        row.parent = Some(parent);
    }
    row
}

/// The read's elements with a token, named by their label or, when unnamed, the text under them.
pub fn desktop_rows(elements: &[Entry], markdown: &str) -> Vec<DesktopRow> {
    let lines = parse_tree(markdown);
    let repeated = repeated_indexes(&lines);
    // Text spanning lines can pose as tree lines, so then no name is taken from text. Otherwise an
    // unnamed element takes text written under it, which only its own content can write.
    let names: Vec<(usize, String)> = if spans_lines(markdown, &listed_of(elements)) {
        Vec::new()
    } else {
        names_from_tree(&lines)
    };
    elements
        .iter()
        .filter_map(|entry| {
            let token = string(entry.get("element_token"))?;
            let index = natural(entry.get("element_index"));
            let label = string(entry.get("label")).unwrap_or("");
            let lifted_name = index
                .filter(|i| label.is_empty() && !repeated.contains(i))
                .and_then(|i| {
                    names
                        .iter()
                        .find(|(n, _)| *n == i)
                        .map(|(_, name)| name.as_str())
                });
            let raw_actions: Vec<String> = entry
                .get("actions")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            // Only a structured id: tree text is written unescaped and can pose as metadata.
            let id = string(entry.get("identifier")).map(|i| utf16_prefix(i, 400).to_owned());
            let row = DraftElement {
                role: string(entry.get("role")).unwrap_or("unknown").to_owned(),
                name: lifted_name.unwrap_or(label).to_owned(),
                text: entry
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                index,
                driver_token: token.to_owned(),
                ..DraftElement::default()
            };
            let mut row = with_element_detail(row, entry);
            row.id = id;
            row.lifted = lifted_name.is_some_and(|n| !n.is_empty());
            if !raw_actions.is_empty() {
                row.raw_actions = Some(raw_actions);
            }
            Some(row)
        })
        .collect()
}

fn field(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let trimmed = js_trim(text);
    (!trimmed.is_empty()).then(|| utf16_prefix(trimmed, 400).to_owned())
}

/// A query's fields, or None when it names none.
pub fn desktop_query(value: Option<&Value>) -> Option<DesktopQuery> {
    let given = object(value);
    let query = DesktopQuery {
        role: field(given.and_then(|g| g.get("role"))),
        name: field(given.and_then(|g| g.get("name"))),
        text: field(given.and_then(|g| g.get("text"))),
        id: field(given.and_then(|g| g.get("id"))),
    };
    (query != DesktopQuery::default()).then_some(query)
}

/// The substring the driver filters by.
pub fn driver_query(query: &DesktopQuery) -> Option<&str> {
    query
        .text
        .as_deref()
        .or(query.name.as_deref())
        .or(query.id.as_deref())
}

/// The element role pushed down to the driver's `query_role` parameter when present.
pub fn driver_query_role(query: &DesktopQuery) -> Option<&str> {
    query.role.as_deref()
}

pub fn bare_role(role: &str) -> String {
    let lower = role.to_lowercase();
    lower.strip_prefix("ax").map(str::to_owned).unwrap_or(lower)
}

fn has(haystack: Option<&str>, needle: &str) -> bool {
    haystack
        .unwrap_or("")
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

/// Every field the query names matches this one element.
pub fn matches_query(row: &DesktopRow, query: &DesktopQuery) -> bool {
    query
        .role
        .as_deref()
        .is_none_or(|role| bare_role(&row.role) == bare_role(role))
        && query
            .name
            .as_deref()
            .is_none_or(|name| has(Some(&row.name), name))
        && query
            .text
            .as_deref()
            .is_none_or(|text| has(Some(&row.name), text) || has(row.text.as_deref(), text))
        && query
            .id
            .as_deref()
            .is_none_or(|id| row.id.as_deref() == Some(id))
}

/// What a query could not search. Only a walk the driver finished and did not compact proves an
/// absence; ordinary macOS reads compact or skip parts, so a miss there proves nothing.
pub fn query_omission(
    state: &Entry,
    matched: usize,
    filtered: bool,
    covered: usize,
    query: Option<&DesktopQuery>,
) -> Vec<Value> {
    let truncated = state.get("truncated") == Some(&Value::Bool(true));
    let reason = || {
        string(state.get("truncation_reason"))
            .map(|r| utf16_prefix(r, 40).to_owned())
            .unwrap_or_else(|| "element limit".to_owned())
    };
    if matched > 0 && !truncated {
        return Vec::new();
    }
    if matched > 0 {
        return vec![json!({
            "kind": "budget",
            "detail": format!("The search stopped early ({}) within up to 4,096 elements; a more specific name or text reaches the rest.", reason()),
        })];
    }
    // A whole walk the driver finished proves the absence, so it carries no omission.
    if state.get("elements_complete") == Some(&Value::Bool(true)) && !filtered && !truncated {
        return Vec::new();
    }
    // Name only the fields matchesQuery compared; a driver-filtered read never had child text.
    let read = if filtered {
        "driver filtered: text under elements was not searched"
    } else {
        "whole read"
    };
    let fields: Vec<&str> = [
        query.and_then(|q| q.role.as_ref()).map(|_| "role"),
        query.and_then(|q| q.name.as_ref()).map(|_| "name"),
        query
            .and_then(|q| q.text.as_ref())
            .map(|_| "name and row text"),
        query
            .and_then(|q| q.id.as_ref())
            .map(|_| "accessibility id"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let next = if filtered || truncated {
        "Try observe({depth: 2}) then observe({within: n})."
    } else {
        "Try a different field."
    };
    let compared = if fields.is_empty() {
        "nothing".to_owned()
    } else {
        fields.join(", ")
    };
    let mut omitted = vec![json!({
        "kind": "budget",
        "detail": format!("No match in {covered} elements read ({read}); compared {compared}. {next}"),
    })];
    if truncated {
        omitted.push(json!({
            "kind": "budget",
            "detail": format!("Search stopped early ({}); absence is unproven.", reason()),
        }));
    }
    omitted
}

/// What a full read walked when the whole window would not fit.
pub fn bounded_read_detail(limit: usize) -> String {
    format!("Read stopped at {limit} elements; observe({{query:{{name}}}}) searches up to 4,096.")
}

/// The next page: the read's elements from index after on that no earlier page carried.
fn page_rows(pages: &DesktopPages, after: usize) -> Vec<DesktopRow> {
    pages
        .rows
        .iter()
        .filter(|row| {
            row.index
                .is_some_and(|i| i >= after && !pages.given.contains(&i))
        })
        .cloned()
        .collect()
}

/// A page's draft: those rows under the lines above them, which stay as context. Frames stay
/// only while the window is where the read measured it (basis is the host's current one).
fn page_draft(
    pages: &DesktopPages,
    after: usize,
    target_ref: &Value,
    generation: u64,
    basis: Option<Rect>,
) -> ObservationDraft {
    let rows = page_rows(pages, after);
    let placed = matches!((pages.origin, basis), (Some(o), Some(b)) if same_rect(o, b));
    let moved = if placed {
        0
    } else {
        rows.iter().filter(|row| row.frame.is_some()).count()
    };
    let mut omitted = frames_omission(pages.dropped);
    if moved != 0 {
        omitted.push(json!({
            "kind": "frames",
            "detail": "Frames left out: the window moved or was not measured since this read; observe again for window points.",
        }));
    }
    let keep: HashSet<usize> = rows.iter().filter_map(|row| row.index).collect();
    ObservationDraft {
        target_ref: target_ref.clone(),
        target_id: target_ref
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        target_generation: generation,
        surface_generation: generation,
        indexed_text: keep_tree_lines(&pages.text, &keep),
        complete: false,
        truncated: false,
        loading: false,
        elements: if placed {
            rows
        } else {
            rows.into_iter()
                .map(|row| DraftElement { frame: None, ..row })
                .collect()
        },
        omitted,
        viewport: pages.screen.viewport,
        screen_frames: Some(pages.screen.screen_frames.clone()),
        ..ObservationDraft::default()
    }
}

pub fn render_failure(cause: RenderError) -> ScreenRunError {
    fail(
        match cause {
            RenderError::MetadataOverBudget => "tree_limit",
            RenderError::PageOutlivedRead => "downstream_failure",
        },
        OBSERVE_AND_RETRY,
    )
}

/// What to do about a read too large to carry, by what was read.
pub fn too_large_step(capture: bool, query: bool) -> &'static str {
    if capture {
        "This window's capture answer is larger than GOAT carries in one read; nothing changed. Observe again."
    } else if query {
        "Too many matches to return; use a more specific name or text."
    } else {
        "This window's accessibility tree is larger than GOAT carries even at 256 elements; nothing changed. Take a screenshot of it, or observe({query:{name}})."
    }
}

fn quote(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

/// A filtered read's tree text, rebuilt from the driver's element list: the filter can keep a line
/// written inside another element's text and drop the real one, while each entry is one element.
fn structured_tree(elements: &[Entry]) -> String {
    elements
        .iter()
        .map(|entry| {
            let index = natural(entry.get("element_index"));
            let label = string(entry.get("label"));
            let value = string(entry.get("value"));
            format!(
                "{}- {}{}{}{}",
                "  ".repeat(natural(entry.get("depth")).unwrap_or(0).min(64)),
                index.map(|i| format!("[{i}] ")).unwrap_or_default(),
                string(entry.get("role")).unwrap_or("unknown"),
                label.map(|l| format!(" {}", quote(l))).unwrap_or_default(),
                value
                    .filter(|v| Some(*v) != label)
                    .map(|v| format!(" = {}", quote(v)))
                    .unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The read's tree text: a filtered read may keep a line another element's text wrote and drop
/// the real one.
pub fn tree_of(state: &Entry, elements: &[Entry], filtered: bool) -> String {
    if filtered {
        structured_tree(elements)
    } else {
        state
            .get("tree_markdown")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    }
}

/// Parses an `observe({ query })` argument, supporting both structured `{role, name, text, id}`
/// objects and a string shorthand (`observe({ query: "Save" })`) cleanly (`DF-603`).
pub fn desktop_query_arg(value: Option<&Value>) -> Option<DesktopQuery> {
    if let Some(Value::String(s)) = value {
        let trimmed = js_trim(s);
        return (!trimmed.is_empty()).then(|| DesktopQuery {
            text: Some(utf16_prefix(trimmed, 400).to_owned()),
            ..DesktopQuery::default()
        });
    }
    desktop_query(value)
}

/// The tree text as shown: numbers kept only where a line verifiably shows its element (all of a
/// read rebuilt from the element list, when no elements are given), labels paired, actions named.
pub fn shown_tree(markdown: &str, elements: Option<&[Entry]>) -> String {
    let checked = match elements {
        Some(elements) => {
            let mut listed = listed_of(elements);
            // Descriptions and action names are also written into the raw tree and can inject
            // lines, but are deliberately not used to verify a number.
            if elements.iter().any(|entry| {
                entry
                    .get("description")
                    .into_iter()
                    .chain(
                        entry
                            .get("actions")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten(),
                    )
                    .any(|v| {
                        v.as_str()
                            .is_some_and(|s| s.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
                    })
            }) {
                listed.retain(|entry| {
                    entry.label.as_deref() != Some("")
                        || !["AXRow", "AXCell", "AXOutlineRow"].contains(&entry.role.as_str())
                });
            }
            unmark_unverified(markdown, &listed)
        }
        None => markdown.to_owned(),
    };
    clean_action_text(&pair_tree_text(&checked))
}

/// The listed elements' index, role, label and value, for checking tree lines against them.
pub fn listed_of(elements: &[Entry]) -> Vec<Listed> {
    elements
        .iter()
        .filter_map(|entry| {
            Some(Listed {
                index: natural(entry.get("element_index"))?,
                role: string(entry.get("role")).unwrap_or("").to_owned(),
                label: entry
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                value: entry
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

pub fn observe_scope(
    followed_sheet: bool,
    from_sheet_id: u64,
    window_id: u64,
    query: bool,
    interactive: bool,
) -> Option<String> {
    let base = followed_sheet.then(|| format!("sheet {from_sheet_id} of window {window_id}"));
    if query {
        Some(format!("{} query", base.as_deref().unwrap_or("window")))
    } else if interactive {
        Some(format!(
            "{} interactive",
            base.as_deref().unwrap_or("window")
        ))
    } else {
        base
    }
}

pub struct ObservedDraftInput<'a> {
    pub target_ref: &'a Value,
    pub generation: u64,
    pub state: &'a Entry,
    pub filtered: bool,
    pub limit: usize,
    pub shown: Vec<DesktopRow>,
    pub shown_text: String,
    pub omitted: Vec<Value>,
    /// Screen geometry for the budget; shown frames are window points.
    pub screen: ScreenPlacement,
    pub fallback_title: Option<&'a str>,
}

pub fn build_observed_draft(input: ObservedDraftInput<'_>) -> ObservationDraft {
    let title = string(input.state.get("window_title"))
        .or_else(|| string(input.state.get("title")))
        .or(input.fallback_title)
        .map(|t| utf16_prefix(t, 1024).to_owned());
    let url = string(input.state.get("url")).map(|u| utf16_prefix(u, 8192).to_owned());
    ObservationDraft {
        target_ref: input.target_ref.clone(),
        target_id: input
            .target_ref
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        target_generation: input.generation,
        surface_generation: input.generation,
        title,
        url,
        indexed_text: input.shown_text,
        complete: input.state.get("elements_complete") == Some(&Value::Bool(true))
            && !input.filtered,
        truncated: input.state.get("truncated") == Some(&Value::Bool(true))
            || input.limit < READ_BOUNDS[0],
        loading: false,
        elements: input.shown,
        omitted: input.omitted,
        viewport: input.screen.viewport,
        screen_frames: Some(input.screen.screen_frames),
        ..ObservationDraft::default()
    }
}

/// The next page of a read cut for budget, as observe({after}) asks for it.
#[allow(clippy::too_many_arguments)]
pub fn render_page_observation(
    observations: &mut ScreenObservations,
    pages: Option<&mut DesktopPages>,
    bound_id: Option<&str>,
    target_ref: &Value,
    epoch: u64,
    // The window basis the host holds now; a screenshot that showed the window moved cleared it.
    basis: Option<Rect>,
    args: &Entry,
    tree_bytes: usize,
) -> Result<Value, Box<ScreenRunError>> {
    let Some(from) = natural(args.get("after")) else {
        return Err(Box::new(fail(
            "invalid_argument",
            "Pass after the number the omission names.",
        )));
    };
    let base = string(args.get("baseObservationId"));
    let Some(pages) =
        pages.filter(|p| Some(p.base.as_str()) == bound_id && base.is_none_or(|b| b == p.base))
    else {
        return Err(Box::new(fail(
            "stale_reference",
            "A newer read ended that read's pages; observe again.",
        )));
    };
    let observation = observations
        .render_observation(RenderInput {
            draft: page_draft(pages, from, target_ref, epoch, basis),
            mode: Mode::Query,
            base_observation_id: None,
            prediffed: false,
            reset_reason: None,
            scope: Some(format!("after [{from}]")),
            page: Some(pages.base.clone()),
            tree_bytes,
        })
        .map_err(|cause| Box::new(render_failure(cause)))?;
    for element in observation["elements"].as_array().into_iter().flatten() {
        if let Some(index) = natural(element.get("index")) {
            pages.given.insert(index);
        }
    }
    if let Some(id) = observation["observationId"].as_str() {
        pages.ids.insert(id.to_owned());
    }
    Ok(observation)
}
