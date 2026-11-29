//! Signed, thread-bound handles for live work started through the MCP dispatcher.
use super::{idempotency_mismatch, keys, storage_failed};
use crate::api::{ErrorCode, SurfaceResult};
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
struct Snapshot {
    state: &'static str,
    result: Option<SurfaceResult>,
    finished_at: Option<i64>,
}
struct Record {
    kind: Kind,
    tx: watch::Sender<Snapshot>,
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
        ErrorCode::FailedPrecondition,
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
#[cfg(not(unix))]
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
    async fn issue(&self, kind: Kind, id: Uuid, caller: &str) -> Result<String, SurfaceResult> {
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
        Ok(format!(
            "op1.{body}.{}",
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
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
        if keys::now_ms().saturating_sub(payload.t) > RETENTION_MS {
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
        if let Some(SurfaceResult::NeedsHuman { handoff, .. }) = &snapshot.result {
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
        let mut records = self.records.lock().expect("operation registry");
        let now = keys::now_ms();
        records.retain(|_, record| {
            record
                .tx
                .borrow()
                .finished_at
                .is_none_or(|at| now.saturating_sub(at) <= RETENTION_MS)
        });
        let id = Uuid::parse_str(&payload.n).map_err(|_| ())?;
        match records.get(&id) {
            Some(record) if record.kind != payload.k => Err(()),
            Some(record) => Ok(Some(record.tx.subscribe())),
            None => Ok(None),
        }
    }
    pub(super) async fn start<F>(&self, kind: Kind, caller: &str, future: F) -> SurfaceResult
    where
        F: Future<Output = SurfaceResult> + Send + 'static,
    {
        let id = Uuid::new_v4();
        let token = match self.issue(kind, id, caller).await {
            Ok(token) => token,
            Err(e) => return e,
        };
        let queued = Snapshot {
            state: "queued",
            result: None,
            finished_at: None,
        };
        let (tx, _) = watch::channel(queued.clone());
        {
            let mut records = self.records.lock().expect("operation registry");
            let now = keys::now_ms();
            records.retain(|_, record| {
                record
                    .tx
                    .borrow()
                    .finished_at
                    .is_none_or(|at| now.saturating_sub(at) <= RETENTION_MS)
            });
            records.insert(
                id,
                Record {
                    kind,
                    tx: tx.clone(),
                },
            );
        }
        let operation = Self::reference(&token, kind, &queued);
        tokio::spawn(async move {
            tx.send_replace(Snapshot {
                state: "running",
                result: None,
                finished_at: None,
            });
            let result = tokio::spawn(future).await;
            let (state, result) = match result {
                Ok(result) => {
                    let state = match &result {
                        SurfaceResult::Ok { .. } => "succeeded",
                        SurfaceResult::Error { error }
                            if error.code == ErrorCode::UnknownOutcome =>
                        {
                            "unknown"
                        }
                        SurfaceResult::Error { .. } => "failed",
                        SurfaceResult::NeedsHuman { .. } => "waiting_human",
                    };
                    let bounded = serde_json::to_vec(&result)
                        .ok()
                        .filter(|bytes| bytes.len() <= keys::MAX_RESULT_BYTES)
                        .map(|_| result);
                    if bounded.is_some() {
                        (state, bounded)
                    } else {
                        ("unknown", None)
                    }
                }
                Err(_) => ("unknown", None),
            };
            tx.send_replace(Snapshot {
                state,
                result,
                finished_at: matches!(state, "succeeded" | "failed" | "cancelled")
                    .then(keys::now_ms),
            });
        });
        SurfaceResult::Ok {
            value: json!({"accepted":true}),
            meta: Some(json!({"operation":operation})),
        }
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
                finished_at: None,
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
                        finished_at: None,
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
