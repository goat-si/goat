//! What a launch says and hands its child, and the kept stderr (process.rs).

use super::{Launch, STDERR_TAIL_BYTES, StderrTail};

/// The child's own PATH and PATHEXT decide: the last one set, else the inherited one unless a name
/// or a prefix removes it.
#[test]
fn child_env_is_what_the_child_will_see() {
    let mut launch = Launch::new("codex");
    assert_eq!(launch.child_env("PATH"), std::env::var_os("PATH"));
    launch.env_remove_prefixes.push("PATHE".into());
    assert_eq!(launch.child_env("PATHEXT"), None);
    assert_eq!(launch.child_path(), std::env::var_os("PATH"));
    launch.env_remove.push("PATH".into());
    assert_eq!(launch.child_path(), None);
    launch.env_set.push(("PATHEXT".into(), ".CMD".into()));
    launch.env_set.push(("PATHEXT".into(), ".EXE".into()));
    assert_eq!(launch.child_env("PATHEXT"), Some(".EXE".into()));
}

/// Windows has one environment name whatever its case.
#[test]
fn environment_names_ignore_case_on_windows_only() {
    let mut set = Launch::new("codex");
    set.env_set.push(("PathExt".into(), ".EXE".into()));
    let mut removed = Launch::new("codex");
    removed.env_remove_prefixes.push("pat".into());
    let inherited = |key: &str| std::env::var_os(key);
    if cfg!(windows) {
        assert_eq!(set.child_env("PATHEXT"), Some(".EXE".into()));
        assert_eq!(removed.child_env("PATHEXT"), None);
        assert_eq!(removed.child_path(), None);
    } else {
        assert_eq!(set.child_env("PATHEXT"), inherited("PATHEXT"));
        assert_eq!(removed.child_path(), inherited("PATH"));
    }
}

/// A launch's Debug output shows variable names, never values, arguments or paths.
#[test]
fn launch_debug_never_prints_values() {
    let mut launch = Launch::new("/private/home/bin/codex")
        .arg("--token=SECRET-ARG")
        .arg("app-server");
    launch.cwd = Some("/private/home/cwd".into());
    launch
        .env_set
        .push(("OPENAI_API_KEY".into(), "sk-test-SECRET-VALUE".into()));
    let shown = format!("{launch:?}");
    assert!(shown.contains("OPENAI_API_KEY"), "{shown}");
    for secret in ["SECRET-VALUE", "SECRET-ARG", "/private/home"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

/// API-key final review: once the kept stderr is cut at its front, its partial first line
/// (which could hold the tail of a key) is left out.
#[test]
fn a_cut_stderr_tail_starts_at_a_whole_line() {
    let mut tail = StderrTail::default();
    tail.push(b"one\ntwo\n");
    assert_eq!(tail.text(), "one\ntwo\n");
    let mut tail = StderrTail::default();
    tail.push(b"sk-proj-SECRETPREFIX");
    tail.push(&vec![b'x'; STDERR_TAIL_BYTES - 10]);
    tail.push(b"\nlast line\n");
    assert_eq!(tail.text(), "last line\n");
}

/// Codex's stderr is bytes (a path or a tool's text in any encoding): what is not UTF-8 shows
/// as U+FFFD and the text around it stays.
#[test]
fn stderr_that_is_not_utf8_keeps_its_text() {
    let mut tail = StderrTail::default();
    tail.push(b"bad \xff\xfe path\nlast line");
    assert_eq!(tail.text(), "bad \u{fffd}\u{fffd} path\nlast line");
    // A character split across two reads is whole again; one cut off by the exit is replaced.
    let mut tail = StderrTail::default();
    let word = "오류".as_bytes();
    tail.push(&word[..2]);
    tail.push(&word[2..]);
    tail.push(&word[..4]);
    assert_eq!(tail.text(), "오류오\u{fffd}");
}

/// The cap can fall inside a character: the text still starts at a whole line.
#[test]
fn a_cap_inside_a_character_keeps_the_later_lines() {
    for extra in 0..4 {
        let mut tail = StderrTail::default();
        tail.push("가".repeat(STDERR_TAIL_BYTES / 3 + 1).as_bytes());
        tail.push(&vec![b'x'; extra]);
        tail.push("\n마지막 줄".as_bytes());
        assert!(tail.is_truncated());
        assert_eq!(tail.text(), "마지막 줄");
    }
}

/// The same through a real child: its last unfinished line is there after it exits.
#[cfg(unix)]
#[tokio::test]
async fn a_childs_last_broken_line_reaches_the_tail() {
    let launch = Launch::new("/bin/sh")
        .arg("-c")
        .arg("printf 'first\\nfatal: \\377\\354\\230' >&2; exit 3");
    let mut child = super::ChildProcess::spawn(&launch).unwrap();
    let summary = child.shutdown().await;
    assert_eq!(summary.status.and_then(|s| s.code()), Some(3));
    assert_eq!(child.stderr_tail(), "first\nfatal: \u{fffd}\u{fffd}");
}

#[cfg(unix)]
#[tokio::test]
async fn unresponsive_process_escalates_past_sigterm_to_bounded_sigkill_reaping() {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let mut launch = Launch::new("/bin/sh");
    launch.args = vec![
        "-c".into(),
        "trap '' TERM; printf 'READY\\n'; exec /bin/sleep 60".into(),
    ];
    launch.kill_grace = std::time::Duration::from_millis(200);
    let mut child = super::ChildProcess::start(&launch)
        .await
        .expect("spawn child");

    let stdout = child.take_stdout().expect("stdout");
    let mut line = String::new();
    let mut reader = BufReader::new(stdout);
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        reader.read_line(&mut line),
    )
    .await
    .expect("ready timeout")
    .expect("ready read");
    assert_eq!(line.trim(), "READY");

    let summary = child.terminate_group().await;
    assert!(summary.signalled, "must signal unresponsive process");
    assert!(summary.killed, "must escalate past SIGTERM to SIGKILL");
    assert!(summary.status.is_some(), "child must be reaped cleanly");
    assert!(!child.group_alive(), "process group must be gone");
}
