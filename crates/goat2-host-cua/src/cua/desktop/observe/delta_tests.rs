//! Tests of the node lists a delta read returns.

use serde_json::{Map, Value, json};

use super::*;

fn row(index: usize, role: &str, id: &str, name: &str, text: Option<&str>) -> DesktopRow {
    DesktopRow {
        index: Some(index),
        role: role.into(),
        name: name.into(),
        text: text.map(str::to_owned),
        id: (!id.is_empty()).then(|| id.to_owned()),
        driver_token: if id == "pw" {
            "secure".into()
        } else {
            format!("t{index}")
        },
        ..Default::default()
    }
}

fn base(id: &str, rows: &[DesktopRow], tree: Option<&str>) -> DeltaBase {
    DeltaBase::new(id, rows, tree, |token| {
        (token == "secure").then_some("AXSecureTextField")
    })
}

fn described(old: &DeltaBase, new: &DeltaBase, driver_diff: Option<(&str, bool)>) -> Value {
    let mut value = Map::new();
    describe(
        &mut value,
        &DeltaRead {
            base: Some(old),
            base_id: Some("o1"),
            current: Some(new),
            driver_diff,
            whole_bytes: 10_000,
        },
    );
    Value::Object(value)
}

#[test]
fn options_are_exact() {
    let ask = |v: Value| delta_only(false, v.as_object().unwrap()).map_err(|e| e.error.code);
    assert_eq!(
        ask(json!({"mode": "diff", "deltaOnly": true, "baseObservationId": "o1"})),
        Ok(true)
    );
    assert_eq!(
        ask(json!({"deltaOnly": true, "include_ocr": false})),
        Ok(true)
    );
    assert_eq!(ask(json!({"mode": "diff"})), Ok(false));
    for bad in [
        json!({"deltaOnly": false}),
        json!({"deltaOnly": "true"}),
        json!({"deltaOnly": null}),
        json!({"mode": "query", "deltaOnly": true}),
        json!({"mode": "full", "deltaOnly": true}),
        json!({"deltaOnly": true, "query": {"text": "a"}}),
        json!({"deltaOnly": true, "depth": 2}),
        json!({"deltaOnly": true, "within": 1}),
        json!({"deltaOnly": true, "after": 1}),
        json!({"deltaOnly": true, "interactiveOnly": true}),
        json!({"deltaOnly": true, "since": "s"}),
    ] {
        assert_eq!(ask(bad.clone()), Err("invalid_argument"), "{bad}");
    }
    assert!(delta_only(true, json!({"deltaOnly": true}).as_object().unwrap()).is_err());
}

#[test]
fn a_row_inserted_at_the_top_is_the_only_change() {
    let old: Vec<_> = (0..40)
        .map(|i| row(i, "AXButton", "", &format!("b{i}"), None))
        .collect();
    let mut new = vec![row(0, "AXStaticText", "", "New", None)];
    new.extend((0..40).map(|i| row(i + 1, "AXButton", "", &format!("b{i}"), None)));
    let out = described(
        &base("o1", &old, Some("")),
        &base("o2", &new, Some("")),
        None,
    );
    assert_eq!(
        out["nodeDelta"]["added"],
        json!([{"index": 0, "role": "AXStaticText", "name": "New"}])
    );
    assert_eq!(out["nodeDelta"]["changed"], json!([]));
    assert_eq!(out["nodeDelta"]["removed"], json!([]));
    assert_eq!(out["renumbered"], true);
    assert_eq!(out["unchanged"], false);
}

#[test]
fn rows_pair_by_id_then_name_then_place() {
    let old = [
        row(0, "AXWindow", "", "W", None),
        row(1, "AXTextField", "title", "Title", Some("a")),
        row(2, "AXCheckBox", "", "Wrap", None),
        row(3, "AXStaticText", "", "1 of 9", None),
        row(4, "AXButton", "", "Gone", None),
    ];
    let new = [
        row(0, "AXWindow", "", "W", None),
        row(1, "AXTextField", "title", "Renamed", Some("b")),
        DesktopRow {
            selected: Some(true),
            ..row(2, "AXCheckBox", "", "Wrap", None)
        },
        row(3, "AXStaticText", "", "2 of 9", None),
        row(4, "AXLink", "", "Here", None),
    ];
    let out = described(
        &base("o1", &old, Some("")),
        &base("o2", &new, Some("")),
        None,
    );
    let changed: Vec<_> = out["nodeDelta"]["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["index"].clone())
        .collect();
    assert_eq!(changed, [json!(1), json!(2)]);
    // Unequal roles stay apart: nothing is called a change of something it is not.
    assert_eq!(out["nodeDelta"]["removed"], json!([3, 4]));
    assert_eq!(out["nodeDelta"]["added"].as_array().unwrap().len(), 2);
    let relabelled = [
        old[0].clone(),
        old[1].clone(),
        old[2].clone(),
        row(3, "AXStaticText", "", "2 of 9", None),
        old[4].clone(),
    ];
    let out = described(
        &base("o1", &old, Some("")),
        &base("o2", &relabelled, Some("")),
        None,
    );
    assert_eq!(
        out["nodeDelta"],
        json!({"added": [], "changed": [{"index": 3, "role": "AXStaticText", "name": "2 of 9"}], "removed": []})
    );
}

#[test]
fn unchanged_needs_equal_rows_and_equal_text() {
    let rows = [row(0, "AXWindow", "", "W", None)];
    let tree = "- [0] AXWindow \"W\"\n  - AXStaticText \"Saved\"";
    let old = base("o1", &rows, Some(tree));
    assert_eq!(
        described(&old, &base("o2", &rows, Some(tree)), None)["unchanged"],
        true
    );
    // Text without a number is in no element list, so the rows alone would call this unchanged.
    let edited = tree.replace("Saved", "Edited");
    let out = described(&old, &base("o2", &rows, Some(&edited)), None);
    assert_eq!(out["unchanged"], false);
    assert_eq!(
        out["otherChanges"],
        "+ - AXStaticText \"Edited\"\n- - AXStaticText \"Saved\""
    );
    let out = described(
        &old,
        &base("o2", &rows, None),
        Some(("~ AXStaticText \"Edited\"\n~ [0] AXWindow \"W\"", false)),
    );
    assert_eq!(out["unchanged"], false);
    assert_eq!(out["otherChanges"], "~ AXStaticText \"Edited\"");
    assert_eq!(
        described(&old, &base("o2", &rows, None), Some(("", true)))["unchanged"],
        true
    );
    // A base without its text cannot prove anything.
    let blind = base("o1", &rows, None);
    assert_eq!(
        described(&blind, &base("o2", &rows, Some(tree)), None)["unchanged"],
        false
    );
    let moved = [DesktopRow {
        focused: Some(true),
        ..rows[0].clone()
    }];
    assert_eq!(
        described(&old, &base("o2", &moved, Some(tree)), None)["nodeDelta"]["changed"][0]["focused"],
        true
    );
}

#[test]
fn secure_fields_give_no_text_and_large_changes_no_list() {
    let old = [row(9, "AXTextField", "pw", "Password", Some("hunter2"))];
    let new = [DesktopRow {
        focused: Some(true),
        ..row(9, "AXTextField", "pw", "Password", Some("hunter3"))
    }];
    let out = described(
        &base("o1", &old, Some("")),
        &base("o2", &new, Some("")),
        None,
    );
    assert_eq!(
        out["nodeDelta"]["changed"],
        json!([{"index": 9, "role": "AXTextField", "focused": true, "secure": true}])
    );
    assert!(!out.to_string().contains("hunter"));
    let many = |tag: &str| {
        (0..400)
            .map(|i| row(i, "AXButton", "", &format!("{tag}{i}"), None))
            .collect::<Vec<_>>()
    };
    let out = described(
        &base("o1", &many("a"), Some("")),
        &base("o2", &many("b"), Some("")),
        None,
    );
    assert!(out.get("nodeDelta").is_none());
    assert_eq!(out["resetReason"], "full read: most rows changed");
    let other = described(
        &base("o0", &old, Some("")),
        &base("o2", &new, Some("")),
        None,
    );
    assert_eq!(
        other["resetReason"],
        "full read: no earlier whole read to compare with"
    );
}
