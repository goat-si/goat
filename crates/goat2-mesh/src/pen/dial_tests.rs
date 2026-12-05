use std::path::PathBuf;
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;
use crate::pen::PenChannel;

const ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const KEY: &str = "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU";

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = std::env::temp_dir().join(format!("goat2-mesh-dial-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("channel"), "release\n").unwrap();
        Fixture { dir }
    }
    /// A stand-in for goat2-pen: a shell script with this body ($3 node id, $5 key, $7 home, $8 @service).
    fn pen(&self, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let p = self.dir.join(format!("pen-{}", rand::random::<u32>()));
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    fn node(&self) -> PenNode {
        PenNode {
            dir: self.dir.clone(),
            channel: PenChannel::Release,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn target() -> ServiceTarget {
    ServiceTarget {
        node_id: ID.into(),
        noise_pub: KEY.into(),
    }
}

#[tokio::test]
async fn a_ready_line_opens_a_two_way_stream_with_the_exact_arguments_and_a_stderr_tail() {
    let f = Fixture::new();
    let args = f.dir.join("args");
    let pen = f.pen(&format!(
        r#"echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; echo "$@" > '{1}'; printf 'pen-ready v1 %s %s\nafter\n' "$3" "$5" >&2; exec cat"#,
        f.dir.display(),
        args.display()
    ));
    let (arm, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
    arm_after_pid(&f, arm, &mut dial).await;
    let mut s = settle(dial).await.unwrap();
    s.write_all(b"ping").await.unwrap();
    s.shutdown().await.unwrap();
    let mut back = String::new();
    s.read_to_string(&mut back).await.unwrap();
    assert_eq!(back, "ping");
    assert!(s.wait().await.unwrap().success());
    assert_eq!(s.stderr_tail(), "after\n");
    assert_eq!(
        std::fs::read_to_string(&args).unwrap().trim(),
        format!(
            "pipe --node {ID} --noise {KEY} --home {} @goat2",
            f.dir.display()
        )
    );
}

#[tokio::test]
async fn every_wrong_start_is_refused_and_leaves_no_child() {
    let f = Fixture::new();
    type Check = fn(&OpenError) -> bool;
    let cases: [(&str, Check); 5] = [
        (
            r#"printf 'pen-ready v1 cccccccccccccccccccccccccc %s\n' "$5" >&2; exec sleep 30"#,
            |e| matches!(e, OpenError::Line),
        ),
        (
            r#"head -c 200 /dev/zero | tr '\0' x >&2; exec sleep 30"#,
            |e| matches!(e, OpenError::Line),
        ),
        (
            r#"printf x; sleep 0.2; printf 'pen-ready v1 %s %s\n' "$3" "$5" >&2; exec sleep 30"#,
            |e| matches!(e, OpenError::Stdout),
        ),
        ("exit 3", |e| matches!(e, OpenError::Exit)),
        ("exec sleep 30", |e| matches!(e, OpenError::Deadline)),
    ];
    for (body, want) in cases {
        let _ = std::fs::remove_file(f.dir.join("pid")); // no pid of an earlier case
        let pen = f.pen(&format!(
            "echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; {body}",
            f.dir.display()
        ));
        // AGENTS.md (owner 2026-11-30): the deadline is armed only once the stand-in has proved it runs (its pid
        // file), so every case, the deadline case included, is tested against a running child. A fast-failing
        // case must answer within 5 s of its proven start (review of e5dd8e52021 and 5b7d4057037).
        let deadline_case = body == "exec sleep 30";
        let (arm, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
        let (pid, started) = arm_after_pid(&f, arm, &mut dial).await;
        let e = settle(dial).await.err().unwrap();
        assert!(want(&e), "{body}: {e:?}");
        if !deadline_case {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{body}: not within 5 s of its start"
            );
        }
        assert!(gone(&pid), "{body}: the child is still running");
    }
}

#[tokio::test]
async fn a_bad_target_or_the_other_channels_folder_spawns_nothing() {
    let f = Fixture::new();
    let marker = f.dir.join("ran");
    let pen = f.pen(&format!("touch '{}'", marker.display()));
    let bad_id = ServiceTarget {
        node_id: "B".repeat(26),
        ..target()
    };
    let bad_key = ServiceTarget {
        noise_pub: "x".into(),
        ..target()
    };
    assert!(matches!(
        open_service(&f.node(), &pen, &bad_id, "goat2").await,
        Err(OpenError::Invalid(_))
    ));
    assert!(matches!(
        open_service(&f.node(), &pen, &bad_key, "goat2").await,
        Err(OpenError::Invalid(_))
    ));
    assert!(matches!(
        open_service(&f.node(), &pen, &target(), "a.b").await,
        Err(OpenError::Invalid(_))
    ));
    let dev = PenNode {
        channel: PenChannel::Dev,
        ..f.node()
    };
    assert!(matches!(
        open_service(&dev, &pen, &target(), "goat2").await,
        Err(OpenError::Node(_))
    ));
    assert!(!marker.exists());
}

/// The pid a stand-in wrote: a positive decimal number, or the test fails (review of 0a0605b3ba3, P1: a
/// literal "$" made every "gone" check pass).
fn pid_in(text: &str) -> String {
    let pid = text.trim();
    assert!(
        pid.parse::<u32>().is_ok_and(|n| n > 0),
        "not a pid: {pid:?}"
    );
    pid.to_owned()
}

/// Gone means no such process, or one that exited and waits to be reaped. `ps -p` exits 1 with no output
/// for a pid it can't find; any other failure of ps fails the test rather than counting as gone (review of
/// 71dfeb2d21a, cc-02 P2 3).
fn gone(pid: &str) -> bool {
    let pid = pid_in(pid);
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid.trim()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    match out.status.code() {
        Some(0) => stat.trim().starts_with('Z'),
        Some(1) if stat.trim().is_empty() && out.stderr.is_empty() => true,
        other => panic!(
            "ps failed for {pid}: {other:?} {}",
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// The dial's answer, bounded: once its deadline is armed it answers within the deadline (5 s here) plus the
/// kill; 10 s means it hung. A hung dial is aborted and the abort is awaited (bounded), which kills its child
/// (reviews of e5dd8e52021 and 5b7d4057037).
async fn settle(
    mut dial: tokio::task::JoinHandle<Result<ServiceStream, OpenError>>,
) -> Result<ServiceStream, OpenError> {
    match tokio::time::timeout(Duration::from_secs(10), &mut dial).await {
        Ok(joined) => joined.unwrap(),
        Err(_) => {
            dial.abort();
            let _ = tokio::time::timeout(Duration::from_secs(5), dial).await;
            panic!("the dial did not answer within 10 s of its armed deadline");
        }
    }
}

/// A dial whose deadline is armed only when the returned sender fires (or never, if it is dropped).
///
/// On Linux a fresh stand-in script can fail to start with "text file busy" (ETXTBSY) while another test thread
/// forks with the script's write handle still open (rust-lang/rust#114554). That is the test harness, not the
/// dial, so the spawn is retried (bounded); every attempt waits for the same gate (lidge merge gate, 2026-11-30).
fn dial_gated(
    f: &Fixture,
    pen: &std::path::Path,
    deadline: Duration,
) -> (
    tokio::sync::watch::Sender<bool>,
    tokio::task::JoinHandle<Result<ServiceStream, OpenError>>,
) {
    let (arm, armed) = tokio::sync::watch::channel(false);
    let (node, pen) = (f.node(), pen.to_path_buf());
    let dial = tokio::spawn(async move {
        let mut tries = 0;
        loop {
            let mut armed = armed.clone();
            let gate = async move {
                if armed.wait_for(|on| *on).await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            match open_with_gate(&node, &pen, &target(), "goat2", deadline, gate).await {
                Err(OpenError::Spawn(e)) if e.raw_os_error() == Some(ETXTBSY) && tries < 50 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                answer => return answer,
            }
        }
    });
    (arm, dial)
}

/// errno ETXTBSY on Linux and macOS.
const ETXTBSY: i32 = 26;

/// The stand-in's pid once it is published (bounded: 10 s). A dial that ends first is reported with its own answer,
/// never as a missing pid (review of bf724d9c19c, P3 1).
async fn wait_pid(
    f: &Fixture,
    dial: &mut tokio::task::JoinHandle<Result<ServiceStream, OpenError>>,
) -> String {
    let path = f.dir.join("pid");
    let until = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        // finished is read before the file: a stand-in that published its pid and then exited (so the dial ended) is
        // still seen by the read below (review of bb288c8e7d3, P3)
        let finished = dial.is_finished();
        if let Ok(s) = std::fs::read_to_string(&path)
            && s.ends_with('\n')
        {
            return pid_in(&s);
        }
        if finished {
            let answer = match dial.await.unwrap() {
                Ok(_) => "a stream".to_owned(),
                Err(e) => format!("{e:?}"),
            };
            panic!("the dial ended before the stand-in published its pid: {answer}");
        }
        assert!(
            std::time::Instant::now() < until,
            "{} never appeared",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits (bounded) for the stand-in's pid, then arms the dial's deadline; returns the pid and the instant it was
/// armed (the proven start).
async fn arm_after_pid(
    f: &Fixture,
    arm: tokio::sync::watch::Sender<bool>,
    dial: &mut tokio::task::JoinHandle<Result<ServiceStream, OpenError>>,
) -> (String, std::time::Instant) {
    let pid = wait_pid(f, dial).await;
    let started = std::time::Instant::now();
    // the value stays true after the sender is dropped, so a retried spawn sees the gate open
    let _ = arm.send(true);
    (pid, started)
}

/// Kills the pid a stand-in's descendant publishes in this file, if it did, when the test ends however it ends.
struct KillOnDrop(PathBuf);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(&self.0) {
            let _ = std::process::Command::new("kill").arg(pid.trim()).status();
        }
    }
}

async fn eventually_gone(pid: &str) -> bool {
    for _ in 0..100 {
        if gone(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    false
}

#[tokio::test]
async fn a_caller_that_gives_up_before_the_ready_line_leaves_no_pipe_running() {
    let f = Fixture::new();
    let pen = f.pen(&format!(
        "echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; exec sleep 30",
        f.dir.display()
    ));
    // no deadline at all: the gate is never opened; the test gives up once the stand-in surely runs (its pid)
    let (_never, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
    let pid = wait_pid(&f, &mut dial).await;
    dial.abort();
    assert!(matches!(dial.await, Err(e) if e.is_cancelled()));
    assert!(
        eventually_gone(&pid).await,
        "the pipe outlived the cancelled dial"
    );
}

#[tokio::test]
async fn a_pipe_that_exits_while_a_descendant_holds_its_pipes_is_an_exit_at_once() {
    let f = Fixture::new();
    // cleanup owned before anything starts: whatever pid the descendant publishes is killed when the test ends
    let _kid = KillOnDrop(f.dir.join("kid"));
    let pen = f.pen(&format!(
        "sleep 30 & echo $! > '{0}/kid.tmp' && mv '{0}/kid.tmp' '{0}/kid'; echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; exit 3",
        f.dir.display()
    ));
    // the deadline is armed once the stand-in's pid exists; Exit must come within 5 s of that (AGENTS.md)
    let (arm, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
    let (_, started) = arm_after_pid(&f, arm, &mut dial).await;
    let e = settle(dial).await.err().unwrap();
    assert!(
        matches!(e, OpenError::Exit),
        "waited for the deadline instead of the exit: {e:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_pipe_that_ignores_sigterm_is_still_stopped() {
    let f = Fixture::new();
    let pen = f.pen(&format!(
        "echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; trap '' TERM; echo 'not the ready line' >&2; exec sleep 30",
        f.dir.display()
    ));
    // the wrong line comes after the pid is written, so the kill always meets a running, TERM-deaf shell; the
    // deadline is armed only after that pid exists
    let (arm, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
    let (pid, _) = arm_after_pid(&f, arm, &mut dial).await;
    let e = settle(dial).await.err().unwrap();
    assert!(matches!(e, OpenError::Line), "{e:?}");
    assert!(gone(&pid), "killed and reaped before the error returned");
}

#[tokio::test]
async fn stdout_written_just_before_the_ready_line_fails_but_a_closed_stdout_does_not() {
    let f = Fixture::new();
    let early = f.pen(&format!(
        r#"echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; printf x; printf 'pen-ready v1 %s %s\n' "$3" "$5" >&2; exec sleep 30"#,
        f.dir.display()
    ));
    let (arm, mut dial) = dial_gated(&f, &early, Duration::from_secs(5));
    let (pid, _) = arm_after_pid(&f, arm, &mut dial).await;
    let e = settle(dial).await.err().unwrap();
    assert!(matches!(e, OpenError::Stdout), "{e:?}");
    assert!(gone(&pid));
    let _ = std::fs::remove_file(f.dir.join("pid"));
    let closed = f.pen(&format!(
        r#"echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; exec 1>&-; printf 'pen-ready v1 %s %s\n' "$3" "$5" >&2; exec sleep 30"#,
        f.dir.display()
    ));
    let (arm, mut dial) = dial_gated(&f, &closed, Duration::from_secs(5));
    let (pid, _) = arm_after_pid(&f, arm, &mut dial).await;
    let mut s = settle(dial).await.unwrap();
    let mut b = Vec::new();
    assert_eq!(s.read_to_end(&mut b).await.unwrap(), 0);
    let _ = std::process::Command::new("kill").arg(pid.trim()).status();
    s.wait().await.unwrap();
}

/// A pipe that writes its path line with the ready line (Pen 1.9, CONTRACT "Exact dial and the ready line") gives
/// the stream that path, also when the two lines pass the 128-byte ready read; the path line stays in the stderr tail.
#[tokio::test]
async fn the_path_line_after_the_ready_line_names_the_sessions_path() {
    let long_relay = format!("https://{}.example", "r".repeat(100));
    for (line, want) in [
        (
            format!("pen-path v1 relay {long_relay}"),
            PenPath::Relay(Some(long_relay.clone())),
        ),
        (
            "pen-path v1 direct tailscale".to_owned(),
            PenPath::Direct(DirectClass::Tailscale),
        ),
        (
            "pen-path v1 direct lan".to_owned(),
            PenPath::Direct(DirectClass::Lan),
        ),
    ] {
        let f = Fixture::new();
        let pen = f.pen(&format!(
            r#"echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; printf 'pen-ready v1 %s %s\n{line}\n' "$3" "$5" >&2; exec cat"#,
            f.dir.display(),
        ));
        let (arm, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
        arm_after_pid(&f, arm, &mut dial).await;
        let mut s = settle(dial).await.unwrap();
        let mut path = s.path();
        let got = tokio::time::timeout(Duration::from_secs(10), path.wait_for(Option::is_some))
            .await
            .expect("the path line is read")
            .expect("the path line is read before stderr ends")
            .clone();
        assert_eq!(got, Some(want), "{line}");
        s.shutdown().await.unwrap();
        assert!(s.wait().await.unwrap().success());
        assert_eq!(s.stderr_tail(), format!("{line}\n"));
    }
}

/// An older pipe writes no path line: the path stays unknown (never direct), and watchers see it end with the pipe.
#[tokio::test]
async fn a_pipe_without_a_path_line_leaves_the_path_unknown() {
    for after in [
        "",
        "pen-path v2 direct lan\n",
        "some error text\npen-path v1 relay\n",
    ] {
        let f = Fixture::new();
        let pen = f.pen(&format!(
            r#"echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; printf 'pen-ready v1 %s %s\n{after}' "$3" "$5" >&2; exec cat"#,
            f.dir.display(),
        ));
        let (arm, mut dial) = dial_gated(&f, &pen, Duration::from_secs(5));
        arm_after_pid(&f, arm, &mut dial).await;
        let mut s = settle(dial).await.unwrap();
        let mut path = s.path();
        s.shutdown().await.unwrap();
        assert!(s.wait().await.unwrap().success());
        let ended = tokio::time::timeout(Duration::from_secs(10), path.wait_for(Option::is_some))
            .await
            .expect("the watch ends with the pipe");
        assert!(ended.is_err(), "{after:?}: a path was read");
        assert_eq!(*s.path().borrow(), None, "{after:?}");
    }
}

#[test]
fn path_lines_parse_exactly() {
    let ok = [
        ("pen-path v1 direct lan", PenPath::Direct(DirectClass::Lan)),
        (
            "pen-path v1 direct tailscale",
            PenPath::Direct(DirectClass::Tailscale),
        ),
        (
            "pen-path v1 direct other",
            PenPath::Direct(DirectClass::Other),
        ),
        (
            "pen-path v1 direct wan6",
            PenPath::Direct(DirectClass::Other),
        ),
        ("pen-path v1 relay", PenPath::Relay(None)),
        (
            "pen-path v1 relay https://pen-relay.example",
            PenPath::Relay(Some("https://pen-relay.example".into())),
        ),
        (
            "pen-path v1 relay https://user:secret@relay.example:8443/r?token=abc#frag",
            PenPath::Relay(Some("https://relay.example:8443/r".into())),
        ),
        ("pen-path v1 relay https://@/x", PenPath::Relay(None)),
        ("pen-path v1 relay relay.example", PenPath::Relay(None)),
    ];
    for (line, want) in ok {
        assert_eq!(parse_path_line(line.as_bytes()), Some(want), "{line}");
    }
    let long = format!("pen-path v1 relay https://{}", "r".repeat(600));
    for line in [
        "",
        "pen-path v2 direct lan",
        "pen-path v1 direct",
        "pen-path v1 direct ",
        "pen-path v1 direct lan extra",
        "pen-path v1 relay a b",
        "pen-path v1 relay ",
        "pen-path v1 tunnel x",
        "pen-ready v1 x y",
        "pen-path v1 relay https://a\rb",
        long.as_str(),
    ] {
        assert_eq!(parse_path_line(line.as_bytes()), None, "{line:?}");
    }
}
