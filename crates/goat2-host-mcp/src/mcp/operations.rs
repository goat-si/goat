//! Signed, thread-bound handles for live work started through the MCP dispatcher.
use super::{Settle, idempotency_mismatch, keys, settlement, storage_failed};
use crate::api::{ErrorCode, HandoffObservation, McpHost, SurfaceResult};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::watch;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;
type Secret = ([u8; 32], String);
const RETENTION_MS: i64 = keys::KEY_LIFETIME_MS;
const POLL_MS: u64 = 3000;
const DEFAULT_WAIT_MS: u64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    ProjectClone,
    WorktreeCleanup,
    Task,
    SshSetup,
    ProviderSync,
    Handoff,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    k: Kind,
    n: String,
    e: String,
    p: String,
    t: i64,
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    state: &'static str,
    result: Option<SurfaceResult>,
    observed_at: i64,
    pub(super) settle: Option<Settle>,
}
struct Record {
    kind: Kind,
    tx: watch::Sender<Snapshot>,
    issued_at: i64,
}

/// A keyed operation is not observed terminal until its durable key has settled.
async fn finish(
    tx: &watch::Sender<Snapshot>,
    gate: &Option<Arc<tokio::sync::Notify>>,
    state: &'static str,
    result: Option<SurfaceResult>,
    settle: Settle,
) {
    if let Some(gate) = gate {
        let mut pending = tx.borrow().clone();
        pending.observed_at = keys::now_ms();
        pending.settle = Some(settle);
        tx.send_replace(pending);
        gate.notified().await;
    }
    tx.send_replace(Snapshot {
        state,
        result,
        observed_at: keys::now_ms(),
        settle: Some(settle),
    });
}

#[derive(Clone)]
pub(super) struct OperationRegistry {
    dir: Option<PathBuf>,
    secret: Arc<OnceLock<Secret>>,
    records: Arc<Mutex<HashMap<Uuid, Record>>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReadArgs {
    pub operation_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct WaitArgs {
    pub operation_id: String,
    pub timeout_ms: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CancelArgs {
    pub operation_id: String,
    pub client_request_id: String,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 4096
}
fn digest(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))[..22].to_owned()
}
fn not_found() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::NotFound,
        "not_found",
        "No operation with that id was issued here to this caller. Start or find the work again.",
        false,
    )
}
fn expired() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Expired,
        "expired",
        "This operation is older than GOAT keeps its records. Read the work directly.",
        false,
    )
}
fn not_cancellable() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::FailedPrecondition,
        "not_cancellable",
        "This kind of work has no cancel path. Read it until it finishes.",
        false,
    )
}

#[cfg(unix)]
fn load_secret(dir: &Path) -> std::io::Result<([u8; 32], String)> {
    use rand::RngCore;
    use std::{
        io::{Read, Write},
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let canonical = std::fs::canonicalize(dir)?;
    let environment = digest(canonical.as_os_str().as_encoded_bytes());
    let folder = canonical.join("mcp-keys");
    let path = folder.join("agent-surface-operation-key");
    if !path.exists() {
        let temp = folder.join(format!(".operation-key-{}", Uuid::new_v4()));
        let created = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)?;
            let mut key = [0u8; 32];
            rand::rng().fill_bytes(&mut key);
            file.write_all(&key)?;
            file.sync_all()?;
            match std::fs::hard_link(&temp, &path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                Err(e) => Err(e),
            }
        })();
        let _ = std::fs::remove_file(&temp);
        created?;
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o777 != 0o600 || meta.len() != 32 {
        return Err(std::io::Error::other(
            "operation key is not private or has invalid length",
        ));
    }
    let mut key = [0; 32];
    file.read_exact(&mut key)?;
    Ok((key, environment))
}
#[cfg(windows)]
fn load_secret(dir: &Path) -> std::io::Result<([u8; 32], String)> {
    use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict};
    use rand::RngCore;
    use std::{
        io::{Read, Write},
        os::windows::fs::OpenOptionsExt,
    };
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;

    let canonical = std::fs::canonicalize(dir)?;
    let environment = digest(canonical.as_os_str().as_encoded_bytes());
    let folder = canonical.join("mcp-keys");
    // Require `mcp-keys/` to already exist (created atomically by `KeyStore::open`), matching the
    // Unix path so an early `operation.read`/`wait` never creates an empty `mcp-keys/` without
    // `mcp-keys.sqlite` and trips `KeyStore`'s `mcp-keys.refused` latch.
    let folder_pin = Pinned::open_readonly(&folder, Kind::Dir)?;
    if folder_pin.verdict()? != Verdict::Exact {
        return Err(std::io::Error::other("operation key folder is not private"));
    }

    let path = folder.join("agent-surface-operation-key");
    let key_pin = match Pinned::open_readonly(&path, Kind::File) {
        Ok(pin) => pin,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let temp = folder.join(format!(".operation-key-{}", Uuid::new_v4()));
            let created = (|| -> std::io::Result<()> {
                {
                    let pinned_tmp = Pinned::create(&temp, Kind::File)?;
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                        .open(&temp)?;
                    if !pinned_tmp.same_file(&file)? {
                        return Err(std::io::Error::other(
                            "operation key temp file changed while opening",
                        ));
                    }
                    let mut key = [0u8; 32];
                    rand::rng().fill_bytes(&mut key);
                    file.write_all(&key)?;
                    file.sync_all()?;
                }
                match std::fs::hard_link(&temp, &path) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                    Err(e) => Err(e),
                }
            })();
            let _ = std::fs::remove_file(&temp);
            created?;
            Pinned::open_readonly(&path, Kind::File)?
        }
        Err(err) => return Err(err),
    };

    if key_pin.verdict()? != Verdict::Exact && !key_pin.is_strictly_owner_only_file()? {
        return Err(std::io::Error::other(
            "operation key is not private or has invalid length",
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    if !key_pin.same_file(&file)? {
        return Err(std::io::Error::other("operation key changed while opening"));
    }
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != 32 {
        return Err(std::io::Error::other(
            "operation key is not private or has invalid length",
        ));
    }
    let mut key = [0u8; 32];
    file.read_exact(&mut key)?;
    Ok((key, environment))
}

#[cfg(not(any(unix, windows)))]
fn load_secret(_: &Path) -> std::io::Result<([u8; 32], String)> {
    Err(std::io::Error::other("private operation keys unavailable"))
}

impl OperationRegistry {
    pub(super) fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            secret: Arc::new(OnceLock::new()),
            records: Arc::new(Mutex::new(HashMap::new())),
        }
    }
    async fn key(&self) -> Result<([u8; 32], String), SurfaceResult> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(secret) = this.secret.get() {
                return Ok(secret.clone());
            }
            let dir = this.dir.as_deref().ok_or(())?;
            let secret = load_secret(dir).map_err(|_| ())?;
            let _ = this.secret.set(secret);
            this.secret.get().cloned().ok_or(())
        })
        .await
        .map_err(|_| storage_failed())?
        .map_err(|_| storage_failed())
    }
    pub(super) async fn ready(&self) -> Result<(), SurfaceResult> {
        self.key().await.map(|_| ())
    }
    async fn issue(
        &self,
        kind: Kind,
        id: Uuid,
        caller: &str,
    ) -> Result<(String, i64), SurfaceResult> {
        let (secret, environment) = self.key().await?;
        let payload = Payload {
            k: kind,
            n: id.to_string(),
            e: environment,
            p: digest(format!("thread:{caller}").as_bytes()),
            t: keys::now_ms(),
        };
        let body =
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).map_err(|_| storage_failed())?);
        let mut mac = HmacSha256::new_from_slice(&secret).map_err(|_| storage_failed())?;
        mac.update(body.as_bytes());
        Ok((
            format!(
                "op1.{body}.{}",
                URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
            ),
            payload.t,
        ))
    }
    async fn resolve(&self, token: &str, caller: &str) -> Result<Payload, SurfaceResult> {
        if !valid_id(token) {
            return Err(not_found());
        }
        let mut parts = token.split('.');
        let (Some("op1"), Some(body), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(not_found());
        };
        let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| not_found())?;
        let payload_bytes = URL_SAFE_NO_PAD.decode(body).map_err(|_| not_found())?;
        let (secret, environment) = self.key().await?;
        let mut mac = HmacSha256::new_from_slice(&secret).map_err(|_| storage_failed())?;
        mac.update(body.as_bytes());
        mac.verify_slice(&signature).map_err(|_| not_found())?;
        let payload: Payload = serde_json::from_slice(&payload_bytes).map_err(|_| not_found())?;
        Uuid::parse_str(&payload.n).map_err(|_| not_found())?;
        if payload.e != environment || payload.p != digest(format!("thread:{caller}").as_bytes()) {
            return Err(not_found());
        }
        let now = keys::now_ms();
        if now.saturating_sub(payload.t) > RETENTION_MS {
            let mut records = self
                .records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Self::prune_records(&mut records, now);
            return Err(expired());
        }
        Ok(payload)
    }
    fn reference(token: &str, kind: Kind, snapshot: &Snapshot) -> Value {
        let mut r =
            json!({"operationId":token,"kind":kind,"state":snapshot.state,"cancellable":false});
        if !matches!(snapshot.state, "succeeded" | "failed" | "cancelled") {
            r["pollAfterMs"] = json!(POLL_MS);
        }
        if snapshot.state == "waiting_human"
            && let Some(SurfaceResult::NeedsHuman { handoff, .. }) = &snapshot.result
        {
            r["handoffId"] = json!(handoff.handoff_id);
        }
        r
    }
    fn observation(token: &str, kind: Kind, snapshot: &Snapshot) -> Value {
        let mut answer = json!({"operation":Self::reference(token, kind, snapshot)});
        if let Some(result) = &snapshot.result {
            answer["result"] = json!(result);
        }
        answer
    }
    fn subscribe(&self, payload: &Payload) -> Result<Option<watch::Receiver<Snapshot>>, ()> {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = keys::now_ms();
        Self::prune_records(&mut records, now);
        let id = Uuid::parse_str(&payload.n).map_err(|_| ())?;
        match records.get(&id) {
            Some(record) if record.kind != payload.k => Err(()),
            Some(record) => Ok(Some(record.tx.subscribe())),
            None => Ok(None),
        }
    }
    fn prune_records(records: &mut HashMap<Uuid, Record>, now: i64) {
        records.retain(|_, record| {
            // The token expires from issuance, even if the work keeps making observations.
            let expires_at = record.issued_at.saturating_add(RETENTION_MS);
            record.tx.borrow().observed_at <= expires_at && now <= expires_at
        });
    }

    #[cfg(all(test, any(unix, windows)))]
    pub(super) fn expire_records_for_test(&self, issued_at: i64, now: i64) -> usize {
        let mut records = self.records.lock().expect("operation registry");
        for record in records.values_mut() {
            record.issued_at = issued_at;
        }
        Self::prune_records(&mut records, now);
        records.len()
    }

    pub(super) async fn start<F>(
        &self,
        kind: Kind,
        caller: &str,
        host: Arc<dyn McpHost>,
        gate: Option<Arc<tokio::sync::Notify>>,
        future: F,
    ) -> (SurfaceResult, Option<watch::Receiver<Snapshot>>)
    where
        F: Future<Output = SurfaceResult> + Send + 'static,
    {
        let id = Uuid::new_v4();
        let (token, issued_at) = match self.issue(kind, id, caller).await {
            Ok(token) => token,
            Err(e) => return (e, None),
        };
        let queued = Snapshot {
            state: "queued",
            result: None,
            observed_at: keys::now_ms(),
            settle: None,
        };
        let (tx, rx) = watch::channel(queued.clone());
        {
            let mut records = self
                .records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Self::prune_records(&mut records, keys::now_ms());
            records.insert(
                id,
                Record {
                    kind,
                    tx: tx.clone(),
                    issued_at,
                },
            );
        }
        // Expiry must release an idle registry too, without aborting the underlying work.
        let records = Arc::downgrade(&self.records);
        tokio::spawn(async move {
            let expires_at = issued_at.saturating_add(RETENTION_MS).saturating_add(1);
            loop {
                let remaining = expires_at.saturating_sub(keys::now_ms());
                if remaining <= 0 {
                    if let Some(records) = records.upgrade() {
                        let mut records = records
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        Self::prune_records(&mut records, keys::now_ms());
                    }
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(remaining as u64)).await;
            }
        });
        let operation = Self::reference(&token, kind, &queued);
        let thread = goat2_contracts::ThreadId::from(caller);
        tokio::spawn(async move {
            tx.send_replace(Snapshot {
                state: "running",
                result: None,
                observed_at: keys::now_ms(),
                settle: None,
            });
            let mut result = match tokio::spawn(future).await {
                Ok(result) => result,
                Err(_) => {
                    finish(&tx, &gate, "unknown", None, Settle::Unknown).await;
                    return;
                }
            };
            loop {
                if serde_json::to_vec(&result)
                    .ok()
                    .is_none_or(|bytes| bytes.len() > keys::MAX_RESULT_BYTES)
                {
                    finish(&tx, &gate, "unknown", None, Settle::Unknown).await;
                    return;
                }
                if let SurfaceResult::NeedsHuman { handoff, .. } = &result {
                    let handoff_id = handoff.handoff_id.clone();
                    tx.send_replace(Snapshot {
                        state: "waiting_human",
                        result: Some(result.clone()),
                        observed_at: keys::now_ms(),
                        settle: None,
                    });
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(POLL_MS)).await;
                        if keys::now_ms().saturating_sub(issued_at) > RETENTION_MS {
                            finish(&tx, &gate, "unknown", None, Settle::Unknown).await;
                            return;
                        }
                        match host.handoff_read(&thread, &handoff_id).await {
                            Ok(HandoffObservation::Pending) => {
                                tx.send_replace(Snapshot {
                                    state: "waiting_human",
                                    result: Some(result.clone()),
                                    observed_at: keys::now_ms(),
                                    settle: None,
                                });
                            }
                            Ok(HandoffObservation::Cancelled) => {
                                if let SurfaceResult::NeedsHuman { handoff, .. } = &mut result {
                                    handoff.state = "cancelled".into();
                                }
                                finish(&tx, &gate, "cancelled", Some(result), Settle::Complete)
                                    .await;
                                return;
                            }
                            Ok(HandoffObservation::Unknown) => {
                                if let SurfaceResult::NeedsHuman { handoff, .. } = &mut result {
                                    handoff.state = "resolved".into();
                                }
                                finish(&tx, &gate, "unknown", Some(result), Settle::Unknown).await;
                                return;
                            }
                            Ok(HandoffObservation::Result(next)) => {
                                result = *next;
                                break;
                            }
                            Err(error) => {
                                finish(&tx, &gate, "unknown", Some(error.into()), Settle::Unknown)
                                    .await;
                                return;
                            }
                        }
                    }
                    continue;
                }
                let settle = settlement(&result);
                let state = match &result {
                    SurfaceResult::Ok { .. } => "succeeded",
                    SurfaceResult::Error { .. } if settle == Settle::Unknown => "unknown",
                    SurfaceResult::Error { .. } => "failed",
                    SurfaceResult::NeedsHuman { .. } => unreachable!(),
                };
                finish(&tx, &gate, state, Some(result), settle).await;
                return;
            }
        });
        (
            SurfaceResult::Ok {
                value: json!({"accepted":true}),
                meta: Some(json!({"operation":operation})),
                images: Vec::new(),
            },
            Some(rx),
        )
    }
    pub(super) async fn read(&self, caller: &str, token: &str) -> SurfaceResult {
        let payload = match self.resolve(token, caller).await {
            Ok(p) => p,
            Err(e) => return e,
        };
        let snapshot = match self.subscribe(&payload) {
            Ok(Some(rx)) => rx.borrow().clone(),
            Ok(None) => Snapshot {
                state: "unknown",
                result: None,
                observed_at: keys::now_ms(),
                settle: Some(Settle::Unknown),
            },
            Err(()) => return not_found(),
        };
        SurfaceResult::ok(Self::observation(token, payload.k, &snapshot))
    }
    pub(super) async fn wait(
        &self,
        caller: &str,
        token: &str,
        timeout: Option<u64>,
    ) -> SurfaceResult {
        let payload = match self.resolve(token, caller).await {
            Ok(p) => p,
            Err(e) => return e,
        };
        let mut rx = match self.subscribe(&payload) {
            Ok(Some(rx)) => rx,
            Ok(None) => {
                return SurfaceResult::ok(Self::observation(
                    token,
                    payload.k,
                    &Snapshot {
                        state: "unknown",
                        result: None,
                        observed_at: keys::now_ms(),
                        settle: Some(Settle::Unknown),
                    },
                ));
            }
            Err(()) => return not_found(),
        };
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_millis(timeout.unwrap_or(DEFAULT_WAIT_MS));
        loop {
            let snapshot = rx.borrow_and_update().clone();
            let mut value = Self::observation(token, payload.k, &snapshot);
            if matches!(
                snapshot.state,
                "succeeded" | "failed" | "cancelled" | "unknown"
            ) {
                return SurfaceResult::ok(value);
            }
            let wake = (tokio::time::Instant::now() + std::time::Duration::from_millis(POLL_MS))
                .min(deadline);
            if tokio::time::Instant::now() >= deadline {
                value["timedOut"] = json!(true);
                return SurfaceResult::ok(value);
            }
            let _ = tokio::time::timeout_at(wake, rx.changed()).await;
        }
    }
    pub(super) async fn cancel(
        &self,
        store: &keys::Keys,
        caller: &str,
        args: &CancelArgs,
    ) -> SurfaceResult {
        let payload = match self.resolve(&args.operation_id, caller).await {
            Ok(p) => p,
            Err(e) => return e,
        };
        if self.subscribe(&payload).is_err() {
            return not_found();
        }
        let keys::Keys::Durable(store) = store else {
            return storage_failed();
        };
        let store = store.clone();
        let caller = caller.to_owned();
        let args = args.clone();
        match tokio::task::spawn_blocking(move || {
            super::key_domains::operation_cancel::admit(
                &store,
                &caller,
                &args.client_request_id,
                &json!({"operationId":args.operation_id}),
                keys::now_ms(),
            )
        })
        .await
        {
            Ok(Ok(true)) => not_cancellable(),
            Ok(Ok(false)) => idempotency_mismatch(),
            _ => storage_failed(),
        }
    }
}

#[cfg(test)]
mod load_secret_tests {
    use super::*;

    #[test]
    fn load_secret_creates_reloads_and_validates_key_file() {
        let dir = tempfile::tempdir().unwrap();
        let keys_dir = dir.path().join("mcp-keys");
        // Missing `mcp-keys/` must fail without creating an empty directory (KeyStore owns creation).
        assert!(load_secret(dir.path()).is_err());
        assert!(!keys_dir.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir_all(&keys_dir).unwrap();
            std::fs::set_permissions(&keys_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(windows)]
        {
            let _pin = goat2_host_kit::owner_acl::Pinned::create(
                &keys_dir,
                goat2_host_kit::owner_acl::Kind::Dir,
            )
            .unwrap();
        }
        let (first_key, first_env) = load_secret(dir.path()).unwrap();
        let (second_key, second_env) = load_secret(dir.path()).unwrap();
        assert_eq!(first_key, second_key);
        assert_eq!(first_env, second_env);

        // Truncated key must be rejected fail-closed.
        let key_path = keys_dir.join("agent-surface-operation-key");
        std::fs::write(&key_path, b"short").unwrap();
        assert!(load_secret(dir.path()).is_err());
    }
}
