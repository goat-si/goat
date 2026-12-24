use super::*;
use serde_json::json;

/// Five reads in a row of one window by the pinned driver, each compared with the one before. Recorded on
/// Linux through the embedded daemon; only the browser's name was replaced.
const RECORDED: &str = include_str!("testdata/tree_diff_0_79_2_goat_4.json");

fn recorded() -> Vec<Map<String, Value>> {
    serde_json::from_str(RECORDED).unwrap()
}

fn asked(base: &Map<String, Value>) -> Map<String, Value> {
    let request = json!({"pid": 1, "window_id": 2, PARAM: base["snapshot_id"]});
    request.as_object().unwrap().clone()
}

/// The tree's lines, counted.
fn lines(state: &Map<String, Value>) -> HashMap<String, i64> {
    let mut lines = HashMap::new();
    let tree = state["tree_markdown"].as_str().unwrap();
    for line in tree.lines().filter(|line| !line.is_empty()) {
        *lines.entry(line.to_owned()).or_default() += 1;
    }
    lines
}

fn ref_of(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("- [")?.split(']').next()
}

#[test]
fn recorded_differences_lead_from_one_tree_to_the_next() {
    let reads = recorded();
    let mut compared = 0;
    for pair in reads.windows(2) {
        let (before, mut after) = (&pair[0], pair[1].clone());
        let answer = after.clone();
        check(&asked(before), &mut after);
        assert_eq!(
            after, answer,
            "the host changes nothing about a good answer"
        );
        let Some(diff) = after.get(DIFF) else {
            assert_eq!(after[REASON], "max_chain_depth");
            continue;
        };
        compared += 1;
        // The base tree with every operation applied has exactly the lines of the new tree.
        let mut tree = lines(before);
        for op in diff["ops"].as_array().unwrap() {
            let depth = op["depth"].as_u64().unwrap() as usize;
            let line = format!("{}{}", "  ".repeat(depth), op["line"].as_str().unwrap());
            let gone = match op["op"].as_str().unwrap() {
                "add" => None,
                "remove" => Some(line.clone()),
                // An update replaces the line of the same element.
                "update" => tree
                    .keys()
                    .find(|l| ref_of(l).is_some() && ref_of(l) == ref_of(&line))
                    .cloned(),
                other => panic!("unknown operation {other}"),
            };
            if op["op"] != "add" {
                *tree
                    .get_mut(&gone.expect("the line was in the base tree"))
                    .unwrap() -= 1;
            }
            if op["op"] != "remove" {
                *tree.entry(line).or_default() += 1;
            }
        }
        tree.retain(|_, count| *count != 0);
        assert_eq!(tree, lines(&after));
    }
    assert_eq!(compared, 3);
}

#[test]
fn a_difference_that_does_not_fit_its_tree_is_taken_out() {
    let reads = recorded();
    let changed = reads
        .iter()
        .position(|r| {
            r.get(DIFF)
                .is_some_and(|d| d["ops"].as_array().unwrap().len() == 3)
        })
        .unwrap();
    let bad: [fn(&mut Map<String, Value>); 11] = [
        |s| s[DIFF]["base_snapshot_id"] = json!("s0"),
        |s| s[DIFF]["snapshot_id"] = json!("s0"),
        |s| s[DIFF]["chain_depth"] = json!(4),
        |s| s[DIFF]["chain_depth"] = json!(0),
        |s| s[DIFF]["unchanged_count"] = json!(36),
        |s| s[DIFF]["unchanged_count"] = json!(u64::MAX),
        |s| s[DIFF]["ops"][0]["line"] = json!("- [21] paragraph \"other\""),
        |s| s[DIFF]["ops"][0]["depth"] = json!(u64::MAX),
        |s| s[DIFF]["ops"][0]["op"] = json!("move"),
        // The same fields as a list.
        |s| {
            let keys = [
                "base_snapshot_id",
                "snapshot_id",
                "chain_depth",
                "unchanged_count",
                "ops",
            ];
            s[DIFF] = keys.iter().map(|key| s[DIFF][*key].clone()).collect();
        },
        |s| {
            s.remove("tree_markdown");
        },
    ];
    for change in bad {
        let mut state = reads[changed].clone();
        change(&mut state);
        let tree = state.get("tree_markdown").cloned();
        check(&asked(&reads[changed - 1]), &mut state);
        assert_eq!(state.get(DIFF), None);
        assert_eq!(state[REASON], UNVERIFIED);
        assert_eq!(
            state.get("tree_markdown").cloned(),
            tree,
            "the whole tree stays"
        );
    }
    // The readable form is written from the operations that were checked.
    let mut state = reads[changed].clone();
    let good = state[DIFF]["rendered"].clone();
    state[DIFF]["rendered"] = json!("+ something else");
    check(&asked(&reads[changed - 1]), &mut state);
    assert_eq!(state[DIFF]["rendered"], good);
    // Nobody asked for a difference.
    let mut state = reads[changed].clone();
    check(&Map::new(), &mut state);
    assert_eq!(state.get(DIFF), None);
}

#[test]
fn one_line_of_the_tree_answers_for_one_operation() {
    let state = |count: usize| {
        let ops = vec![json!({"op": "add", "depth": 1, "line": "- static = \"x\""}); 2];
        json!({"snapshot_id": "s2", "tree_markdown": "- [0] frame\n  - static = \"x\"\n",
            "diff": {"base_snapshot_id": "s1", "snapshot_id": "s2", "chain_depth": 1, "unchanged_count": count, "ops": ops}})
    };
    let mut twice = state(0).as_object().unwrap().clone();
    check(json!({PARAM: "s1"}).as_object().unwrap(), &mut twice);
    assert_eq!(twice[REASON], UNVERIFIED);
}
