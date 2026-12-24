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

/// Decided before the stop: whoever cannot finish the restart stops nothing.
#[test]
fn the_starter_is_known_before_anything_stops() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("goat2-host");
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
    let decide =
        |inside: Option<bool>, old: &HostJson, status: &Value, program: Option<PathBuf>| {
            let inside = move |_: u32| inside;
            let request = Request {
                data_dir: dir.path(),
                force: true,
                sibling: None,
                inside: &inside,
            };
            starter(&request, old, status, program)
        };
    let found = || Some(program.clone());

    assert_eq!(
        decide(Some(true), &app, &Value::Null, None),
        Ok(Starter::App)
    );
    let managed = json!({ "installed": true, "running": true, "mainPid": me });
    assert_eq!(
        decide(Some(true), &service, &managed, found()),
        Ok(Starter::Manager)
    );

    // An installed service that runs something else does not start this host again.
    let beside = json!({ "installed": true, "running": false, "mainPid": 0 });
    for status in [&beside, &json!({ "installed": false })] {
        for inside in [Some(true), None] {
            let refused = decide(inside, &service, status, found()).unwrap_err();
            assert_eq!(refused.code, "inside_host");
        }
        assert_eq!(
            decide(Some(false), &service, status, found()),
            Ok(Starter::Caller {
                installed: status["installed"] == true,
                program: program.clone(),
            })
        );
    }
    let refused = decide(Some(false), &service, &beside, None).unwrap_err();
    assert_eq!(refused.code, "missing_host_bin");
}

/// The running program starts again; one that is gone, or is no host, gives way to the one beside the command,
/// and so does an older version of the same install.
#[test]
fn the_program_to_start_is_an_existing_host() {
    let dir = tempfile::tempdir().unwrap();
    let file = |path: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        path
    };
    let running = file("a/goat2-host");
    let beside = file("b/goat2-host");
    let choose =
        |running: &Path, beside: &Path| choose_program(Some(running.to_path_buf()), Some(beside));
    assert_eq!(choose(&running, &beside), Some(running.clone()));
    assert_eq!(
        choose(&dir.path().join("gone/goat2-host"), &beside),
        Some(beside.clone())
    );
    assert_eq!(choose(&file("c/some-app"), &beside), Some(beside.clone()));
    assert_eq!(
        choose(&file("d/other"), &dir.path().join("gone/goat2-host")),
        None
    );

    let old = file("prefix/versions/1.0.0/goat2-host");
    let new = file("prefix/versions/1.1.0/goat2-host");
    let foreign = file("elsewhere/versions/2.0.0/goat2-host");
    assert_eq!(choose(&old, &new), Some(new));
    assert_eq!(choose(&old, &foreign), Some(old));
}

/// A `goat2-host` that answers `service status` with `status` and writes each call to `calls`. Copied into place, so this
/// process never holds the program open for writing while another test forks.
fn fake_program(dir: &Path, status: &Value) -> PathBuf {
    let (source, program) = (dir.join("source"), dir.join("goat2-host"));
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\n[ \"$2\" = status ] || touch '{}'\necho '{status}'\n",
        dir.join("calls").display(),
        dir.join("restarted").display()
    );
    std::fs::write(&source, script).unwrap();
    let copied = std::process::Command::new("/bin/sh")
        .args(["-c", "cp \"$0\" \"$1\" && chmod 755 \"$1\""])
        .args([&source, &program])
        .status()
        .unwrap();
    assert!(copied.success());
    program
}

/// Final review P1: the service is read by the host program. `goat2` itself would read a Windows task as another
/// program's and refuse every restart there.
#[test]
fn the_host_program_is_asked_about_its_service() {
    let dir = tempfile::tempdir().unwrap();
    let status = json!({ "installed": true, "running": true, "mainPid": 7 });
    let program = fake_program(dir.path(), &status);
    let old = HostJson {
        owner: HostOwner::Service,
        ..HostJson::default()
    };
    let data = Path::new("/data of/goat2");
    assert_eq!(service_status(&old, data, Some(&program)), Ok(status));
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(calls, "service status --data-dir /data of/goat2\n");

    let refused = service_status(&old, data, Some(Path::new("/nonexistent/goat2-host")));
    assert_eq!(refused.unwrap_err().code, "service_unknown");
    assert_eq!(
        service_status(&old, data, None).unwrap_err().code,
        "missing_host_bin"
    );
}

/// An installed service whose manager runs nothing is started through it, and one that is on its way is waited for.
#[test]
fn an_installed_service_is_started_through_its_manager() {
    let old = HostJson {
        instance: "old".into(),
        ..HostJson::default()
    };
    let idle = tempfile::tempdir().unwrap();
    let program = fake_program(idle.path(), &json!({ "installed": true, "mainPid": 0 }));
    let (next, _) = host(idle.path(), vec![]);
    let (data, marker) = (idle.path().to_owned(), idle.path().join("restarted"));
    let manager = std::thread::spawn(move || {
        while !marker.exists() {
            // discipline-allow: test-fixed-sleep waits for the fake program's proof that it was called
            std::thread::sleep(Duration::from_millis(20));
        }
        crate::host_process::write_host_json(&data.join("host.json"), &next).unwrap();
    });
    let started = start_service(idle.path(), &old, &program, Duration::from_secs(60))
        .ok()
        .unwrap();
    assert_eq!(started.record.instance, "first");
    manager.join().unwrap();

    let busy = tempfile::tempdir().unwrap();
    let program = fake_program(busy.path(), &json!({ "installed": true, "mainPid": 9 }));
    assert!(start_service(busy.path(), &old, &program, Duration::from_millis(600)).is_err());
    assert!(
        !busy.path().join("restarted").exists(),
        "a live process is never restarted"
    );
}
