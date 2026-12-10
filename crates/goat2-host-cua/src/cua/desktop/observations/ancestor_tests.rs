use super::*;

#[test]
fn stale_eviction_removes_index_and_previous() {
    let mut observations = ScreenObservations::default();
    for target in ["active", "inactive", "expired"] {
        observations
            .render_observation(RenderInput {
                draft: ObservationDraft {
                    target_id: target.into(),
                    complete: true,
                    ..Default::default()
                },
                mode: Mode::Full,
                base_observation_id: None,
                prediffed: false,
                reset_reason: None,
                scope: None,
                page: None,
                tree_bytes: 131072,
            })
            .unwrap();
    }
    let now = Instant::now();
    *observations
        .index
        .entry("expired")
        .unwrap()
        .last_access
        .lock()
        .unwrap() = now - Duration::from_secs(100);
    observations.evict_stale(
        &HashSet::from(["active".into(), "expired".into()]),
        now,
        Duration::from_secs(60),
    );
    assert_eq!(observations.index.by_target.len(), 1);
    assert!(observations.previous.contains_key("active"));
    assert!(!observations.previous.contains_key("inactive"));
    assert!(!observations.previous.contains_key("expired"));
}

#[test]
fn incremental_sizes_match_serialization_during_budget_cuts() {
    for count in [0usize, 1, 8, 30] {
        for budget in [0, 200, 400, 800, 1024, 4096, 131072] {
            let elements = (0..count)
                .map(|i| DraftElement {
                    role: "AXButton".into(),
                    name: format!("name {i} \"\\\né😀\u{0001}"),
                    text: Some("é😀\n\\\"".repeat(10)),
                    parent: i.checked_sub(1),
                    driver_token: i.to_string(),
                    ..Default::default()
                })
                .collect();
            let draft = ObservationDraft {
                target_id: "target".into(),
                target_ref: json!({"text": "\\\"é😀"}),
                complete: true,
                title: Some("Title \"é".into()),
                url: Some("https://example.test/\\".into()),
                indexed_text: (0..count)
                    .map(|i| format!("- [{i}] AXButton é😀\\\"\n"))
                    .collect(),
                elements,
                ..Default::default()
            };
            let input = RenderInput {
                draft,
                mode: Mode::Full,
                base_observation_id: None,
                prediffed: false,
                reset_reason: None,
                scope: None,
                page: None,
                tree_bytes: budget,
            };
            let render = |reference| {
                REFERENCE_BUDGET.set(reference);
                let mut id = 0;
                let mut observations = ScreenObservations::with_ids(move || {
                    id += 1;
                    id.to_string()
                });
                observations
                    .render_observation(input.clone())
                    .map(|v| serde_json::to_vec(&v).unwrap())
            };
            let incremental = render(false);
            let reference = render(true);
            REFERENCE_BUDGET.set(false);
            assert_eq!(incremental, reference, "count={count}, budget={budget}");
        }
    }
}

#[test]
fn exact_budget_matches_reference() {
    let input = RenderInput {
        draft: ObservationDraft {
            target_id: "t".into(),
            complete: true,
            indexed_text: "é\n\"\\😀".into(),
            ..Default::default()
        },
        mode: Mode::Full,
        base_observation_id: None,
        prediffed: false,
        reset_reason: None,
        scope: None,
        page: None,
        tree_bytes: 131072,
    };
    let render = |input: RenderInput, reference| {
        REFERENCE_BUDGET.set(reference);
        let mut observations = ScreenObservations::with_ids(|| "fixed".into());
        observations
            .render_observation(input)
            .map(|v| serde_json::to_vec(&v).unwrap())
    };
    let length = render(input.clone(), false).unwrap().len();
    for tree_bytes in [length - 1, length, length + 1] {
        let item = RenderInput {
            tree_bytes,
            ..input.clone()
        };
        assert_eq!(render(item.clone(), false), render(item, true));
    }
    REFERENCE_BUDGET.set(false);
}

#[test]
fn targets_are_evicted_in_access_order_with_previous_state() {
    let mut counter = 0;
    let mut observations = ScreenObservations::with_ids(move || {
        counter += 1;
        counter.to_string()
    });
    let render = |observations: &mut ScreenObservations, target: &str| {
        observations
            .render_observation(RenderInput {
                draft: ObservationDraft {
                    target_id: target.into(),
                    complete: true,
                    elements: vec![DraftElement {
                        role: "textbox".into(),
                        driver_token: target.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                mode: Mode::Full,
                base_observation_id: None,
                prediffed: false,
                reset_reason: None,
                scope: None,
                page: None,
                tree_bytes: 131072,
            })
            .unwrap()
    };
    let first = render(&mut observations, "0");
    let second = render(&mut observations, "1");
    let point = PointRef {
        observation_id: second["observationId"].as_str().unwrap().into(),
        region_id: "region".into(),
        x: 1.0,
        y: 1.0,
    };
    assert!(observations.index.put_region(
        "1",
        &point.observation_id,
        "region",
        RegionBounds {
            kind: None,
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            pixel_width: None,
            pixel_height: None,
            scale: None
        }
    ));
    for i in 2..32 {
        render(&mut observations, &i.to_string());
    }
    let element = &first["elements"][0]["ref"];
    let reference = ElementRef {
        id: element["id"].as_str().unwrap().into(),
        target_id: "0".into(),
        observation_id: element["observationId"].as_str().unwrap().into(),
        surface_generation: 0,
    };
    assert_eq!(observations.index.resolve_element(&reference), Some("0"));
    render(&mut observations, "32");
    assert!(observations.index.entry("0").is_some());
    assert!(observations.previous.contains_key("0"));
    assert!(observations.index.entry("1").is_none());
    assert!(!observations.previous.contains_key("1"));
    assert!(observations.index.resolve_point(&point).is_none());
    assert_eq!(observations.index.by_target.len(), 32);
}

#[test]
fn page_eviction_preserves_reissued_ids_and_cleans_old_entries() {
    let mut index = ObservationIndex::default();
    index.put("t", "base", 1, HashMap::new(), HashSet::new());
    for i in 0..40 {
        let tokens = HashMap::from([
            (format!("id{i}"), format!("token{i}")),
            ("shared".into(), format!("shared{i}")),
        ]);
        let editable = if i == 0 {
            HashSet::from(["shared".into(), "id0".into()])
        } else {
            HashSet::new()
        };
        assert!(index.add_page("t", "base", &format!("p{i}"), &tokens, &editable));
    }
    let entry = index.entry("t").unwrap();
    assert!(!entry.tokens.contains_key("id0"));
    assert!(!entry.page_of.contains_key("id0"));
    assert!(!entry.editable.contains("id0"));
    assert_eq!(
        entry.tokens.get("shared").map(String::as_str),
        Some("shared39")
    );
    assert_eq!(entry.page_of.get("shared").map(String::as_str), Some("p39"));
    assert!(!entry.editable.contains("shared"));
}

#[test]
fn a_kept_element_points_at_its_nearest_kept_ancestor() {
    let gone: HashSet<usize> = [2, 3].into();
    let parents: HashMap<usize, usize> = [(2, 3), (3, 1)].into();
    assert_eq!(nearest_kept_ancestor(Some(2), &gone, &parents), Some(1));
    assert_eq!(nearest_kept_ancestor(Some(5), &gone, &parents), Some(5));
    assert_eq!(nearest_kept_ancestor(None, &gone, &parents), None);
    let rootless: HashMap<usize, usize> = [(2, 3)].into();
    assert_eq!(nearest_kept_ancestor(Some(2), &gone, &rootless), None);
}

#[test]
fn a_parent_cycle_among_given_up_elements_ends_without_a_parent() {
    // 2 -> 3 -> 2 and 4 -> 4: the walk would never end without the visited set.
    let gone: HashSet<usize> = [2, 3, 4].into();
    let parents: HashMap<usize, usize> = [(2, 3), (3, 2), (4, 4)].into();
    assert_eq!(nearest_kept_ancestor(Some(2), &gone, &parents), None);
    assert_eq!(nearest_kept_ancestor(Some(4), &gone, &parents), None);
}
