use super::*;

fn row(index: usize, token: &str, name: &str) -> DesktopRow {
    DesktopRow {
        role: if index == 0 { "AXWindow" } else { "AXButton" }.into(),
        name: name.into(),
        driver_token: token.into(),
        index: Some(index),
        parent: (index > 0).then_some(0),
        ..DesktopRow::default()
    }
}

#[test]
fn tokens_carry_over_only_to_a_certain_match() {
    let list = |prefix: &str| {
        ["Doc", "Delete", "Delete", "Delete", "Add"]
            .iter()
            .enumerate()
            .map(|(i, name)| row(i, &format!("{prefix}{i}"), name))
            .collect::<Vec<_>>()
    };
    // Row one was deleted and another scrolled in: every row still looks the same.
    let carried = carried_tokens(&list("old"), &list("new"));
    let certain = HashMap::from([("old4".to_owned(), "new4".to_owned())]);
    assert_eq!(carried, certain, "only Add, and no Delete");
    // Only one Delete is left, and nothing says which it was.
    let left = [
        row(0, "w", "Doc"),
        row(1, "x", "Delete"),
        row(2, "z", "Add"),
    ];
    let carried = carried_tokens(&list("old"), &left);
    assert!((1..4).all(|i| !carried.contains_key(&format!("old{i}"))));
    assert_eq!(carried["old4"], "z");
}

fn cand(
    token: &str,
    role: &str,
    id: Option<&str>,
    name: &str,
    ancestors: &[&str],
    frame: Option<Rect>,
) -> RecoveryCandidate {
    RecoveryCandidate {
        driver_token: token.to_owned(),
        fingerprint: ElementFingerprint {
            role: role.to_owned(),
            subrole: None,
            id: id.map(str::to_owned),
            name: name.to_owned(),
            pairing_title: None,
            ancestor_roles: ancestors.iter().map(|s| (*s).to_owned()).collect(),
            frame,
            anchor: None,
            label_offset: None,
            repeated: false,
            id_repeated: false,
        },
        text: None,
    }
}

fn at(x: f64, y: f64, w: f64, h: f64) -> Option<Rect> {
    Some(Rect { x, y, w, h })
}

fn row_anchor(text: &str) -> SpatialAnchor {
    SpatialAnchor {
        row_anchor: Some(text.into()),
        near_label: None,
    }
}

fn near_label(text: &str) -> SpatialAnchor {
    SpatialAnchor {
        row_anchor: None,
        near_label: Some(text.into()),
    }
}

/// Two list rows 40 pt apart, each with its name on the left and Delete on the right.
fn list(prefix: &str, names: &[&str]) -> Vec<RecoveryCandidate> {
    let mut out = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let y = 100.0 + 40.0 * i as f64;
        let rows = &["row", "table"];
        let label = format!("{prefix}-name-{name}");
        let button = format!("{prefix}-delete-{name}");
        out.push(cand(
            &label,
            "AXStaticText",
            None,
            name,
            rows,
            at(10.0, y, 80.0, 20.0),
        ));
        out.push(cand(
            &button,
            "AXButton",
            None,
            "Delete",
            rows,
            at(400.0, y, 60.0, 24.0),
        ));
    }
    out
}

fn pick(candidates: &[&str], rows: &[RecoveryCandidate], anchor: &SpatialAnchor) -> Option<String> {
    let rows: Vec<AnchorRow<'_>> = rows
        .iter()
        .map(|c| AnchorRow {
            token: &c.driver_token,
            role: &c.fingerprint.role,
            id: c.fingerprint.id.as_deref(),
            name: &c.fingerprint.name,
            text: c.text.as_deref(),
            frame: c.fingerprint.frame,
        })
        .collect();
    pick_by_anchor(candidates, &rows, anchor).map(str::to_owned)
}

#[test]
fn a_row_anchor_picks_the_control_on_its_row() {
    let rows = list("t", &["Alice", "Bob"]);
    let both = ["t-delete-Alice", "t-delete-Bob"];
    assert_eq!(
        pick(&both, &rows, &row_anchor(" bob ")).as_deref(),
        Some("t-delete-Bob")
    );
    assert_eq!(
        pick(&both, &rows, &row_anchor("Carol")),
        None,
        "no such row"
    );
    // One control left, on another row: the anchor does not fall back to it.
    assert_eq!(pick(&both[..1], &rows, &row_anchor("Bob")), None);
    // Two rows show the same name.
    let twins = list("t", &["Alice", "Alice"]);
    assert_eq!(
        pick(&["t-delete-Alice"], &twins, &row_anchor("Alice")),
        None
    );
}

#[test]
fn a_near_label_needs_eight_points_or_one_control_in_its_column() {
    let label = cand(
        "label",
        "AXStaticText",
        None,
        "Email",
        &[],
        at(100.0, 100.0, 60.0, 16.0),
    );
    let field = |token: &str, x: f64, y: f64| {
        cand(token, "AXButton", None, "Edit", &[], at(x, y, 40.0, 20.0))
    };
    let near = near_label("Email");
    // Gaps of 10 and 18: exactly 8.0 pt apart is enough.
    let clear = vec![
        label.clone(),
        field("a", 170.0, 98.0),
        field("b", 42.0, 98.0),
    ];
    assert_eq!(pick(&["a", "b"], &clear, &near).as_deref(), Some("a"));
    // Gaps of 10 and 17.9, both beside the label: neither is proven.
    let close = vec![
        label.clone(),
        field("a", 170.0, 98.0),
        field("b", 42.1, 98.0),
    ];
    assert_eq!(pick(&["a", "b"], &close, &near), None);
    // As close, but only one of them stands under the label.
    let column = vec![
        label.clone(),
        field("a", 170.0, 98.0),
        field("b", 100.0, 128.0),
    ];
    assert_eq!(pick(&["a", "b"], &column, &near).as_deref(), Some("b"));
    // A control without a frame could be the nearest one.
    let mut unplaced = clear.clone();
    unplaced[2].fingerprint.frame = None;
    assert_eq!(pick(&["a", "b"], &unplaced, &near), None);
    assert_eq!(pick(&["a", "b"], &clear, &SpatialAnchor::default()), None);
}

#[test]
fn a_label_and_the_text_inside_it_are_one_place() {
    let mut rows = list("t", &["Alice", "Bob"]);
    let cell = cand(
        "cell",
        "AXCell",
        None,
        "Bob",
        &[],
        at(0.0, 136.0, 200.0, 28.0),
    );
    rows.insert(0, cell);
    let both = ["t-delete-Alice", "t-delete-Bob"];
    assert_eq!(
        pick(&both, &rows, &row_anchor("Bob")).as_deref(),
        Some("t-delete-Bob")
    );
}

#[test]
fn an_id_that_every_row_shares_names_no_control() {
    let button =
        |token: &str, id: &str, name: &str| cand(token, "AXButton", Some(id), name, &["row"], None);
    let planned = |rows: &[RecoveryCandidate], at: usize| {
        let placed: Vec<AnchorRow<'_>> = rows
            .iter()
            .map(|c| AnchorRow {
                token: &c.driver_token,
                role: &c.fingerprint.role,
                id: c.fingerprint.id.as_deref(),
                name: &c.fingerprint.name,
                text: None,
                frame: None,
            })
            .collect();
        fingerprint_target(
            rows[at].fingerprint.clone(),
            &rows[at].driver_token,
            &placed,
            None,
        )
    };
    let twins = [
        button("a", "delete", "Delete"),
        button("b", "delete", "Delete"),
    ];
    let target = planned(&twins, 0);
    assert!(target.id_repeated);
    let left = [button("n", "delete", "Delete")];
    assert_eq!(relocate_element(&target, &left, true), Relocation::NotFound);
    // The name still finds a control when it was the only one with that name.
    let named = [button("a", "row", "Alice"), button("b", "row", "Bob")];
    let target = planned(&named, 0);
    let gone = [button("n", "row", "Bob")];
    assert_eq!(relocate_element(&target, &gone, true), Relocation::NotFound);
    let stayed = [button("n", "row", "Alice")];
    assert!(matches!(
        relocate_element(&target, &stayed, true),
        Relocation::Found(_)
    ));
    // An id of its own still counts after a rename.
    let own = [button("a", "save", "Save"), button("b", "quit", "Quit")];
    let renamed = [button("n", "save", "Saved")];
    assert!(matches!(
        relocate_element(&planned(&own, 0), &renamed, true),
        Relocation::Found(_)
    ));
}

#[test]
fn a_window_or_group_with_the_wanted_title_is_no_row() {
    let holder = |role: &str, frame| cand("holder", role, None, "Bob", &[], frame);
    let mut rows = list("t", &["Alice"]);
    rows.insert(0, holder("AXWindow", at(0.0, 0.0, 600.0, 400.0)));
    for anchor in [row_anchor("Bob"), near_label("Bob")] {
        assert_eq!(pick(&["t-delete-Alice"], &rows, &anchor), None);
    }
    // Beside a real label the title is no second place.
    let mut both = list("t", &["Alice", "Bob"]);
    both.insert(0, holder("AXWindow", at(0.0, 0.0, 600.0, 400.0)));
    assert_eq!(
        pick(
            &["t-delete-Alice", "t-delete-Bob"],
            &both,
            &row_anchor("Bob")
        )
        .as_deref(),
        Some("t-delete-Bob")
    );
    // Neither is a tall sidebar beside the list.
    rows[0] = holder("AXGroup", at(-200.0, 0.0, 180.0, 400.0));
    assert_eq!(pick(&["t-delete-Alice"], &rows, &row_anchor("Bob")), None);
    // A row that carries the text itself holds its own controls.
    rows[0] = holder("table row", at(0.0, 90.0, 600.0, 40.0));
    assert_eq!(
        pick(&["t-delete-Alice"], &rows, &row_anchor("Bob")).as_deref(),
        Some("t-delete-Alice")
    );
}

#[test]
fn the_control_left_under_another_label_is_not_the_target() {
    let form = |prefix: &str, names: &[(&str, f64)]| {
        let mut out = Vec::new();
        for (name, y) in names {
            let (label, edit) = (format!("{prefix}-{name}"), format!("{prefix}-edit-{name}"));
            out.push(cand(
                &label,
                "AXStaticText",
                None,
                name,
                &["group"],
                at(10.0, *y, 60.0, 16.0),
            ));
            out.push(cand(
                &edit,
                "AXButton",
                None,
                "Edit",
                &["group"],
                at(90.0, *y, 40.0, 20.0),
            ));
        }
        out
    };
    let old = form("old", &[("Email", 100.0), ("Phone", 160.0)]);
    let rows: Vec<AnchorRow<'_>> = old
        .iter()
        .map(|c| AnchorRow {
            token: &c.driver_token,
            role: &c.fingerprint.role,
            id: c.fingerprint.id.as_deref(),
            name: &c.fingerprint.name,
            text: None,
            frame: c.fingerprint.frame,
        })
        .collect();
    let named =
        |anchor| fingerprint_target(old[1].fingerprint.clone(), "old-edit-Email", &rows, anchor);
    let target = named(Some(near_label("Email")));
    assert!(target.repeated);
    // The whole form moved down: Email's button still sits beside Email.
    let moved = form("new", &[("Email", 300.0), ("Phone", 360.0)]);
    assert!(matches!(
        relocate_element(&target, &moved, true),
        Relocation::Found(found) if found.driver_token == "new-edit-Email"
    ));
    // Email's own button is gone, its label stayed, and Phone's button is the only one left.
    let mut left = form("new", &[("Email", 100.0), ("Phone", 160.0)]);
    left.remove(1);
    assert_eq!(
        relocate_element(&target, &left, true),
        Relocation::Ambiguous
    );
    // Without a label, a control that had a twin is never found by its name again.
    assert_eq!(
        relocate_element(&named(None), &left, true),
        Relocation::NotFound
    );
}

#[test]
fn relocation_keeps_the_anchor_when_the_list_moves() {
    let old = list("old", &["Alice", "Bob"]);
    let mut target = old[3].fingerprint.clone();
    target.anchor = Some(row_anchor("Bob"));
    // Alice is gone, Bob moved up into her place and Carol arrived.
    let moved = list("new", &["Bob", "Carol"]);
    assert_eq!(
        relocate_element(&target, &moved, true),
        Relocation::Found(RecoveredElement {
            driver_token: "new-delete-Bob".into(),
            tier: RecoveryTier::SpatialAnchor,
        })
    );
    // Bob is gone. The one Delete that is left matches by role, name and ancestors, but it is
    // not Bob's.
    let gone = list("new", &["Carol"]);
    assert!(recover_element(&target, &gone, true).is_some());
    assert_eq!(
        relocate_element(&target, &gone, true),
        Relocation::Ambiguous
    );
    assert_eq!(
        relocate_element(&target, &gone, false),
        Relocation::NotFound
    );
    // Without an anchor the old rule stands.
    target.anchor = None;
    assert_eq!(
        relocate_element(&target, &moved, true),
        Relocation::NotFound
    );
}

#[test]
fn recovers_by_exact_id_and_role() {
    let target = cand(
        "old",
        "AXButton",
        Some("submit-btn"),
        "Send",
        &["group"],
        None,
    )
    .fingerprint;
    let candidates = vec![
        cand(
            "t1",
            "AXButton",
            Some("cancel-btn"),
            "Cancel",
            &["group"],
            None,
        ),
        cand(
            "t2",
            "AXButton",
            Some("submit-btn"),
            "Sending",
            &["toolbar"],
            None,
        ),
    ];
    let recovered = recover_element(&target, &candidates, true).unwrap();
    assert_eq!(recovered.driver_token, "t2");
    assert_eq!(recovered.tier, RecoveryTier::ExactIdAndRole);
}

#[test]
fn refuses_frame_fallback_when_repeated_delete_buttons_exist() {
    let row1_frame = Rect {
        x: 200.0,
        y: 100.0,
        w: 60.0,
        h: 24.0,
    };
    let target = cand(
        "old",
        "AXButton",
        None,
        "Delete",
        &["row", "table"],
        Some(row1_frame),
    )
    .fingerprint;
    // Row 1 was deleted; Row 2 shifted into Row 1's exact frame while Row 3 also says "Delete".
    let candidates = vec![
        cand(
            "row2_del",
            "AXButton",
            None,
            "Delete",
            &["row", "table"],
            Some(row1_frame),
        ),
        cand(
            "row3_del",
            "AXButton",
            None,
            "Delete",
            &["row", "table"],
            Some(Rect {
                x: 200.0,
                y: 140.0,
                w: 60.0,
                h: 24.0,
            }),
        ),
    ];
    assert!(recover_element(&target, &candidates, true).is_none());
}

#[test]
fn refuses_secure_fields_and_possible_commit_errors() {
    assert!(!is_recoverable_stale_refusal(
        "stale_element_token",
        None,
        false,
        true
    ));
    assert!(!is_recoverable_stale_refusal(
        "stale_element_token",
        None,
        true,
        false
    ));
    assert!(is_recoverable_stale_refusal(
        "driver_refused",
        Some("stale_element_token"),
        false,
        false
    ));

    let mut secure = cand("old", "AXTextField", Some("pw"), "Password", &[], None);
    secure.fingerprint.subrole = Some("AXSecureTextField".into());
    let candidates = vec![secure.clone()];
    assert!(recover_element(&secure.fingerprint, &candidates, true).is_none());
}
