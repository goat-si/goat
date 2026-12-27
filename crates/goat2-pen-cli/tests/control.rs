#![cfg(unix)]
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Output},
    thread,
};
fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
        .env_clear()
        .env("HOME", home)
        .env("GOAT2_PEN_HOME", home)
        .args(args)
        .output()
        .unwrap()
}
fn home() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("p1c-")
        .tempdir_in("/tmp")
        .unwrap()
}
#[test]
fn checked_connections() {
    for kind in [
        "go", "rust", "replace", "silent", "refuse", "extra", "long", "eof",
    ] {
        let dir = home();
        let path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let copy = path.clone();
        let worker = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            assert_eq!(first, "{\"op\":\"status\",\"continue\":true}\n");
            if kind == "silent" {
                let mut more = String::new();
                reader.read_line(&mut more).unwrap();
                assert!(more.is_empty());
                return;
            }
            let status = if kind == "go" {
                "{}\n"
            } else if kind == "extra" {
                "{\"impl\":\"rust\"}\nextra"
            } else {
                "{\"impl\":\"rust\"}\n"
            };
            // review r2: a status of 65,537 bytes with its LF is over Go's 64 KiB line limit
            let long = format!(
                "{{\"impl\":\"rust\",\"x\":\"{}\"}}\n",
                "a".repeat(65_537 - 23)
            );
            let status = if kind == "long" {
                long.as_str()
            } else {
                status
            };
            let other = if kind == "replace" {
                std::fs::remove_file(&copy).unwrap();
                let l = UnixListener::bind(&copy).unwrap();
                l.set_nonblocking(true).unwrap();
                Some(l)
            } else {
                None
            };
            if kind == "long" {
                assert_eq!(status.len(), 65_537);
            }
            let _ = socket.write_all(status.as_bytes());
            if kind == "eof" {
                // review r2: a Rust status and then the daemon's end is no Rust daemon waiting for the request
                socket.shutdown(std::net::Shutdown::Write).unwrap();
            }
            let mut second = String::new();
            let _ = reader.read_line(&mut second);
            if kind == "go" || kind == "extra" || kind == "long" || kind == "eof" {
                assert!(second.is_empty());
                return;
            }
            assert_eq!(second, "{\"op\":\"impl.yield\"}\n");
            if let Some(l) = other {
                assert!(matches!(l.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
            }
            let response = if kind == "refuse" {
                "{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n"
            } else {
                "{\"t\":\"yielding\"}\n"
            };
            socket.write_all(response.as_bytes()).unwrap();
        });
        let output = run(dir.path(), &["yield"]);
        worker.join().unwrap();
        assert_eq!(
            output.status.code(),
            Some(if kind == "rust" || kind == "replace" {
                0
            } else {
                1
            }),
            "{kind}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if kind == "go" {
            assert!(String::from_utf8_lossy(&output.stderr).contains("is Go goat2-pen"));
        }
        if kind == "refuse" {
            assert_eq!(output.stderr, b"pen: pen impl: unverified client\n");
        }
    }
}
/// A Go daemon from an earlier GOAT version: every request is refused with the way to move the node, and down stops it.
#[test]
fn down_stops_a_go_daemon_and_other_verbs_say_so() {
    let dir = home();
    let listener = UnixListener::bind(dir.path().join("control.sock")).unwrap();
    let worker = thread::spawn(move || {
        let mut seen = Vec::new();
        for answer in [
            "{\"version\":\"0.1.0\"}\n",
            "{\"version\":\"0.1.0\"}\n",
            "{\"ok\":true}\n",
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(socket.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            seen.push(line);
            socket.write_all(answer.as_bytes()).unwrap();
        }
        seen
    });
    let ls = run(dir.path(), &["ls"]);
    let said = String::from_utf8_lossy(&ls.stderr).into_owned();
    assert_eq!(ls.status.code(), Some(1), "{said}");
    assert!(
        said.contains("goat2-pen down") && said.contains("goat2-pen up"),
        "{said}"
    );
    let down = run(dir.path(), &["down"]);
    let said = String::from_utf8_lossy(&down.stderr).into_owned();
    assert_eq!(down.status.code(), Some(0), "{said}");
    assert_eq!(down.stdout, b"stopped pen\n");
    let check = "{\"op\":\"status\",\"continue\":true}\n";
    assert_eq!(
        worker.join().unwrap(),
        [check, check, "{\"op\":\"stop\"}\n"]
    );
}

/// With no daemon, yield says so. Since Phase 4a-1 `up` without `--foreground` starts the node (before it, D6, it
/// exited 2): on a scratch home it runs detached and installs no OS service under HOME (tests/up_service.rs has the
/// rest). `down` runs before any assertion, so a failed one leaves no daemon behind.
#[test]
fn no_service_and_no_daemon() {
    let dir = home();
    let out = run(dir.path(), &["yield"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no daemon answers"));
    let up = run(dir.path(), &["up"]);
    let down = run(dir.path(), &["down"]);
    assert_eq!(
        up.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&up.stderr)
    );
    assert_eq!(
        down.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    assert!(!dir.path().join("Library").exists());
    assert!(!dir.path().join(".config").exists());
}

/// Review r1 finding 3: yield checks the folder's channel before any socket, as Go's state.OpenDir does. A folder of
/// the other node, the other channel's default folder, and a node folder without a record are refused, and a daemon
/// listening there gets no connection.
#[test]
fn yield_refuses_the_other_channels_folders_before_any_socket() {
    fn listening(dir: &Path) -> UnixListener {
        std::fs::create_dir_all(dir).unwrap();
        let l = UnixListener::bind(dir.join("control.sock")).unwrap();
        l.set_nonblocking(true).unwrap();
        l
    }
    fn untouched(l: &UnixListener) {
        assert!(matches!(l.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    }
    let yield_in = |user: &Path, home: &Path, bin: &str| {
        Command::new(bin)
            .env_clear()
            .env("HOME", user)
            .env("GOAT2_PEN_HOME", home)
            .env("GOAT2_DEV_PEN_HOME", home)
            .arg("yield")
            .output()
            .unwrap()
    };
    let release = env!("CARGO_BIN_EXE_goat2-pen-rust");
    let dev = env!("CARGO_BIN_EXE_goat2-dev-pen-rust");

    // a folder whose record names the other node, both ways
    for (bin, record, want) in [(release, "dev", "release"), (dev, "release", "dev")] {
        let user = home();
        let node = user.path().join("n");
        let l = listening(&node);
        std::fs::write(node.join("channel"), format!("{record}\n")).unwrap();
        let out = yield_in(user.path(), &node, bin);
        assert_eq!(out.status.code(), Some(1));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains(&format!("belongs to the {record} Pen 2 node"))
                && err.contains(&format!("is the {want} one")),
            "{err}"
        );
        untouched(&l);
    }
    // the other channel's default folder, even with no record
    for (bin, other) in [(release, ".goat2-dev"), (dev, ".goat2")] {
        let user = home();
        let node = user.path().join(other).join("pen");
        let l = listening(&node);
        let out = yield_in(user.path(), &node, bin);
        assert_eq!(out.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("is the other Pen 2 channel's default folder")
        );
        untouched(&l);
    }
    // a node folder without a record that is not this channel's default
    let user = home();
    let node = user.path().join("n");
    let l = listening(&node);
    std::fs::write(node.join("identity.json"), "{}").unwrap();
    let out = yield_in(user.path(), &node, release);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("holds a Pen 2 node but no channel record")
    );
    untouched(&l);
    assert!(!node.join("channel").exists(), "yield writes no record");
}
