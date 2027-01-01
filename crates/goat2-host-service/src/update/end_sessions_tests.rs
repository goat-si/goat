use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use super::*;

/// A host that answers the question with `status` and says which headers it got.
pub(crate) fn host(data_dir: &Path, status: u16, instance: &str) -> mpsc::Receiver<bool> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::create_dir_all(data_dir).unwrap();
    let record = HostJson {
        port,
        instance: "one".into(),
        token: Some("secret".into()),
        ..HostJson::default()
    };
    let record = serde_json::to_vec(&record).unwrap();
    std::fs::write(data_dir.join("host.json"), record).unwrap();
    let (asked, questions) = mpsc::channel();
    let instance = instance.to_owned();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            loop {
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        break;
                    }
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                if request.is_empty() {
                    break;
                }
                let (status, body) = if request.starts_with("GET /health ") {
                    (200, format!(r#"{{"instance":"{instance}"}}"#))
                } else {
                    assert!(request.starts_with("POST /lifecycle/end-fenced-sessions "));
                    assert!(request.contains("Authorization: Bearer secret\r\n"));
                    let _ = asked.send(request.contains("x-goat-switch-done: 1\r\n"));
                    (status, "{}".to_owned())
                };
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n{body}"
                );
            }
        }
    });
    questions
}

#[test]
fn every_host_ends_its_sessions_and_hears_when_the_switch_is_done() {
    let home = tempfile::tempdir().unwrap();
    let dirs = ["a", "b", "none"].map(|name| home.path().join(name));
    let hosts = [host(&dirs[0], 200, "one"), host(&dirs[1], 200, "one")];
    let ended = end_in(&dirs).unwrap();
    for asked in &hosts {
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [false]);
    }
    drop(ended);
    for asked in &hosts {
        assert_eq!(asked.recv_timeout(LIMIT), Ok(true));
    }
}

#[test]
fn only_a_host_that_cannot_end_them_stops_the_update() {
    let home = tempfile::tempdir().unwrap();
    // An older host, and a port that belongs to another program now.
    for (name, status, instance) in [("old", 404, "one"), ("other", 409, "two")] {
        let dir = home.path().join(name);
        let _asked = host(&dir, status, instance);
        assert!(end_in(&[dir]).unwrap().0.is_empty(), "{name}");
    }
    let dirs = ["good", "busy"].map(|name| home.path().join(name));
    let good = host(&dirs[0], 200, "one");
    let _busy = host(&dirs[1], 409, "one");
    let error = end_in(&dirs).unwrap_err();
    assert!(error.contains("busy"), "{error}");
    // The other one starts sessions again.
    assert_eq!(good.recv_timeout(LIMIT), Ok(false));
    assert_eq!(good.recv_timeout(LIMIT), Ok(true));
}
