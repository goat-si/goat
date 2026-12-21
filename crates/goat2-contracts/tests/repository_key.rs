//! Lane goat2_remote_workspace_identity: ThreadCard.repositoryKey, the repository grouping key the owning host serves
//! in memory so another machine can put the thread under its own project (v1 repositoryGroupingKeyOf).
use goat2_contracts::*;

fn example() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/thread_card/example.json")).unwrap()
}

/// Absent reads as none and writes no key, so cards from older hosts and today's bytes are unchanged.
#[test]
fn a_card_without_a_repository_key_reads_and_writes_none() {
    let card: ThreadCard = serde_json::from_value(example()).unwrap();
    assert!(card.repository_key.is_none());
    assert!(
        !serde_json::to_string(&card)
            .unwrap()
            .contains("repositoryKey")
    );
}

/// A served key round-trips as a plain string; null is invalid (absent-only).
#[test]
fn a_repository_key_round_trips_and_null_is_refused() {
    let mut value = example();
    value["repositoryKey"] = "github.com/goat-si/goat".into();
    let card: ThreadCard = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        card.repository_key.as_deref(),
        Some("github.com/goat-si/goat")
    );
    assert_eq!(
        serde_json::to_value(&card).unwrap()["repositoryKey"],
        "github.com/goat-si/goat"
    );
    value["repositoryKey"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<ThreadCard>(value).is_err());
}

/// `rootCommitSha` is absent-only and must be a lowercase 40-char hex commit SHA.
#[test]
fn root_commit_sha_round_trips_and_rejects_null_or_malformed_values() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let mut value = example();
    value["rootCommitSha"] = sha.into();
    let card: ThreadCard = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(card.root_commit_sha.as_deref(), Some(sha));
    assert_eq!(serde_json::to_value(&card).unwrap()["rootCommitSha"], sha);

    for bad in [
        serde_json::Value::Null,
        "".into(),
        "0123456789abcdef".into(),
        "0123456789ABCDEF0123456789abcdef01234567".into(),
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz".into(),
    ] {
        let mut invalid = example();
        invalid["rootCommitSha"] = bad;
        assert!(serde_json::from_value::<ThreadCard>(invalid).is_err());
    }
}

/// The key a card carries is the one the sidebar groups projects by: origin.canonicalKey ?? canonicalKey.
#[test]
fn the_grouping_key_prefers_the_origin_key() {
    let identity = |origin: Option<&str>| -> RepositoryIdentity {
        let mut value = serde_json::json!({
            "canonicalKey": "github.com/fork/goat",
            "locator": { "source": "git-remote", "remoteName": "origin", "remoteUrl": "https://github.com/fork/goat.git" },
        });
        if let Some(origin) = origin {
            value["origin"] = serde_json::json!({ "canonicalKey": origin });
        }
        serde_json::from_value(value).unwrap()
    };
    assert_eq!(identity(None).grouping_key(), "github.com/fork/goat");
    assert_eq!(
        identity(Some("github.com/goat-si/goat")).grouping_key(),
        "github.com/goat-si/goat"
    );
}
