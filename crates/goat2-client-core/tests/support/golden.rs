//! Replays a sectioned JSON fixture. `packages/goat2-client` replays the shared ones too
//! (`src/testing/sharedGolden.test-utils.ts`). `expect` is the TypeScript answer; a case with `rustExpect` is a recorded difference, and `difference` says why.

use serde_json::Value;

pub type Rule = fn(&Value) -> Value;

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} is a string"))
}

/// Runs every case of every section through its rule, and reports all cases that answer something else at once.
pub fn replay(fixture: &str, rules: &[(&str, Rule)]) {
    let golden: Value = serde_json::from_str(fixture).expect("fixture");
    let sections = golden["sections"].as_object().expect("sections");
    let mut listed: Vec<&str> = sections.keys().map(String::as_str).collect();
    let mut known: Vec<&str> = rules.iter().map(|(section, _)| *section).collect();
    listed.sort_unstable();
    known.sort_unstable();
    assert_eq!(
        listed, known,
        "every section of the fixture has one Rust rule"
    );

    let mut failures = Vec::new();
    for (section, rule) in rules {
        let cases = sections[*section].as_array().expect("cases");
        assert!(!cases.is_empty(), "{section} has cases");
        for case in cases {
            let name = text(case, "name");
            let expected = match case.get("rustExpect") {
                None => &case["expect"],
                Some(recorded) => {
                    assert!(
                        !text(case, "difference").trim().is_empty(),
                        "{section} / {name}: a recorded difference needs a reason"
                    );
                    assert_ne!(
                        recorded, &case["expect"],
                        "{section} / {name}: both sides agree now, so drop rustExpect"
                    );
                    recorded
                }
            };
            let answer = rule(&case["input"]);
            if &answer != expected {
                failures.push(format!(
                    "{section} / {name}\n  input:    {}\n  expected: {expected}\n  rust:     {answer}",
                    case["input"]
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
