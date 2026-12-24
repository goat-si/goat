//! The mirror primitives against a real herdr-core, isolated (its own state, config and socket):
//! `GOAT2_HC_SMOKE_BIN=/path/to/hc cargo test -p goat2-host-terminal --lib real_hc_mirror -- --ignored`.

use serde_json::json;

use super::super::lease::{AcquireTypingLease, LeaseAcquireResult, PaneInput};
use super::super::osc7501::ProgramStateKind;
use super::*;

struct Core {
    hc: PathBuf,
    root: tempfile::TempDir,
}

impl Core {
    fn start() -> Self {
        let core = Self {
            hc: std::env::var_os("GOAT2_HC_SMOKE_BIN")
                .expect("GOAT2_HC_SMOKE_BIN")
                .into(),
            root: tempfile::Builder::new()
                .prefix("hcs")
                .tempdir_in("/tmp")
                .unwrap(),
        };
        assert!(core.run(&["server", "start"]));
        core
    }

    fn socket(&self) -> PathBuf {
        self.root.path().join("c.sock")
    }

    fn run(&self, args: &[&str]) -> bool {
        std::process::Command::new(&self.hc)
            .args(args)
            .env("XDG_STATE_HOME", self.root.path().join("state"))
            .env("XDG_CONFIG_HOME", self.root.path().join("config"))
            .env("HC_SOCKET", self.socket())
            .env("HC_SESSION", "s")
            .output()
            .is_ok_and(|out| out.status.success())
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.run(&["server", "stop"]);
    }
}

async fn until<T>(what: &str, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    let wait = async {
        loop {
            if let Some(found) = check().await {
                return found;
            }
            // discipline-allow: test-fixed-sleep polls a real process until it shows what the test waits for
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .unwrap_or_else(|_| panic!("never: {what}"))
}

#[tokio::test]
#[ignore = "needs a herdr-core binary in GOAT2_HC_SMOKE_BIN"]
async fn real_hc_mirror_reads_types_and_agrees_on_status() {
    let core = Core::start();
    let data = tempfile::tempdir().unwrap();
    let service = TerminalService::new(TerminalConfig {
        data_dir: data.path().to_path_buf(),
        socket: core.socket(),
        hc_program: None,
        history_lines: 500,
        history_bytes: 64 * 1024,
    });
    // Reports a state for every line it gets.
    let script = r#"printf 'wo\033[2Crds \033[31mred\033[0m\033[1;4Hr\nready> '; while read -r line; do printf '\033]7501;%s\007got %s\nready> ' "$line" "$line"; done"#;
    let info = service
        .open(
            "thr_1",
            "/tmp",
            vec!["/bin/sh".into(), "-c".into(), script.into()],
            200,
            30,
        )
        .await
        .unwrap();
    let address = info.address.as_str();
    let _view = service
        .subscribe(address, None, 4096, 200, 30)
        .await
        .unwrap();
    let foreground = until("a foreground process", async || {
        let record = service.record(address).await.unwrap();
        assert!(record.pid.is_some());
        record.foreground
    })
    .await;
    assert!(!foreground.name.is_empty());

    let lease = match service
        .acquire_typing_lease(
            address,
            AcquireTypingLease {
                client_id: "mirror".into(),
                ttl_ms: 60_000,
                lease_token: None,
            },
        )
        .await
        .unwrap()
    {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("{other:?}"),
    };
    let screen_with = async |text: &str| {
        until(text, async || {
            match service.read_screen(address).await.unwrap() {
                ScreenRead::Stable(screen) if screen.text.contains(text) => {
                    // Drawn text: the redaction depends on it.
                    assert!(screen.text.contains("wo rrds red"), "{:?}", screen.text);
                    assert!(!screen.text.contains('\x1b'));
                    Some(screen)
                }
                _ => None,
            }
        })
        .await
    };

    let mut input_seq = 1;
    for (frame, state, message) in [
        (
            "state=blocked:kind=auth:app=example-cli:msg=U2lnbiBpbiB0byBjb250aW51ZQ==",
            ProgramStateKind::Blocked,
            Some("Sign in to continue"),
        ),
        ("state=idle:app=example-cli", ProgramStateKind::Idle, None),
    ] {
        let before = screen_with("ready>").await.revision;
        let input = PaneInput {
            client_id: lease.holder_client_id.clone(),
            lease_epoch: lease.lease_epoch,
            lease_token: lease.lease_token.clone(),
            input_seq,
            bytes: frame.as_bytes().to_vec(),
        };
        let paste = service
            .paste_at_revision(address, input, before)
            .await
            .unwrap();
        let after = screen_with(frame).await.revision;
        let enter = service
            .enter_at_revision(address, paste.enter.unwrap(), after, Duration::ZERO)
            .await
            .unwrap();
        assert!(enter.is_written(), "{enter:?}");
        input_seq += 2;
        screen_with(&format!("got {frame}")).await;

        // What the raw bytes say alone, and what the core says alone.
        let mut raw = ProgramStateStore::new();
        let read = service.read(address, None, 64 * 1024).unwrap();
        raw.feed_bytes(&read.read.data);
        let client = service.client().await.unwrap();
        let status = until("the core's status", async || {
            let record = client
                .call("terminal.get", json!({"terminal": address}))
                .await
                .unwrap();
            let mut core = ProgramStateStore::new();
            core.apply_hc_status_event(&json!({"status": record["status"]}));
            core.effective_status().filter(|s| s.state == state)
        })
        .await;
        assert_eq!(raw.effective_status(), Some(status.clone()), "{frame}");
        assert_eq!(status.message.as_deref(), message);
    }
}
