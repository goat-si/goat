//! Windows: what the Files tab's git reads leave running, and the paths they give git.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::ProcessTree;
use goat2_host_testkit::held_git::HeldGit;

use super::git_status::git_status;
use super::ignore_rules::{ReadFailure, finish_read};

fn start(held: &HeldGit) -> (std::process::Child, ProcessTree) {
    let mut git = Command::new("git");
    git.args(held.args())
        .current_dir(held.dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ProcessTree::spawn_std(&mut git, |git| git.spawn()).unwrap()
}

#[test]
fn a_read_past_its_limit_returns_and_ends_the_real_git() {
    let held = HeldGit::waiting();
    let (git, tree) = start(&held);
    let pid = held.started();
    let began = Instant::now();
    let read = finish_read(git, &tree, None, Duration::from_millis(200));
    assert_eq!(read, Err(ReadFailure::TimedOut));
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "the limit did not hold"
    );
    assert!(held.ends(pid), "git's process outlived the read");
}

#[test]
fn a_process_holding_the_output_does_not_hold_the_read() {
    let held = HeldGit::leaving(true);
    let (git, tree) = start(&held);
    held.started();
    let began = Instant::now();
    let read = finish_read(git, &tree, None, Duration::from_secs(30));
    assert_eq!(read, Ok((0, Vec::new())));
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "the read waited for it"
    );
}

#[test]
fn a_share_folds_to_one_name_with_and_without_the_verbatim_prefix() {
    let folded = |path: &str| super::file_io::fold_non_unix_path(Path::new(path));
    assert_eq!(
        folded("\\\\?\\UNC\\Srv\\Share\\data\\"),
        folded(r"\\srv\share\Data")
    );
    assert_eq!(folded(r"\\?\C:\Data"), folded(r"c:\data"));
    assert_ne!(folded(r"\\?\UNC\srv\share"), folded(r"\\srv\share2"));
}

#[test]
fn status_reads_an_excludes_file_named_relative_to_the_checkout() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let git = goat2_host_testkit::git()
            .args(args)
            .current_dir(repo.path())
            .status()
            .unwrap();
        assert!(git.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["config", "core.excludesFile", "rules"]);
    std::fs::write(repo.path().join("rules"), "rules\n*.skip\n").unwrap();
    std::fs::write(repo.path().join("a.skip"), "").unwrap();
    std::fs::write(repo.path().join("new"), "").unwrap();
    let list = git_status(repo.path().to_str().unwrap()).unwrap();
    let paths: Vec<_> = list.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["new"]);
}
