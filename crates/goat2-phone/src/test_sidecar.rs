//! A scripted sidecar on a private socket, for adapter tests.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{
    ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand,
};

pub(crate) const DEVICE: &str = "dev-1";

pub(crate) struct Fake {
    pub(crate) adapter: Goat2PhoneAdapter,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    _dir: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fake {
    pub(crate) fn new(reply: impl Fn(&str, &Value) -> Value + Send + 'static) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let method = req["method"].as_str().unwrap_or_default().to_owned();
                let mut resp = reply(&method, &req["params"]);
                resp["id"] = req["id"].clone();
                seen.lock().unwrap().push((method, req["params"].clone()));
                let _ = write.write_all(format!("{resp}\n").as_bytes()).await;
            }
        });
        Self {
            adapter: Goat2PhoneAdapter::with_sidecar_socket(&path),
            calls,
            _dir: dir,
            server,
        }
    }

    pub(crate) fn count(&self, method: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == method)
            .count()
    }

    /// The parameters of every `method` request so far.
    pub(crate) fn params(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let of_method = calls.iter().filter(|(m, _)| m == method);
        of_method.map(|(_, params)| params.clone()).collect()
    }

    pub(crate) async fn observe(&self) -> CommandReceipt {
        self.adapter.observe(CommandTarget::new(DEVICE)).await
    }

    pub(crate) async fn press(&self, button: &str) -> CommandReceipt {
        let button = button.to_owned();
        self.adapter
            .act(
                CommandTarget::with_epoch(DEVICE, 1),
                PhoneCommand::Button { button },
            )
            .await
    }
}

pub(crate) fn frame(extra: Value) -> Value {
    let mut detail = json!({
        "deviceId": DEVICE, "platform": "physical_ios",
        "foregroundBundle": "com.example.notes", "locked": false,
        "secureScreenDetected": false, "privacyCurtainActive": false,
        "surfaceAttested": true, "elements": []
    });
    for (key, value) in extra.as_object().unwrap() {
        detail[key] = value.clone();
    }
    detail
}

pub(crate) fn observed(detail: Value) -> Value {
    json!({ "ok": true, "result": {
        "verdict": "confirmed", "effect": "done", "snapshotId": "snap_1",
        "errorCode": null, "nothingSent": false, "detail": detail
    } })
}

pub(crate) fn status(probe: bool) -> Value {
    json!({ "ok": true, "result": { "capabilities": {
        "foregroundBinding": true, "probeForeground": probe
    } } })
}

pub(crate) fn refused_with(receipt: &CommandReceipt, code: &str, name: &str) {
    assert_eq!(
        receipt.verdict,
        CommandVerdict::Refused,
        "{name}: {receipt:?}"
    );
    assert_eq!(receipt.effect, ActionEffect::NotSent, "{name}");
    assert_eq!(receipt.error_code.as_deref(), Some(code), "{name}");
}
