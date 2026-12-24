//! The checkout's config writes while another git holds `.git/config.lock`.

use super::*;
use crate::forge::git_actions::git_config::testing::LockedConfig;

const KEY: &str = "branch.topic.remote";

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    dir
}

#[tokio::test]
async fn adding_and_removing_a_key_wait_out_the_lock() {
    let dir = repo();
    let locked = LockedConfig::new(dir.path(), 2);
    add_config(&locked.git, dir.path(), KEY, "origin")
        .await
        .unwrap();
    assert_eq!(git(dir.path(), &["config", "--get-all", KEY]), "origin\n");

    let locked = LockedConfig::new(dir.path(), 2);
    assert!(unset_owned_value(&locked.git, dir.path(), KEY, "origin").await);
    assert_eq!(locked.writes(), 3);
    assert_eq!(git(dir.path(), &["config", "--get-all", KEY]), "");
}

#[tokio::test]
async fn a_key_the_lock_holder_wrote_is_not_added_twice() {
    let dir = repo();
    let locked = LockedConfig::new(dir.path(), 100);
    let config = dir.path().join(".git/config");
    let before = std::fs::read_to_string(&config).unwrap();
    // The holder's result becomes visible after the first refused write.
    let holder = async {
        while locked.writes() == 0 {
            tokio::task::yield_now().await;
        }
        std::fs::write(
            &config,
            format!("{before}[branch \"topic\"]\n\tremote = other\n"),
        )
        .unwrap();
    };
    let (added, ()) = tokio::join!(add_config(&locked.git, dir.path(), KEY, "origin"), holder);
    assert!(added.is_err());
    assert_eq!(locked.writes(), 1);
    assert_eq!(git(dir.path(), &["config", "--get-all", KEY]), "other\n");
}
