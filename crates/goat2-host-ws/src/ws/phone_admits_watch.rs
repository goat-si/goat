//! Event-driven watcher for Pen's `phone.account.watch` stream (`{"t":"phone-account-admits","requests":[...]}`).
//! Shared per router `data_dir` and fed into LocalUiOnly `host_status` WS frames so desktop UI windows
//! receive pending phone account-admit cards over WS without 3-second blind HTTP polling.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use goat2_contracts::{MAX_PHONE_ACCOUNT_ADMITS, PhoneAccountAdmitRequest};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::watch;

const LINE_CAP: u64 = 256 * 1024;
const WATCH_RETRY: Duration = Duration::from_secs(5);

fn clean_str(value: Option<&Value>, max_len: usize) -> Option<String> {
    let raw = value?.as_str()?.trim();
    if raw.is_empty() || raw.len() > max_len || raw.chars().any(char::is_control) {
        return None;
    }
    Some(raw.to_owned())
}

/// Parses a Pen `{"t":"phone-account-admits","requests":[...]}` line into bounded wire items.
pub(super) fn parse_phone_account_admits(raw: &Value) -> Vec<PhoneAccountAdmitRequest> {
    let Some(list) = raw.get("requests").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .take(MAX_PHONE_ACCOUNT_ADMITS)
        .filter_map(|entry| {
            let id = clean_str(entry.get("id"), 64)?;
            let device_name = clean_str(entry.get("deviceName"), 64)?;
            let platform = clean_str(entry.get("platform"), 16)?;
            let code = clean_str(entry.get("code"), 16)?;
            let fingerprint = clean_str(entry.get("fingerprint"), 64)?;
            let at = entry.get("at").and_then(Value::as_u64)?;
            let expires_at = entry.get("expiresAt").and_then(Value::as_u64)?;
            let email = clean_str(entry.get("email"), 128);
            Some(PhoneAccountAdmitRequest {
                id,
                device_name,
                platform,
                email,
                code,
                fingerprint,
                at,
                expires_at,
            })
        })
        .collect()
}

pub(super) struct PhoneAdmitsWatch {
    data_dir: PathBuf,
    tx: watch::Sender<Vec<PhoneAccountAdmitRequest>>,
    started: OnceLock<()>,
}

impl PhoneAdmitsWatch {
    pub(super) fn new(data_dir: PathBuf) -> Arc<Self> {
        let (tx, _rx) = watch::channel(Vec::new());
        Arc::new(Self {
            data_dir,
            tx,
            started: OnceLock::new(),
        })
    }

    /// Subscribes to live pending phone account-admit updates; lazily spawns the single Pen UDS
    /// `phone.account.watch` reader on first call.
    pub(super) fn subscribe(self: &Arc<Self>) -> watch::Receiver<Vec<PhoneAccountAdmitRequest>> {
        if self.started.set(()).is_ok() && tokio::runtime::Handle::try_current().is_ok() {
            let weak = Arc::downgrade(self);
            let dir = self.data_dir.clone();
            tokio::spawn(async move { run_watch(weak, dir).await });
        }
        self.tx.subscribe()
    }

    fn update(&self, next: Vec<PhoneAccountAdmitRequest>) {
        self.tx.send_if_modified(|cur| {
            if *cur == next {
                false
            } else {
                *cur = next;
                true
            }
        });
    }
}

async fn run_watch(this: Weak<PhoneAdmitsWatch>, dir: PathBuf) {
    loop {
        let node = goat2_host_peer::pen::pen_node(&dir);
        if let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node)).await
        {
            let (read, mut write) = tokio::io::split(stream);
            let mut reader = BufReader::new(read);
            if write
                .write_all(b"{\"op\":\"phone.account.watch\"}\n")
                .await
                .is_ok()
            {
                loop {
                    let mut buf = Vec::new();
                    match (&mut reader)
                        .take(LINE_CAP)
                        .read_until(b'\n', &mut buf)
                        .await
                    {
                        Ok(n) if n > 0 => {}
                        _ => break,
                    }
                    let Ok(line) = serde_json::from_slice::<Value>(&buf) else {
                        break;
                    };
                    if line.get("t").and_then(Value::as_str) != Some("phone-account-admits") {
                        break;
                    }
                    let Some(this) = this.upgrade() else {
                        return;
                    };
                    this.update(parse_phone_account_admits(&line));
                }
            }
        }
        let Some(this) = this.upgrade() else {
            return;
        };
        this.update(Vec::new());
        drop(this);
        tokio::time::sleep(WATCH_RETRY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_valid_phone_account_admits_and_drops_malformed_or_excess_rows() {
        let line = json!({
            "t": "phone-account-admits",
            "requests": [
                {
                    "id": "admit-1",
                    "deviceName": "Jun's iPhone",
                    "platform": "ios",
                    "email": "jun@lidgeai.com",
                    "code": "123456",
                    "fingerprint": "ABCD 1234",
                    "at": 1000,
                    "expiresAt": 2000
                },
                {
                    "id": "bad\ncontrol",
                    "deviceName": "Bad",
                    "platform": "ios",
                    "code": "000000",
                    "fingerprint": "FFFF",
                    "at": 1000,
                    "expiresAt": 2000
                }
            ]
        });
        let parsed = parse_phone_account_admits(&line);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "admit-1");
        assert_eq!(parsed[0].device_name, "Jun's iPhone");
        assert_eq!(parsed[0].email.as_deref(), Some("jun@lidgeai.com"));
        assert_eq!(parsed[0].code, "123456");
    }
}
