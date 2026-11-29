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
        r#"echo "$@" > '{}'; printf 'pen-ready v1 %s %s\nafter\n' "$3" "$5" >&2; exec cat"#,
        args.display()
    ));
    let mut s = open_service(&f.node(), &pen, &target(), "goat2")
        .await
        .unwrap();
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
        let deadline_case = body == "exec sleep 30";
        // AGENTS.md (owner 2026-11-30): no deadline may race the stand-in's start. The cases that fail fast get a
        // deadline far past any start-up (60 s) and are timed from the stand-in's proven start (its pid file);
        // the deadline case answers Deadline whether or not the stand-in got to run, so its 1.5 s races nothing.
        let deadline = if deadline_case {
            Duration::from_millis(1500)
        } else {
            Duration::from_secs(60)
        };
        let (node, dial_pen) = (f.node(), pen.clone());
        let dial =
            tokio::spawn(
                async move { open_with(&node, &dial_pen, &target(), "goat2", deadline).await },
            );
        let started = if deadline_case {
            None
        } else {
            Some((
                pid_in(&wait_for(&f.dir.join("pid")).await),
                std::time::Instant::now(),
            ))
        };
        let e = dial.await.unwrap().err().unwrap();
        assert!(want(&e), "{body}: {e:?}");
        if let Some((_, at)) = &started {
            assert!(
                at.elapsed() < Duration::from_secs(5),
                "{body}: not within 5 s of its start"
            );
        }
        // The deadline case may kill the stand-in before its first command on a loaded machine (Dev gate,
        // mac-studio): then there is no pid file. That case still proves the child is reaped: open_with
        // answers Deadline only after kill() waited for its exit (it answers Cleanup otherwise). Every other
        // case fails only after the pid is written, so its file must hold a pid. The stand-ins publish the pid
        // by rename, so a file is never seen empty (review of 71dfeb2d21a, cc-02 P2 1).
        let pid = match std::fs::read_to_string(f.dir.join("pid")) {
            Ok(text) => pid_in(&text),
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    && matches!(e, OpenError::Deadline) =>
            {
                continue;
            }
            Err(err) => panic!("{body}: {err}"),
        };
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

/// The file's contents once it exists (bounded: 10 s).
async fn wait_for(path: &std::path::Path) -> String {
    for _ in 0..500 {
        if let Ok(s) = std::fs::read_to_string(path)
            && s.ends_with('\n')
        {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} never appeared", path.display());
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
    let (node, dial_pen) = (f.node(), pen.clone());
    let dial =
        tokio::spawn(async move { open_service(&node, &dial_pen, &target(), "goat2").await });
    // give up once the stand-in is surely running (its pid written), not after a fixed time
    let pid = pid_in(&wait_for(&f.dir.join("pid")).await);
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
    let pen = f.pen(&format!(
        "sleep 30 & echo $! > '{0}/kid.tmp' && mv '{0}/kid.tmp' '{0}/kid'; exit 3",
        f.dir.display()
    ));
    // timed from the stand-in's proven start (the descendant's pid file), with a deadline far past it (AGENTS.md)
    let (node, dial_pen) = (f.node(), pen.clone());
    let dial = tokio::spawn(async move {
        open_with(
            &node,
            &dial_pen,
            &target(),
            "goat2",
            Duration::from_secs(60),
        )
        .await
    });
    let kid = pid_in(&wait_for(&f.dir.join("kid")).await);
    let started = std::time::Instant::now();
    let e = dial.await.unwrap().err().unwrap();
    assert!(matches!(e, OpenError::Exit), "{e:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "waited for the deadline instead of the exit"
    );
    let _ = std::process::Command::new("kill").arg(kid.trim()).status();
}

#[tokio::test]
async fn a_pipe_that_ignores_sigterm_is_still_stopped() {
    let f = Fixture::new();
    let pen = f.pen(&format!(
        "echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; trap '' TERM; echo 'not the ready line' >&2; exec sleep 30",
        f.dir.display()
    ));
    // the wrong line comes after the pid is written, so the kill always meets a running, TERM-deaf shell
    let e = open_with(&f.node(), &pen, &target(), "goat2", Duration::from_secs(30))
        .await
        .err()
        .unwrap();
    assert!(matches!(e, OpenError::Line), "{e:?}");
    let pid = pid_in(&std::fs::read_to_string(f.dir.join("pid")).unwrap());
    assert!(gone(&pid), "killed and reaped before the error returned");
}

#[tokio::test]
async fn stdout_written_just_before_the_ready_line_fails_but_a_closed_stdout_does_not() {
    let f = Fixture::new();
    let early = f.pen(r#"printf x; printf 'pen-ready v1 %s %s\n' "$3" "$5" >&2; exec sleep 30"#);
    let e = open_service(&f.node(), &early, &target(), "goat2")
        .await
        .err()
        .unwrap();
    assert!(matches!(e, OpenError::Stdout), "{e:?}");
    let closed = f.pen(&format!(
        r#"echo $$ > '{0}/pid.tmp' && mv '{0}/pid.tmp' '{0}/pid'; exec 1>&-; printf 'pen-ready v1 %s %s\n' "$3" "$5" >&2; exec sleep 30"#,
        f.dir.display()
    ));
    let mut s = open_service(&f.node(), &closed, &target(), "goat2")
        .await
        .unwrap();
    let mut b = Vec::new();
    assert_eq!(s.read_to_end(&mut b).await.unwrap(), 0);
    let pid = pid_in(&std::fs::read_to_string(f.dir.join("pid")).unwrap());
    let _ = std::process::Command::new("kill").arg(pid.trim()).status();
    s.wait().await.unwrap();
}
