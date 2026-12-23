//! The cases of packages/secret-redaction/test/evaluateGuardSinks.json, which the TypeScript guard runs too.

use super::is_blocked_cookie_evaluate_expression as blocked;

const CASES: &str =
    include_str!("../../../../../../packages/secret-redaction/test/evaluateGuardSinks.json");

fn cases(kind: &str) -> Vec<String> {
    let all: serde_json::Value = serde_json::from_str(CASES).expect("the case file is JSON");
    let list = all[kind].as_array().expect("a list of expressions");
    assert!(!list.is_empty());
    list.iter()
        .map(|expr| expr.as_str().expect("an expression").to_owned())
        .collect()
}

#[test]
fn indirect_ways_to_a_guarded_value_or_unchecked_code_are_refused() {
    let missed: Vec<String> = cases("blocked")
        .into_iter()
        .filter(|e| !blocked(e))
        .collect();
    assert_eq!(missed, Vec::<String>::new());
}

#[test]
fn ordinary_reflection_elements_html_and_methods_named_eval_stay_allowed() {
    let refused: Vec<String> = cases("allowed")
        .into_iter()
        .filter(|e| blocked(e))
        .collect();
    assert_eq!(refused, Vec::<String>::new());
}
