use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use super::*;

/// A host that answers `/health` as itself and each other request from `script`, in order. Returns its record
/// and the request lines it was sent.
fn host(dir: &Path, script: Vec<(u16, Value)>) -> (HostJson, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let record = HostJson {
        pid: std::process::id(),
        port: listener.local_addr().unwrap().port(),
        instance: "first".into(),
        owner: HostOwner::Service,
        token: Some("ui-token".into()),
        data_dir: dir.display().to_string(),
        ..HostJson::default()
    };
    let health = json!({
        "instance": record.instance, "pid": record.pid, "owner": "service", "dataDir": record.data_dir,
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut script = script.into_iter();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut text = String::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                text.push_str(&String::from_utf8_lossy(&buf[..n]));
                while let Some(end) = text.find("\r\n\r\n") {
                    let head: String = text.drain(..end + 4).collect();
                    let (code, body) = if head.starts_with("GET /health ") {
                        (200, health.clone())
                    } else {
                        log.lock().unwrap().push(head);
                        script.next().unwrap_or((500, Value::Null))
                    };
                    let body = body.to_string();
                    let answer = format!(
                        "HTTP/1.1 {code} X\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(answer.as_bytes()).unwrap();
                }
            }
        }
    });
    (record, seen)
}

fn paths(seen: &Mutex<Vec<String>>) -> Vec<String> {
    let seen = seen.lock().unwrap();
    seen.iter()
        .map(|head| head.split(" HTTP").next().unwrap().to_owned())
        .collect()
}

#[test]
fn the_host_decides_idle_itself_and_a_busy_one_is_left_running() {
    let dir = tempfile::tempdir().unwrap();
    let (record, seen) = host(dir.path(), vec![(200, json!({ "stopping": true }))]);
    let stopping = stop(&record, dir.path(), false).unwrap();
    assert_eq!((stopping.interrupted, stopping.idle_check), (0, "host"));
    assert_eq!(paths(&seen), ["POST /lifecycle/stop-if-idle"]);
    let head = seen.lock().unwrap()[0].clone();
    assert!(head.contains("x-goat-explicit-stop: 1\r\n"), "{head}");
    assert!(head.contains("x-goat-host-instance: first\r\n"), "{head}");

    let (record, seen) = host(
        dir.path(),
        vec![(409, json!({ "refused": "busy", "busyThreads": 3 }))],
    );
    let refused = stop(&record, dir.path(), false).err().unwrap();
    assert_eq!(refused.code, "host_busy");
    assert!(
        refused.message.starts_with("3 threads are working"),
        "{}",
        refused.message
    );
    assert_eq!(paths(&seen).len(), 1, "no other stop is tried");
}

/// A host from before the explicit stop refuses it; it is stopped only when it counts no work.
#[test]
fn an_older_host_is_asked_for_its_count_first() {
    let dir = tempfile::tempdir().unwrap();
    for refused in ["detached", "incompatible_replacement"] {
        let old = (409, json!({ "refused": refused }));
        let (record, seen) = host(
            dir.path(),
            vec![
                old.clone(),
                (200, json!({ "busyThreads": 0 })),
                (200, json!({})),
            ],
        );
        assert_eq!(stop(&record, dir.path(), false).unwrap().idle_check, "read");
        assert_eq!(paths(&seen).last().unwrap(), "POST /lifecycle/stop");

        for count in [json!({ "busyThreads": 1 }), json!({})] {
            let (record, seen) = host(dir.path(), vec![old.clone(), (200, count)]);
            assert!(stop(&record, dir.path(), false).is_err());
            assert!(!paths(&seen).contains(&"POST /lifecycle/stop".to_owned()));
        }
    }
    // Another start of the host took its place: never stopped in its stead.
    let (record, seen) = host(
        dir.path(),
        vec![(409, json!({ "refused": "other_instance" }))],
    );
    assert_eq!(
        stop(&record, dir.path(), false).err().unwrap().code,
        "host_stop_refused"
    );
    assert_eq!(paths(&seen).len(), 1);
}

#[test]
fn a_server_that_is_not_the_recorded_host_never_gets_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (record, seen) = host(dir.path(), vec![(200, json!({}))]);
    for wrong in [
        HostJson {
            instance: "second".into(),
            ..record.clone()
        },
        HostJson {
            pid: 1,
            ..record.clone()
        },
        HostJson {
            owner: HostOwner::App,
            ..record.clone()
        },
        HostJson {
            data_dir: other.path().display().to_string(),
            ..record.clone()
        },
    ] {
        assert!(stop(&wrong, dir.path(), true).is_err());
    }
    assert!(paths(&seen).is_empty(), "{:?}", paths(&seen));
}

fn request<'a>(
    dir: &'a Path,
    sibling: Option<PathBuf>,
    inside: &'a dyn Fn(u32) -> bool,
) -> Request<'a> {
    Request {
        data_dir: dir,
        force: true,
        sibling,
        inside,
    }
}

/// Decided before the stop: whoever cannot finish the restart stops nothing.
#[test]
fn the_starter_is_known_before_anything_stops() {
    let dir = tempfile::tempdir().unwrap();
    let sibling = dir.path().join("goat2-host");
    std::fs::write(&sibling, "").unwrap();
    let me = std::process::id();
    let service = HostJson {
        pid: me,
        owner: HostOwner::Service,
        ..HostJson::default()
    };
    let app = HostJson {
        owner: HostOwner::App,
        owner_id: Some("a".into()),
        ..service.clone()
    };
    let nobody = |_: u32| false;
    let inside = |pid: u32| pid == me;
    let outside = request(dir.path(), Some(sibling.clone()), &nobody);
    let within = request(dir.path(), Some(sibling.clone()), &inside);

    assert_eq!(starter(&within, &app, &Value::Null), Ok(Starter::App));
    let managed = json!({ "installed": true, "running": true, "mainPid": me });
    assert_eq!(starter(&within, &service, &managed), Ok(Starter::Manager));

    // An installed service that runs something else does not start this host again.
    let beside = json!({ "installed": true, "running": false, "mainPid": 0 });
    for status in [&beside, &json!({ "installed": false })] {
        let refused = starter(&within, &service, status).unwrap_err();
        assert_eq!(refused.code, "inside_host");
        assert_eq!(
            starter(&outside, &service, status),
            Ok(Starter::Caller {
                installed: status["installed"] == true,
                program: sibling.clone(),
            }),
            "this test binary is no goat2-host, so the one beside the command is used"
        );
    }
    let without = request(
        dir.path(),
        Some(dir.path().join("gone/goat2-host")),
        &nobody,
    );
    let refused = starter(&without, &service, &beside).unwrap_err();
    assert_eq!(refused.code, "missing_host_bin");
}
