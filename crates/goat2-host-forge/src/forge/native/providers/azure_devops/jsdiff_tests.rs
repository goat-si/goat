//! The native diff renderer against the real v1 `azureDevOpsFilePatch` (jsdiff 8.0.3) on a generated
//! corpus (`tests/fixtures/forge-contract/azure-devops-diff/`).

use serde_json::Value;

use super::super::diff::{FileTexts, file_patch};
use super::super::json::Change;
use super::*;

#[test]
fn file_patches_match_the_helper_corpus() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/forge-contract/azure-devops-diff/file-patch-corpus.json");
    let corpus: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(corpus.len() >= 400);
    let mut failures = Vec::new();
    for (index, case) in corpus.iter().enumerate() {
        let kind: &'static str = match case["change"]["changeKind"].as_str().unwrap() {
            "new" => "new",
            "deleted" => "deleted",
            "rename-pure" => "rename-pure",
            "rename-changed" => "rename-changed",
            _ => "change",
        };
        let change = Change {
            path: case["change"]["path"].as_str().unwrap().to_owned(),
            old_path: case["change"]["oldPath"].as_str().unwrap().to_owned(),
            kind,
            object_id: None,
            original_object_id: None,
        };
        let texts = FileTexts {
            old_contents: case["texts"]["oldContents"].as_str().unwrap().to_owned(),
            new_contents: case["texts"]["newContents"].as_str().unwrap().to_owned(),
            binary: case["texts"]["binary"].as_bool().unwrap(),
        };
        let patch = file_patch(&change, &texts);
        let expected = &case["patch"];
        if patch.section != expected["section"].as_str().unwrap()
            || patch.truncated != expected["truncated"].as_bool().unwrap()
            || patch.abandoned != expected["abandoned"].as_bool().unwrap()
            || patch.edits as u64 != expected["edits"].as_u64().unwrap()
        {
            failures.push(format!("case {index}: native {patch:?} helper {expected}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn identical_texts_have_no_hunks_and_limits_abandon() {
    assert_eq!(
        structured_patch(
            "a\nb\n",
            "a\nb\n",
            3,
            2000,
            std::time::Duration::from_secs(2)
        ),
        Some(Vec::new())
    );
    let old = "a\n".repeat(50);
    let new = "b\n".repeat(50);
    assert_eq!(
        structured_patch(&old, &new, 3, 10, std::time::Duration::from_secs(2)),
        None
    );
}
