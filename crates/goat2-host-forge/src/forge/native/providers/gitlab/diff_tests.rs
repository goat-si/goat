//! Contract replays for GitLab diff and file contents.
use super::testkit;

#[tokio::test]
async fn diff_and_contents_contracts() {
    let names: Vec<_> = testkit::fixture_names()
        .into_iter()
        .filter(|name| {
            (name.starts_with("diff-") || name.starts_with("contents-"))
                && !name.ends_with("-needs-timeline")
        })
        .collect();
    assert!(!names.is_empty());
    for name in names {
        testkit::run(&name)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

#[tokio::test]
async fn scoped_commits_need_timeline() {
    for name in [
        "diff-commit-needs-timeline",
        "contents-commit-needs-timeline",
    ] {
        testkit::run(name)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}
