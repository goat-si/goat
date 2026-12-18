//! The implementation check of goat2-pen-rust's own client verbs against fake daemons (P1-C's rules on this side):
//! bytes behind the check answer, even when its LF ends exactly on a read boundary, mean the daemon is not a Rust one
//! waiting for the request, so nothing is sent; an answer after the check may exceed the check's 64 KiB cap, as Go's
//! decoder reads it.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output};
use std::thread;

fn home() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("p2a-cc-")
        .tempdir_in("/tmp")
        .unwrap()
}

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
        .env_clear()
        .env("HOME", home)
        .env("GOAT2_PEN_HOME", home.join("pen"))
        .args(args)
        .output()
        .unwrap()
}

fn listen(home: &Path) -> UnixListener {
    std::fs::create_dir_all(home.join("pen")).unwrap();
    UnixListener::bind(home.join("pen/control.sock")).unwrap()
}

#[test]
fn bytes_behind_the_check_answer_refuse_the_daemon() {
    let dir = home();
    let l = listen(dir.path());
    let fake = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut first = String::new();
        r.read_line(&mut first).unwrap();
        assert_eq!(first, "{\"op\":\"status\",\"continue\":true}\n");
        // the LF is byte 4096, the client's read size; one more byte follows
        let head = "{\"impl\":\"rust\",\"version\":\"dev\",\"pid\":1,\"features\":[],\"x\":\"";
        let line = format!("{head}{}\"}}\n", "a".repeat(4096 - head.len() - 3));
        assert_eq!(line.len(), 4096);
        // one write, so the trailing byte is queued before the client looks for it
        s.write_all(format!("{line}x").as_bytes()).unwrap();
        let mut more = String::new();
        let _ = r.read_line(&mut more);
        more
    });
    let out = run(dir.path(), &["down"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unexpected data after the status"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fake.join().unwrap(), "", "no stop reached the fake");
}

#[test]
fn answers_after_the_check_are_not_capped_at_64_kib() {
    let dir = home();
    let l = listen(dir.path());
    let key = format!("ssh-ed25519 {}", "A".repeat(100 << 10));
    let reply = format!(
        "{{\"self\":\"n\",\"meshId\":\"m\",\"relay\":\"\",\"uplink\":\"up\",\"members\":[{{\"nodeId\":\"n\",\"signPub\":\"s\",\"noisePub\":\"k\",\"name\":\"a\",\"hostKeys\":[\"{key}\"],\"since\":1,\"fingerprint\":\"f\",\"self\":true,\"online\":true}}],\"revoked\":[],\"locked\":false,\"pending\":0,\"records\":1,\"trafficReading\":1}}\n"
    );
    assert!(reply.len() > 64 << 10);
    let sent = reply.clone();
    let fake = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        s.write_all(b"{\"impl\":\"rust\",\"version\":\"dev\",\"pid\":1,\"features\":[]}\n")
            .unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"op\":\"ls\"}\n");
        s.write_all(sent.as_bytes()).unwrap();
    });
    let out = run(dir.path(), &["ls", "--json"]);
    fake.join().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains(&key));
}
