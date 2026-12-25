//! The login shell behind the Vault fence.

use super::*;
use crate::fenced_start::test_support::FakeFence;

const HOME: &str = "GOAT_KIT_TEST_LOGIN_HOME";

/// Runs the test `name` again in a process whose home folder and shell are its own, and returns what it wrote.
fn again(name: &str, home: &std::path::Path, start_file: &str) -> String {
    std::fs::write(home.join(".profile"), start_file).unwrap();
    // A shell that reads the start file and nothing of this machine.
    let shell = home.join("shell");
    let text = format!(
        "#!/bin/sh\n. '{}/.profile'\nshift\neval \"$1\"\n",
        home.display()
    );
    goat2_engine_api::spawn_guard::create_locked(|| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&shell, text).unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    });
    let mut command = Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    let test = format!("shell_environment::posix::fenced_tests::{name}");
    let output = command
        .args(["--exact", &test, "--nocapture"])
        .env(HOME, home)
        .env("HOME", home)
        .env("SHELL", &shell)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("1 passed"), "{text}\n{errors}");
    text + &errors
}

fn path() -> String {
    std::env::var("PATH").unwrap()
}

#[test]
fn the_path_of_a_fenced_login_shell_arrives() {
    if let Some(home) = std::env::var_os(HOME) {
        let home = std::path::PathBuf::from(home);
        let (fence, _seen) = FakeFence::working().on_this_thread();
        hydrate();
        assert!(path().starts_with("/from/the/shell:"), "{}", path());
        assert_eq!(fence.asked(), ["Startup"]);
        assert!(fence.starts()[0].contains("--new-session"));
        let facts = std::fs::read_to_string(home.join("facts")).unwrap();
        assert_eq!(facts, "fence:1\nno terminal\n");
        // What the start file left in the shell's group ended with it.
        let left = std::fs::read_to_string(home.join("left")).unwrap();
        let left: libc::pid_t = left.trim().parse().unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        // SAFETY: signal zero only asks whether the process exists.
        while unsafe { libc::kill(left, 0) } == 0 {
            // discipline-allow: test-wall-clock upper limit of a poll for the end of a process
            assert!(Instant::now() < until, "the background process still runs");
            // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
            std::thread::sleep(Duration::from_millis(10));
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // It is loud, leaves a process with the output open and asks for a terminal.
    let start_file = "cd \"$HOME\"\n\
        echo \"fence:$TEST_BEHIND_THE_FENCE\" > facts\n\
        head -c 300000 /dev/zero >&2\n\
        sleep 600 &\necho $! > left\n\
        if (read -r answer < /dev/tty) 2>/dev/null; then echo terminal; else echo no terminal; fi >> facts\n\
        export PATH=/from/the/shell:$PATH\n";
    again(
        "the_path_of_a_fenced_login_shell_arrives",
        dir.path(),
        start_file,
    );
}

#[test]
fn a_shell_that_cannot_start_behind_the_fence_does_not_start_at_all() {
    if let Some(home) = std::env::var_os(HOME) {
        let ran = std::path::PathBuf::from(home).join("ran");
        for fence in [
            FakeFence::refusing("installation_unusable"),
            FakeFence::launcher_refuses(),
        ] {
            let (fence, _seen) = fence.on_this_thread();
            hydrate();
            assert!(!ran.exists());
            assert!(path().contains("/usr/bin:/bin"), "{}", path());
            assert_eq!(fence.asked().len(), 1, "another shell gets the same answer");
        }
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let said = again(
        "a_shell_that_cannot_start_behind_the_fence_does_not_start_at_all",
        dir.path(),
        "touch \"$HOME/ran\"\nexport PATH=/from/the/shell:$PATH\n",
    );
    assert!(
        said.contains("could not protect its saved secrets"),
        "{said}"
    );
}

#[test]
fn without_a_fence_the_login_shell_starts_as_it_did_before() {
    if std::env::var_os(HOME).is_some() {
        let _none = goat2_engine_api::vault_fence::fence_for_this_thread(None);
        hydrate();
        assert!(path().starts_with("/from/the/shell:"), "{}", path());
        let home = std::path::PathBuf::from(std::env::var_os(HOME).unwrap());
        let facts = std::fs::read_to_string(home.join("facts")).unwrap();
        assert_eq!(facts, "fence:\nnull\nnull\nleads\n");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let start_file = "cd \"$HOME\"\n{ echo \"fence:$TEST_BEHIND_THE_FENCE\"\n\
        [ -c /dev/stdin ] && echo null\n[ -c /dev/stderr ] && echo null\n\
        [ \"$(/bin/ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo leads; } > facts\n\
        export PATH=/from/the/shell:$PATH\n";
    again(
        "without_a_fence_the_login_shell_starts_as_it_did_before",
        dir.path(),
        start_file,
    );
}
