//! Guard: test git runs never use the user's global git config (goat2_test_git_isolation, 2026-12-04).
//!
//! A user's global config that signs every commit with an SSH key literal makes git write
//! `.git_signing_key_tmp*` (and `.git_signing_buffer_tmp*`) into TMPDIR for each signature and leave them
//! when git is killed; 1,011 of them filled /tmp on one lane machine. Here HOME holds such a config whose
//! signing program SIGKILLs git, and whose hooks fail. The control commit, run as tests used to run git,
//! leaves those files; the testkit's `git()` and plain git started by this process after the testkit's
//! pre-main isolation (what product code under test runs) commit cleanly and leave none.
//!
//! One test function on purpose: the signer script is written once, before any git starts, and no other
//! test of this binary forks while it is open (ETXTBSY).
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use goat2_host_testkit::{
    TEST_GIT_USER_NAME, git, isolate_git_config, private_tempdir, test_git_config, test_self_exe,
};

/// Set on the re-run of this test that checks what the pre-main isolation removed.
const PROBE: &str = "GOAT2_TESTKIT_GIT_ENV_PROBE";

/// Inherited variables that would undo the isolation: a repository selector that points fixture git at
/// another checkout, and command-scope config (`GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS`) that turns
/// signing back on over any global config.
const POISON: [(&str, &str); 5] = [
    ("GIT_DIR", "/nonexistent/goat2-testkit-git-dir"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "commit.gpgsign"),
    ("GIT_CONFIG_VALUE_0", "true"),
    ("GIT_CONFIG_PARAMETERS", "'commit.gpgsign'='true'"),
];

/// Variables that point git at another repository; a test run started from a git hook inherits them.
const REPOSITORY_SELECTORS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// A syntactically valid ed25519 public key that belongs to nobody: git only copies it into its temp file.
const KEY_LITERAL: &str = "key::ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGZha2Uta2V5LWZvci1nb2F0Mi10ZXN0cy0wMDAwMDAw goat2-test";

struct Hostile {
    home: PathBuf,
    signed: PathBuf,
    hooked: PathBuf,
}

fn write_executable(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// HOME with a global config that signs commits and tags through a program that SIGKILLs git (as a
/// killed test does), and a pre-commit hook that fails. Each run of the program or hook leaves a marker.
fn hostile_home(root: &Path) -> Hostile {
    let home = root.join("home");
    let hooks = home.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let signed = root.join("signer-ran");
    let hooked = root.join("hook-ran");
    let signer = home.join("signer");
    write_executable(
        &signer,
        &format!("#!/bin/sh\ntouch '{}'\nkill -9 $PPID\n", signed.display()),
    );
    write_executable(
        &hooks.join("pre-commit"),
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", hooked.display()),
    );
    std::fs::write(
        home.join(".gitconfig"),
        format!(
            "[user]\n\tname = Owner\n\temail = owner@example.invalid\n\tsigningkey = {KEY_LITERAL}\n\
             [commit]\n\tgpgsign = true\n[tag]\n\tgpgsign = true\n[gpg]\n\tformat = ssh\n\
             [gpg \"ssh\"]\n\tprogram = {}\n[core]\n\thooksPath = {}\n",
            signer.display(),
            hooks.display()
        ),
    )
    .unwrap();
    Hostile {
        home,
        signed,
        hooked,
    }
}

fn leftovers(tmp: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(tmp)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.starts_with(".git_signing_key_tmp") || name.starts_with(".git_signing_buffer_tmp")
        })
        .collect();
    names.sort();
    names
}

fn ok(out: Output, what: &str) -> String {
    assert!(
        out.status.success(),
        "{what}: {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository with one staged file, made with the testkit's git.
fn staged_repo(root: &Path, name: &str) -> PathBuf {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    ok(
        git()
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repo)
            .output()
            .unwrap(),
        "init",
    );
    std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
    ok(
        git()
            .args(["add", "file.txt"])
            .current_dir(&repo)
            .output()
            .unwrap(),
        "add",
    );
    repo
}

#[test]
fn test_git_never_uses_the_users_global_config() {
    // The testkit isolated this process before main: no test had to call anything first.
    let config = test_git_config();
    assert_eq!(
        std::env::var_os("GIT_CONFIG_GLOBAL").as_deref(),
        Some(config.as_os_str())
    );
    assert_eq!(std::env::var("GIT_CONFIG_NOSYSTEM").as_deref(), Ok("1"));

    // Inherited GIT_* variables are gone before main too: this test re-run with poisoned ones sees none.
    if std::env::var_os(PROBE).is_some() {
        for (name, _) in POISON {
            assert_eq!(
                std::env::var_os(name),
                None,
                "{name} survived the pre-main isolation"
            );
        }
        return;
    }
    let mut probe = Command::new(test_self_exe());
    probe
        .args([
            "--exact",
            "test_git_never_uses_the_users_global_config",
            "--test-threads=1",
        ])
        .env(PROBE, "1")
        .envs(POISON);
    ok(probe.output().unwrap(), "pre-main isolation probe");

    let root = private_tempdir();
    let hostile = hostile_home(root.path());
    let tmp = |name: &str| {
        let dir = root.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };

    // Control: git as tests ran it before, with the user's global config. The killed signature leaves
    // its temp files, so this test would see a leak.
    let control = staged_repo(root.path(), "control");
    let control_tmp = tmp("tmp-control");
    let mut cmd = Command::new("git");
    cmd.args(["commit", "-q", "--no-verify", "-m", "control"])
        .current_dir(&control)
        .env("HOME", &hostile.home)
        .env("TMPDIR", &control_tmp)
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("GIT_CONFIG_NOSYSTEM");
    for name in REPOSITORY_SELECTORS {
        cmd.env_remove(name);
    }
    let out = cmd.output().unwrap();
    assert!(
        !out.status.success(),
        "the hostile signer must kill the control commit"
    );
    assert!(
        hostile.signed.exists(),
        "the control commit must reach the signer"
    );
    let leaked = leftovers(&control_tmp);
    assert!(
        leaked
            .iter()
            .any(|name| name.starts_with(".git_signing_key_tmp")),
        "the killed control signature leaves its key file: {leaked:?}"
    );
    std::fs::remove_file(&hostile.signed).unwrap();

    // The testkit helper: commits and an annotated tag succeed, unsigned, as GOAT Test, no hook runs.
    let helper = staged_repo(root.path(), "helper");
    let helper_tmp = tmp("tmp-helper");
    let helper_git = |args: &[&str]| {
        git()
            .args(args)
            .current_dir(&helper)
            .env("HOME", &hostile.home)
            .env("TMPDIR", &helper_tmp)
            .output()
            .unwrap()
    };
    ok(
        helper_git(&["commit", "-q", "-m", "helper"]),
        "helper commit",
    );
    ok(helper_git(&["tag", "-a", "v1", "-m", "v1"]), "helper tag");
    assert_eq!(
        ok(helper_git(&["log", "-1", "--format=%an"]), "log"),
        TEST_GIT_USER_NAME
    );
    assert_eq!(leftovers(&helper_tmp), Vec::<String>::new());

    // Plain git that inherits this process's environment, as product code under test runs it.
    isolate_git_config();
    let plain = staged_repo(root.path(), "plain");
    let plain_tmp = tmp("tmp-plain");
    let plain_git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&plain)
            .env("HOME", &hostile.home)
            .env("TMPDIR", &plain_tmp)
            .output()
            .unwrap()
    };
    ok(plain_git(&["commit", "-q", "-m", "plain"]), "plain commit");
    ok(
        plain_git(&["commit-tree", "HEAD^{tree}", "-m", "plumbing"]),
        "plain commit-tree",
    );
    // A test's own identity still wins over the test config: it is git's lowest (global) scope.
    ok(
        plain_git(&[
            "-c",
            "user.name=Override",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "override",
        ]),
        "override commit",
    );
    assert_eq!(
        ok(plain_git(&["log", "-1", "--format=%an"]), "log"),
        "Override"
    );
    ok(plain_git(&["config", "user.name", "Local"]), "local config");
    ok(
        plain_git(&["commit", "-q", "--allow-empty", "-m", "local"]),
        "local commit",
    );
    assert_eq!(
        ok(plain_git(&["log", "-1", "--format=%an"]), "log"),
        "Local"
    );
    assert_eq!(leftovers(&plain_tmp), Vec::<String>::new());

    assert!(
        !hostile.signed.exists(),
        "no isolated git may reach the user's signer"
    );
    assert!(
        !hostile.hooked.exists(),
        "no isolated git may run the user's hooks"
    );
}
