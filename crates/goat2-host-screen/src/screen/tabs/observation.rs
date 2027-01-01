//! Building the observation text and element rows the cell gets back from `observe`.

use super::*;
use std::fmt::Write as _;
use std::ops::Range;

pub(super) struct ObserveMeta {
    pub(super) interactive_only: bool,
    pub(super) full_page: bool,
    pub(super) scope: Option<String>,
    pub(super) want_diff: bool,
    pub(super) base_observation_id: Option<String>,
    pub(super) delta_capable: bool,
}

pub(super) fn row_metadata_sig(element: &Value) -> String {
    serde_json::to_string(&json!([element.get("level"), element.get("field")])).unwrap_or_default()
}

/// What an element says besides its words, which a cut may have shortened.
fn state_of(element: &Value) -> String {
    let field = &element["field"];
    let flags = ["kind", "filled", "checked", "required"].map(|key| &field[key]);
    json!([element["role"], element["states"], flags]).to_string()
}

pub(super) struct BuiltObservation {
    pub(super) shown: Value,
    /// Every row, numbered and joined by newlines, whatever the mode shows.
    pub(super) text: Arc<String>,
    /// Where each row of `text` is.
    pub(super) rows: Vec<Range<usize>>,
    pub(super) full_elements: Vec<Value>,
    /// Rows of the page a diff neither shows nor builds on: the agent was never shown them.
    pub(super) hidden_rows: usize,
    pub(super) snapshot: StoredTabObservation,
}

/// Longest part of a removed row a diff repeats: enough to recognise it.
const REMOVED_ROW_MAX_CHARS: usize = 256;
/// Rows that were not read whole and keep their number for a later read, newest first.
const MAX_PARTIAL_ROWS: usize = 4096;

/// For each raw element, whether the observation leaves it out: a text or generic child that is not interactive and
/// only repeats the name its parent's row shows. The others keep their numbers.
pub(super) fn repeated_children(elements: &[Value]) -> Vec<bool> {
    // The name on the row of each element, or on the row that stands for one left out.
    let mut names: HashMap<(Option<&str>, u64), &str> = HashMap::new();
    let mut repeated = Vec::with_capacity(elements.len());
    for element in elements {
        let frame = element["frameId"].as_str();
        let parent_name = element["parentBackendNodeId"]
            .as_u64()
            .and_then(|parent| names.get(&(frame, parent)).copied());
        let stands_for = parent_name.filter(|name| only_repeats(element, name));
        repeated.push(stands_for.is_some());
        let own_name = element["name"]
            .as_str()
            .filter(|_| element["omitted"].is_null());
        if let (Some(node), Some(name)) =
            (element["backendNodeId"].as_u64(), stands_for.or(own_name))
        {
            names.insert((frame, node), name);
        }
    }
    repeated
}

fn only_repeats(element: &Value, name: &str) -> bool {
    let plain = matches!(element["role"].as_str(), Some("text" | "generic"))
        && ["omitted", "field", "href"]
            .iter()
            .all(|key| element[*key].is_null())
        && element["states"]
            .as_array()
            .is_none_or(|states| states.iter().all(|state| state == "offscreen"));
    let mut said = ["name", "text"]
        .iter()
        .filter_map(|key| element[*key].as_str())
        .filter(|words| !words.trim().is_empty())
        .peekable();
    plain
        && said.peek().is_some()
        && said.all(|words| words.split_whitespace().eq(name.split_whitespace()))
}

/// The page's scroll position in one line (`scroll: y=1200/5400`), or None when the backend gives none or the page does
/// not scroll. `scroll` is the offset the element bounds include, so 0, 0 without a maximum says nothing about the page.
/// A backend whose bounds count from the viewport gives the position as `scrolled`.
fn scroll_summary(value: &Value) -> Option<String> {
    let scroll = value.get("scrolled").or_else(|| value.get("scroll"))?;
    let number = |key: &str| {
        let number = scroll.get(key)?.as_f64().filter(|n| n.is_finite())?;
        Some(number.round() as i64)
    };
    let max = |key: &str| number(key).filter(|max| *max > 0);
    let at = |axis: &str, at: i64, max: Option<i64>| match max {
        Some(max) => format!("{axis}={at}/{max}"),
        None => format!("{axis}={at}"),
    };
    let max_y = max("maxY");
    let y = number("y")
        .filter(|y| *y != 0 || max_y.is_some())
        .map(|y| at("y", y, max_y));
    let x = number("x")
        .filter(|x| *x != 0)
        .map(|x| at("x", x, max("maxX")));
    let parts: Vec<String> = y.into_iter().chain(x).collect();
    (!parts.is_empty()).then(|| format!("scroll: {}", parts.join(" ")))
}

/// Order of the compact state prefix: value states, then states that block or limit actuation, then visibility.
const STATE_PREFIX_ORDER: [&str; 13] = [
    "checked",
    "mixed",
    "selected",
    "pressed",
    "expanded",
    "collapsed",
    "filled",
    "disabled",
    "readonly",
    "required",
    "focused",
    "occluded",
    "offscreen",
];

/// Appends formatted text. Writing to a String cannot fail.
fn append(out: &mut String, text: std::fmt::Arguments<'_>) {
    let _ = out.write_fmt(text);
}

/// Appends the ` [state, ...]` prefix: known states in one fixed order, then the others in source order, each once.
fn append_states(out: &mut String, element: &Value, required: bool, filled: bool) {
    let raw: &[Value] = element["states"].as_array().map_or(&[], Vec::as_slice);
    let mut first = true;
    let mut push = |state: &str| {
        out.push_str(if first { " [" } else { ", " });
        out.push_str(state);
        first = false;
    };
    for known in STATE_PREFIX_ORDER {
        if raw.iter().any(|state| state.as_str() == Some(known))
            || (required && known == "required")
            || (filled && known == "filled")
        {
            push(known);
        }
    }
    for (index, value) in raw.iter().enumerate() {
        if let Some(state) = value.as_str()
            && !state.is_empty()
            && !STATE_PREFIX_ORDER.contains(&state)
            && !raw[..index].contains(value)
        {
            push(state);
        }
    }
    if !first {
        out.push(']');
    }
}

/// Appends ` selected="a, b"`: the labels joined, then quoted as one string.
fn append_selected(out: &mut String, field: Option<&Value>) {
    let mut labels = field
        .and_then(|field| field.get("selected"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let Some(label) = labels.next() else {
        return;
    };
    append(out, format_args!(" selected={label:?}"));
    for label in labels {
        // Escaping works per character, so the quoted pieces join into the quoted whole.
        out.pop();
        out.push_str(", ");
        let quote = out.len();
        append(out, format_args!("{label:?}"));
        out.remove(quote);
    }
}

/// Appends ` options=[0 "Red", 2 "Blue" (disabled), +4 more]`, numbered as selecting by index counts them.
fn append_options(out: &mut String, field: Option<&Value>) {
    let options = field.and_then(|field| field.get("options")?.as_array());
    let listed = options.into_iter().flatten().map(|option| {
        let disabled = if option["disabled"] == true {
            " (disabled)"
        } else {
            ""
        };
        format!(
            "{} {:?}{disabled}",
            option["index"],
            option["label"].as_str().unwrap_or("")
        )
    });
    let more = field.and_then(|field| field["moreOptions"].as_u64());
    let more = more.map(|more| format!("+{more} more"));
    let listed: Vec<String> = listed.chain(more).collect();
    if !listed.is_empty() {
        append(out, format_args!(" options=[{}]", listed.join(", ")));
    }
}

/// Whether the row says `filled`: the field holds something that no state, label or value on the row shows.
fn shows_filled(field: Option<&Value>) -> bool {
    let Some(field) = field.filter(|field| field["filled"] == true) else {
        return false;
    };
    let has_label = field["selected"]
        .as_array()
        .is_some_and(|labels| labels.iter().any(Value::is_string));
    let has_value = field["value"]
        .as_str()
        .is_some_and(|value| !value.is_empty());
    !matches!(field["kind"].as_str(), Some("checkbox" | "radio")) && !has_label && !has_value
}

/// Appends one element row without its number to `out`, the text buffer all rows of a snapshot share.
pub(super) fn render_element_body(out: &mut String, element: &Value) {
    let role = element["role"].as_str().unwrap_or("generic");
    out.push_str(role);
    if let Some(reason) = element["omitted"].as_str() {
        append(out, format_args!(" (omitted: {reason})"));
        return;
    }
    let field = element.get("field");
    let field_text = |key: &str| {
        field
            .and_then(|field| field.get(key))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    if field_text("kind") == Some("file") {
        out.push_str(" (type=file)");
    }
    if role == "canvas"
        && let Some(bounds) = element.get("bounds").and_then(Value::as_object)
        && let (Some(w), Some(h)) = (
            bounds.get("width").and_then(Value::as_f64),
            bounds.get("height").and_then(Value::as_f64),
        )
        && w > 0.0
        && h > 0.0
    {
        append(
            out,
            format_args!(" [size={}x{}]", w.round() as i64, h.round() as i64),
        );
    }
    // State comes before the name (Part 4-2 2.7): a long name cut by the line or observe budget never hides that a
    // control is disabled or checked. The prefix is compact and stable: known states in one fixed order, each once.
    let required = field
        .and_then(|field| field.get("required"))
        .and_then(Value::as_bool)
        == Some(true);
    append_states(out, element, required, shows_filled(field));
    if let Some(name) = element["name"].as_str() {
        append(out, format_args!(" {name:?}"));
    }
    // An empty text field's prompt, when the desktop found one that adds to the name.
    if let Some(placeholder) = field_text("placeholder") {
        append(out, format_args!(" placeholder={placeholder:?}"));
    }
    append_selected(out, field);
    append_options(out, field);
    if let Some(exact_value) = field_text("value") {
        append(out, format_args!(" value={exact_value:?}"));
    }
    if let Some(text) = element["text"].as_str() {
        out.push(' ');
        out.push_str(text);
    }
    if let Some(href) = element["href"].as_str() {
        out.push_str(" -> ");
        out.push_str(href);
    }
}

/// Room for every row of a snapshot, so the shared buffer rarely grows while it is written.
fn snapshot_text_capacity(elements: Option<&Vec<Value>>) -> usize {
    const ROW_OVERHEAD_BYTES: usize = 48;
    elements
        .into_iter()
        .flatten()
        .map(|element| {
            ["name", "text", "href"]
                .iter()
                .filter_map(|key| element[*key].as_str())
                .map(str::len)
                .sum::<usize>()
                + ROW_OVERHEAD_BYTES
        })
        .sum()
}

/// The rows of one snapshot in one buffer: `[n] body` lines joined by newlines.
struct RowWriter {
    text: String,
    rows: Vec<Range<usize>>,
}

impl RowWriter {
    fn new(elements: Option<&Vec<Value>>) -> Self {
        Self {
            text: String::with_capacity(snapshot_text_capacity(elements)),
            rows: Vec::with_capacity(elements.map_or(0, Vec::len)),
        }
    }

    /// Writes the row of `element` and returns where its body (the row without its number) is.
    fn push(&mut self, index: usize, element: &Value) -> Range<usize> {
        if !self.rows.is_empty() {
            self.text.push('\n');
        }
        let start = self.text.len();
        append(&mut self.text, format_args!("[{index}] "));
        let body = self.text.len();
        render_element_body(&mut self.text, element);
        self.rows.push(start..self.text.len());
        body..self.text.len()
    }
}

/// `text` with the page's scroll line, if there is one, above it.
pub(super) fn under_scroll_line(line: Option<&str>, text: &str) -> String {
    match line {
        Some(line) if text.is_empty() => line.to_owned(),
        Some(line) => format!("{line}\n{text}"),
        None => text.to_owned(),
    }
}

fn make_element_entry(
    index: usize,
    element: &Value,
    target_id: &Value,
    observation_id: &str,
    ref_generation: u64,
) -> Value {
    let role = element["role"].as_str().unwrap_or("generic");
    let mut entry = json!({
        "index": index,
        "role": role,
        "ref": {
            "targetId": target_id,
            "generation": ref_generation,
            "observationId": observation_id,
            "frameId": element["frameId"],
            "backendNodeId": element["backendNodeId"],
        }
    });
    if let Some(name) = element.get("name").filter(|n| n.is_string()) {
        entry["name"] = name.clone();
    }
    if let Some(text) = element.get("text").filter(|t| t.is_string()) {
        entry["text"] = text.clone();
    }
    if let Some(states) = element
        .get("states")
        .filter(|s| s.as_array().is_some_and(|a| !a.is_empty()))
    {
        entry["states"] = states.clone();
    }
    if let Some(level) = element.get("level").filter(|l| l.is_u64()) {
        entry["level"] = level.clone();
    }
    if let Some(href) = element.get("href").filter(|h| h.is_string()) {
        entry["href"] = href.clone();
    }
    if let Some(field) = element.get("field").filter(|f| f.is_object()) {
        entry["field"] = field.clone();
    }
    entry
}

pub(super) fn build_observation(
    value: &Value,
    target_ref: &Value,
    generation: u64,
    cut: bool,
    meta: &ObserveMeta,
    previous: Option<&StoredTabObservation>,
) -> BuiltObservation {
    let observation_id = crate::util::new_id("obs");
    let ref_generation = previous.map_or(1, |prev| prev.generation.saturating_add(1));
    let target_id = target_ref.get("id").cloned().unwrap_or(Value::Null);
    let raw_elements = value["elements"].as_array();
    let current_surface_gen = value.get("surfaceGeneration").and_then(Value::as_u64);
    let current_url = value.get("url").and_then(Value::as_str).map(str::to_owned);
    let current_frame_list = value.get("frames").cloned();

    let mut current_frames = BTreeSet::new();
    let mut current_keys_seen = BTreeSet::new();
    let mut has_valid_unique_keys = true;
    for el in raw_elements.into_iter().flatten() {
        let frame_id = el.get("frameId").and_then(Value::as_str).map(str::to_owned);
        current_frames.insert(frame_id.clone());
        match el.get("backendNodeId").and_then(Value::as_u64) {
            Some(node_id) => {
                if !current_keys_seen.insert((frame_id, node_id)) {
                    has_valid_unique_keys = false;
                }
            }
            None => has_valid_unique_keys = false,
        }
    }

    let truncated = cut || value["truncated"] == true;
    // How many of the first elements the backend's text budget left as they are.
    let whole_elements = value["wholeElements"].as_u64();
    let comparable = !truncated || whole_elements.is_some();
    let mut reset_reason: Option<&'static str> = None;
    let diff_base = if meta.want_diff || meta.base_observation_id.is_some() {
        match previous {
            None => {
                reset_reason = Some("no_base_observation");
                None
            }
            Some(prev) => {
                if meta
                    .base_observation_id
                    .as_deref()
                    .is_some_and(|b| b != prev.observation_id)
                {
                    reset_reason = Some("base_observation_mismatch");
                    None
                } else if prev.truncated {
                    reset_reason = Some("base_truncated");
                    None
                } else if !comparable {
                    // Nobody can say which rows still hold all their words.
                    reset_reason = Some("page_truncated");
                    None
                } else if prev.surface_generation != current_surface_gen
                    || current_surface_gen.is_none()
                {
                    reset_reason = Some("surface_generation_changed");
                    None
                } else if prev.url != current_url {
                    reset_reason = Some("url_changed");
                    None
                } else if (prev.interactive_only, prev.full_page, prev.scope.as_deref())
                    != (meta.interactive_only, meta.full_page, meta.scope.as_deref())
                {
                    reset_reason = Some("filter_changed");
                    None
                } else if prev.frames != current_frames || prev.frame_list != current_frame_list {
                    reset_reason = Some("frame_changed");
                    None
                } else if !has_valid_unique_keys {
                    reset_reason = Some("unkeyed_elements");
                    None
                } else {
                    Some(prev)
                }
            }
        }
    } else {
        None
    };

    let is_whole =
        |at: usize| !truncated || whole_elements.is_some_and(|whole| (at as u64) < whole);
    let left_out = value
        .pointer("/omitted/byReason/cap")
        .and_then(Value::as_u64);
    let rows_missing = truncated && left_out.is_some_and(|count| count > 0);
    let all_elements = raw_elements.map_or(&[][..], Vec::as_slice);
    let repeated = repeated_children(all_elements);
    let kept_elements = || {
        all_elements
            .iter()
            .enumerate()
            .filter(|(i, _)| !repeated[*i])
    };
    let scroll_line = scroll_summary(value);
    let mut writer = RowWriter::new(raw_elements);
    let mut elements = Vec::new();
    let mut full_elements = Vec::new();
    let mut removed_indices: Vec<usize> = Vec::new();
    let mut current_order: Vec<usize> = Vec::new();
    let mut order_changed = false;
    let mut hidden_rows = 0usize;
    let mut delta_only = false;
    let mut stored_rows = Vec::new();
    let mut partial_rows = Vec::new();
    let mut next_index;

    let (mode, base_id_out, indexed_text) = if let Some(prev) = diff_base {
        let prev_map: HashMap<&(Option<String>, u64), &StoredTabObservationRow> =
            prev.rows.iter().map(|r| (&r.key, r)).collect();
        let prev_partial: HashMap<&(Option<String>, u64), &PartialRow> =
            prev.partial_rows.iter().map(|r| (&r.key, r)).collect();
        let mut cur_keys = BTreeSet::new();
        // The rows the agent has already been shown, in today's order.
        let mut known_order: Vec<usize> = Vec::new();
        next_index = prev.next_index;
        let mut diff = String::new();
        let mut note = |line: std::fmt::Arguments<'_>| {
            if !diff.is_empty() {
                diff.push('\n');
            }
            append(&mut diff, line);
        };
        // Transmit only delta elements when the caller explicitly confirmed it holds the base
        // observation in memory and this observation is not truncated.
        delta_only = !truncated
            && meta.delta_capable
            && meta.base_observation_id.as_deref() == Some(prev.observation_id.as_str());
        for (at, element) in kept_elements() {
            let frame_id = element
                .get("frameId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let backend_node_id = element
                .get("backendNodeId")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let key = (frame_id, backend_node_id);
            cur_keys.insert(key.clone());
            let metadata_sig = row_metadata_sig(element);
            let old = prev_map.get(&key);
            let partial = prev_partial.get(&key);
            let number = old.map(|old| old.index).or(partial.map(|old| old.index));
            let index = number.unwrap_or(next_index);
            let whole = is_whole(at);
            let state = state_of(element);
            let body = writer.push(index, element);
            let shown_body = &writer.text[body.clone()];
            let changed_or_added = if number.is_none() {
                next_index += 1;
                note(format_args!("+ [{index}] {shown_body}"));
                true
            } else {
                // Words that were cut then or now say nothing, but a box may still have been ticked.
                let changed = if whole {
                    old.is_none_or(|old| {
                        prev.body(old) != shown_body || old.metadata_sig != metadata_sig
                    })
                } else {
                    let before = old.map(|old| &old.state);
                    before.or(partial.map(|old| &old.state)) != Some(&state)
                };
                if changed {
                    note(format_args!("~ [{index}] {shown_body}"));
                }
                changed
            };
            let known = old.is_some_and(|old| old.shown);
            // A row left out of the base stays left out until it changes.
            let shown = known || partial.is_some_and(|old| old.shown) || changed_or_added;
            if known {
                known_order.push(index);
            }
            if shown {
                current_order.push(index);
                order_changed |= !known;
            } else {
                hidden_rows += 1;
            }
            if whole {
                stored_rows.push(StoredTabObservationRow {
                    index,
                    key,
                    body,
                    metadata_sig,
                    state,
                    shown,
                });
            } else {
                partial_rows.push(PartialRow {
                    index,
                    key,
                    state,
                    shown,
                });
            }
            let entry =
                make_element_entry(index, element, &target_id, &observation_id, ref_generation);
            if shown && (!delta_only || changed_or_added) {
                elements.push(entry.clone());
            }
            full_elements.push(entry);
        }
        let prev_surviving_order: Vec<usize> = prev
            .rows
            .iter()
            .filter(|old| old.shown && cur_keys.contains(&old.key))
            .map(|old| old.index)
            .collect();
        let moved = known_order != prev_surviving_order;
        order_changed |= moved;
        let gone_rows = prev.rows.iter().filter(|old| !cur_keys.contains(&old.key));
        let gone_partial = prev
            .partial_rows
            .iter()
            .filter(|old| !current_keys_seen.contains(&old.key));
        let gone = gone_rows
            .map(|old| (old.index, &old.key, &old.state, old.shown, prev.body(old)))
            .chain(gone_partial.map(|old| (old.index, &old.key, &old.state, old.shown, "")));
        // A row the agent was never shown may have gone: that is not named, and not called "no change".
        let mut unseen_gone = false;
        for (index, key, state, shown, body) in gone {
            if rows_missing {
                let (key, state) = (key.clone(), state.clone());
                partial_rows.push(PartialRow {
                    index,
                    key,
                    state,
                    shown,
                });
                continue;
            }
            if !shown {
                unseen_gone = true;
                continue;
            }
            if !meta.full_page {
                note(format_args!("- [{index}] (out of view or removed)"));
            } else if let Some((end, _)) = body.char_indices().nth(REMOVED_ROW_MAX_CHARS) {
                let start = &body[..end];
                note(format_args!(
                    "- [{index}] {start}{OBSERVATION_TRUNCATION_MARKER}"
                ));
            } else if body.is_empty() {
                note(format_args!("- [{index}]"));
            } else {
                note(format_args!("- [{index}] {body}"));
            }
            removed_indices.push(index);
        }
        partial_rows.truncate(MAX_PARTIAL_ROWS);
        let mut text = if diff.is_empty() && moved {
            "(order changed)".to_owned()
        } else if diff.is_empty() {
            format!(
                "no change{} since {}; numbers as in that observation",
                match (truncated, unseen_gone) {
                    (true, _) => " in the rows read whole",
                    (_, true) => " in the rows shown",
                    _ => "",
                },
                prev.observation_id
            )
        } else {
            diff
        };
        if scroll_line != prev.scroll_line {
            text = under_scroll_line(scroll_line.as_deref(), &text);
        }
        ("diff", Some(prev.observation_id.clone()), text)
    } else {
        next_index = all_elements.len() + 1;
        for (i, element) in kept_elements() {
            let index = i + 1;
            let body = writer.push(index, element);
            let metadata_sig = row_metadata_sig(element);
            if let Some(node_id) = element.get("backendNodeId").and_then(Value::as_u64) {
                let frame_id = element
                    .get("frameId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let (key, state, shown) = ((frame_id, node_id), state_of(element), true);
                if is_whole(i) {
                    stored_rows.push(StoredTabObservationRow {
                        index,
                        key,
                        body,
                        metadata_sig,
                        state,
                        shown,
                    });
                } else {
                    partial_rows.push(PartialRow {
                        index,
                        key,
                        state,
                        shown,
                    });
                }
            }
            let entry =
                make_element_entry(index, element, &target_id, &observation_id, ref_generation);
            elements.push(entry);
        }
        let text = under_scroll_line(scroll_line.as_deref(), &writer.text);
        ("full", None, text)
    };

    let omitted: Vec<Value> = value["omitted"]["byReason"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(kind, count)| json!({"kind": kind, "count": count}))
        .collect();
    let by_reason_sum: u64 = value["omitted"]["byReason"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, count)| count.as_u64())
        .fold(0u64, u64::saturating_add);
    let backend_omitted_nodes = by_reason_sum.max(value["omitted"]["total"].as_u64().unwrap_or(0));
    let total_chars = (indexed_text.chars().count() as u64)
        .max(value.get("totalChars").and_then(Value::as_u64).unwrap_or(0));
    let scope_label = value
        .get("scope")
        .and_then(Value::as_str)
        .or(meta.scope.as_deref())
        .unwrap_or("page");
    let complete = value
        .get("complete")
        .and_then(Value::as_bool)
        .unwrap_or(!truncated);
    let loading = value
        .get("loading")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut shown = json!({
        "observationId": observation_id,
        "mode": mode,
        "url": value["url"],
        "title": value["title"],
        "targetRef": target_ref,
        "targetGeneration": generation,
        "surfaceGeneration": value["surfaceGeneration"],
        "scope": scope_label,
        "complete": complete,
        "truncated": truncated,
        "totalChars": total_chars,
        "omittedNodes": backend_omitted_nodes,
        "loading": loading,
        "omitted": omitted,
        "elements": elements,
        "indexedText": indexed_text,
    });
    if let Some(base_id) = base_id_out {
        shown["baseObservationId"] = json!(base_id);
    }
    if delta_only {
        shown["deltaOnly"] = json!(true);
        if !removed_indices.is_empty() {
            shown["removedIndices"] = json!(removed_indices);
        }
        if order_changed {
            shown["elementOrder"] = json!(current_order);
        }
    }
    if let Some(reason) = reset_reason {
        shown["resetReason"] = json!(reason);
    }
    if let Some(dialog) = value.get("dialog").filter(|d| d.is_object()) {
        shown["dialog"] = dialog.clone();
    }
    if let Some(alerts) = value
        .get("recentAlerts")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
    {
        shown["recentAlerts"] = Value::Array(alerts.clone());
    }
    let RowWriter { text, rows } = writer;
    let text = Arc::new(text);
    let snapshot = StoredTabObservation {
        generation: ref_generation,
        guard: None,
        observation_id,
        surface_generation: current_surface_gen,
        url: current_url,
        interactive_only: meta.interactive_only,
        full_page: meta.full_page,
        scope: meta.scope.clone(),
        frames: current_frames,
        frame_list: current_frame_list,
        scroll_line,
        text: text.clone(),
        rows: if comparable { stored_rows } else { Vec::new() },
        partial_rows: if comparable { partial_rows } else { Vec::new() },
        next_index,
        cut: truncated,
        truncated: !comparable,
    };
    BuiltObservation {
        shown,
        text,
        rows,
        full_elements,
        hidden_rows,
        snapshot,
    }
}

#[cfg(test)]
#[path = "observation_tests.rs"]
mod tests;
