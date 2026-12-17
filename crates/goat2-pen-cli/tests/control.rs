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
