//! Pending account-join approvals (`pending.watch`, `account.approve`, `account.deny`) and the
//! read-only fail-closed check of `<data_dir>/mesh/phones.json` used to enforce solo-mesh safety.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_contracts::{
    AccountJoinAnswer, AccountJoinAnswerState, AccountJoinApprovalRequest,
    MAX_ACCOUNT_JOIN_APPROVALS, MAX_PHONE_ACCOUNT_APPROVALS, PhoneAccountApprovalRequest,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

use crate::code_join::CodeJoinError;

const LINE_CAP: u64 = 256 * 1024;
const WATCH_RETRY: Duration = Duration::from_secs(5);

/// Watches Pen's `pending.watch` stream for machines waiting on owner approval to join this
/// account mesh, and forwards local-UI `account.approve` / `account.deny` answers to Pen.
#[derive(Default)]
pub struct AccountJoins {
    waiting: Mutex<Vec<AccountJoinApprovalRequest>>,
    watcher: OnceLock<()>,
    phone_waiting: Mutex<Vec<PhoneAccountApprovalRequest>>,
    phone_watcher: OnceLock<()>,
}

/// Read-only, fail-closed check of `<data_dir>/mesh/phones.json`.
///
/// Unlike `Phones::load`, this never renames or modifies an unreadable file. Returns `false` only
/// when `phones.json` does not exist or parses cleanly with an empty `phones` array; any existing
/// phone entry or unreadable/malformed file returns `true` so auto-join fails closed instead of
/// replacing a mesh with paired devices.
pub fn host_has_paired_phones(data_dir: &Path) -> bool {
    let path = data_dir.join("mesh").join("phones.json");
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return true;
    };
    match val.get("phones").and_then(Value::as_array) {
        Some(list) => !list.is_empty(),
        None => true,
    }
}

/// Parses a Pen `{"t":"account-pending","requests":[...]}` line into sanitized UI approval rows.
pub fn requests_of(line: &Value) -> Vec<AccountJoinApprovalRequest> {
    let mut out: Vec<(i64, AccountJoinApprovalRequest)> = line
        .get("requests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let at_ms = r.get("at")?.as_i64()?;
            let exp_ms = r.get("expiresAt")?.as_i64()?;
            let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms)?;
            let exp = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(exp_ms)?;
            let mut obj = json!({
                "id": r.get("id")?,
                "fingerprint": r.get("fingerprint")?,
                "name": r.get("name")?,
                "nodeId": r.get("nodeId")?,
                "requestedAt": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "expiresAt": exp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            });
            if let Some(email) = r
                .get("email")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                obj["email"] = json!(email);
            }
            let req = serde_json::from_value::<AccountJoinApprovalRequest>(obj).ok()?;
            Some((at_ms, req))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    out.into_iter()
        .take(MAX_ACCOUNT_JOIN_APPROVALS)
        .map(|(_, r)| r)
        .collect()
}

/// Parses a Pen `{"t":"phone-account-pending","requests":[...]}` line into sanitized phone UI rows.
pub fn phone_requests_of(line: &Value) -> Vec<PhoneAccountApprovalRequest> {
    let mut out: Vec<(i64, PhoneAccountApprovalRequest)> = line
        .get("requests")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let at_ms = r.get("at")?.as_i64()?;
            let exp_ms = r.get("expiresAt")?.as_i64()?;
            let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms)?;
            let exp = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(exp_ms)?;
            let mut obj = json!({
                "requestId": r.get("requestId")?,
                "sasCode": r.get("sasCode")?,
                "fingerprint": r.get("fingerprint")?,
                "name": r.get("name")?,
                "platform": r.get("platform")?,
                "requestedAt": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "expiresAt": exp.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            });
            if let Some(email) = r
                .get("email")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                obj["email"] = json!(email);
            }
            let req = serde_json::from_value::<PhoneAccountApprovalRequest>(obj).ok()?;
            Some((at_ms, req))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.request_id.cmp(&b.1.request_id)));
    out.into_iter()
        .take(MAX_PHONE_ACCOUNT_APPROVALS)
        .map(|(_, r)| r)
        .collect()
}

impl AccountJoins {
    /// Current machines AND mobile phones waiting for account approval on this host; starts
    /// following Pen's `pending.watch` and `phone.account.watch` streams on first call.
    pub fn waiting_all(
        self: &Arc<Self>,
        data_dir: &Path,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> (
        Vec<AccountJoinApprovalRequest>,
        Vec<PhoneAccountApprovalRequest>,
    ) {
        let machines = self.waiting(data_dir, on_change.clone());
        let phones = self.phone_waiting(data_dir, on_change);
        (machines, phones)
    }

    /// Current mobile phones waiting for 1-click Desktop SAS approval on this host; starts
    /// following Pen's `phone.account.watch` stream on first call.
    pub fn phone_waiting(
        self: &Arc<Self>,
        data_dir: &Path,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Vec<PhoneAccountApprovalRequest> {
        if self.phone_watcher.set(()).is_ok() && tokio::runtime::Handle::try_current().is_ok() {
            let this = Arc::downgrade(self);
            let dir = data_dir.to_path_buf();
            tokio::spawn(async move { watch_phones(this, dir, on_change).await });
        }
        self.phone_waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn set_phone_waiting(&self, next: Vec<PhoneAccountApprovalRequest>) -> bool {
        let mut cur = self.phone_waiting.lock().unwrap_or_else(|p| p.into_inner());
        if *cur == next {
            return false;
        }
        *cur = next;
        true
    }
    /// Current machines waiting for account-join approval on this host; starts following Pen's
    /// `pending.watch` stream on first call.
    pub fn waiting(
        self: &Arc<Self>,
        data_dir: &Path,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Vec<AccountJoinApprovalRequest> {
        if self.watcher.set(()).is_ok() && tokio::runtime::Handle::try_current().is_ok() {
            let this = Arc::downgrade(self);
            let dir = data_dir.to_path_buf();
            tokio::spawn(async move { watch(this, dir, on_change).await });
        }
        self.waiting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn set_waiting(&self, next: Vec<AccountJoinApprovalRequest>) -> bool {
        let mut cur = self.waiting.lock().unwrap_or_else(|p| p.into_inner());
        if *cur == next {
            return false;
        }
        *cur = next;
        true
    }

    /// Approves or denies a pending account-join request via Pen (`account.approve` / `account.deny`).
    pub async fn answer(
        &self,
        data_dir: &Path,
        id: &str,
        accept: bool,
    ) -> Result<AccountJoinAnswer, CodeJoinError> {
        if id.trim().starts_with("pa_") {
            return Err(CodeJoinError::Invalid(
                "phone admission requests cannot use machine account_join_answer".into(),
            ));
        }
        let op = if accept {
            "account.approve"
        } else {
            "account.deny"
        };
        match crate::identity::pen_request(data_dir, json!({"op": op, "subject": id})).await {
            Ok(_) => Ok(AccountJoinAnswer {
                id: id.to_owned(),
                state: if accept {
                    AccountJoinAnswerState::Approved
                } else {
                    AccountJoinAnswerState::Denied
                },
            }),
            Err(crate::identity::IdentityError::Invalid(t)) if t.starts_with("unknown op") => {
                Err(CodeJoinError::Unavailable(
                    "This machine's Pen is too old to answer an account join request.".into(),
                ))
            }
            Err(crate::identity::IdentityError::Invalid(t))
                if t.contains("no pending request") || t.contains("not found") =>
            {
                Ok(AccountJoinAnswer {
                    id: id.to_owned(),
                    state: AccountJoinAnswerState::Absent,
                })
            }
            Err(crate::identity::IdentityError::Invalid(t)) => Err(CodeJoinError::Invalid(t)),
            Err(crate::identity::IdentityError::Unavailable(t)) => {
                Err(CodeJoinError::Unavailable(t))
            }
        }
    }
}

async fn watch(
    this: std::sync::Weak<AccountJoins>,
    dir: PathBuf,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
    loop {
        let node = goat2_host_peer::pen::pen_node(&dir);
        if let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node)).await
        {
            let (read, mut write) = tokio::io::split(stream);
            let mut reader = BufReader::new(read);
            if write
                .write_all(b"{\"op\":\"pending.watch\"}\n")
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
                    if line.get("t").and_then(Value::as_str) != Some("account-pending") {
                        break;
                    }
                    let Some(this) = this.upgrade() else {
                        return;
                    };
                    if this.set_waiting(requests_of(&line)) {
                        on_change();
                    }
                }
            }
        }
        let Some(this) = this.upgrade() else {
            return;
        };
        if this.set_waiting(Vec::new()) {
            on_change();
        }
        drop(this);
        tokio::time::sleep(WATCH_RETRY).await;
    }
}

async fn watch_phones(
    this: std::sync::Weak<AccountJoins>,
    dir: PathBuf,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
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
                    if line.get("t").and_then(Value::as_str) != Some("phone-account-pending") {
                        break;
                    }
                    let Some(this) = this.upgrade() else {
                        return;
                    };
                    if this.set_phone_waiting(phone_requests_of(&line)) {
                        on_change();
                    }
                }
            }
        }
        let Some(this) = this.upgrade() else {
            return;
        };
        if this.set_phone_waiting(Vec::new()) {
            on_change();
        }
        drop(this);
        tokio::time::sleep(WATCH_RETRY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_has_paired_phones_is_read_only_and_fail_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Missing phones.json -> false (solo allowed)
        assert!(!host_has_paired_phones(dir.path()));

        let mesh_dir = dir.path().join("mesh");
        std::fs::create_dir_all(&mesh_dir).expect("mkdir mesh");
        let phones_path = mesh_dir.join("phones.json");

        // Empty phones array -> false
        std::fs::write(&phones_path, br#"{"phones":[]}"#).expect("write empty");
        assert!(!host_has_paired_phones(dir.path()));

        // Non-empty phones array -> true
        std::fs::write(
            &phones_path,
            br#"{"phones":[{"id":"phone-1","name":"Jun's iPhone"}]}"#,
        )
        .expect("write populated");
        assert!(host_has_paired_phones(dir.path()));

        // Malformed JSON -> true (fail closed) AND file is NOT renamed or removed
        std::fs::write(&phones_path, b"{not valid json").expect("write malformed");
        assert!(host_has_paired_phones(dir.path()));
        assert!(phones_path.exists());
    }

    #[test]
    fn requests_of_parses_sanitized_pending_views_only() {
        let line = json!({
            "t": "account-pending",
            "requests": [
                {
                    "id": "8D65 E213",
                    "fingerprint": "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D",
                    "name": "MacBook Pro",
                    "nodeId": "node_demo_001",
                    "email": "alice@example.com",
                    "at": 1_770_000_000_000_i64,
                    "expiresAt": 1_770_086_400_000_i64,
                    "card": {"secret": "must-be-ignored"}
                },
                {
                    "id": "not-valid-id",
                    "fingerprint": "not-valid-fp",
                    "name": "Bad Entry",
                    "nodeId": "node_bad",
                    "at": 1_770_000_000_000_i64,
                    "expiresAt": 1_770_086_400_000_i64
                }
            ]
        });
        let parsed = requests_of(&line);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "8D65 E213");
        assert_eq!(
            parsed[0].fingerprint,
            "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D"
        );
        assert_eq!(parsed[0].name, "MacBook Pro");
        assert_eq!(parsed[0].node_id, "node_demo_001");
        assert_eq!(parsed[0].email.as_deref(), Some("alice@example.com"));
    }
}
