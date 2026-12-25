//! Windows: git on PATH is a wrapper that starts the real git, so ending only the wrapper leaves the rest running.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_engine_api::windows_process::{is_alive, terminate_if};

use super::{exit_code_within, start};

/// Records the Windows id of the shell git started, and keeps it for a minute.
const STAY: &str = "alias.held=!cat /proc/$$/winpid > held.tmp && mv held.tmp held.pid; i=0; while [ $i -lt 300 ]; do sleep 0.2; i=$((i+1)); done";

#[test]
fn a_check_past_its_limit_ends_the_real_git() {
    let dir = tempfile::tempdir().unwrap();
    let mut git = Command::new("git");
    git.args(["-c", STAY, "held"])
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (child, tree) = start(&mut git).unwrap();
    let within = |seconds, done: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while !done() {
            if Instant::now() >= deadline {
                return false;
            }
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for a real child
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    };
    let mut pid = None;
    let started = within(30, &mut || {
        pid = std::fs::read_to_string(dir.path().join("held.pid"))
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok());
        pid.is_some()
    });
    assert!(started, "git did not start its shell");
    let pid = pid.unwrap();
    // Only now does the limit begin.
    let code = exit_code_within(child, &tree, Duration::from_millis(200));
    let ended = within(5, &mut || !is_alive(pid));
    terminate_if(pid, |process| {
        (process.image.file_name()).is_some_and(|name| {
            ["sh.exe", "bash.exe"]
                .iter()
                .any(|shell| name.eq_ignore_ascii_case(shell))
        })
    });
    // The shell runs in the folder that is removed at the end.
    within(5, &mut || !is_alive(pid));
    assert_eq!(code, None);
    assert!(ended, "git's shell outlived the check");
}
