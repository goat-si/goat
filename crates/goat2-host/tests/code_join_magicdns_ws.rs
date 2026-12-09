//! Pen v1.18 code join by MagicDNS name through a live host's command path: `code_join_start` forwards a validated
//! `<node>.<tailnet>.ts.net:<port>` to this machine's Pen only when Pen's `status` lists `join.code.magicdns/1`, and
//! refuses other addresses with `details.refusal` before Pen is asked anything.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

#[cfg(unix)]
mod unix {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use goat2_contracts::ClientFrame;
    use goat2_host::api::WsHost as _;
    use goat2_host::core::{Host, HostOptions};
    use goat2_host::engine::fake::{FakeEngine, FakeScript};
    use goat2_host::stall::StallRecorder;
    use goat2_host::store::LaneAStore;
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    fn open_test_host(dir: &Path) -> Host {
        let (store, _) = LaneAStore::open(dir).unwrap();
        let engine = Arc::new(FakeEngine::new(FakeScript::default()));
        let opts = HostOptions::new(
            dir.to_path_buf(),
            1,
            "test-ui-token".into(),
            dir.display().to_string(),
        );
        let stall = StallRecorder::open(dir).unwrap();
        Host::open(opts, Arc::new(store), engine, stall).unwrap()
    }

    /// A host whose release Pen control socket answers `status` with features and `join.code` with a code, logging
    /// every request line.
    fn host_with_pen(features: Value) -> (tempfile::TempDir, Host, Arc<Mutex<Vec<Value>>>) {
        // A Unix socket path is short (SUN_LEN): this data dir is under /tmp (the AGENTS.md exception for sockets).
        let dir = tempfile::Builder::new()
            .prefix("ts6cj")
            .tempdir_in("/tmp")
            .unwrap();
        std::fs::create_dir_all(dir.path().join("pen")).unwrap();
        std::fs::write(dir.path().join("pen/channel"), "release\n").unwrap();
        let listener = tokio::net::UnixListener::bind(dir.path().join("pen/control.sock")).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, features) = (log.clone(), features.clone());
                tokio::spawn(async move {
                    let (read, mut write) = tokio::io::split(stream);
                    let mut lines = BufReader::new(read).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let v: Value = serde_json::from_str(&line).unwrap();
                        log.lock().unwrap().push(v.clone());
                        let answer = match v["op"].as_str() {
                            Some("status") => json!({"name": "n2", "features": features}),
                            Some("join.code") => {
                                json!({"t": "code", "code": "042917", "node": "aaaaaaaaaaaaaaaaaaaaaaaaaa"})
                            }
                            _ => json!({"error": "unexpected"}),
                        };
                        let mut bytes = serde_json::to_vec(&answer).unwrap();
                        bytes.push(b'\n');
                        if write.write_all(&bytes).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let host = open_test_host(dir.path());
        (dir, host, seen)
    }

    /// The frame as the UI socket sends it: decoded from JSON by the closed wire contract, then checked by the host.
    /// Phones never send it.
    fn start(address: &str) -> ClientFrame {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let frame: ClientFrame = serde_json::from_value(json!({
            "type": "code_join_start",
            "reqId": "r1",
            "clientRequestId": format!("start-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
            "address": address,
            "name": "office-mac",
        }))
        .unwrap_or_else(|e| panic!("wire refused {address:?}: {e}"));
        assert!(!goat2_host::ws::phone::phone_frame_allowed(&frame));
        frame
    }

    #[tokio::test]
    async fn a_magicdns_name_reaches_a_pen_that_lists_the_feature() {
        let (_dir, host, seen) =
            host_with_pen(json!(["join.code.relay/1", "join.code.magicdns/1"]));
        let value = host
            .command(start("Studio.Tail1234.ts.net:47021"))
            .await
            .expect("started");
        let started = value.code_join_started.expect("code_join_started");
        assert_eq!(started.code, "042917");
        assert_eq!(
            seen.lock().unwrap().clone(),
            vec![
                json!({"op": "status"}),
                json!({"op": "join.code", "address": "studio.tail1234.ts.net:47021", "name": "office-mac"}),
            ]
        );
    }

    #[tokio::test]
    async fn an_older_pen_never_gets_the_name() {
        for features in [json!(["join.code.relay/1"]), json!(null)] {
            let (_dir, host, seen) = host_with_pen(features.clone());
            let err = host
                .command(start("studio.tail1234.ts.net:47021"))
                .await
                .expect_err("older Pen");
            assert_eq!(err.reason, "not_available", "{features}");
            assert_eq!(
                err.details,
                Some(json!({"refusal": "code_join_pen_too_old"}))
            );
            assert!(err.message.contains("Tailscale IP"), "{}", err.message);
            assert_eq!(seen.lock().unwrap().clone(), vec![json!({"op": "status"})]);
        }
    }

    #[tokio::test]
    async fn other_addresses_are_refused_before_pen_is_asked() {
        let (_dir, host, seen) = host_with_pen(json!(["join.code.magicdns/1"]));
        for (address, refusal) in [
            ("evil.com:80", "code_join_address_not_magicdns"),
            (
                "studio.tail1234.ts.net.evil.com:47021",
                "code_join_address_not_magicdns",
            ),
            ("studio.tail1234.ts.net", "code_join_address_missing_port"),
            ("studio.tail1234.ts.net:0", "code_join_address_bad_port"),
            (
                "user@studio.tail1234.ts.net:47021",
                "code_join_address_malformed",
            ),
            (
                "studio.tail1234.ts.net:47021/v1/node",
                "code_join_address_malformed",
            ),
            (
                "studio.tail1234.ts.net :47021",
                "code_join_address_malformed",
            ),
            ("100.64.0.20:47021", "code_join_address_malformed"),
            ("127.0.0.1", "code_join_address_not_allowed"),
            ("169.254.169.254", "code_join_address_not_allowed"),
            ("8.8.8.8", "code_join_address_not_allowed"),
            ("::ffff:10.0.0.1", "code_join_address_not_allowed"),
        ] {
            let err = host.command(start(address)).await.expect_err(address);
            assert_eq!(err.reason, "invalid_request", "{address}");
            assert_eq!(err.details, Some(json!({"refusal": refusal})), "{address}");
        }
        assert!(
            seen.lock().unwrap().is_empty(),
            "Pen was asked: {:?}",
            seen.lock().unwrap()
        );
    }
}
