//! [FencedCommand::new_session]: the launcher makes the session, so until it did there is no process group to stop.

use super::tests::{failure, gone, launcher};
use super::*;
use crate::vault_fence::{FenceFailure, FenceOutcome};

/// Starts itself again in a session of its own, as the real launcher does with one call. The shell has no command for it
/// on macOS.
const ENTER_SESSION: &str = r#"
[ "$1 $2 $3 $4" = "--vault-fence --agent-stdio --new-session --" ] || exit 9
if [ -z "$IN_SESSION" ]; then
  export IN_SESSION=1
  exec /usr/bin/perl -MPOSIX=setsid -e 'setsid() > 0 or die "no session"; exec @ARGV' "$0" "$@"
fi
shift 4
"#;

const HANG: &str = "echo $$ > \"$here/pid\"\nexec sleep 600";

fn session_of(pid: u32) -> i32 {
    // SAFETY: only reads the session of a child nobody has waited for.
    unsafe { libc::getsid(pid as i32) }
}

#[tokio::test]
async fn the_program_leads_a_session_of_its_own() {
    let body = format!(
        "{ENTER_SESSION}\nread -r length\ndd bs=1 count=\"$length\" of=/dev/null 2>/dev/null\n\
         printf 'exec\\n'\nexec \"$@\""
    );
    let command = |request: &FenceRequest| {
        FencedCommand::new_session(request.clone(), "/bin/sh")
            .args(["-c", "read -r line"])
            .keep_stdin()
    };
    let fixture = launcher(&body, b"{}");
    let mut child = command(&fixture.request)
        .spawn()
        .unwrap()
        .confirm()
        .await
        .unwrap();
    let pid = child.id().unwrap();
    let session = session_of(pid);
    drop(child.stdin.take());
    assert!(!child.wait().await.unwrap().success(), "read got no line");
    assert_eq!(session, pid as i32);

    let fixture = launcher(&body, b"{}");
    let mut child = command(&fixture.request)
        .spawn_std()
        .unwrap()
        .confirm_blocking()
        .unwrap();
    let session = session_of(child.id());
    drop(child.stdin.take());
    child.wait().unwrap();
    assert_eq!(session, child.id() as i32);
}

/// It is still in this host's process group then, so only its own number reaches it.
#[tokio::test]
async fn a_launcher_that_hangs_before_its_session_is_stopped_and_reaped() {
    for (blocking, waits) in [(true, true), (true, false), (false, true), (false, false)] {
        let fixture = launcher(HANG, b"{}");
        let command = FencedCommand::new_session(fixture.request.clone(), "/bin/sh")
            .answer_timeout(Duration::from_millis(200));
        // The limit starts with the wait for the answer, so the launcher is known to run first.
        let error = if blocking {
            let starting = command.spawn_std().unwrap();
            fixture.pid("pid");
            assert_ne!(session_of(starting.id()), starting.id() as i32);
            waits.then(|| starting.confirm_blocking().unwrap_err())
        } else {
            let starting = command.spawn().unwrap();
            fixture.pid("pid");
            assert_ne!(session_of(starting.id()), starting.id() as i32);
            if waits {
                Some(starting.confirm().await.unwrap_err())
            } else {
                None
            }
        };
        if let Some(error) = error {
            assert_eq!(failure(&error), &FenceFailure::TimedOut);
            let code = "launcher_timed_out".to_owned();
            assert_eq!(
                fixture.request.outcome(),
                Some(FenceOutcome::Failed { code })
            );
        }
        let pid = fixture.pid("pid");
        assert!(gone(pid).await, "blocking {blocking}, waits {waits}");
    }
}

#[tokio::test]
async fn a_launcher_that_hangs_in_its_session_is_stopped_with_what_it_started() {
    let body = format!("{ENTER_SESSION}\nsleep 600 &\necho $! > \"$here/helper\"\n{HANG}");
    for blocking in [false, true] {
        let fixture = launcher(&body, b"{}");
        let command = FencedCommand::new_session(fixture.request.clone(), "/bin/sh")
            .answer_timeout(Duration::from_millis(200));
        let error = if blocking {
            let starting = command.spawn_std().unwrap();
            fixture.pid("pid");
            starting.confirm_blocking().unwrap_err()
        } else {
            let starting = command.spawn().unwrap();
            fixture.pid("pid");
            starting.confirm().await.unwrap_err()
        };
        assert_eq!(failure(&error), &FenceFailure::TimedOut);
        assert!(gone(fixture.pid("pid")).await && gone(fixture.pid("helper")).await);
    }
}
