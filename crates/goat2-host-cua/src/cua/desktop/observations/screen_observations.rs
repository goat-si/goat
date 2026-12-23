use super::*;

impl ScreenObservations {
    /// With an id source of its own (tests use 36-character counters, as long as a UUID).
    pub fn with_ids(next_id: impl FnMut() -> String + Send + 'static) -> Self {
        Self {
            index: ObservationIndex::default(),
            previous: HashMap::new(),
            snapshots: super::snapshot_delta::SnapshotStore::from_env(),
            next_id: Box::new(next_id),
        }
    }

    pub fn evict_target(&mut self, target_id: &str) {
        self.index.invalidate_target(target_id);
        self.previous.remove(target_id);
    }

    #[allow(dead_code)] // Wired in Wave 3B.
    pub(crate) fn evict_stale(&mut self, active: &HashSet<String>, now: Instant, ttl: Duration) {
        self.index.by_target.retain(|(id, entry)| {
            active.contains(id)
                && now.saturating_duration_since(
                    *entry.last_access.lock().unwrap_or_else(|e| e.into_inner()),
                ) < ttl
        });
        self.previous
            .retain(|id, _| self.index.by_target.iter().any(|(target, _)| target == id));
    }

    pub fn render_observation(&mut self, input: RenderInput) -> Result<Value, RenderError> {
        let draft = &input.draft;
        let old = self.previous.get(&draft.target_id);
        let mut mode = input.mode;
        let mut reset_reason = input.reset_reason.clone();
        let scope = input.scope.clone().unwrap_or_else(|| "window".to_owned());
        // An app query or page arrives already filtered by the host.
        let selected = &draft.elements;
        // A toggle's or selected row's line says so ([on], [off], [selected]); the rest of the text is
        // the draft's own.
        let marked =
            crate::cua::desktop::state_badges::mark_states(&draft.indexed_text, &draft.elements);
        let rendered_text = marked.as_ref();
        // A diff against a read of another scope would report filtered rows as removed.
        if mode == Mode::Diff && !input.prediffed && old.is_some_and(|o| o.scope != scope) {
            mode = Mode::Full;
            reset_reason = Some("scope_changed".to_owned());
        }
        if mode == Mode::Diff && !input.prediffed {
            let valid = old.is_some_and(|old| {
                Some(&old.observation_id) == input.base_observation_id.as_ref()
                    && old.complete
                    && !old.truncated
                    && draft.complete
                    && !draft.truncated
                    && old.draft.lineage == draft.lineage
                    && old.draft.target_generation == draft.target_generation
                    && old.draft.surface_generation == draft.surface_generation
            });
            // Unreachable from v1's app callers (see the module note): a valid base would take
            // v1's tab diff, which app reads never use.
            reset_reason = Some(
                if valid {
                    "ambiguous_rows"
                } else {
                    "lineage_or_completeness_changed"
                }
                .to_owned(),
            );
            mode = Mode::Full;
        }
        let observation_id = (self.next_id)();
        let next_id = &mut self.next_id;
        let mut tokens: HashMap<String, String> = HashMap::new();
        let mut editable: HashSet<String> = HashSet::new();
        let mut elements: Vec<Rendered> = selected
            .iter()
            .take(4096)
            .enumerate()
            .map(|(position, element)| {
                let id = next_id();
                tokens.insert(id.clone(), element.driver_token.clone());
                if editable_role(&element.role) {
                    editable.insert(id.clone());
                }
                let index = element.index.unwrap_or(position);
                let role = utf16_prefix(&element.role, 200).to_owned();
                let name = utf16_prefix(&element.name, 1024).to_owned();
                let mut json = Map::new();
                json.insert("index".into(), json!(index));
                json.insert("role".into(), json!(role));
                json.insert("name".into(), json!(name));
                if let Some(text) = &element.text {
                    json.insert("text".into(), json!(clip_middle(text, 4096)));
                }
                if let Some(actions) = &element.actions {
                    let actions: Vec<&str> = actions
                        .iter()
                        .take(16)
                        .map(|a| utf16_prefix(a, 80))
                        .collect();
                    json.insert("actions".into(), json!(actions));
                }
                for (key, value) in [
                    ("enabled", element.enabled),
                    ("selected", element.selected),
                    ("focused", element.focused),
                ] {
                    if let Some(value) = value {
                        json.insert(key.into(), json!(value));
                    }
                }
                if let Some(text) = &element.selected_text {
                    json.insert("selectedText".into(), json!(utf16_prefix(text, 4096)));
                }
                if let Some((location, length)) = element.selected_text_range {
                    json.insert(
                        "selectedTextRange".into(),
                        json!({"location": js_number(location), "length": js_number(length)}),
                    );
                }
                if let Some(text) = &element.value_description {
                    json.insert("valueDescription".into(), json!(utf16_prefix(text, 1024)));
                }
                if let Some(url) = &element.url {
                    json.insert("url".into(), json!(utf16_prefix(url, 8192)));
                }
                if let Some(frame) = &element.frame {
                    json.insert("frame".into(), frame.clone());
                }
                if let Some(range) = &element.range {
                    json.insert("range".into(), range.clone());
                }
                if let Some(parent) = element.parent {
                    json.insert("parent".into(), json!(parent));
                }
                if let Some(ax) = &element.id {
                    json.insert("id".into(), json!(utf16_prefix(ax, 400)));
                }
                json.insert(
                    "ref".into(),
                    json!({
                        "id": id,
                        "targetId": draft.target_id,
                        "observationId": observation_id,
                        "surfaceGeneration": draft.surface_generation,
                    }),
                );
                let frame = element.frame.as_ref().and_then(|f| {
                    Some(Viewport {
                        x: f.get("x")?.as_f64()?,
                        y: f.get("y")?.as_f64()?,
                        width: f.get("width")?.as_f64()?,
                        height: f.get("height")?.as_f64()?,
                    })
                });
                let json_bytes = json_len(&json);
                Rendered {
                    index,
                    parent: element.parent,
                    ref_id: id,
                    budget: Placed {
                        index,
                        role,
                        name,
                        actions: element.actions.clone(),
                        frame,
                    },
                    json,
                    json_bytes,
                }
            })
            .collect();
        let tree_budget = input.tree_bytes.min(128 * 1024);
        let full_text = rendered_text.to_owned();
        let mut text = cut_utf8(&full_text, tree_budget);
        let mut title = draft
            .title
            .as_deref()
            .map(|t| utf16_prefix(t, 1024).to_owned());
        let mut url = draft
            .url
            .as_deref()
            .map(|u| utf16_prefix(u, 8192).to_owned());
        let mut truncated = draft.truncated
            || utf16_len(&text) != utf16_len(&full_text)
            || elements.len() != selected.len();
        let mut dropped: Vec<usize> = Vec::new();
        let draft_has_budget_omission = draft
            .omitted
            .iter()
            .any(|o| o.get("kind").and_then(Value::as_str) == Some("budget"));
        let build = |text: &str,
                     title: &Option<String>,
                     url: &Option<String>,
                     truncated: bool,
                     dropped: &[usize],
                     elements: &[Rendered]|
         -> Value {
            let mut omitted: Vec<Value> = draft.omitted.clone();
            if !dropped.is_empty() {
                let next = dropped.iter().copied().min();
                omitted
                    .push(json!({"kind": "budget", "detail": budget::cut_detail(dropped, next)}));
            }
            if truncated && !draft_has_budget_omission && dropped.is_empty() {
                omitted.push(json!({"kind": "budget"}));
            }
            omitted.truncate(16);
            let mut out = Map::new();
            out.insert("observationId".into(), json!(observation_id));
            out.insert("targetRef".into(), draft.target_ref.clone());
            out.insert("targetGeneration".into(), json!(draft.target_generation));
            out.insert("surfaceGeneration".into(), json!(draft.surface_generation));
            out.insert("mode".into(), json!(mode.as_str()));
            if mode == Mode::Diff
                && let Some(base) = input.base_observation_id.as_ref().filter(|b| !b.is_empty())
            {
                out.insert("baseObservationId".into(), json!(base));
            }
            if let Some(reason) = reset_reason.as_ref().filter(|r| !r.is_empty()) {
                out.insert("resetReason".into(), json!(reason));
            }
            out.insert("scope".into(), json!(scope));
            if !omitted.is_empty() {
                out.insert("omitted".into(), Value::Array(omitted));
            }
            if mode == Mode::Query {
                out.insert(
                    "incompleteSearch".into(),
                    json!(!draft.complete || truncated),
                );
            }
            if let Some(roles) = &draft.roles_present {
                out.insert("rolesPresent".into(), json!(roles));
            }
            out.insert("complete".into(), json!(draft.complete && !truncated));
            out.insert("loading".into(), json!(draft.loading));
            if let Some(title) = title {
                out.insert("title".into(), json!(title));
            }
            if let Some(url) = url {
                out.insert("url".into(), json!(url));
            }
            out.insert("truncated".into(), json!(truncated));
            out.insert("indexedText".into(), json!(text));
            out.insert(
                "elements".into(),
                Value::Array(
                    elements
                        .iter()
                        .map(|e| Value::Object(e.json.clone()))
                        .collect(),
                ),
            );
            Value::Object(out)
        };
        // The metadata is independent of the elements and text. Count cached element JSON
        // lengths and escaped text separately instead of serializing the whole tree repeatedly.
        let size = |text: &str,
                    title: &Option<String>,
                    url: &Option<String>,
                    truncated: bool,
                    dropped: &[usize],
                    elements: &[Rendered]| {
            let metadata = json_len(&build("", title, url, truncated, dropped, &[]));
            let length = metadata
                .saturating_add(json_string_content_len(text))
                .saturating_add(elements.iter().map(|e| e.json_bytes).sum::<usize>())
                .saturating_add(elements.len().saturating_sub(1));
            #[cfg(test)]
            {
                let reference = json_len(&build(text, title, url, truncated, dropped, elements));
                if REFERENCE_BUDGET.get() {
                    return reference;
                }
                assert_eq!(length, reference);
            }
            length
        };
        // An app read over budget gives up its url and title, then elements in the order
        // desktopCutOrder plans (chrome outlasts table body, visible outlasts off-window).
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget && url.is_some()
        {
            url = None;
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget
            && title.is_some()
        {
            title = None;
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget {
            let plain = ACTIONS_LIST
                .replace_all(rendered_text, "")
                .replace(" []", "");
            text = cut_utf8(&plain, tree_budget);
            let placed: Vec<Placed> = elements.iter().map(|e| e.budget.clone()).collect();
            let plan = budget::desktop_cut_order(
                &placed,
                &draft.indexed_text,
                draft.viewport,
                draft.screen_frames.as_ref(),
            );
            let sizes: HashMap<usize, usize> = elements
                .iter()
                .map(|e| (e.index, e.json_bytes + 1))
                .collect();
            let parents: HashMap<usize, usize> = elements
                .iter()
                .filter_map(|e| e.parent.map(|p| (e.index, p)))
                .collect();
            let words: HashMap<usize, String> = elements
                .iter()
                .map(|e| {
                    let name = e.json.get("name").and_then(Value::as_str).unwrap_or("");
                    let text = e.json.get("text").and_then(Value::as_str).unwrap_or("");
                    (
                        e.index,
                        if name.is_empty() { text } else { name }.to_owned(),
                    )
                })
                .collect();
            let compact: HashSet<usize> = plan.compact_rows.iter().copied().collect();
            let mut gone: HashSet<usize> = HashSet::new();
            let mut next = 0;
            // Elements may use what the text leaves, keeping at most 40% of the budget for the
            // text; the text is trimmed after, so elements are never all spent on a long text.
            let text_share = text.len().min(tree_budget * 2 / 5);
            let without_text = |title: &Option<String>,
                                url: &Option<String>,
                                truncated: bool,
                                dropped: &[usize],
                                elements: &[Rendered]| {
                size("", title, url, truncated, dropped, elements)
            };
            while without_text(&title, &url, truncated, &dropped, &elements)
                > tree_budget.saturating_sub(text_share)
                && next < plan.order.len()
            {
                let mut need = without_text(&title, &url, truncated, &dropped, &elements) as i64
                    - tree_budget.saturating_sub(text_share) as i64;
                while need > 0 && next < plan.order.len() {
                    let index = plan.order[next];
                    next += 1;
                    gone.insert(index);
                    need -= sizes.get(&index).copied().unwrap_or(0) as i64;
                }
                let mut at = elements.len();
                while at > 0 {
                    at -= 1;
                    if !gone.contains(&elements[at].index) {
                        continue;
                    }
                    let element = elements.remove(at);
                    tokens.remove(&element.ref_id);
                    editable.remove(&element.ref_id);
                    dropped.push(element.index);
                }
                // A kept element whose parent went points at its nearest kept ancestor. The
                // driver's parent_index is untrusted: a cycle among given-up elements ends the
                // walk with no parent instead of looping (4a review P1; v1
                // ScreenObservations.ts:680-683 walks without a bound).
                for element in &mut elements {
                    let parent = nearest_kept_ancestor(element.parent, &gone, &parents);
                    if parent != element.parent {
                        element.parent = parent;
                        match parent {
                            Some(p) => element.json.insert("parent".into(), json!(p)),
                            None => element.json.remove("parent"),
                        };
                        element.json_bytes = json_len(&element.json);
                    }
                }
                text = cut_utf8(
                    &if input.prediffed {
                        plain.clone()
                    } else {
                        budget::cut_tree_text(&plain, &gone, &compact, |i| {
                            words.get(&i).cloned().unwrap_or_default()
                        })
                    },
                    tree_budget,
                );
                truncated = true;
            }
        }
        // For an app read, text over budget is trimmed below instead of costing elements; any
        // element still given up loses its number from the text.
        while size("", &title, &url, truncated, &dropped, &elements) > tree_budget
            && let Some(removed) = elements.pop()
        {
            tokens.remove(&removed.ref_id);
            editable.remove(&removed.ref_id);
            dropped.insert(0, removed.index);
            truncated = true;
        }
        let carried: HashSet<usize> = elements.iter().map(|e| e.index).collect();
        let marker_at: &Regex = if input.prediffed {
            &PREDIFF_MARKER
        } else {
            &ROW_MARKER
        };
        let mut renumbered = String::with_capacity(text.len());
        let mut copied = 0;
        for marker in line_start_markers(&text, marker_at) {
            renumbered.push_str(&text[copied..marker.start]);
            if carried.contains(&number(marker.digits)) {
                renumbered.push_str(&text[marker.start..marker.end]);
            } else {
                renumbered.push_str(marker.head);
                if input.prediffed {
                    renumbered.push(' ');
                }
            }
            copied = marker.end;
        }
        renumbered.push_str(&text[copied..]);
        text = renumbered;
        while size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget
            && !text.is_empty()
        {
            text = utf16_prefix(&text, utf16_len(&text).saturating_sub(256)).to_owned();
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget && url.is_some()
        {
            url = None;
            truncated = true;
        }
        if size(&text, &title, &url, truncated, &dropped, &elements) > tree_budget
            && title.is_some()
        {
            title = None;
            truncated = true;
        }
        let observation = build(&text, &title, &url, truncated, &dropped, &elements);
        if json_len(&observation) > tree_budget {
            return Err(RenderError::MetadataOverBudget);
        }
        if mode == Mode::Diff && !input.prediffed && truncated {
            return self.render_observation(RenderInput {
                mode: Mode::Full,
                reset_reason: Some("diff_exceeds_budget".to_owned()),
                ..input
            });
        }
        if let Some(page) = &input.page {
            if !self
                .index
                .add_page(&draft.target_id, page, &observation_id, &tokens, &editable)
            {
                return Err(RenderError::PageOutlivedRead);
            }
            return Ok(observation);
        }
        self.index.put(
            &draft.target_id,
            &observation_id,
            draft.surface_generation,
            tokens,
            editable,
        );
        self.previous
            .retain(|id, _| self.index.by_target.iter().any(|(target, _)| target == id));
        self.previous.insert(
            draft.target_id.clone(),
            Previous {
                observation_id,
                scope,
                complete: draft.complete && !truncated,
                truncated,
                draft: input.draft.clone(),
            },
        );
        Ok(observation)
    }
}

/// The nearest ancestor of an element that the budget kept, starting at `parent` (v1
/// ScreenObservations.ts:680-683). The driver's parent_index is untrusted: a cycle among given-up
/// elements ends the walk with no parent instead of looping (4a review P1; v1 walks unbounded).
pub(super) fn nearest_kept_ancestor(
    parent: Option<usize>,
    gone: &HashSet<usize>,
    parents: &HashMap<usize, usize>,
) -> Option<usize> {
    let mut parent = parent;
    let mut seen = HashSet::new();
    while let Some(p) = parent.filter(|p| gone.contains(p)) {
        if !seen.insert(p) {
            return None;
        }
        parent = parents.get(&p).copied();
    }
    parent
}
