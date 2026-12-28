//! Crash-recoverable, once-only webhook secret rotation (`rotate_scheduled_task_webhook_token`,
//! W2-B09).
//!
//! A rotation mints a new signing secret for a signed webhook routine (the URL token is rotated by
//! `rotate_webhook_token` at the desktop, and a routine authenticated by its URL token alone has no
//! secret to rotate here). The plaintext secret goes to the live ingress gateway and, once, to the
//! live reply of the request that minted it; it is never stored with the routine: the routine keeps
//! its SHA-256 digest ([digest_webhook_secret]) and the clientRequestId receipt keeps the result
//! without it ([goat2_contracts::RotateWebhookTokenResult::scrubbed]).
//!
//! The steps, each durable before the next:
//! 1. journal a [PendingRotation] (digests only) in `<dataDir>/secrets/pending-rotations.json`
//!    (owner-only, written whole and renamed into place);
//! 2. under the routine write lock, register the new secret on the live gateway, then store its
//!    digest and this request as the routine's applied rotation in one transaction
//!    ([ScheduledTaskService::rotate_webhook_secret]);
//! 3. the command admission records the scrubbed receipt;
//! 4. the admission clears the journal entry ([finish]) and answers with the live secret.
//!
//! A retry of the same clientRequestId after a crash:
//! - Case A, step 2's transaction never landed (a crash, or a gateway or store failure): the routine
//!   does not name this request as applied, so the entry is an orphan; the retry replaces it and
//!   rotates once (the gateway takes the retry's secret, replacing one it may have taken but nobody
//!   saw). A failure keeps the entry, so nothing is lost before the retry decides.
//! - Case B, step 2 landed: the routine names this request as applied (or a later rotation marked
//!   the entry swapped), so the retry finishes without minting a second secret and answers
//!   `webhookSecretOnce: None`, `secretAlreadyRevealed: true` (the gateway already holds that
//!   secret), even when a desktop save changed the secret since.
//! - Case C, a repeat after step 3: the receipt answers (scrubbed) before this module runs.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::RotateWebhookTokenResult;
use serde::{Deserialize, Serialize};

use super::service::WebhookSecretRotation;
use super::{ScheduleError, ScheduledTaskService, TaskRecord, digest_webhook_secret};

/// The journal's file name inside `<dataDir>/secrets`. The file secret store lists only `.bin`
/// files there, so this file is never taken for a secret.
pub const JOURNAL_FILE: &str = "pending-rotations.json";
/// Entries kept at most; the oldest go first.
const MAX_ENTRIES: usize = 256;
/// Entries older than this are dropped when the journal is next written (a week).
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// One rotation between its start and its recorded receipt. Holds digests, never a secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRotation {
    pub client_request_id: String,
    pub task_id: String,
    pub new_secret_digest: String,
    #[serde(default)]
    pub old_secret_digest: Option<String>,
    pub created_at_ms: i64,
    /// Set when a later rotation of the same routine found this one's secret stored: this request
    /// did rotate, so its retry must never mint again even though the routine moved on since.
    #[serde(default)]
    pub swapped: bool,
}

impl std::fmt::Debug for PendingRotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingRotation")
            .field("client_request_id", &self.client_request_id)
            .field("task_id", &self.task_id)
            .field("created_at_ms", &self.created_at_ms)
            .finish_non_exhaustive()
    }
}

/// What a journal entry found for a retry means for the routine as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Case B: the routine already holds the journalled new secret; finish without a new one.
    AlreadyRotated,
    /// Case A: the routine never got the new secret; drop the entry and rotate once.
    Orphan,
}

/// Classify a journal entry against the routine and the request id of the rotation last applied
/// to it (stored with its digest, [ScheduledTaskService::rotate_webhook_secret]).
pub fn classify(entry: &PendingRotation, task_id: &str, applied: Option<&str>) -> Recovery {
    if entry.task_id == task_id
        && (entry.swapped || applied == Some(entry.client_request_id.as_str()))
    {
        Recovery::AlreadyRotated
    } else {
        Recovery::Orphan
    }
}

/// Why a rotation did not happen.
#[derive(Debug)]
pub enum RotateError {
    Schedule(ScheduleError),
    /// The journal could not be read or written; nothing was rotated.
    Journal,
    /// This clientRequestId already rotated another routine (its receipt never landed): a reused
    /// request id with other arguments, refused like any idempotency conflict; nothing was rotated.
    ConflictingRequest,
}

impl From<ScheduleError> for RotateError {
    fn from(e: ScheduleError) -> Self {
        Self::Schedule(e)
    }
}

fn owned_by_another(entries: &[PendingRotation], client_request_id: &str, task_id: &str) -> bool {
    entries
        .iter()
        .any(|e| e.client_request_id == client_request_id && e.task_id != task_id)
}

/// Whether another routine's pending rotation owns `client_request_id` (checked before anything else).
fn pending_owner_conflict(
    data_dir: &Path,
    client_request_id: &str,
    task_id: &str,
) -> Result<bool, RotateError> {
    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let entries = load(&journal_path(data_dir)).map_err(|_| RotateError::Journal)?;
    Ok(owned_by_another(&entries, client_request_id, task_id))
}

/// One journal writer per process: rotations and [finish] never interleave their read-modify-write.
static JOURNAL_LOCK: Mutex<()> = Mutex::new(());

/// `<dataDir>/secrets/pending-rotations.json`.
pub fn journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets").join(JOURNAL_FILE)
}

fn load(path: &Path) -> std::io::Result<Vec<PendingRotation>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn save(path: &Path, entries: &[PendingRotation]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("journal path has no folder"))?;
    goat2_engine_api::private_fs::create_private_dir_all(dir)?;
    if entries.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec(entries).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(
        "{JOURNAL_FILE}.{}.tmp",
        goat2_host_kit::util::new_token()
    ));
    let written = (|| {
        let mut file = goat2_engine_api::private_fs::create_private_file(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// A new signing secret in the form the routine's scheme takes: `whsec_` and base64 for Standard
/// Webhooks, 64 hex characters (32 random bytes) for HMAC, GitHub and Slack.
fn mint_signing_secret(task: &TaskRecord) -> String {
    use base64::Engine as _;
    use rand::RngCore as _;
    let standard = task
        .schedule
        .webhook_signature()
        .is_some_and(|sig| sig.effective_scheme() == "standard_webhooks");
    if !standard {
        return goat2_host_kit::util::new_token();
    }
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// Rotate the webhook routine `task_id` for request `client_request_id`, or finish an earlier
/// attempt of the same request (module docs). The caller records the scrubbed receipt and then
/// calls [finish].
pub fn rotate_webhook_token(
    data_dir: &Path,
    svc: &ScheduledTaskService,
    client_request_id: &str,
    task_id: &str,
) -> Result<RotateWebhookTokenResult, RotateError> {
    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    // Ownership first: a request id another routine's pending rotation owns is a conflict whatever
    // this routine is (missing, not a webhook), so no other refusal is ever recorded under it.
    let path = journal_path(data_dir);
    let mut entries = load(&path).map_err(|_| RotateError::Journal)?;
    if owned_by_another(&entries, client_request_id, task_id) {
        return Err(RotateError::ConflictingRequest);
    }
    // Under the routine write lock: classify this request against the routine's applied rotation,
    // and journal a new secret before the gateway or the routine sees it. A refusal after the
    // journal write keeps the entry; the retry's classification decides from what landed.
    let rotation =
        svc.rotate_webhook_secret::<RotateError>(task_id, client_request_id, |task, applied| {
            // The routine naming this request as applied settles it even without a journal entry.
            if applied == Some(client_request_id)
                || entries
                    .iter()
                    .find(|e| e.client_request_id == client_request_id)
                    .is_some_and(|entry| {
                        classify(entry, task_id, applied) == Recovery::AlreadyRotated
                    })
            {
                return Ok(None);
            }
            let secret = mint_signing_secret(task);
            let now = now_ms();
            // This request's own entry is an orphan here (Case A). Another request's entry for this
            // routine that the routine names as applied did rotate before its receipt landed: keep it,
            // marked swapped, so its retry answers without a secret. Other entries for this routine
            // never rotated: drop them.
            entries.retain_mut(|e| {
                if e.client_request_id == client_request_id
                    || now.saturating_sub(e.created_at_ms) > MAX_AGE_MS
                {
                    return false;
                }
                if e.task_id != task_id {
                    return true;
                }
                if applied == Some(e.client_request_id.as_str()) {
                    e.swapped = true;
                }
                e.swapped
            });
            entries.push(PendingRotation {
                client_request_id: client_request_id.to_owned(),
                task_id: task_id.to_owned(),
                new_secret_digest: digest_webhook_secret(&secret),
                old_secret_digest: task.webhook_secret_digest.clone(),
                created_at_ms: now,
                swapped: false,
            });
            if entries.len() > MAX_ENTRIES {
                let excess = entries.len() - MAX_ENTRIES;
                entries.drain(..excess);
            }
            save(&path, &entries).map_err(|_| RotateError::Journal)?;
            Ok(Some(secret))
        })?;
    Ok(match rotation {
        WebhookSecretRotation::Applied(view) => RotateWebhookTokenResult {
            task: view.into(),
            webhook_secret_once: None,
            secret_already_revealed: true,
            grace_until: None,
        },
        WebhookSecretRotation::Rotated { view, secret } => RotateWebhookTokenResult {
            task: view.into(),
            webhook_secret_once: Some(secret),
            secret_already_revealed: false,
            grace_until: None,
        },
    })
}

/// Clear the journal entry of `client_request_id` once its scrubbed receipt is recorded.
pub fn finish(data_dir: &Path, client_request_id: &str) -> std::io::Result<()> {
    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = journal_path(data_dir);
    let mut entries = load(&path)?;
    let before = entries.len();
    entries.retain(|e| e.client_request_id != client_request_id);
    if entries.len() == before {
        return Ok(());
    }
    save(&path, &entries)
}

/// Read the journal (tests and diagnostics).
pub fn pending(data_dir: &Path) -> std::io::Result<Vec<PendingRotation>> {
    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    load(&journal_path(data_dir))
}

/// The WebSocket `rotate_scheduled_task_webhook_token` command: rotate (or finish an earlier attempt of
/// the same request) and answer as a command, refusing with the error a client sees.
#[allow(clippy::result_large_err)] // reason: CommandReply's error is the shared CommandError, as every reply here
pub fn rotate_command(
    data_dir: &Path,
    svc: &ScheduledTaskService,
    client_request_id: &str,
    task_id: &str,
) -> Result<goat2_contracts::CommandValue, crate::api::CommandError> {
    use crate::api::{Reason, command_error};
    let to_command_error = |e: RotateError| match e {
        RotateError::Schedule(e) => super::edit::schedule_command_error(e),
        RotateError::Journal => command_error(
            Reason::NotAvailable,
            "the webhook rotation journal is unavailable; nothing was rotated",
        ),
        RotateError::ConflictingRequest => command_error(
            Reason::IdempotencyConflict,
            "clientRequestId was already used with different arguments",
        ),
    };
    if pending_owner_conflict(data_dir, client_request_id, task_id).map_err(to_command_error)? {
        return Err(to_command_error(RotateError::ConflictingRequest));
    }
    super::edit::validate_ws_task_id(task_id)?;
    let rotation = rotate_webhook_token(data_dir, svc, client_request_id, task_id)
        .map_err(to_command_error)?;
    Ok(goat2_contracts::CommandValue {
        scheduled_task_webhook_rotation: Some(Box::new(rotation)),
        ..goat2_contracts::CommandValue::default()
    })
}

/// [rotate_command] for a `rotate_scheduled_task_webhook_token` frame. Any other frame is refused
/// as `invalid_request` "unexpected scheduled task command", so the scheduled task command router
/// (host-core execute_12) sends it every frame its own arms do not take.
#[allow(clippy::result_large_err)] // reason: CommandReply's error is the shared CommandError, as every reply here
pub fn rotate_ws_command(
    data_dir: &Path,
    svc: &ScheduledTaskService,
    command: &crate::api::Command,
) -> Result<goat2_contracts::CommandValue, crate::api::CommandError> {
    let crate::api::Command::RotateScheduledTaskWebhookToken {
        client_request_id,
        scheduled_task_id,
        ..
    } = command
    else {
        return Err(crate::api::command_error(
            crate::api::Reason::InvalidRequest,
            "unexpected scheduled task command",
        ));
    };
    rotate_command(data_dir, svc, client_request_id, scheduled_task_id)
}

/// The command admission's side of a rotation: the one-time secret reaches the minting caller
/// alone. [SecretOnce::split] gives the reply every receipt, cache and waiting repeat keeps
/// (scrubbed) and the live reply; [SecretOnce::settle] clears the journal entry once the scrubbed
/// receipt is stored and answers the caller. Any other command passes through untouched.
#[derive(Debug, Default)]
pub struct SecretOnce {
    client_request_id: Option<String>,
}

impl SecretOnce {
    /// For `command`: active only on `rotate_scheduled_task_webhook_token`.
    pub fn of(command: &crate::api::Command) -> Self {
        match command {
            crate::api::Command::RotateScheduledTaskWebhookToken {
                client_request_id, ..
            } => Self {
                client_request_id: Some(client_request_id.clone()),
            },
            _ => Self::default(),
        }
    }

    /// Whether a refusal of this command is answered without being recorded. Every refusal of a
    /// rotation means nothing rotated (each one comes before the swap or rolls back), and recording
    /// one under the clientRequestId would make that request's own retry replay it after the
    /// condition passed (another routine owning the id, an unreadable journal, a bot-write freeze).
    /// Freezes and other gates still refuse each attempt; only the replay goes.
    pub fn is_unrecorded_refusal(&self, _error: &crate::api::CommandError) -> bool {
        self.client_request_id.is_some()
    }

    /// The scrubbed reply to keep, and the live reply when it carries a secret.
    pub fn split<E>(
        &self,
        executed: Result<goat2_contracts::CommandValue, E>,
    ) -> (
        Result<goat2_contracts::CommandValue, E>,
        Option<goat2_contracts::CommandValue>,
    ) {
        match executed {
            Ok(value)
                if self.client_request_id.is_some()
                    && value
                        .scheduled_task_webhook_rotation
                        .as_ref()
                        .is_some_and(|r| r.webhook_secret_once.is_some()) =>
            {
                let mut scrubbed = value.clone();
                if let Some(rotation) = scrubbed.scheduled_task_webhook_rotation.as_mut() {
                    **rotation = rotation.scrubbed();
                }
                (Ok(scrubbed), Some(value))
            }
            other => (other, None),
        }
    }

    /// After the scrubbed `reply` was recorded: clear the journal entry (a failed clear leaves an
    /// entry a retry reads as already rotated, Case B) and answer the caller with the live reply.
    #[allow(clippy::result_large_err)] // reason: CommandReply's error is the shared CommandError, as every reply here
    pub async fn settle(
        self,
        data_dir: &Path,
        reply: crate::api::CommandReply,
        live: Option<goat2_contracts::CommandValue>,
    ) -> crate::api::CommandReply {
        let Some(client_request_id) = self.client_request_id else {
            return reply;
        };
        let recorded = reply?;
        let data_dir = data_dir.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || finish(&data_dir, &client_request_id)).await;
        Ok(live.unwrap_or(recorded))
    }
}

#[cfg(test)]
#[path = "pending_rotations_tests.rs"]
mod tests;
