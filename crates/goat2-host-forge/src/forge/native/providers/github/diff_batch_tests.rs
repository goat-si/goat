use super::super::super::testkit;
use super::*;
use crate::forge::native::replay::Exchange;

const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";
const MOVED: &str = "3333333333333333333333333333333333333333";

fn refs(head: &str) -> Exchange {
    Exchange::new("GET", "/repos/acme/web/pulls/7", 200)
        .json(json!({"base": {"sha": BASE}, "head": {"sha": head}}))
}

fn listing(page: u32, rows: Value) -> Exchange {
    let path = format!("/repos/acme/web/pulls/7/files?per_page=100&page={page}");
    Exchange::new("GET", &path, 200).json(rows)
}

fn row(name: &str, patch: &str) -> Value {
    json!({"filename": name, "status": "modified", "additions": 1, "deletions": 0, "patch": patch})
}

async fn batch(extra: Value, exchanges: Vec<Exchange>) -> Result<Value, ForgeError> {
    let mut params =
        json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web", "number": 7});
    for (key, value) in extra.as_object().unwrap() {
        params[key] = value.clone();
    }
    testkit::exchange("pr.diff_batch", params, exchanges).await
}

fn at(page: u32) -> String {
    Position {
        page,
        base: BASE.into(),
        head: HEAD.into(),
    }
    .encode()
    .unwrap()
}

#[tokio::test]
async fn a_huge_patch_is_left_out_and_the_rest_comes_along() {
    let huge = format!("@@ -0,0 +1 @@\n+{}", "x".repeat(3 * 1024 * 1024));
    let rows = json!([
        row("small.rs", "@@ -1 +1,2 @@\n a\n+b"),
        row("huge.json", &huge),
        {"filename": "image.png", "status": "added", "additions": 0, "deletions": 0},
        {"filename": "new name.rs", "previous_filename": "old.rs", "status": "renamed", "additions": 0, "deletions": 0},
        {"filename": "withheld.lock", "status": "modified", "additions": 90000, "deletions": 4},
        {"filename": 7},
    ]);
    let value = batch(json!({}), vec![refs(HEAD), listing(1, rows), refs(HEAD)])
        .await
        .unwrap();
    let files: Vec<(&str, &str, bool)> = value["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap(),
                f["changeType"].as_str().unwrap(),
                f["patchDeferred"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            ("small.rs", "change", false),
            ("huge.json", "change", true),
            ("image.png", "new", false),
            ("new name.rs", "rename-pure", false),
            ("withheld.lock", "change", true),
        ]
    );
    assert_eq!(value["files"][3]["previousPath"], "old.rs");
    let patch = value["patch"].as_str().unwrap();
    assert!(patch.contains("+b") && !patch.contains("huge.json") && !patch.contains("withheld"));
    // The row without a name is not listed, so the list is not complete.
    assert_eq!(value["truncated"], true);
    assert_eq!(value["patchesDeferred"], true);
    assert_eq!(value["revision"], json!({"baseSha": BASE, "headSha": HEAD}));
    assert_eq!(value["nextCursor"], Value::Null);
    serde_json::from_value::<goat2_contracts::PullRequestDiffResult>(value).unwrap();
}

#[tokio::test]
async fn many_small_patches_stay_within_the_page_budget() {
    let patch = format!("@@ -0,0 +1 @@\n+{}", "x".repeat(40 * 1024));
    let rows: Vec<Value> = (0..100).map(|n| row(&format!("f{n}"), &patch)).collect();
    let value = batch(
        json!({}),
        vec![refs(HEAD), listing(1, json!(rows)), refs(HEAD)],
    )
    .await
    .unwrap();
    assert!(value["patch"].as_str().unwrap().len() <= INLINE_PAGE);
    assert_eq!(value["files"].as_array().unwrap().len(), 100);
    let next = value["nextCursor"].as_str().unwrap().to_owned();
    let last = batch(
        json!({"cursor": next}),
        vec![refs(HEAD), listing(2, json!([row("z", "@@")])), refs(HEAD)],
    )
    .await
    .unwrap();
    assert_eq!(
        (&last["nextCursor"], &last["patchesDeferred"]),
        (&Value::Null, &json!(false))
    );
    assert!(last.get("patchesCursor").is_none());
}

#[tokio::test]
async fn left_out_patches_are_read_together_from_their_page() {
    let big = format!("@@ -0,0 +1 @@\n+{}", "y".repeat(400 * 1024));
    let rows = json!([row("a", &big), row("b", &big), row("c", &big),
        {"filename": "withheld", "status": "modified", "additions": 9, "deletions": 1}]);
    let listed = batch(
        json!({}),
        vec![refs(HEAD), listing(1, rows.clone()), refs(HEAD)],
    )
    .await
    .unwrap();
    let cursor = listed["patchesCursor"].clone();
    let read = |paths: Value| {
        let input = json!({"cursor": cursor, "paths": paths});
        batch(
            input,
            vec![refs(HEAD), listing(1, rows.clone()), refs(HEAD)],
        )
    };
    let two = read(json!(["b", "a"])).await.unwrap();
    assert_eq!(
        two["patch"].as_str().unwrap().matches("diff --git").count(),
        2
    );
    assert_eq!(two["truncated"], false);
    assert!(two.get("omittedFileStats").is_none());
    // Three are more than one answer holds: the third is named, not lost.
    let three = read(json!(["a", "b", "c", "withheld"])).await.unwrap();
    assert_eq!(
        three["patch"]
            .as_str()
            .unwrap()
            .matches("diff --git")
            .count(),
        2
    );
    let omitted: Vec<&str> = three["omittedFileStats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(omitted, ["c", "withheld"]);
    assert_eq!(three["truncated"], true);
    assert_eq!(
        read(json!(["a", "nope"])).await.unwrap_err(),
        ForgeError::BadRequest
    );
}

#[tokio::test]
async fn a_pull_request_that_moved_is_never_mixed() {
    let rows = json!([row("a", "@@")]);
    let during = batch(json!({}), vec![refs(HEAD), listing(1, rows), refs(MOVED)]).await;
    assert_eq!(during.unwrap_err(), ForgeError::Invalidated);
    let new_base = || {
        Exchange::new("GET", "/repos/acme/web/pulls/7", 200)
            .json(json!({"base": {"sha": MOVED}, "head": {"sha": HEAD}}))
    };
    let rows = json!([row("a", "@@")]);
    let during = batch(json!({}), vec![refs(HEAD), listing(1, rows), new_base()]).await;
    assert_eq!(during.unwrap_err(), ForgeError::Invalidated);
    let later = batch(json!({"cursor": at(2)}), vec![new_base()]).await;
    assert_eq!(later.unwrap_err(), ForgeError::Invalidated);
    for extra in [
        json!({"cursor": at(2)}),
        json!({"cursor": at(1), "paths": ["a"]}),
    ] {
        assert_eq!(
            batch(extra, vec![refs(MOVED)]).await.unwrap_err(),
            ForgeError::Invalidated
        );
    }
}

#[tokio::test]
async fn cursors_of_other_reads_are_refused_without_a_request() {
    for cursor in [
        "2".to_owned(),
        "goat2-diff-v1:e30".to_owned(),
        format!("{CURSOR}e30"),
        at(0),
        at(31),
        String::new(),
    ] {
        let read = batch(json!({"cursor": cursor}), Vec::new()).await;
        assert_eq!(read.unwrap_err(), ForgeError::BadRequest, "{cursor}");
    }
}

#[tokio::test]
async fn sign_in_problems_keep_their_own_error() {
    for (status, error) in [
        (401, ForgeError::Unauthenticated),
        (403, ForgeError::Forbidden),
        (404, ForgeError::NotFound),
    ] {
        let refused =
            Exchange::new("GET", "/repos/acme/web/pulls/7", status).json(json!({"message": "no"}));
        assert_eq!(
            batch(json!({}), vec![refused]).await.unwrap_err(),
            error,
            "{status}"
        );
    }
}

/// The CLI masks what looks like a card number, so commit ids never stand in a cursor as they are.
#[test]
fn a_cursor_survives_output_redaction() {
    for base in [
        "4111111111111111111111111111111111111111",
        "b9db6196710516964c435555555555554444aaaa",
    ] {
        let cursor = Position {
            page: 3,
            base: base.into(),
            head: HEAD.into(),
        }
        .encode()
        .unwrap();
        assert_eq!(goat2_secret_redaction::redact_text(&cursor), cursor);
        assert_eq!(Position::decode(&cursor).unwrap().base, base);
    }
}
