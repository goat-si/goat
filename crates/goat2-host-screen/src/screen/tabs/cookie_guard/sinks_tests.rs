//! The cases of evaluateGuardSinks.json and evaluateGuardPatterns.json in packages/secret-redaction/test, which the
//! TypeScript guard runs too.

use super::is_blocked_cookie_evaluate_expression as blocked;

const CASES: [&str; 2] = [
    include_str!("../../../../../../packages/secret-redaction/test/evaluateGuardSinks.json"),
    include_str!("../../../../../../packages/secret-redaction/test/evaluateGuardPatterns.json"),
];

/// The expressions of one list that the guard does not judge as expected.
fn misjudged(kind: &str, expected: bool) -> Vec<String> {
    let lists = CASES.map(|file| {
        let mut all: serde_json::Value = serde_json::from_str(file).expect("the file is JSON");
        let list: Vec<String> = serde_json::from_value(all[kind].take()).expect("expressions");
        assert!(!list.is_empty());
        list
    });
    let wrong = |expr: &String| blocked(expr) != expected;
    lists.into_iter().flatten().filter(wrong).collect()
}

#[test]
fn indirect_ways_to_a_guarded_value_or_unchecked_code_are_refused() {
    assert_eq!(misjudged("blocked", true), Vec::<String>::new());
}

#[test]
fn ordinary_reflection_elements_html_and_methods_named_eval_stay_allowed() {
    assert_eq!(misjudged("allowed", false), Vec::<String>::new());
}
