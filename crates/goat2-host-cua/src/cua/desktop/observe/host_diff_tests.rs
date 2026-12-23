use super::*;

fn row(index: usize, role: &str, name: &str) -> DesktopRow {
    DesktopRow {
        role: role.into(),
        name: name.into(),
        index: Some(index),
        ..DesktopRow::default()
    }
}

/// A window with one button per name, numbered in order.
fn tree(names: &[&str]) -> (String, Vec<DesktopRow>) {
    let mut text = "- [0] AXWindow \"Notes\"".to_owned();
    let mut rows = vec![row(0, "AXWindow", "Notes")];
    for (at, name) in names.iter().enumerate() {
        text.push_str(&format!("\n  - [{}] AXButton \"{name}\"", at + 1));
        rows.push(row(at + 1, "AXButton", name));
    }
    (text, rows)
}

fn read((text, rows): &(String, Vec<DesktopRow>)) -> TreeRows {
    tree_rows(text, rows).expect("numbered rows")
}

/// What an agent holds after reading the diff over the tree it was shown.
fn applied(base: &TreeRows, diff: &HostDiff) -> Vec<(usize, String)> {
    let mut held: BTreeMap<usize, String> = base
        .rows
        .iter()
        .map(|(n, r)| (*n, r.body.clone()))
        .collect();
    for line in diff.text.split('\n') {
        let Some((sign, rest)) = line.split_once(" [") else {
            continue;
        };
        let Some((index, body)) = rest.split_once("] ") else {
            continue;
        };
        let index = index.parse().expect("number");
        match sign {
            "+" | "~" => held.insert(index, body.to_owned()),
            "-" => held.remove(&index),
            _ => None,
        };
    }
    held.into_iter().collect()
}

const MANY: [&str; 12] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L"];

#[test]
fn the_diff_over_the_shown_tree_gives_the_current_tree() {
    let base = read(&tree(&MANY));
    let mut renamed = MANY;
    renamed[4] = "Renamed";
    let mut longer = MANY.to_vec();
    longer.push("M");
    let mut inserted_late = MANY.to_vec();
    inserted_late.insert(10, "New");
    let shorter = &MANY[..10];
    // Two rows with one name: only the number tells which one changed.
    let mut twins = MANY;
    twins[7] = "A";
    for (names, counts) in [
        (renamed.to_vec(), (0, 1, 0)),
        (longer, (1, 0, 0)),
        (inserted_late, (1, 2, 0)),
        (shorter.to_vec(), (0, 0, 2)),
        (twins.to_vec(), (0, 1, 0)),
        (MANY.to_vec(), (0, 0, 0)),
    ] {
        let current = tree(&names);
        let rows = read(&current);
        let diff = compare(&base, &rows, current.0.len()).expect("a diff");
        assert_eq!(
            (diff.added, diff.changed, diff.removed),
            counts,
            "{names:?}"
        );
        let wanted: Vec<(usize, String)> = rows
            .rows
            .iter()
            .map(|(n, r)| (*n, r.body.clone()))
            .collect();
        assert_eq!(applied(&base, &diff), wanted, "{names:?}");
    }
}

#[test]
fn a_row_inserted_at_the_top_reads_whole() {
    let base = read(&tree(&MANY));
    let mut names = MANY.to_vec();
    names.insert(0, "First");
    let current = tree(&names);
    assert_eq!(
        compare(&base, &read(&current), current.0.len()),
        Err("most rows changed")
    );
}

#[test]
fn a_row_that_moved_under_another_reads_whole() {
    let shown = tree(&MANY);
    let moved = (shown.0.replace("  - [5] ", "    - [5] "), shown.1.clone());
    assert_eq!(
        compare(&read(&shown), &read(&moved), moved.0.len()),
        Err("rows moved in the tree")
    );
}

#[test]
fn focus_selection_and_shortened_text_are_changes() {
    let base = tree(&MANY);
    let mut focused = base.clone();
    focused.1[3].focused = Some(true);
    let diff = compare(&read(&base), &read(&focused), base.0.len()).expect("a diff");
    assert_eq!(diff.text, "focused element is [3]");
    assert_eq!((diff.added, diff.changed, diff.removed), (0, 0, 0));

    let mut text = base.clone();
    text.1[2].text = Some("the end of a long text".into());
    let diff = compare(&read(&base), &read(&text), base.0.len()).expect("a diff");
    assert_eq!(
        diff.text,
        "~ [2] AXButton \"B\" (changed in a part this line leaves out)"
    );
}

#[test]
fn trees_whose_rows_cannot_be_told_apart_are_not_compared() {
    let rows = [row(0, "AXWindow", "Notes")];
    assert_eq!(tree_rows("", &rows), None);
    assert_eq!(tree_rows("no number here", &rows), None);
    assert_eq!(tree_rows("- [1] A\n- [1] B", &rows), None);
    assert_eq!(tree_rows("- [2] A\n- [1] B", &rows), None);
    // A line without a number belongs to the row above it.
    let read = tree_rows("- [0] AXWindow\n  second line", &rows).expect("rows");
    assert_eq!(read.rows[&0].body, "AXWindow\n  second line");
}

#[test]
fn a_tree_counts_as_shown_only_when_its_whole_text_came_back() {
    let (text, rows) = tree(&MANY);
    let mut shown = ShownTree {
        observation_id: "o".into(),
        snapshot_id: None,
        rows: read(&(text.clone(), rows)),
        text: text.clone(),
        shown: false,
    };
    for value in [
        Value::Null,
        json!({"text": &text[..text.len() / 2]}),
        json!(["clicked", 3]),
    ] {
        shown.note_shown(&value);
        assert!(!shown.shown, "{value}");
    }
    shown.note_shown(&json!([{"text": format!("before\n{text}")}]));
    assert!(shown.shown);
}
