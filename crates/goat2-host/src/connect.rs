//! Local host attachment information. The credential is never included in the report.
//!
//! A host counts as attachable only when it is proven to be this data dir's host: host.json and
//! /health name the same non-empty instance, the same pid and the requested data dir (the desktop's
//! hostAttach.ts rule; an empty legacy instance proves nothing).

use std::path::Path;

/// The verified host record for `data_dir`, or why it is not attachable.
fn verified(data_dir: &Path) -> Result<crate::server::HostJson, &'static str> {
    let record =
        crate::server::read_host_json(&data_dir.join("host.json")).ok_or("no host.json")?;
    if record.instance.is_empty() {
        return Err("host.json is from an older goat2-host (no instance)");
    }
    let wanted = std::fs::canonicalize(data_dir).map_err(|_| "data dir not found")?;
    let same_dir =
        |dir: &str| !dir.is_empty() && std::fs::canonicalize(dir).is_ok_and(|d| d == wanted);
    if !same_dir(&record.data_dir) {
        return Err("host.json names another data dir");
    }
    let health = crate::server::get_health(record.port).ok_or("not answering")?;
    let same_host = health["instance"].as_str() == Some(record.instance.as_str())
        && health["pid"].as_u64() == Some(u64::from(record.pid))
        && health["dataDir"].as_str().is_some_and(same_dir);
    if same_host {
        Ok(record)
    } else {
        Err("another server answers on the port")
    }
}

pub fn report(data_dir: &Path, json: bool) -> (String, bool) {
    let host = verified(data_dir);
    let running = host.is_ok();
    let ws_url = host
        .as_ref()
        .ok()
        .map(|h| format!("ws://127.0.0.1:{}/ws", h.port));
    let hint = if running {
        "The token is in host.json (0600, readable only by this user)."
    } else {
        "Start a host with goat2-host serve or goat2-host service install."
    };
    let result = serde_json::json!({
        "running": running,
        "pid": host.as_ref().ok().map(|h| h.pid),
        "owner": host.as_ref().ok().map(|h| h.owner),
        "version": host.as_ref().ok().map(|h| h.version.clone()),
        "wsUrl": ws_url,
        "dataDir": data_dir,
        "reason": host.as_ref().err().copied(),
        "hint": hint,
    });
    if json {
        (result.to_string(), running)
    } else if running {
        (
            format!(
                "Running: yes\nPID: {}\nOwner: {}\nVersion: {}\nWebSocket: {}\nData directory: {}\n{}",
                result["pid"],
                result["owner"].as_str().unwrap_or("unknown"),
                result["version"].as_str().unwrap_or("unknown"),
                result["wsUrl"].as_str().unwrap_or("unknown"),
                data_dir.display(),
                hint
            ),
            true,
        )
    } else {
        (
            format!(
                "Running: no\nData directory: {}\n{}",
                data_dir.display(),
                hint
            ),
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    /// A fake host for `dir`: host.json written, and one thread answering one /health request with
    /// `health`. It is blocked in accept() before this returns (AGENTS.md: a fake proves it is up
    /// before the deadline under test runs; the host's /health deadline is 2 s).
    struct FakeHost {
        handle: std::thread::JoinHandle<()>,
        port: u16,
    }

    impl FakeHost {
        /// Releases an accept() that no request reached (a report that refused before asking),
        /// then waits for the thread.
        fn finish(self) {
            let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
            self.handle.join().unwrap();
        }
    }

    fn fake_host(
        dir: &std::path::Path,
        instance: &str,
        record_dir: &str,
        health: impl FnOnce(u16) -> String + Send + 'static,
    ) -> FakeHost {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = crate::server::HostJson {
            pid: 123,
            port,
            instance: instance.into(),
            version: "test-version".into(),
            token: Some("secret-test-token".into()),
            data_dir: record_dir.into(),
            ..Default::default()
        };
        std::fs::write(dir.join("host.json"), serde_json::to_vec(&record).unwrap()).unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let mut request = [0; 1024];
            // The release connection from finish() sends nothing: no answer for it.
            if !matches!(conn.read(&mut request), Ok(n) if n > 0) {
                return;
            }
            let body = health(port);
            let _ = write!(
                conn,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("fake host thread started");
        FakeHost { handle, port }
    }

    fn dir_str(dir: &std::path::Path) -> String {
        std::fs::canonicalize(dir).unwrap().display().to_string()
    }

    #[test]
    fn connect_missing_host_has_start_hint() {
        let dir = tempfile::tempdir().unwrap();
        let (output, running) = super::report(dir.path(), false);
        assert!(!running);
        assert!(output.contains("goat2-host serve"));
        assert!(output.contains("goat2-host service install"));
    }

    #[test]
    fn connect_live_host_has_url_but_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir_str(dir.path());
        let d2 = d.clone();
        let server = fake_host(dir.path(), "test-instance", &d, move |_| {
            serde_json::json!({"pid":123,"instance":"test-instance","dataDir":d2}).to_string()
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(running, "{output}");
        assert!(output.contains("ws://127.0.0.1:"));
        assert!(!output.contains("secret-test-token"));
        let (text, _) = super::report(dir.path(), false);
        assert!(!text.contains("secret-test-token"));
    }

    #[test]
    fn connect_refuses_health_without_or_with_another_data_dir() {
        for health_dir in [None, Some("/somewhere/else")] {
            let dir = tempfile::tempdir().unwrap();
            let d = dir_str(dir.path());
            let server = fake_host(dir.path(), "test-instance", &d, move |_| match health_dir {
                None => r#"{"pid":123,"instance":"test-instance"}"#.to_string(),
                Some(other) => {
                    serde_json::json!({"pid":123,"instance":"test-instance","dataDir":other})
                        .to_string()
                }
            });
            let (output, running) = super::report(dir.path(), true);
            server.finish();
            assert!(!running, "{output}");
            assert!(!output.contains("ws://"), "{output}");
        }
    }

    #[test]
    fn connect_refuses_a_record_for_another_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let o = dir_str(other.path());
        let o2 = o.clone();
        let server = fake_host(dir.path(), "test-instance", &o, move |_| {
            serde_json::json!({"pid":123,"instance":"test-instance","dataDir":o2}).to_string()
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(!running, "{output}");
        assert!(output.contains("another data dir"), "{output}");
    }

    #[test]
    fn connect_refuses_an_empty_legacy_instance() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir_str(dir.path());
        let d2 = d.clone();
        let server = fake_host(dir.path(), "", &d, move |_| {
            serde_json::json!({"pid":123,"instance":"","dataDir":d2}).to_string()
        });
        let (output, running) = super::report(dir.path(), true);
        server.finish();
        assert!(!running, "{output}");
        assert!(output.contains("older goat2-host"), "{output}");
    }
}
