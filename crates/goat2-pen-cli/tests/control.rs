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
    for kind in ["go", "rust", "replace", "silent", "refuse", "extra"] {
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
            let other = if kind == "replace" {
                std::fs::remove_file(&copy).unwrap();
                let l = UnixListener::bind(&copy).unwrap();
                l.set_nonblocking(true).unwrap();
                Some(l)
            } else {
                None
            };
            socket.write_all(status.as_bytes()).unwrap();
            let mut second = String::new();
            reader.read_line(&mut second).unwrap();
            if kind == "go" || kind == "extra" {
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
#[test]
fn no_service_and_no_daemon() {
    let dir = home();
    let out = run(dir.path(), &["up"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let out = run(dir.path(), &["yield"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no daemon answers"));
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
