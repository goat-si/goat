//! Replays golden.json: the outputs GOAT v1's own TypeScript gave for a fixed corpus
//! (crates/goat2-host-cua/tests/fixtures/cua/desktop/gen-golden.mjs, v1 @ 916b5ccc1b2), against the
//! Rust ports of DesktopTreeText, DesktopObservationBudget and DesktopFrames. One run lists every
//! mismatch.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use super::frames::{self, ComputerUseOverlayPoint, Placed as FramePlaced, Rect};
use super::guards;
use super::observation_budget::{self as budget, Placed as BudgetPlaced, Viewport};
use super::observations::{
    DraftElement, ElementRef, Mode, ObservationDraft, RenderInput, ScreenObservations,
};
use super::observe_depth;
use super::observe_read::{self as read, DesktopQuery};
use super::target_points;
use super::tree_text::{self, Listed, TreeLine};
use super::{tree_state, window_intent};

const GOLDEN: &str = include_str!("../../../tests/fixtures/cua/desktop/golden.json");

fn s(v: &Value) -> &str {
    v.as_str().expect("string arg")
}
fn index(v: &Value) -> usize {
    v.as_f64().expect("number") as u64 as usize
}
fn indexes(v: &Value) -> Vec<usize> {
    v.as_array().expect("array").iter().map(index).collect()
}
fn opt_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}
fn listed(v: &Value) -> Vec<Listed> {
    v.as_array()
        .expect("listed")
        .iter()
        .map(|e| Listed {
            index: index(&e["index"]),
            role: s(&e["role"]).to_owned(),
            label: opt_str(e.get("label")),
            value: opt_str(e.get("value")),
        })
        .collect()
}
fn tree_line(line: &TreeLine) -> Value {
    let mut out = Map::new();
    out.insert("depth".into(), json!(line.depth));
    out.insert("role".into(), json!(line.role));
    if let Some(i) = line.index {
        out.insert("index".into(), json!(i as f64));
    }
    if let Some(w) = &line.words {
        out.insert("words".into(), json!(w));
    }
    Value::Object(out)
}
fn viewport(v: &Value) -> Option<Viewport> {
    let v = v.as_object()?;
    Some(Viewport {
        x: v["x"].as_f64()?,
        y: v["y"].as_f64()?,
        width: v["width"].as_f64()?,
        height: v["height"].as_f64()?,
    })
}
fn budget_elements(v: &Value) -> Vec<BudgetPlaced> {
    v.as_array()
        .expect("elements")
        .iter()
        .map(|e| BudgetPlaced {
            index: index(&e["index"]),
            role: s(&e["role"]).to_owned(),
            name: s(&e["name"]).to_owned(),
            actions: e.get("actions").map(|a| {
                a.as_array()
                    .expect("actions")
                    .iter()
                    .map(|x| s(x).to_owned())
                    .collect()
            }),
            frame: e.get("frame").and_then(viewport),
        })
        .collect()
}
fn rect(v: &Value) -> Option<Rect> {
    let v = v.as_object()?;
    Some(Rect {
        x: v["x"].as_f64()?,
        y: v["y"].as_f64()?,
        w: v["w"].as_f64()?,
        h: v["h"].as_f64()?,
    })
}
fn rect_json(r: Rect) -> Value {
    json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})
}
fn placed_json(p: &FramePlaced) -> Value {
    let mut out = Map::new();
    out.insert("frame".into(), rect_json(p.frame));
    if let Some(w) = p.window {
        out.insert("window".into(), rect_json(w));
    }
    Value::Object(out)
}
fn entries(v: &Value) -> Vec<Map<String, Value>> {
    v.as_array()
        .expect("entries")
        .iter()
        .map(|e| e.as_object().expect("entry").clone())
        .collect()
}

fn draft_of(v: &Value) -> ObservationDraft {
    let elements = v["elements"]
        .as_array()
        .expect("elements")
        .iter()
        .map(|e| DraftElement {
            role: s(&e["role"]).to_owned(),
            name: s(&e["name"]).to_owned(),
            text: opt_str(e.get("text")),
            driver_token: s(&e["driverToken"]).to_owned(),
            index: e.get("index").map(index),
            actions: e.get("actions").map(|a| {
                a.as_array()
                    .expect("actions")
                    .iter()
                    .map(|x| s(x).to_owned())
                    .collect()
            }),
            enabled: e.get("enabled").and_then(Value::as_bool),
            selected: e.get("selected").and_then(Value::as_bool),
            focused: e.get("focused").and_then(Value::as_bool),
            selected_text: opt_str(e.get("selectedText")),
            selected_text_range: e.get("selectedTextRange").map(|r| {
                (
                    r["location"].as_f64().expect("n"),
                    r["length"].as_f64().expect("n"),
                )
            }),
            value_description: opt_str(e.get("valueDescription")),
            url: opt_str(e.get("url")),
            frame: e.get("frame").cloned(),
            range: e.get("range").cloned(),
            parent: e.get("parent").map(index),
            id: opt_str(e.get("id")),
            ..DraftElement::default()
        })
        .collect();
    ObservationDraft {
        target_ref: v["targetRef"].clone(),
        target_id: s(&v["targetRef"]["id"]).to_owned(),
        target_generation: v["targetGeneration"].as_u64().expect("n"),
        surface_generation: v["surfaceGeneration"].as_u64().expect("n"),
        indexed_text: s(&v["indexedText"]).to_owned(),
        complete: v["complete"] == json!(true),
        truncated: v["truncated"] == json!(true),
        loading: v["loading"] == json!(true),
        title: opt_str(v.get("title")),
        url: opt_str(v.get("url")),
        lineage: opt_str(v.get("lineage")),
        omitted: v
            .get("omitted")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        roles_present: None,
        viewport: v.get("viewport").and_then(viewport),
        screen_frames: v
            .get("screenFrames")
            .and_then(Value::as_array)
            .map(|pairs| {
                pairs
                    .iter()
                    .map(|p| (index(&p[0]), viewport(&p[1]).expect("frame")))
                    .collect()
            }),
        elements,
    }
}

const FIRST_ID: &str = "00000000-0000-4000-8000-000000000001";

fn run_guards(fun: &str, a: &[Value], golden: &Value) -> Option<Value> {
    if fun != "inspectTreeElements" {
        return None;
    }
    let n = index(&a[0]);
    let tree = s(&golden["guardTrees"][n]).to_owned();
    let entries = entries(&golden["guardEntries"][n]);
    let rows = read::desktop_rows(&entries, &tree);
    let markdown = (a[1] != json!(true)).then_some(tree.as_str());
    let driver_tree = if a[1] == json!(true) {
        None
    } else if a[2] == json!(true) {
        Some("")
    } else {
        Some(tree.as_str())
    };
    let map = guards::inspect_tree_elements(&entries, &rows, markdown, driver_tree);
    // v1 Map order is the entries' order; the Rust map is keyed, so walk the entries.
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in &entries {
        let Some(token) = entry
            .get("element_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        if !seen.insert(token.to_owned()) {
            continue;
        }
        let g = &map[token];
        let mut o = Map::new();
        if let Some(i) = g.index {
            o.insert("index".into(), json!(i));
        }
        o.insert("role".into(), json!(g.role));
        o.insert("name".into(), json!(g.name));
        o.insert("rawLabel".into(), json!(g.raw_label));
        o.insert("nonValueLabel".into(), json!(g.non_value_label));
        o.insert("description".into(), json!(g.description));
        o.insert("placeholder".into(), json!(g.placeholder));
        o.insert("subrole".into(), json!(g.subrole));
        o.insert("identifier".into(), json!(g.identifier));
        o.insert("editable".into(), json!(g.editable));
        o.insert("editingCell".into(), json!(g.editing_cell));
        o.insert("tableCell".into(), json!(g.table_cell));
        o.insert("menuSurface".into(), json!(g.menu_surface));
        out.push(json!([token, Value::Object(o)]));
    }
    Some(Value::Array(out))
}

fn shot_of(v: &Value) -> target_points::ScreenshotBasis {
    target_points::ScreenshotBasis {
        region_id: s(&v["regionId"]).to_owned(),
        basis: rect(&v["basis"]).expect("basis"),
        pixel_width: v["pixelWidth"].as_f64().expect("n"),
        pixel_height: v["pixelHeight"].as_f64().expect("n"),
        scale: v["scale"].as_f64().expect("n"),
        capture_id: opt_str(v.get("captureId")),
        point_basis: opt_str(v.get("pointBasis")),
        point_basis_missing: opt_str(v.get("pointBasisMissing")),
        delivered: None,
    }
}
fn shot_json(b: &target_points::ScreenshotBasis) -> Value {
    let mut out = Map::new();
    out.insert("regionId".into(), json!(b.region_id));
    out.insert("basis".into(), rect_json(b.basis));
    out.insert("pixelWidth".into(), json!(b.pixel_width));
    out.insert("pixelHeight".into(), json!(b.pixel_height));
    out.insert("scale".into(), json!(b.scale));
    for (key, value) in [
        ("captureId", &b.capture_id),
        ("pointBasis", &b.point_basis),
        ("pointBasisMissing", &b.point_basis_missing),
    ] {
        if let Some(value) = value {
            out.insert(key.into(), json!(value));
        }
    }
    Value::Object(out)
}
fn error_json(e: &crate::cua::screen_error::ScreenRunError) -> Value {
    json!({"code": e.code, "effectStarted": e.effect_started, "nextStep": e.next_step})
}

fn run_points(fun: &str, a: &[Value], golden: &Value, table: &[Value]) -> Option<Value> {
    Some(match fun {
        "applyDesktopPointerArgs" => {
            let args = golden["pointArgs"][index(&a[1])]
                .as_object()
                .expect("args")
                .clone();
            let st = &golden["pointStates"][index(&a[2])];
            let frames = st
                .get("frames")
                .map(|n| frames::element_frames(&entries(&table[index(n)])));
            let shots: Option<HashMap<String, target_points::ScreenshotBasis>> =
                st.get("screenshots").and_then(Value::as_array).map(|list| {
                    list.iter()
                        .map(|v| (s(&v["regionId"]).to_owned(), shot_of(v)))
                        .collect()
                });
            let latest = st
                .get("latest")
                .and_then(Value::as_str)
                .and_then(|id| shots.as_ref().and_then(|m| m.get(id)));
            let resolve = |element: &Map<String, Value>| opt_str(element.get("token"));
            let state = target_points::PointResolutionState {
                is_mac: st["platform"] == json!("darwin"),
                points_stale: (st.get("pointsStale") == Some(&json!("restart")))
                    .then_some(target_points::PointsStale::Restart),
                frames: frames.as_ref(),
                frames_basis: st.get("framesBasis").and_then(rect),
                window_bounds: st.get("windowBounds").and_then(rect),
                screenshots: shots.as_ref(),
                latest_screenshot: latest,
                resolve_token: &resolve,
            };
            let mut forwarded = args.clone();
            if forwarded.remove("element").is_some() {
                forwarded.insert("element_token".into(), json!("tok-1"));
            }
            let result = match target_points::apply_desktop_pointer_args(
                s(&a[0]),
                &args,
                &mut forwarded,
                &state,
            ) {
                Ok(ok) => {
                    let mut out = Map::new();
                    out.insert("ok".into(), json!(true));
                    if let Some((x, y)) = ok.window_point {
                        out.insert("windowPoint".into(), json!({"x": x, "y": y}));
                    }
                    out.insert("needs".into(), json!(ok.needs.as_str()));
                    Value::Object(out)
                }
                Err(e) => json!({"ok": false, "error": error_json(&e)}),
            };
            json!({"result": result, "forwarded": forwarded})
        }
        "annotatePointerResult" => {
            let value = &golden["annotateValues"][index(&a[0])];
            let wp = a[1]
                .as_object()
                .map(|p| (p["x"].as_f64().expect("n"), p["y"].as_f64().expect("n")));
            target_points::annotate_pointer_value(Some(value), wp, a[2].as_str())
                .unwrap_or_else(|| value.clone())
        }
        "treeWindowBasis" => target_points::tree_window_basis(
            &frames::element_frames(&entries(&table[index(&a[0])])),
            rect(&a[1]),
        )
        .map_or(Value::Null, rect_json),
        "buildScreenshotCapture" => {
            let state = golden["captureStates"][index(&a[0])]
                .as_object()
                .expect("state")
                .clone();
            let n = |v: &Value| v.as_f64().expect("n");
            let part = target_points::ImagePart {
                width: n(&a[3]),
                height: n(&a[4]),
                mime_type: s(&a[5]).to_owned(),
                bytes: "QUJD".to_owned(),
            };
            let window = a[6].as_object().map(|w| {
                (
                    w["pid"].as_i64().expect("n"),
                    w["windowId"].as_u64().expect("n"),
                )
            });
            let mut counter = 0u64;
            let mut next = || {
                counter += 1;
                format!("00000000-0000-4000-8000-{counter:012}")
            };
            target_points::build_screenshot_capture(
                target_points::ScreenshotInput {
                    call_id: 3,
                    target_id: "t",
                    observation_id: "o",
                    state: &state,
                    image_part: Some(&part),
                    width: Some(n(&a[1])),
                    height: Some(n(&a[2])),
                    window,
                },
                &mut next,
            )
            .map_or(Value::Null, |c| {
                json!({"metadata": c.metadata, "image": c.image, "shotBasis": shot_json(&c.shot_basis)})
            })
        }
        _ => return None,
    })
}

/// The four driver states gen-golden.mjs builds for tree n (keep in step with it).
fn tree_states(tree: &str, base: &[Map<String, Value>]) -> Vec<Map<String, Value>> {
    let varied: Vec<Value> = base
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut e = e.clone();
            let label = e.get("label").cloned();
            match i % 4 {
                0 => {
                    if let Some(label) = label {
                        e.insert("description".into(), label);
                    }
                }
                1 => {
                    e.insert("title".into(), json!("other"));
                }
                2 => {
                    if let Some(label) = label {
                        e.insert("title".into(), label);
                    }
                }
                _ => {}
            }
            Value::Object(e)
        })
        .collect();
    let lead = regex::Regex::new(&format!(r"^[{}]*- \[", super::tree_text::JS_S)).expect("regex");
    let diff = tree
        .split('\n')
        .enumerate()
        .map(|(i, l)| {
            if i % 2 == 1 {
                lead.replace(l, "~ [").into_owned()
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let base: Vec<Value> = base.iter().cloned().map(Value::Object).collect();
    let mut junk = base.clone();
    junk.push(json!("junk"));
    junk.push(Value::Null);
    [
        json!({"elements": base, "tree_markdown": tree}),
        json!({"elements": varied, "tree_markdown": tree}),
        json!({"elements": varied, "tree_markdown": tree, "tree_diff": diff}),
        json!({"elements": junk, "tree_markdown": tree, "label": "x"}),
    ]
    .into_iter()
    .map(|v| v.as_object().expect("state").clone())
    .collect()
}

fn run_state(fun: &str, a: &[Value], drafts: &[Value], table: &[Value]) -> Option<Value> {
    let tree_of_n = |n: usize| s(&drafts[n]["indexedText"]).to_owned();
    Some(match fun {
        "parseDesktopTreeState" => {
            let n = index(&a[0]);
            let tree = tree_of_n(n);
            let state = &tree_states(&tree, &entries(&table[n]))[index(&a[1])];
            let query = a[3].as_object().map(|_| query_of(&a[3]));
            let interactive = a[4] == json!(true);
            let t = tree_state::parse_desktop_tree_state(
                state,
                a[2] == json!(true),
                query.as_ref(),
                interactive,
            );
            let mut out = Map::new();
            out.insert("elements".into(), json!(t.elements.len()));
            out.insert("markdown".into(), json!(t.markdown));
            if query.is_none() && !interactive {
                out.insert("rows".into(), rows_json(&t.rows));
            }
            out.insert(
                "shown".into(),
                json!(
                    t.shown
                        .iter()
                        .map(|r| r.driver_token.clone())
                        .collect::<Vec<_>>()
                ),
            );
            out.insert("shownText".into(), json!(t.shown_text));
            Value::Object(out)
        }
        "fastShownTree" => {
            let n = index(&a[1]);
            let filtered = a[2] == json!(true);
            let base = entries(&table[n]);
            json!(tree_state::fast_shown_tree(
                s(&a[0]),
                (!filtered).then_some(base.as_slice()),
                filtered
            ))
        }
        "canLiftNamesFromTree" => {
            let n = index(&a[0]);
            json!(tree_state::can_lift_names_from_tree(
                &entries(&table[n]),
                &tree_of_n(n)
            ))
        }
        "windowIntentOf" => {
            let acted = a[2].as_str().map(|name| DraftElement {
                role: "AXButton".into(),
                name: name.into(),
                driver_token: "t".into(),
                ..DraftElement::default()
            });
            let forwarded = a[1].as_object().expect("forwarded").clone();
            match window_intent::window_intent_of(s(&a[0]), &forwarded, acted.as_ref()) {
                Some(window_intent::WindowIntent::Open) => json!("open"),
                Some(window_intent::WindowIntent::Close) => json!("close"),
                None => Value::Null,
            }
        }
        "hitCloseButton" => json!(window_intent::hit_close_button(s(&a[0]), Some(&a[1]))),
        _ => return None,
    })
}

fn row_json(row: &DraftElement) -> Value {
    let mut out = Map::new();
    out.insert("role".into(), json!(row.role));
    out.insert("name".into(), json!(row.name));
    if let Some(text) = &row.text {
        out.insert("text".into(), json!(text));
    }
    if let Some(index) = row.index {
        out.insert("index".into(), json!(index));
    }
    if let Some(actions) = &row.actions {
        out.insert("actions".into(), json!(actions));
    }
    for (key, value) in [
        ("enabled", row.enabled),
        ("selected", row.selected),
        ("focused", row.focused),
    ] {
        if let Some(value) = value {
            out.insert(key.into(), json!(value));
        }
    }
    if let Some(text) = &row.selected_text {
        out.insert("selectedText".into(), json!(text));
    }
    if let Some((location, length)) = row.selected_text_range {
        out.insert(
            "selectedTextRange".into(),
            json!({"location": location, "length": length}),
        );
    }
    if let Some(text) = &row.value_description {
        out.insert("valueDescription".into(), json!(text));
    }
    if let Some(url) = &row.url {
        out.insert("url".into(), json!(url));
    }
    if let Some(frame) = &row.frame {
        out.insert("frame".into(), frame.clone());
    }
    if let Some(range) = &row.range {
        out.insert("range".into(), range.clone());
    }
    if let Some(parent) = row.parent {
        out.insert("parent".into(), json!(parent));
    }
    if let Some(id) = &row.id {
        out.insert("id".into(), json!(id));
    }
    if let Some(title) = &row.pairing_title {
        out.insert("pairingTitle".into(), json!(title));
    }
    if row.lifted {
        out.insert("lifted".into(), json!(true));
    }
    if let Some(raw) = &row.raw_actions {
        out.insert("rawActions".into(), json!(raw));
    }
    out.insert("driverToken".into(), json!(row.driver_token));
    Value::Object(out)
}
fn rows_json(rows: &[DraftElement]) -> Value {
    Value::Array(rows.iter().map(row_json).collect())
}
fn viewport_json(v: &Viewport) -> Value {
    json!({"x": v.x, "y": v.y, "width": v.width, "height": v.height})
}
fn screen_frames_json(frames: &HashMap<usize, Viewport>) -> Value {
    let mut pairs: Vec<_> = frames.iter().collect();
    pairs.sort_by_key(|(i, _)| **i);
    Value::Array(
        pairs
            .into_iter()
            .map(|(i, v)| json!([i, viewport_json(v)]))
            .collect(),
    )
}
fn query_of(v: &Value) -> DesktopQuery {
    DesktopQuery {
        role: opt_str(v.get("role")),
        name: opt_str(v.get("name")),
        text: opt_str(v.get("text")),
        id: opt_str(v.get("id")),
    }
}
fn query_json(q: &DesktopQuery) -> Value {
    let mut out = Map::new();
    for (key, value) in [
        ("role", &q.role),
        ("name", &q.name),
        ("text", &q.text),
        ("id", &q.id),
    ] {
        if let Some(value) = value {
            out.insert(key.into(), json!(value));
        }
    }
    Value::Object(out)
}

/// The DesktopObserveRead cases: n names a tree (drafts[n].indexedText) and its driver entries.
fn run_read(fun: &str, a: &[Value], drafts: &[Value], table: &[Value]) -> Option<Value> {
    let n = || index(&a[0]);
    let tree = || s(&drafts[n()]["indexedText"]).to_owned();
    let entries = || entries(&table[n()]);
    let rows = || read::desktop_rows(&entries(), &tree());
    let state = |v: &Value| v.as_object().expect("state").clone();
    Some(match fun {
        "desktopRows" => rows_json(&rows()),
        "placeInWindow" => {
            let entries = entries();
            let (placed, dropped) = read::place_in_window(
                &rows(),
                &entries,
                &frames::element_frames(&entries),
                frames::window_origin(&entries),
            );
            json!({"rows": rows_json(&placed), "dropped": dropped})
        }
        "screenPlacement" => {
            let placement = read::screen_placement(&rows(), rect(&a[1]));
            let mut out = Map::new();
            if let Some(v) = &placement.viewport {
                out.insert("viewport".into(), viewport_json(v));
            }
            out.insert(
                "screenFrames".into(),
                screen_frames_json(&placement.screen_frames),
            );
            Value::Object(out)
        }
        "desktopQuery" => read::desktop_query(Some(&a[0])).map_or(Value::Null, |q| query_json(&q)),
        "matchesQuery" => {
            let q = query_of(&a[1]);
            json!(
                rows()
                    .iter()
                    .map(|row| read::matches_query(row, &q))
                    .collect::<Vec<_>>()
            )
        }
        "treeOf" => json!(read::tree_of(
            &state(&a[1]),
            &entries(),
            a[2] == json!(true)
        )),
        "queryOmission" => {
            let q = a[4].as_object().map(|_| query_of(&a[4]));
            json!(read::query_omission(
                &state(&a[0]),
                index(&a[1]),
                a[2] == json!(true),
                index(&a[3]),
                q.as_ref()
            ))
        }
        "buildObservedDraft" => {
            let shown = rows();
            let screen = read::screen_placement(
                &shown,
                Some(Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 9.0,
                    h: 9.0,
                }),
            );
            let target_ref = json!({"kind": "app", "id": "t", "generation": 3});
            let state = state(&a[1]);
            let d = read::build_observed_draft(read::ObservedDraftInput {
                target_ref: &target_ref,
                generation: 3,
                state: &state,
                filtered: a[2] == json!(true),
                limit: index(&a[3]),
                shown,
                shown_text: format!("shown {}", n()),
                omitted: read::frames_omission(n() % 3),
                screen,
                fallback_title: (n() % 2 == 1).then_some("fallback"),
            });
            let mut out = Map::new();
            out.insert("targetRef".into(), d.target_ref.clone());
            out.insert("targetGeneration".into(), json!(d.target_generation));
            out.insert("surfaceGeneration".into(), json!(d.surface_generation));
            if let Some(t) = &d.title {
                out.insert("title".into(), json!(t));
            }
            if let Some(u) = &d.url {
                out.insert("url".into(), json!(u));
            }
            out.insert("indexedText".into(), json!(d.indexed_text));
            out.insert("complete".into(), json!(d.complete));
            out.insert("truncated".into(), json!(d.truncated));
            out.insert("loading".into(), json!(d.loading));
            out.insert("elements".into(), rows_json(&d.elements));
            if !d.omitted.is_empty() {
                out.insert("omitted".into(), json!(d.omitted));
            }
            if let Some(v) = &d.viewport {
                out.insert("viewport".into(), viewport_json(v));
            }
            out.insert(
                "screenFrames".into(),
                screen_frames_json(d.screen_frames.as_ref().expect("frames")),
            );
            Value::Object(out)
        }
        "shownTree" => {
            let with = a[1] == json!(true);
            let entries = entries();
            json!(read::shown_tree(
                &tree(),
                with.then_some(entries.as_slice())
            ))
        }
        "listedOf" => json!(
            read::listed_of(&entries())
                .iter()
                .map(|l| {
                    let mut out = Map::new();
                    out.insert("index".into(), json!(l.index));
                    out.insert("role".into(), json!(l.role));
                    if let Some(label) = &l.label {
                        out.insert("label".into(), json!(label));
                    }
                    if let Some(value) = &l.value {
                        out.insert("value".into(), json!(value));
                    }
                    Value::Object(out)
                })
                .collect::<Vec<_>>()
        ),
        "framesOmission" => json!(read::frames_omission(index(&a[0]))),
        "boundedReadDetail" => json!(read::bounded_read_detail(index(&a[0]))),
        "tooLargeStep" => json!(read::too_large_step(
            a[0] == json!(true),
            a[1] == json!(true)
        )),
        "observeScope" => json!(read::observe_scope(
            a[0] == json!(true),
            a[1].as_u64().expect("n"),
            a[2].as_u64().expect("n"),
            a[3] == json!(true),
            a[4] == json!(true)
        )),
        _ => return None,
    })
}

/// golden.json as serde can read it: a lone UTF-16 surrogate escape (v1's slice can cut an emoji
/// in half, and JSON.stringify writes the half as \udXXX) is dropped, which is what the Rust
/// ports do with such a cut (a Rust string cannot hold half a character).
fn without_lone_surrogates(text: &str) -> String {
    let bytes = text.as_bytes();
    let escape_at = |at: usize| -> Option<u16> {
        let hex = text.get(at + 2..at + 6)?;
        (bytes.get(at) == Some(&b'\\') && bytes.get(at + 1) == Some(&b'u'))
            .then(|| u16::from_str_radix(hex, 16).ok())
            .flatten()
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut previous_high = false;
    while at < text.len() {
        if bytes[at] == b'\\' {
            if let Some(unit) = escape_at(at) {
                let high = (0xD800..=0xDBFF).contains(&unit);
                let low = (0xDC00..=0xDFFF).contains(&unit);
                let paired_high =
                    high && escape_at(at + 6).is_some_and(|n| (0xDC00..=0xDFFF).contains(&n));
                if (high && !paired_high) || (low && !previous_high) {
                    at += 6;
                    previous_high = false;
                    continue;
                }
                out.push_str(&text[at..at + 6]);
                previous_high = paired_high;
                at += 6;
                continue;
            }
            // Any other escape: copy it whole so an escaped backslash is never read as \u.
            out.push_str(&text[at..at + 2]);
            at += 2;
            previous_high = false;
            continue;
        }
        let c = text[at..].chars().next().expect("char");
        out.push(c);
        at += c.len_utf8();
        previous_high = false;
    }
    out
}

/// The steps gen-golden.mjs renders for each draft and budget (keep in step with it).
fn steps(draft: &ObservationDraft, tree_bytes: usize) -> Vec<RenderInput> {
    let base = |draft: ObservationDraft, mode| RenderInput {
        draft,
        mode,
        base_observation_id: None,
        prediffed: false,
        reset_reason: None,
        scope: None,
        page: None,
        tree_bytes,
    };
    let mut last_two = draft.clone();
    last_two.elements = draft.elements[draft.elements.len().saturating_sub(2)..].to_vec();
    let mut changed = draft.clone();
    changed.indexed_text = "~ [1] AXButton changed\n+ [2] AXButton new".to_owned();
    vec![
        base(draft.clone(), Mode::Full),
        RenderInput {
            scope: Some("after [3]".into()),
            page: Some(FIRST_ID.into()),
            ..base(last_two, Mode::Query)
        },
        RenderInput {
            prediffed: true,
            base_observation_id: Some(FIRST_ID.into()),
            ..base(changed, Mode::Diff)
        },
        RenderInput {
            page: Some(FIRST_ID.into()),
            ..base(draft.clone(), Mode::Query)
        },
        RenderInput {
            base_observation_id: Some("00000000-0000-4000-8000-000000000002".into()),
            scope: Some("window".into()),
            ..base(draft.clone(), Mode::Diff)
        },
        RenderInput {
            reset_reason: Some("asked".into()),
            scope: Some("other".into()),
            ..base(draft.clone(), Mode::Diff)
        },
    ]
}

fn render_sequence(drafts: &[Value], n: usize, tree_bytes: usize) -> Value {
    let mut counter = 0u64;
    let mut observations = ScreenObservations::with_ids(move || {
        counter += 1;
        format!("00000000-0000-4000-8000-{counter:012}")
    });
    let outs: Vec<Value> = steps(&draft_of(&drafts[n]), tree_bytes)
        .into_iter()
        .map(|step| match observations.render_observation(step) {
            Ok(observation) => observation,
            Err(error) => json!({"error": error.to_string()}),
        })
        .collect();
    let first: Vec<ElementRef> = outs[0]["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| ElementRef {
            id: s(&e["ref"]["id"]).to_owned(),
            target_id: s(&e["ref"]["targetId"]).to_owned(),
            observation_id: s(&e["ref"]["observationId"]).to_owned(),
            surface_generation: e["ref"]["surfaceGeneration"].as_u64().expect("n"),
        })
        .collect();
    json!({
        "outs": outs,
        "resolved": first.iter().map(|r| observations.index.resolve_element(r)).collect::<Vec<_>>(),
        "editable": first.iter().map(|r| observations.index.is_editable(r)).collect::<Vec<_>>(),
    })
}

/// JSON equality with numbers compared as f64 (JavaScript has one number type).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

fn run(fun: &str, a: &[Value]) -> Value {
    match fun {
        "parseTree" => Value::Array(
            tree_text::parse_tree(s(&a[0]))
                .iter()
                .map(tree_line)
                .collect(),
        ),
        "namesFromTree" => json!(
            tree_text::names_from_tree(&tree_text::parse_tree(s(&a[0])))
                .into_iter()
                .map(|(k, v)| json!([k as f64, v]))
                .collect::<Vec<_>>()
        ),
        "repeatedIndexes" => json!(
            tree_text::repeated_indexes(&tree_text::parse_tree(s(&a[0])))
                .into_iter()
                .map(|i| i as f64)
                .collect::<Vec<_>>()
        ),
        "pairTreeText" => json!(tree_text::pair_tree_text(s(&a[0]))),
        "cleanActionText" => json!(tree_text::clean_action_text(s(&a[0]))),
        "unmarkUnverified" => json!(tree_text::unmark_unverified(s(&a[0]), &listed(&a[1]))),
        "titledIndexes" => json!(
            tree_text::titled_indexes(s(&a[0]), &listed(&a[1]))
                .into_iter()
                .map(|i| i as f64)
                .collect::<Vec<_>>()
        ),
        "spansLines" => json!(tree_text::spans_lines(s(&a[0]), &listed(&a[1]))),
        "keepTreeLines" => {
            let keep: HashSet<usize> = indexes(&a[1]).into_iter().collect();
            json!(tree_text::keep_tree_lines(s(&a[0]), &keep))
        }
        "actionName" => json!(tree_text::action_name(s(&a[0]))),
        "isInteractive" => {
            let e = &a[0];
            let actions: Option<Vec<String>> = e.get("actions").map(|x| {
                x.as_array()
                    .expect("actions")
                    .iter()
                    .map(|y| s(y).to_owned())
                    .collect()
            });
            json!(tree_text::is_interactive(
                s(&e["role"]),
                s(&e["name"]),
                actions.as_deref()
            ))
        }
        "desktopCutOrder" => {
            let elements = budget_elements(&a[0]);
            let frames: Option<HashMap<usize, Viewport>> = a[3].as_array().map(|pairs| {
                pairs
                    .iter()
                    .map(|p| (index(&p[0]), viewport(&p[1]).expect("frame")))
                    .collect()
            });
            let cut =
                budget::desktop_cut_order(&elements, s(&a[1]), viewport(&a[2]), frames.as_ref());
            json!({
                "order": cut.order.iter().map(|i| *i as f64).collect::<Vec<_>>(),
                "compactRows": cut.compact_rows.iter().map(|i| *i as f64).collect::<Vec<_>>(),
            })
        }
        "cutTreeText" => {
            let dropped: HashSet<usize> = indexes(&a[1]).into_iter().collect();
            let compact: HashSet<usize> = indexes(&a[2]).into_iter().collect();
            let words = a[3].as_object().expect("words").clone();
            json!(budget::cut_tree_text(s(&a[0]), &dropped, &compact, |i| {
                words
                    .get(&i.to_string())
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            }))
        }
        "cutDetail" => json!(budget::cut_detail(
            &indexes(&a[0]),
            a[1].as_f64().map(|n| n as usize)
        )),
        "elementFrames" => json!(
            frames::element_frames(&entries(&a[0]))
                .iter()
                .map(|(k, v)| json!([k, placed_json(v)]))
                .collect::<Vec<_>>()
        ),
        "windowOrigin" => frames::window_origin(&entries(&a[0])).map_or(Value::Null, rect_json),
        "aimOf" => {
            let placed = a[0].as_object().map(|p| FramePlaced {
                frame: rect(&p["frame"]).expect("frame"),
                window: p.get("window").and_then(rect),
                sheet: None,
            });
            match frames::aim_of(placed, rect(&a[1])) {
                Some(ComputerUseOverlayPoint { fx, fy }) => json!({"fx": fx, "fy": fy}),
                None => Value::Null,
            }
        }
        "boundsOf" => frames::bounds_of(&a[0]).map_or(Value::Null, rect_json),
        "sameRect" => json!(frames::same_rect(
            rect(&a[0]).expect("rect"),
            rect(&a[1]).expect("rect")
        )),
        "stripPartialNote" => {
            let stripped = observe_depth::strip_partial_note(s(&a[0]));
            json!({"tree": stripped.tree, "cut": stripped.cut})
        }
        "structureProblem" => json!(observe_depth::structure_problem(s(&a[0]), &listed(&a[1]))),
        "treeToDepth" => {
            let cut = observe_depth::tree_to_depth(s(&a[0]), index(&a[1]));
            json!({
                "text": cut.text,
                "counts": cut.counts.iter().map(|(k, v)| json!([*k as f64, v])).collect::<Vec<_>>(),
                "dropped": cut.dropped,
            })
        }
        "treeWithin" => json!(observe_depth::tree_within(s(&a[0]), index(&a[1]))),
        "numbersIn" => json!(
            observe_depth::numbers_in(s(&a[0]))
                .into_iter()
                .map(|i| i as f64)
                .collect::<Vec<_>>()
        ),
        "withChildCounts" => {
            let counts: Vec<(usize, usize)> = a[1]
                .as_array()
                .expect("counts")
                .iter()
                .map(|p| (index(&p[0]), index(&p[1])))
                .collect();
            json!(observe_depth::with_child_counts(
                s(&a[0]),
                &counts,
                a[2] == json!(true)
            ))
        }
        other => panic!("golden names an unknown function {other}"),
    }
}

#[test]
fn desktop_ports_match_v1_golden() {
    let golden: Value =
        serde_json::from_str(&without_lone_surrogates(GOLDEN)).expect("golden parses");
    assert_eq!(golden["v1"], "916b5ccc1b2");
    let cases = golden["cases"].as_array().expect("cases");
    let drafts = golden["drafts"].as_array().expect("drafts");
    let table = golden["entries"].as_array().expect("entries");
    let mut mismatches = Vec::new();
    for (n, case) in cases.iter().enumerate() {
        let fun = s(&case["fn"]);
        let args = case["args"].as_array().expect("args");
        let got = if fun == "renderSequence" {
            render_sequence(drafts, index(&args[0]), index(&args[1]))
        } else if let Some(got) = run_read(fun, args, drafts, table) {
            got
        } else if let Some(got) = run_state(fun, args, drafts, table) {
            got
        } else if let Some(got) = run_points(fun, args, &golden, table) {
            got
        } else if let Some(got) = run_guards(fun, args, &golden) {
            got
        } else {
            run(fun, args)
        };
        let ok = same(&got, &case["out"]);
        if !ok {
            let short = |v: &Value| {
                let t = v.to_string();
                if t.len() > 400 {
                    format!("{}…", &t[..t.floor_char_boundary(400)])
                } else {
                    t
                }
            };
            mismatches.push(format!(
                "#{n} {fun} args={}\n  want {}\n  got  {}",
                short(&case["args"]),
                short(&case["out"]),
                short(&got)
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} of {} golden cases differ from v1:\n{}",
        mismatches.len(),
        cases.len(),
        mismatches.join("\n")
    );
}
