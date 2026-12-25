use std::time::Duration;

use super::super::tests::{gone, launcher};
use std::ffi::OsStr;

use super::*;

/// The answer, which these tests may wait for a little longer than the host does.
fn ask(body: &str) -> Result<(), FenceStartError> {
    probe_machine(launcher(body, b"").request.launcher())
}

fn code(answer: Result<(), FenceStartError>) -> String {
    answer.unwrap_err().failure.code().to_owned()
}

#[test]
fn the_launcher_is_asked_about_the_machine_and_nothing_else() {
    // Its input is at its end, so cat returns.
    let body = "[ \"$#:$*\" = '1:--probe-machine' ] || exit 9\n[ -z \"$(cat)\" ] || exit 9\nprintf 'exec\\n'";
    assert_eq!(ask(body), Ok(()));
}

#[test]
fn a_refusal_carries_its_code_and_what_the_launcher_said() {
    let error = ask("printf 'fence:kernel_too_old\\n'\necho 'Landlock 3 at /home/me' >&2\nexit 1")
        .unwrap_err();
    let code = "kernel_too_old".to_owned();
    assert_eq!(error.failure, FenceFailure::Refused { code });
    assert_eq!(error.detail(), "Landlock 3 at /home/me");
    assert!(!error.to_string().contains("/home/me"), "{error}");
}

#[test]
fn anything_but_one_known_line_is_no_answer() {
    for (body, expected) in [
        ("exit 0", "launcher_closed"),
        ("printf exec", "launcher_closed"),
        ("printf 'exec \\n'", "launcher_unexpected_answer"),
        ("printf 'exec\\nexec\\n'", "launcher_unexpected_answer"),
        ("printf 'exec\\nmore'", "launcher_unexpected_answer"),
        (
            "printf 'fence:unsupported\\nfence:unsupported\\n'; exit 1",
            "launcher_unexpected_answer",
        ),
        (
            "printf 'fence:/home/me\\n'; exit 1",
            "launcher_unexpected_answer",
        ),
        // The exit code has to agree with the line.
        ("printf 'exec\\n'; exit 1", "launcher_unexpected_answer"),
        ("printf 'exec\\n'; kill -9 $$", "launcher_unexpected_answer"),
        (
            "printf 'fence:kernel_too_old\\n'",
            "launcher_unexpected_answer",
        ),
        (
            "printf 'fence:kernel_too_old\\n'; exit 3",
            "launcher_unexpected_answer",
        ),
        (
            "printf 'fence:kernel_too_old\\n'; kill -9 $$",
            "launcher_unexpected_answer",
        ),
    ] {
        assert_eq!(code(ask(body)), expected, "{body:?}");
    }
}

#[tokio::test]
async fn a_probe_that_takes_too_long_is_ended_with_the_child_it_made() {
    let hang = "sleep 600 &\necho $! > \"$here/helper\"\necho $$ > \"$here/pid\"\nexec sleep 600";
    // The second one answered and closed its output, and does not end.
    let answered = format!("printf 'exec\\n'\nexec >/dev/null\n{hang}");
    for body in [hang, answered.as_str()] {
        let fixture = launcher(body, b"");
        let child = start(fixture.request.launcher()).unwrap();
        // The limit starts once the launcher and its child are known to run.
        fixture.pid("pid");
        let answer = finish(child, Instant::now() + Duration::from_millis(200));
        assert_eq!(answer.unwrap_err().failure, FenceFailure::TimedOut);
        assert!(gone(fixture.pid("pid")).await && gone(fixture.pid("helper")).await);
    }
}

#[tokio::test]
async fn nothing_stays_behind_after_an_answer() {
    let fixture = launcher(
        "sleep 600 >/dev/null 2>&1 &\necho $! > \"$here/helper\"\nprintf 'exec\\n'",
        b"",
    );
    assert_eq!(probe_machine(fixture.request.launcher()), Ok(()));
    assert!(gone(fixture.pid("helper")).await);
}

#[test]
fn host_and_loader_variables_do_not_reach_the_launcher() {
    let command = command(
        Path::new("/opt/goat/goat2-sandbox-exec"),
        ["LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "HOME"].map(OsString::from),
    );
    let removed: Vec<_> = command.get_envs().collect();
    for name in [
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "GOAT2_HOST_TOKEN",
        "GOAT2_DATA_DIR",
    ] {
        assert!(removed.contains(&(OsStr::new(name), None)), "{name}");
    }
    assert!(!removed.iter().any(|(name, _)| *name == "HOME"));
}

#[test]
fn a_launcher_that_cannot_run_is_no_answer() {
    for launcher in ["/nonexistent/goat2-sandbox-exec", "goat2-sandbox-exec"] {
        let answer = probe_machine(Path::new(launcher));
        assert_eq!(code(answer), "launcher_failed", "{launcher}");
    }
}
