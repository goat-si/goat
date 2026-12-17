//! `pen_dial` under `GOAT_PEN_IMPL` (Phase 0 blueprint, "One implementation check"): with `rust` selected a Go daemon
//! receives only `{"op":"status","continue":true}` and the dial fails without a pipe, for `service.dial`,
//! `service.dial.direct` and `service.dial.primary`; with the default the request goes out alone and a Rust leftover's
//! refusal or marked answer fails the dial without a pipe, as does a Rust daemon the supervisor reports.

use std::path::PathBuf;
use std::time::Duration;

use goat2_mesh::pen::{
    IMPL_CHECK_LINE, PenChannel, PenImpl, PenNode, ServiceTarget, encode_key32, report_rust_daemon,
};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixListener;

use super::uds::{DialOp, Limits, Outcome, try_open_as};
use super::*;

const ID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const GO_STATUS: &str = r#"{"nodeId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","version":"1.21.0","pid":42}"#;
const RUST_STATUS: &str = r#"{"impl":"rust","version":"pen dev","pid":7}"#;
const REFUSED: &str = r#"{"error":"pen impl: unverified client","code":"impl_unverified"}"#;

fn target() -> ServiceTarget {
    ServiceTarget {
        node_id: ID.into(),
        noise_pub: encode_key32(&[7u8; 32]),
    }
}

fn ready(marker: bool) -> String {
    let mut v = serde_json::json!({"t": "ready", "nodeId": ID, "noisePub": encode_key32(&[7u8; 32]), "path": "relay https://r.example"});
    if marker {
        v["impl"] = "rust".into();
    }
    v.to_string()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let dir = std::env::temp_dir().join(format!("g2pi-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("channel"), "release\n").unwrap();
        Scratch(dir)
    }

    fn node(&self) -> PenNode {
        PenNode {
            dir: self.0.clone(),
            channel: PenChannel::Release,
        }
    }

    /// A goat2-pen stand-in that records every start in `spawns`, then acts as an exact pipe that echoes.
    fn pen(&self) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let p = self.0.join("pen");
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\necho start >> '{}/spawns'\nprintf 'pen-ready v1 %s %s\\npen-path v1 relay https://r.example\\n' \"$3\" \"$5\" >&2\nexec cat\n",
                self.0.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn spawns(&self) -> usize {
        std::fs::read_to_string(self.0.join("spawns"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A stand-in daemon for one connection: answers each request line with the next answer, then records what else
/// arrives until the host hangs up. Bound before the host connects (its readiness).
fn daemon(node: &PenNode, answers: Vec<String>) -> tokio::task::JoinHandle<Vec<u8>> {
    let listener = UnixListener::bind(node.socket_path()).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut r = BufReader::new(stream);
        let mut seen = Vec::new();
        for answer in answers {
            let mut line = Vec::new();
            if r.read_until(b'\n', &mut line).await.unwrap() == 0 {
                return seen;
            }
            seen.extend_from_slice(&line);
            if !answer.is_empty() {
                r.get_mut()
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .unwrap();
            }
        }
        r.get_mut().shutdown().await.unwrap();
        r.read_to_end(&mut seen).await.unwrap();
        seen
    })
}

const OPS: [DialOp<'static>; 3] = [
    DialOp::Any,
    DialOp::Direct,
    DialOp::Primary("https://fallback.example"),
];

#[tokio::test]
async fn rust_selected_a_go_daemon_gets_only_the_check_and_the_dial_fails_without_a_pipe() {
    for op in OPS {
        let s = Scratch::new();
        let node = s.node();
        let seen = daemon(&node, vec![GO_STATUS.into()]);
        let out = try_open_as(
            &node,
            &target(),
            "goat2",
            Limits::default(),
            op,
            PenImpl::Rust,
        )
        .await;
        match out {
            Outcome::Failed(PenOpenError::ImplCheck(e)) => {
                assert_eq!(e, goat2_mesh::pen::IMPL_MISMATCH_GO, "{op:?}")
            }
            Outcome::Failed(e) => panic!("{op:?}: {e:?}"),
            Outcome::Open(_) => panic!("{op:?}: opened"),
            Outcome::Fallback => panic!("{op:?}: fell back"),
        }
        assert_eq!(seen.await.unwrap(), IMPL_CHECK_LINE, "{op:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn rust_selected_a_silent_daemon_fails_without_a_pipe() {
    let s = Scratch::new();
    let node = s.node();
    let listener = UnixListener::bind(node.socket_path()).unwrap();
    let held = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut seen = Vec::new();
        let mut r = BufReader::new(stream);
        let _ = r.read_to_end(&mut seen).await;
        seen
    });
    let limits = Limits {
        connect: Duration::from_secs(2),
        answer: Duration::from_secs(25),
    };
    let out = try_open_as(
        &node,
        &target(),
        "goat2",
        limits,
        DialOp::Any,
        PenImpl::Rust,
    )
    .await;
    assert!(
        matches!(out, Outcome::Failed(PenOpenError::ImplCheck(_))),
        "a check without an answer never falls back"
    );
    assert_eq!(held.await.unwrap(), IMPL_CHECK_LINE);
}

#[tokio::test]
async fn rust_selected_a_rust_daemon_carries_the_dial_on_the_checked_connection() {
    let s = Scratch::new();
    let node = s.node();
    let seen = daemon(&node, vec![RUST_STATUS.into(), ready(true)]);
    let out = try_open_as(
        &node,
        &target(),
        "goat2",
        Limits::default(),
        DialOp::Any,
        PenImpl::Rust,
    )
    .await;
    let Outcome::Open(stream) = out else {
        panic!("not opened");
    };
    drop(stream);
    let seen = String::from_utf8(seen.await.unwrap()).unwrap();
    let mut lines = seen.lines();
    assert_eq!(Some("{\"op\":\"status\",\"continue\":true}"), lines.next());
    assert_eq!(op_of(lines.next().unwrap()), "service.dial", "{seen}");
}

#[tokio::test]
async fn rust_selected_no_node_is_the_rust_pipe() {
    let s = Scratch::new();
    let out = try_open_as(
        &s.node(),
        &target(),
        "goat2",
        Limits::default(),
        DialOp::Any,
        PenImpl::Rust,
    )
    .await;
    assert!(matches!(out, Outcome::Fallback));
}

/// The default path: the request alone; a Rust leftover's refusal and its marked `t=ready` fail the dial, never a pipe.
#[tokio::test]
async fn default_path_types_a_rust_refusal_and_a_marked_ready() {
    for op in OPS {
        for answer in [REFUSED.to_owned(), ready(true)] {
            let s = Scratch::new();
            let node = s.node();
            let seen = daemon(&node, vec![answer.clone()]);
            let out = try_open_as(
                &node,
                &target(),
                "goat2",
                Limits::default(),
                op,
                PenImpl::Go,
            )
            .await;
            assert!(
                matches!(out, Outcome::Failed(PenOpenError::ImplRefused)),
                "{op:?} {answer}"
            );
            let seen = String::from_utf8(seen.await.unwrap()).unwrap();
            assert_eq!(seen.lines().count(), 1, "{seen}");
            assert_eq!(op_of(&seen), op_name(op), "{seen}");
        }
    }
    // the public open with a recording pen: the refusal starts no pipe
    let s = Scratch::new();
    let node = s.node();
    let _seen = daemon(&node, vec![REFUSED.into()]);
    let err = open_pen_service(&node, &s.pen(), &target(), "goat2")
        .await
        .err();
    assert!(matches!(err, Some(PenOpenError::ImplRefused)), "{err:?}");
    assert_eq!(s.spawns(), 0);
}

fn op_of(line: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
    v["op"].as_str().unwrap().to_owned()
}

fn op_name(op: DialOp<'_>) -> &'static str {
    match op {
        DialOp::Any => "service.dial",
        DialOp::Direct => "service.dial.direct",
        DialOp::Primary(_) => "service.dial.primary",
    }
}

/// Go answers on the default path behave as before: an unmarked ready opens.
#[tokio::test]
async fn default_path_go_ready_opens_as_before() {
    let s = Scratch::new();
    let node = s.node();
    let seen = daemon(&node, vec![ready(false)]);
    let out = try_open_as(
        &node,
        &target(),
        "goat2",
        Limits::default(),
        DialOp::Any,
        PenImpl::Go,
    )
    .await;
    assert!(matches!(out, Outcome::Open(_)));
    drop(out);
    let seen = String::from_utf8(seen.await.unwrap()).unwrap();
    assert_eq!(op_of(&seen), "service.dial", "{seen}");
}

/// While the supervisor reports a Rust daemon for the node, the default path starts no pipe; once it reports none,
/// the pipe runs as before.
#[tokio::test]
async fn the_pipe_waits_while_a_rust_daemon_is_reported() {
    let s = Scratch::new();
    let node = s.node();
    report_rust_daemon(&node.dir, true);
    let err = open_pen_service(&node, &s.pen(), &target(), "goat2")
        .await
        .err();
    assert!(matches!(err, Some(PenOpenError::ImplRefused)), "{err:?}");
    assert_eq!(s.spawns(), 0);
    report_rust_daemon(&node.dir, false);
    let stream = open_pen_service(&node, &s.pen(), &target(), "goat2")
        .await
        .unwrap();
    assert!(stream.is_pipe());
    drop(stream);
    assert_eq!(s.spawns(), 1);
}
