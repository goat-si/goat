//! Building the observation text and element rows the cell gets back from `observe`.

use super::*;

pub(super) struct ObserveMeta {
    pub(super) interactive_only: bool,
    pub(super) full_page: bool,
    pub(super) scope: Option<String>,
    pub(super) want_diff: bool,
    pub(super) base_observation_id: Option<String>,
    pub(super) delta_capable: bool,
}

fn row_metadata_sig(element: &Value) -> String {
    serde_json::to_string(&json!([element.get("level"), element.get("field")])).unwrap_or_default()
}

pub(super) struct BuiltObservation {
    pub(super) shown: Value,
    pub(super) lines: Vec<String>,
    pub(super) full_elements: Vec<Value>,
    pub(super) snapshot: StoredTabObservation,
}

/// Order of the compact state prefix: value states, then states that block or limit actuation, then visibility.
fn state_prefix_rank(state: &str) -> usize {
    const ORDER: [&str; 12] = [
        "checked",
        "mixed",
        "selected",
        "pressed",
        "expanded",
        "collapsed",
        "disabled",
        "readonly",
        "required",
        "focused",
        "occluded",
        "offscreen",
    ];
    ORDER
        .iter()
        .position(|known| *known == state)
        .unwrap_or(ORDER.len())
}

pub(super) fn render_element_body(element: &Value) -> String {
    let role = element["role"].as_str().unwrap_or("generic");
    if let Some(reason) = element["omitted"].as_str() {
        return format!("{role} (omitted: {reason})");
    }
    let mut body = role.to_owned();
    if element
        .get("field")
        .and_then(|field| field.get("kind"))
        .and_then(Value::as_str)
        == Some("file")
    {
        body.push_str(" (type=file)");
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
        body.push_str(&format!(
            " [size={}x{}]",
            w.round() as i64,
            h.round() as i64
        ));
    }
    // State comes before the name (Part 4-2 2.7): a long name cut by the line or observe budget never hides that a
    // control is disabled or checked. The prefix is compact and stable: known states in one fixed order, each once.
    let mut states: Vec<&str> = Vec::new();
    let required = element
        .get("field")
        .and_then(|field| field.get("required"))
        .and_then(Value::as_bool)
        == Some(true);
    let raw = element["states"].as_array().into_iter().flatten();
    for state in raw
        .filter_map(Value::as_str)
        .chain(required.then_some("required"))
    {
        if !state.is_empty() && !states.contains(&state) {
            states.push(state);
        }
    }
    // Stable sort: unknown states keep their source order after the known ones.
    states.sort_by_key(|state| state_prefix_rank(state));
    if !states.is_empty() {
        body.push_str(&format!(" [{}]", states.join(", ")));
    }
    if let Some(name) = element["name"].as_str() {
        body.push_str(&format!(" {name:?}"));
    }
    // An empty text field's prompt, when the desktop found one that adds to the name.
    if let Some(placeholder) = element
        .get("field")
        .and_then(|field| field.get("placeholder"))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        body.push_str(&format!(" placeholder={placeholder:?}"));
    }
    if let Some(selected) = element
        .get("field")
        .and_then(|field| field.get("selected"))
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
    {
        let labels: Vec<&str> = selected.iter().filter_map(Value::as_str).collect();
        if !labels.is_empty() {
            body.push_str(&format!(" selected={:?}", labels.join(", ")));
        }
    }
    if let Some(exact_value) = element
        .get("field")
        .and_then(|field| field.get("value"))
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
    {
        body.push_str(&format!(" value={exact_value:?}"));
    }
    if let Some(text) = element["text"].as_str() {
        body.push(' ');
        body.push_str(text);
    }
    if let Some(href) = element["href"].as_str() {
        body.push_str(&format!(" -> {href}"));
    }
    body
}

fn make_element_entry(
    index: usize,
    element: &Value,
    target_id: &Value,
    observation_id: &str,
) -> Value {
    let role = element["role"].as_str().unwrap_or("generic");
    let mut entry = json!({
        "index": index,
        "role": role,
        "ref": {
            "targetId": target_id,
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

    let truncated = cut || value["truncated"] == true;
    let mut lines = Vec::new();
    let mut elements = Vec::new();
    let mut full_elements = Vec::new();
    let mut removed_indices: Vec<usize> = Vec::new();
    let mut current_order: Vec<usize> = Vec::new();
    let mut order_changed = false;
    let mut delta_only = false;
    let mut stored_rows = Vec::new();
    let mut next_index = 1usize;

    let (mode, base_id_out, indexed_text) = if let Some(prev) = diff_base {
        let prev_map: HashMap<&(Option<String>, u64), &StoredTabObservationRow> =
            prev.rows.iter().map(|r| (&r.key, r)).collect();
        let mut cur_keys = BTreeSet::new();
        next_index = prev.next_index;
        let mut diff_lines = Vec::new();
        // Transmit only delta elements when the caller explicitly confirmed it holds the base
        // observation in memory and this observation is not truncated.
        delta_only = !truncated
            && meta.delta_capable
            && meta.base_observation_id.as_deref() == Some(prev.observation_id.as_str());
        for element in raw_elements.into_iter().flatten() {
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
            let body = render_element_body(element);
            let metadata_sig = row_metadata_sig(element);
            let (index, changed_or_added) = if let Some(old) = prev_map.get(&key) {
                let body_changed = old.rendered_body != body;
                let meta_changed = old.metadata_sig != metadata_sig;
                if body_changed {
                    diff_lines.push(format!("~ [{}] {body}", old.index));
                }
                (old.index, body_changed || meta_changed)
            } else {
                let assigned = next_index;
                next_index += 1;
                order_changed = true;
                diff_lines.push(format!("+ [{assigned}] {body}"));
                (assigned, true)
            };
            current_order.push(index);
            lines.push(format!("[{index}] {body}"));
            stored_rows.push(StoredTabObservationRow {
                index,
                key,
                rendered_body: body,
                metadata_sig,
            });
            let entry = make_element_entry(index, element, &target_id, &observation_id);
            if !delta_only || changed_or_added {
                elements.push(entry.clone());
            }
            full_elements.push(entry);
        }
        let prev_surviving_order: Vec<usize> = prev
            .rows
            .iter()
            .filter(|old| cur_keys.contains(&old.key))
            .map(|old| old.index)
            .collect();
        if current_order != prev_surviving_order {
            order_changed = true;
        }
        for old in &prev.rows {
            if !cur_keys.contains(&old.key) {
                diff_lines.push(format!("- [{}] {}", old.index, old.rendered_body));
                removed_indices.push(old.index);
            }
        }
        let text = if diff_lines.is_empty() {
            format!(
                "no change since {}; numbers as in that observation",
                prev.observation_id
            )
        } else {
            diff_lines.join("\n")
        };
        ("diff", Some(prev.observation_id.clone()), text)
    } else {
        for (i, element) in raw_elements.into_iter().flatten().enumerate() {
            let index = i + 1;
            next_index = index + 1;
            let body = render_element_body(element);
            let metadata_sig = row_metadata_sig(element);
            lines.push(format!("[{index}] {body}"));
            if let Some(node_id) = element.get("backendNodeId").and_then(Value::as_u64) {
                let frame_id = element
                    .get("frameId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                stored_rows.push(StoredTabObservationRow {
                    index,
                    key: (frame_id, node_id),
                    rendered_body: body,
                    metadata_sig,
                });
            }
            let entry = make_element_entry(index, element, &target_id, &observation_id);
            elements.push(entry);
        }
        ("full", None, lines.join("\n"))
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
    let snapshot = StoredTabObservation {
        observation_id,
        surface_generation: current_surface_gen,
        url: current_url,
        interactive_only: meta.interactive_only,
        full_page: meta.full_page,
        scope: meta.scope.clone(),
        frames: current_frames,
        frame_list: current_frame_list,
        rows: if truncated { Vec::new() } else { stored_rows },
        next_index,
        truncated,
    };
    BuiltObservation {
        shown,
        lines,
        full_elements,
        snapshot,
    }
}
