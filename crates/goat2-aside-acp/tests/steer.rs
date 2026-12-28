//! Messages sent while a turn runs, over a scripted Remote Control and a fake Aside CLI.

#[path = "support/remote.rs"]
mod remote;
mod support;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use remote::{Remote, UNKNOWN, answers, config, new_session, open_session, prompt};
use serde_json::{Value, json};
use support::TestClient;

fn all(answers: &[(u64, &str)]) -> Vec<(u64, String)> {
    let own = |(id, answer): &(u64, &str)| (*id, (*answer).to_owned());
    answers.iter().map(own).collect()
}

async fn remote_turn(dir: &Path) -> (Remote, TestClient, String, u64, Value) {
    let mut remote = Remote::start().await;
    let config = config(
        dir,
        "nonexistent-aside-cli".into(),
        Some(remote.url.clone()),
    );
    let mut client = TestClient::start(config);
    let session = open_session(&mut client).await;
    let first = prompt(&mut client, &session, "count").await;
    let submit = remote.submitted().await;
    assert_eq!(submit["mode"], "prompt");
    remote.ack(&submit);
    remote.draft("one ");
    // The turn runs once its text arrives.
    while client.read_msg().await["params"]["update"]["sessionUpdate"] != "agent_message_chunk" {}
    (remote, client, session, first, submit)
}

#[tokio::test]
async fn a_remote_steer_goes_into_the_open_socket_and_the_turn_goes_on_under_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    let submit = remote.submitted().await;
    assert_eq!(submit["mode"], "steer");
    assert_eq!(submit["message"]["metadata"]["steer"], true);
    assert_eq!(submit["message"]["role"], "user");
    assert_eq!(submit["message"]["content"][0]["text"], "say two");
    remote.ack(&submit);
    let (answered, _) = answers(&mut client, &[first]).await;
    assert_eq!(answered, all(&[(first, "end_turn")]));
    remote.draft("two");
    remote.now("idle");
    remote.turn_end("completed");
    let (answered, text) = answers(&mut client, &[steer]).await;
    assert_eq!(answered, all(&[(steer, "end_turn")]));
    assert_eq!(text, "two");
    assert_eq!(remote.sockets.load(Ordering::SeqCst), 1);
    assert_eq!(remote.called("sessions.interrupt"), 0);
    client.shutdown().await;
    remote.server.abort();
}

/// A steer interrupts the current step. The end of that step is not the end of the turn.
#[tokio::test]
async fn the_end_of_the_interrupted_step_does_not_end_the_steered_turn() {
    for (status, ack_first) in [("stopped", true), ("completed", true), ("stopped", false)] {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
        let steer = prompt(&mut client, &session, "say two").await;
        let submit = remote.submitted().await;
        if ack_first {
            remote.ack(&submit);
            remote.turn_end(status);
        } else {
            remote.turn_end(status);
            remote.ack(&submit);
        }
        // Its answer comes whole, without drafts.
        remote.frame(
            json!({ "t": "event", "event": { "kind": "message", "message": {
            "role": "assistant", "content": [{ "type": "text", "text": "two" }]
        } } }),
        );
        remote.now("idle");
        remote.turn_end("completed");
        let (answered, text) = answers(&mut client, &[first, steer]).await;
        assert_eq!(answered, all(&[(first, "end_turn"), (steer, "end_turn")]));
        assert_eq!(text, "two", "{status}, ack first: {ack_first}");
        client.shutdown().await;
        remote.server.abort();
    }
}

/// Two messages close together: each interrupts a step, and each of those steps has an end.
#[tokio::test]
async fn two_quick_steers_and_the_ends_of_what_they_interrupt_do_not_end_the_turn() {
    for end_between in [true, false] {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
        let second = prompt(&mut client, &session, "say two").await;
        let submit = remote.submitted().await;
        remote.ack(&submit);
        if end_between {
            remote.turn_end("stopped");
        }
        let third = prompt(&mut client, &session, "say three").await;
        let submit = remote.submitted().await;
        assert_eq!(submit["message"]["content"][0]["text"], "say three");
        remote.ack(&submit);
        if !end_between {
            remote.turn_end("stopped");
        }
        remote.turn_end("stopped");
        let (answered, _) = answers(&mut client, &[first, second]).await;
        assert_eq!(answered, all(&[(first, "end_turn"), (second, "end_turn")]));
        // Aside works on in silence for longer than it is first asked about.
        while remote.called("sessions.get") == 0 {
            // discipline-allow: test-fixed-sleep poll until the bridge asked, bounded by the next read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        remote.draft("three");
        remote.now("idle");
        remote.turn_end("completed");
        let (answered, text) = answers(&mut client, &[third]).await;
        assert_eq!(answered, all(&[(third, "end_turn")]));
        assert_eq!(text, "three", "end between: {end_between}");
        assert_eq!(remote.called("sessions.interrupt"), 0);
        client.shutdown().await;
        remote.server.abort();
    }
}

/// The connection drops before Aside says whether it took the steer.
#[tokio::test]
async fn a_socket_lost_before_the_acknowledgement_fails_the_turn_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    assert_eq!(remote.submitted().await["mode"], "steer");
    remote.frame(Value::Null);
    let (answered, _) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(steer, "-32603"), (first, "-32603")]));
    assert_eq!(remote.called("sessions.interrupt"), 1);
    client.shutdown().await;
    remote.server.abort();
}

/// The answer is complete when the connection drops, which Aside confirms by being idle.
#[tokio::test]
async fn a_socket_lost_after_the_last_end_does_not_fail_a_steered_turn() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    remote.draft("two");
    remote.now("idle");
    remote.turn_end("completed");
    remote.frame(Value::Null);
    let (answered, text) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(first, "end_turn"), (steer, "end_turn")]));
    assert_eq!(text, "two");
    assert_eq!(remote.called("sessions.interrupt"), 0);
    client.shutdown().await;
    remote.server.abort();
}

/// Output after the last end does not keep the turn open.
#[tokio::test]
async fn a_steered_turn_ends_without_an_end_of_its_own() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    remote.turn_end("stopped");
    remote.draft("two");
    remote.now("idle");
    let (answered, text) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(first, "end_turn"), (steer, "end_turn")]));
    assert_eq!(text, "two");
    client.shutdown().await;
    remote.server.abort();
}

/// Aside does not say whether it still works: the session is interrupted, never taken for idle.
#[tokio::test]
async fn a_steered_turn_without_a_status_fails_and_interrupts_the_session() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    remote.now(UNKNOWN);
    remote.turn_end("stopped");
    let (answered, _) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(first, "end_turn"), (steer, "-32603")]));
    assert_eq!(remote.called("sessions.get"), 3);
    assert_eq!(remote.called("sessions.interrupt"), 1);
    client.shutdown().await;
    remote.server.abort();
}

/// Nothing follows the end after a steer: Aside says that it is idle, and the turn ends.
#[tokio::test]
async fn a_steered_turn_ends_when_aside_is_idle_after_an_end_without_an_answer() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);
    remote.now("idle");
    remote.turn_end("stopped");
    let (answered, _) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(first, "end_turn"), (steer, "cancelled")]));
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn a_steer_aside_refuses_gets_the_error_and_the_turn_goes_on() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    let submit = remote.submitted().await;
    remote.frame(json!({ "t": "ack", "requestId": submit["requestId"], "error": "not now" }));
    // The end follows at once: the error still goes out first.
    remote.turn_end("completed");
    let (answered, _) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(steer, "-32603"), (first, "end_turn")]));
    client.shutdown().await;
    remote.server.abort();
}

/// Aside never says whether it took the steer. The session is interrupted before the message runs again.
#[tokio::test]
async fn an_unacknowledged_steer_runs_as_the_next_prompt_after_an_interrupt() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let steer = prompt(&mut client, &session, "say two").await;
    assert_eq!(remote.submitted().await["mode"], "steer");
    remote.turn_end("completed");
    let again = remote.submitted().await;
    assert_eq!(again["mode"], "prompt");
    assert_eq!(again["message"]["content"][0]["text"], "say two");
    assert_eq!(remote.called("sessions.interrupt"), 1);
    remote.draft("two");
    remote.turn_end("completed");
    let (answered, text) = answers(&mut client, &[first, steer]).await;
    assert_eq!(answered, all(&[(first, "end_turn"), (steer, "end_turn")]));
    assert_eq!(text, "two");
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn a_cancel_answers_the_turn_and_a_steer_on_its_way() {
    for ended in [false, true] {
        let dir = tempfile::tempdir().expect("tempdir");
        let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
        let steer = prompt(&mut client, &session, "say two").await;
        assert_eq!(remote.submitted().await["mode"], "steer");
        if ended {
            remote.draft("done");
            remote.turn_end("completed");
            // The end is right behind this text.
            while client.read_msg().await["params"]["update"]["content"]["text"] != "done" {}
        }
        client
            .send_request("session/cancel", json!({ "sessionId": session }))
            .await;
        let (answered, _) = answers(&mut client, &[first, steer]).await;
        assert_eq!(answered, all(&[(steer, "cancelled"), (first, "cancelled")]));
        assert_eq!(remote.called("sessions.interrupt"), 1);
        client.shutdown().await;
        remote.server.abort();
    }
}

/// A command alone changes the session and is no message for Aside.
#[tokio::test]
async fn proactive_during_a_turn_is_a_command() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (mut remote, mut client, session, first, _) = remote_turn(dir.path()).await;
    let command = prompt(&mut client, &session, "/proactive on").await;
    let (answered, text) = answers(&mut client, &[first]).await;
    assert_eq!(answered, all(&[(first, "end_turn")]));
    assert!(text.contains("is on"), "{text}");
    assert_eq!(remote.called("sessions.update"), 1);
    let task = prompt(&mut client, &session, "/proactive say two").await;
    let submit = remote.submitted().await;
    assert_eq!(submit["mode"], "steer");
    assert_eq!(submit["message"]["content"][0]["text"], "say two");
    remote.ack(&submit);
    remote.draft("two");
    remote.now("idle");
    remote.turn_end("completed");
    let (answered, _) = answers(&mut client, &[command, task]).await;
    assert_eq!(answered, all(&[(command, "end_turn"), (task, "end_turn")]));
    client.shutdown().await;
    remote.server.abort();
}

#[cfg(unix)]
mod cli {
    use super::*;

    /// An Aside CLI that logs its calls. A run opens its session once the file "open" is there, then waits
    /// for one of the files "print" (prints and exits), "quit" (exits) or "fail" (exits with an error).
    struct FakeCli {
        dir: tempfile::TempDir,
    }

    impl FakeCli {
        /// `steer` is what `aside session steer` does after it was logged.
        fn new(steer: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().expect("tempdir");
            let script = format!(
                r#"#!/bin/sh
cd "{dir}"
echo "$*" >> log
steered() {{ echo '{{"session":{{"id":"ses_1","status":"running"}},"outcome":"steered"}}'; }}
case "$1 $2" in
  "session steer") {steer} ;;
  "session resume") echo "continuing existing session: ses_1" >&2; printf "resumed" ;;
  "session stop") echo '{{"outcome":"stopped"}}' ;;
  exec*)
    while [ ! -e open ]; do sleep 0.01; done
    echo "created new session: ses_1" >&2
    while :; do
      if [ -e print ]; then printf BANANA; exit 0; fi
      if [ -e quit ]; then exit 0; fi
      if [ -e fail ]; then exit 3; fi
      sleep 0.01
    done ;;
esac
"#,
                dir = dir.path().display()
            );
            let path = dir.path().join("fake-aside");
            std::fs::write(&path, script).expect("write script");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            Self { dir }
        }

        fn client(&self, host: Option<&str>) -> TestClient {
            let mut config = config(self.dir.path(), self.dir.path().join("fake-aside"), None);
            config.host = host.map(str::to_owned);
            TestClient::start(config)
        }

        fn touch(&self, name: &str) {
            std::fs::write(self.dir.path().join(name), "").expect("touch");
        }

        fn log(&self) -> Vec<String> {
            let log = std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default();
            let mine = |line: &&str| line.starts_with("exec") || line.starts_with("session");
            log.lines().filter(mine).map(str::to_owned).collect()
        }

        async fn logged(&self, count: usize, start: &str) {
            for _ in 0..1000 {
                if self
                    .log()
                    .iter()
                    .filter(|line| line.starts_with(start))
                    .count()
                    >= count
                {
                    return;
                }
                // discipline-allow: test-fixed-sleep bounded poll for a line the fake CLI logs
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("no {start} in {:?}", self.log());
        }
    }

    #[tokio::test]
    async fn a_steer_reaches_the_attached_cli_which_prints_its_answer() {
        let cli = FakeCli::new("steered");
        cli.touch("open");
        let mut client = cli.client(Some("local"));
        let session = open_session(&mut client).await;
        let first = prompt(&mut client, &session, "count").await;
        // Dashes in front are text, not options.
        let steer = prompt(&mut client, &session, "--say BANANA").await;
        let (answered, _) = answers(&mut client, &[first]).await;
        assert_eq!(answered, all(&[(first, "end_turn")]));
        cli.touch("print");
        let (answered, text) = answers(&mut client, &[steer]).await;
        assert_eq!(answered, all(&[(steer, "end_turn")]));
        assert_eq!(text, "BANANA");
        let log = cli.log();
        assert_eq!(log.len(), 3, "{log:?}");
        assert!(log[0].starts_with("exec "), "{log:?}");
        assert_eq!(
            log[1],
            "session steer --host local --json ses_1 -- --say BANANA"
        );
        // Aside confirms a steer after the end of a run too, so nothing may be left working.
        assert_eq!(log[2], "session stop --host local --json ses_1");
        client.shutdown().await;
    }

    #[tokio::test]
    async fn a_steer_the_cli_refuses_gets_the_error_and_the_turn_goes_on() {
        let cli = FakeCli::new("echo 'steer rejects non-local hosts' >&2; exit 1");
        cli.touch("open");
        let mut client = cli.client(Some("other-mac"));
        let session = open_session(&mut client).await;
        let first = prompt(&mut client, &session, "count").await;
        let steer = prompt(&mut client, &session, "say BANANA").await;
        let (answered, _) = answers(&mut client, &[steer]).await;
        assert_eq!(answered, all(&[(steer, "-32603")]));
        cli.touch("print");
        let (answered, text) = answers(&mut client, &[first]).await;
        assert_eq!(answered, all(&[(first, "end_turn")]));
        assert_eq!(text, "BANANA");
        client.shutdown().await;
    }

    /// The CLI fails after Aside took a steer: nothing stays at work behind the error.
    #[tokio::test]
    async fn a_run_that_fails_after_a_steer_is_stopped() {
        let cli = FakeCli::new("steered");
        cli.touch("open");
        let mut client = cli.client(None);
        let session = open_session(&mut client).await;
        let first = prompt(&mut client, &session, "count").await;
        let steer = prompt(&mut client, &session, "say BANANA").await;
        let (answered, _) = answers(&mut client, &[first]).await;
        assert_eq!(answered, all(&[(first, "end_turn")]));
        cli.touch("fail");
        let (answered, _) = answers(&mut client, &[steer]).await;
        assert_eq!(answered, all(&[(steer, "-32603")]));
        assert_eq!(cli.log().last().expect("log"), "session stop --json ses_1");
        client.shutdown().await;
    }

    /// Aside confirms a steer on an idle session too and runs it with nobody attached. That run is
    /// stopped, and the message runs where its answer is read.
    #[tokio::test]
    async fn a_steer_after_the_end_of_the_run_is_stopped_and_runs_again() {
        for steer in ["touch quit; steered", "touch quit; sleep 5; steered"] {
            let cli = FakeCli::new(steer);
            cli.touch("open");
            let mut client = cli.client(None);
            let session = open_session(&mut client).await;
            let first = prompt(&mut client, &session, "count").await;
            let steer = prompt(&mut client, &session, "say BANANA").await;
            let (answered, text) = answers(&mut client, &[first, steer]).await;
            assert_eq!(answered, all(&[(first, "end_turn"), (steer, "end_turn")]));
            assert_eq!(text, "resumed");
            assert_eq!(
                cli.log()[1..],
                [
                    "session steer --json ses_1 -- say BANANA",
                    "session stop --json ses_1",
                    "session resume ses_1 -- say BANANA",
                ]
            );
            client.shutdown().await;
        }
    }

    #[tokio::test]
    async fn a_steer_is_taken_back_before_the_session_is_open() {
        let cli = FakeCli::new("steered");
        let mut client = cli.client(None);
        let session = open_session(&mut client).await;
        let first = prompt(&mut client, &session, "count").await;
        let steer = prompt(&mut client, &session, "say BANANA").await;
        cli.logged(1, "exec").await;
        let request = json!({ "requestId": steer });
        client
            .send_raw(json!({ "jsonrpc": "2.0", "method": "$/cancel_request", "params": request }))
            .await;
        let (answered, _) = answers(&mut client, &[steer]).await;
        assert_eq!(answered, all(&[(steer, "-32800")]));
        cli.touch("print");
        cli.touch("open");
        let (answered, text) = answers(&mut client, &[first]).await;
        assert_eq!(answered, all(&[(first, "end_turn")]));
        assert_eq!(text, "BANANA");
        assert_eq!(cli.log().len(), 1, "{:?}", cli.log());
        client.shutdown().await;
    }

    /// A steer that was never sent goes back to the client, which has a queue the person sees.
    #[tokio::test]
    async fn a_steer_that_was_never_sent_is_answered_before_the_turn() {
        let cli = FakeCli::new("steered");
        let mut client = cli.client(None);
        let session = open_session(&mut client).await;
        let first = prompt(&mut client, &session, "count").await;
        let steer = prompt(&mut client, &session, "/proactive say BANANA").await;
        cli.touch("print");
        cli.touch("open");
        let (answered, _) = answers(&mut client, &[first, steer]).await;
        assert_eq!(answered[0].0, steer, "{answered:?}");
        assert!(answered[0].1.starts_with('-'), "{answered:?}");
        assert_eq!(answered[1], (first, "end_turn".to_owned()));
        client.shutdown().await;
    }

    #[tokio::test]
    async fn a_cancel_stops_a_steer_on_its_way_before_the_session() {
        let cli = FakeCli::new(
            "while [ ! -e release ]; do sleep 0.01; done; echo 'session steer LATE' >> log; steered",
        );
        cli.touch("open");
        let mut client = cli.client(None);
        let session = open_session(&mut client).await;
        let first = prompt(&mut client, &session, "count").await;
        let steer = prompt(&mut client, &session, "say BANANA").await;
        cli.logged(1, "session steer").await;
        client
            .send_request("session/cancel", json!({ "sessionId": session }))
            .await;
        let (answered, _) = answers(&mut client, &[first, steer]).await;
        assert_eq!(answered, all(&[(steer, "cancelled"), (first, "cancelled")]));
        cli.touch("release");
        // discipline-allow: test-fixed-sleep a steer that still ran would log within its 10 ms poll
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(cli.log().last().expect("log"), "session stop --json ses_1");
        client.shutdown().await;
    }

    /// Turns of two sessions run beside each other, and neither takes the other for one left behind.
    #[tokio::test]
    async fn a_second_session_neither_waits_for_the_first_nor_stops_it() {
        let cli = FakeCli::new("steered");
        cli.touch("open");
        let mut one = cli.client(None);
        let first_session = open_session(&mut one).await;
        let second_session = new_session(&mut one).await;
        // Another bridge process of the same account, as each GOAT thread has its own.
        let mut other = cli.client(None);
        let third_session = open_session(&mut other).await;
        let first = prompt(&mut one, &first_session, "count").await;
        cli.logged(1, "exec").await;
        let second = prompt(&mut one, &second_session, "count").await;
        let third = prompt(&mut other, &third_session, "count").await;
        cli.logged(3, "exec").await;
        cli.touch("print");
        let (mut answered, _) = answers(&mut one, &[first, second]).await;
        answered.sort();
        assert_eq!(answered, all(&[(first, "end_turn"), (second, "end_turn")]));
        let (answered, _) = answers(&mut other, &[third]).await;
        assert_eq!(answered, all(&[(third, "end_turn")]));
        assert_eq!(cli.log().len(), 3, "{:?}", cli.log());
        one.shutdown().await;
        other.shutdown().await;
    }

    #[tokio::test]
    async fn deleting_a_remote_session_archives_it_without_the_cli() {
        let cli = FakeCli::new("steered");
        let mut remote = Remote::start().await;
        let config = config(
            cli.dir.path(),
            cli.dir.path().join("fake-aside"),
            Some(remote.url.clone()),
        );
        let mut client = TestClient::start(config);
        let session = open_session(&mut client).await;
        let turn = prompt(&mut client, &session, "count").await;
        remote.submitted().await;
        remote.turn_end("completed");
        answers(&mut client, &[turn]).await;
        let (deleted, _) = client
            .call("session/delete", json!({ "sessionId": session }))
            .await;
        assert!(deleted.get("error").is_none(), "{deleted}");
        assert_eq!(remote.called("sessions.archive"), 1);
        assert!(cli.log().is_empty(), "{:?}", cli.log());
        client.shutdown().await;
        remote.server.abort();
    }
}
