use goat2_contracts::{
    ProjectSearchContentsInput, ProjectSearchEntriesInput, ProjectSearchEntriesResult,
};
use serde_json::json;
#[test]
fn search_inputs_are_normalized_closed_and_bounded() {
    let parsed: ProjectSearchEntriesInput =
        serde_json::from_value(json!({"cwd":" /repo ","query":" hi ","limit":200})).unwrap();
    assert_eq!(
        serde_json::to_value(parsed).unwrap(),
        json!({"cwd":"/repo","query":"hi","limit":200})
    );
    for value in [
        json!({"cwd":"/repo","query":"x","limit":201}),
        json!({"cwd":"/repo","query":"x","limit":1,"bad":"SENTINEL"}),
        json!({"cwd":"/repo","query":"x","limit":1,"kind":null}),
    ] {
        let e = serde_json::from_value::<ProjectSearchEntriesInput>(value)
            .unwrap_err()
            .to_string();
        assert!(!e.contains("SENTINEL"));
    }
    let v = json!({"cwd":" /repo ","query":" x ","limit":500,"caseSensitive":false,"wholeWord":false,"useRegex":false});
    let parsed: ProjectSearchContentsInput = serde_json::from_value(v).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap()["query"], " x ");
    let r: ProjectSearchEntriesResult =
        serde_json::from_value(json!({"entries":[{"path":"a","kind":"future"}],"truncated":false}))
            .unwrap();
    assert_eq!(
        serde_json::to_value(r).unwrap()["entries"][0]["kind"],
        "future"
    );
}
#[test]
fn content_match_requires_positive_line() {
    assert!(
        serde_json::from_value::<goat2_contracts::ProjectContentMatch>(
            json!({"path":"a","lineNumber":0,"lineContent":"x","matchRanges":[]})
        )
        .is_err()
    );
}
