use super::upstream_tests::{repo, run};
use super::*;

#[tokio::test]
async fn shared_base_selects_own_branch() {
    let (_dir, _, work) = repo();
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    let d = push::destination(&Git::default(), &work, "feat/x", true)
        .await
        .unwrap();
    assert_eq!(d.remote, "origin");
    assert_eq!(d.branch, "feat/x");
    assert!(d.publishes);
    assert!(d.push_remote.is_none());
    assert_eq!(d.upstream.unwrap().branch, "main");
}

#[tokio::test]
async fn branch_push_remote_overrides_default() {
    let (_dir, bare, work) = repo();
    run(&work, &["remote", "add", "fork", bare.to_str().unwrap()]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["config", "remote.pushDefault", "origin"]);
    run(&work, &["config", "branch.feat/x.pushRemote", "fork"]);
    let d = push::destination(&Git::default(), &work, "feat/x", false)
        .await
        .unwrap();
    assert_eq!(d.remote, "fork");
}

#[tokio::test]
async fn push_default_selects_remote() {
    let (_dir, bare, work) = repo();
    run(&work, &["remote", "add", "fork", bare.to_str().unwrap()]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["config", "remote.pushDefault", "fork"]);
    let d = push::destination(&Git::default(), &work, "feat/x", false)
        .await
        .unwrap();
    assert_eq!(d.remote, "fork");
}

#[tokio::test]
async fn local_tracking_publishes_own_branch() {
    let (_dir, _, work) = repo();
    run(&work, &["checkout", "-b", "feat/x", "--track", "main"]);
    let d = push::destination(&Git::default(), &work, "feat/x", true)
        .await
        .unwrap();
    assert_eq!(d.remote, "origin");
    assert_eq!(d.branch, "feat/x");
    assert_eq!(d.upstream.unwrap().remote, ".");
}
