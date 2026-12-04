//! Guard: a person's XDG git ignore and attributes files (`$XDG_CONFIG_HOME/git/ignore`,
//! `~/.config/git/ignore`, the defaults of `core.excludesFile` / `core.attributesFile`) never reach test
//! git. They are read even with `GIT_CONFIG_GLOBAL` set, so a Mac whose global ignore lists `*.png` made
//! `goat2-host-checkpoint` `rebuilt_turn_index_caches_binary_and_empty_file_stats` fail there (macmini,
//! 2026-12-04): the checkpoint left the ignored `image.png` out, as it should for that person.
#![cfg(unix)]

use std::process::Command;

fn run(cmd: &mut Command) -> std::process::Output {
    cmd.output().expect("git")
}

#[test]
fn the_users_xdg_git_ignore_and_attributes_do_not_reach_test_git() {
    let dir = tempfile::tempdir().unwrap();
    let xdg = dir.path().join("xdg");
    std::fs::create_dir_all(xdg.join("git")).unwrap();
    std::fs::write(xdg.join("git").join("ignore"), "*.png\n").unwrap();
    std::fs::write(xdg.join("git").join("attributes"), "*.txt binary\n").unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(
        run(goat2_host_testkit::git()
            .args(["init", "-q"])
            .current_dir(&repo))
        .status
        .success()
    );
    std::fs::write(repo.join("image.png"), b"\0png\0").unwrap();

    // Control: plain git with only the global config isolated still reads the XDG files.
    let control = run(Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("XDG_CONFIG_HOME", &xdg)
        .args(["check-ignore", "-q", "image.png"])
        .current_dir(&repo));
    assert_eq!(
        control.status.code(),
        Some(0),
        "the control must see the ignore"
    );

    for (what, mut cmd) in [
        ("testkit git()", goat2_host_testkit::git()),
        // What product code under test starts: plain git after the pre-main isolation.
        ("plain git", Command::new("git")),
    ] {
        let ignored = run(cmd
            .env("XDG_CONFIG_HOME", &xdg)
            .args(["check-ignore", "-q", "image.png"])
            .current_dir(&repo));
        assert_eq!(
            ignored.status.code(),
            Some(1),
            "{what}: the person's XDG ignore reached test git"
        );
    }
    let attrs = run(goat2_host_testkit::git()
        .env("XDG_CONFIG_HOME", &xdg)
        .args(["check-attr", "binary", "--", "a.txt"])
        .current_dir(&repo));
    assert_eq!(
        String::from_utf8_lossy(&attrs.stdout).trim(),
        "a.txt: binary: unspecified",
        "the person's XDG attributes reached test git"
    );
}
