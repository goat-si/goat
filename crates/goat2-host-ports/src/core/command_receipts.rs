//! Completed receipts for harmful UI commands, separate from the frozen thread log.
//! `PromoteThread` is a Host method, not a Command variant.
use crate::api::{Command, CommandReply};
use crate::mcp::keys::{KeyDomain, Keys, KeysHandle, now_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
pub struct Domain;
pub static DOMAIN: Domain = Domain;
impl KeyDomain for Domain {
    fn schema(&self) -> &'static str {
        "CREATE TABLE IF NOT EXISTS command_receipts (
            request_hash TEXT PRIMARY KEY, args_digest TEXT NOT NULL,
            reply TEXT NOT NULL, expires_at INTEGER NOT NULL
        );"
    }
    fn prune(&self, db: &Connection, now: i64) -> rusqlite::Result<usize> {
        db.execute("DELETE FROM command_receipts WHERE expires_at <= ?1", [now])
    }
    fn name(&self) -> &'static str {
        "command receipts"
    }
}

/// A cloud agent start or control. It may cost money at the provider, so a repeat never sends it again.
pub fn is_cloud_agent_write(command: &Command) -> bool {
    matches!(command, Command::CloudAgent { request, .. } if request.is_write())
}

/// Writes that may have happened outside this host when their caller goes away before the answer.
pub fn is_unknown_on_drop(command: &Command) -> bool {
    is_pr_write(command) || is_cloud_agent_write(command)
}

pub fn is_durable_receipt_command(command: &Command) -> bool {
    is_cloud_agent_write(command)
        || matches!(command, Command::IssueWrite { input, .. } if input.is_mutation())
        || matches!(
            command,
            Command::ClientSettingsUpdate { .. }
                | Command::ForkThread { .. }
                | Command::GitPreparePullRequestThread { .. }
                | Command::GitPull { .. }
                | Command::CreateProject { .. }
                // A new webhook secret: a late repeat (even after a restart) answers the scrubbed
                // receipt, never a second secret (W2-B09).
                | Command::RotateScheduledTaskWebhookToken { .. }
                // New folder: a late repeat must never make a folder again after it was moved or removed.
                | Command::WorkspaceCreateDirectory { .. }
                | Command::CreateDirectory { .. }
                | Command::StopThread { .. }
                | Command::PromoteToSteer { .. }
                | Command::PullRequestRunAction { .. }
                | Command::PullRequestUpdate { .. }
                | Command::PullRequestComment { .. }
                | Command::PullRequestUpdateComment { .. }
                | Command::PullRequestSubmitReview { .. }
                | Command::PullRequestReplyThread { .. }
                | Command::PullRequestSetThreadResolution { .. }
                | Command::PullRequestSetReaction { .. }
                | Command::PullRequestSetFileViewed { .. }
                | Command::PullRequestRequestReviewers { .. }
                | Command::PullRequestSetLabels { .. }
                | Command::PullRequestSetMilestone { .. }
                | Command::PullRequestSetAssignees { .. }
        )
}

/// Forge writes reserve their key before dispatch and keep it across restarts.
pub fn is_pr_write(command: &Command) -> bool {
    matches!(command, Command::IssueWrite { input, .. } if input.is_mutation())
        || matches!(
            command,
            Command::PullRequestRunAction { .. }
                | Command::PullRequestUpdate { .. }
                | Command::PullRequestComment { .. }
                | Command::PullRequestUpdateComment { .. }
                | Command::PullRequestSubmitReview { .. }
                | Command::PullRequestReplyThread { .. }
                | Command::PullRequestSetThreadResolution { .. }
                | Command::PullRequestSetReaction { .. }
                | Command::PullRequestSetFileViewed { .. }
                | Command::PullRequestRequestReviewers { .. }
                | Command::PullRequestSetLabels { .. }
                | Command::PullRequestSetMilestone { .. }
                | Command::PullRequestSetAssignees { .. }
        )
}

/// Writes whose outcome is reserved durably before they run ([reserve_pr_write]): forge writes, cloud agent starts and controls, and New folder, so a
/// late repeat after a crash, or after the folder was moved away, never runs again (it replays the first answer or
/// an unknown outcome).
pub fn is_reserved_write(command: &Command) -> bool {
    is_unknown_on_drop(command)
        || matches!(
            command,
            Command::WorkspaceCreateDirectory { .. } | Command::CreateDirectory { .. }
        )
}

/// What a reserved write answers while its outcome is unknown.
pub fn unknown_write_message(args: &Value) -> &'static str {
    match args.get("type").and_then(Value::as_str) {
        Some("clean_worktree_build_artifacts") => {
            "Build output may have been removed. Refresh the worktree list before trying again."
        }
        Some("issue_write") => {
            "The change may have been applied. Check the issue before trying again."
        }
        Some("workspace_create_directory" | "create_directory") => {
            "The folder may have been made. Check the folder before trying again."
        }
        Some("cloud_agent") => {
            "The provider may have done it. Look at the session at the provider before trying again."
        }
        _ => "The change may have been applied. Check the pull request before trying again.",
    }
}

#[allow(clippy::result_large_err)]
fn unknown_pr_reply(args: &Value) -> CommandReply {
    Err(crate::api::command_error(
        crate::api::Reason::UnknownOutcome,
        unknown_write_message(args),
    ))
}

/// A New folder reply as a receipt or the dedupe cache keeps it: without the folder's path or name.
#[allow(clippy::result_large_err)] // reason: CommandReply's error is the shared CommandError, as every reply here
pub fn without_folder_path(reply: CommandReply) -> CommandReply {
    reply.map(|mut value| {
        if let Some(made) = value.workspace_directory_created.as_mut() {
            made.relative_path.clear();
        }
        if let Some(made) = value.directory_created.as_mut() {
            made.name.clear();
            made.full_path.clear();
        }
        value
    })
}

/// A kept New folder reply with its path rebuilt from the retry's own arguments (the same arguments, so the same
/// folder), as a file save's is; any other reply unchanged.
#[allow(clippy::result_large_err)] // reason: CommandReply's error is the shared CommandError, as every reply here
pub fn with_folder_path(reply: CommandReply, args: &Value) -> CommandReply {
    let text = |field: &str| args.get(field).and_then(Value::as_str).unwrap_or_default();
    reply.map(|mut value| {
        if let Some(made) = value.workspace_directory_created.as_mut()
            && made.relative_path.is_empty()
        {
            made.relative_path =
                goat2_host_assets::files::file_io::relative_display(text("relativePath"));
        }
        if let Some(made) = value.directory_created.as_mut()
            && made.full_path.is_empty()
            && let Ok(parent) =
                goat2_host_assets::files::browse::resolve_target(text("parentPath"), None)
        {
            made.name = text("name").to_owned();
            made.full_path = parent.join(text("name")).to_string_lossy().into_owned();
        }
        value
    })
}

/// Atomically reserve a forge write or return its existing receipt. A successful insertion
/// stores unknown outcome before any transport dispatch; it must not expire into a second write.
pub async fn reserve_pr_write(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
) -> Result<Option<Found>, ()> {
    let Some(store) = store(keys)? else {
        return Err(());
    };
    let key = request_hash(key);
    let digest = store.digest(args);
    let unknown = serde_json::to_string(&unknown_pr_reply(args)).map_err(|_| ())?;
    let args = args.clone();
    tokio::task::spawn_blocking(move || store.with_db(|db| {
        let inserted = db.execute("INSERT INTO command_receipts (request_hash,args_digest,reply,expires_at) VALUES (?1,?2,?3,?4) ON CONFLICT(request_hash) DO UPDATE SET args_digest=excluded.args_digest,reply=excluded.reply,expires_at=excluded.expires_at WHERE command_receipts.expires_at <= ?5", params![key,digest,unknown,i64::MAX,now_ms()])?;
        if inserted == 1 { return Ok(None); }
        let (saved, reply): (String,String) = db.query_row("SELECT args_digest,reply FROM command_receipts WHERE request_hash=?1", params![key], |row| Ok((row.get(0)?,row.get(1)?)))?;
        if saved != digest { return Ok(Some(Found::Conflict)); }
        serde_json::from_str(&reply).map(|reply| Some(Found::Replay(Box::new(with_folder_path(reply, &args))))).map_err(|e| rusqlite::Error::FromSqlConversionFailure(1,rusqlite::types::Type::Text,Box::new(e)))
    })).await.map_err(|_| ())?.map_err(|_| ())
}

/// Replace only this key's still-unknown reservation, leaving a completed receipt immutable.
pub async fn finish_pr_write(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: Result<&crate::api::CommandValue, &crate::api::CommandError>,
) -> Result<(), ()> {
    let Some(store) = store(keys)? else {
        return Err(());
    };
    let key = request_hash(key);
    let digest = store.digest(args);
    let unknown = serde_json::to_string(&unknown_pr_reply(args)).map_err(|_| ())?;
    let kept: CommandReply = reply.cloned().map_err(Clone::clone);
    let reply = serde_json::to_string(&without_folder_path(kept)).map_err(|_| ())?;
    tokio::task::spawn_blocking(move || store.with_db(|db| {
        let updated=db.execute("UPDATE command_receipts SET reply=?1 WHERE request_hash=?2 AND args_digest=?3 AND reply=?4",params![reply,key,digest,unknown])?;
        if updated == 1 { Ok(()) } else { Err(rusqlite::Error::QueryReturnedNoRows) }
    })).await.map_err(|_| ())?.map_err(|_| ())
}

#[derive(Debug)]
pub enum Found {
    Replay(Box<CommandReply>),
    Conflict,
}

/// Checkout reservations are retained indefinitely: a crash can never make the same key safe
/// to execute again merely because a retention window elapsed.
pub enum CheckoutReservation {
    Fresh,
    Replay(Box<CommandReply>),
    Conflict,
}

fn checkout_unknown_json() -> Result<String, serde_json::Error> {
    let error = crate::api::command_error(
        crate::api::Reason::UnknownOutcome,
        "PR checkout may have changed the repository before the host stopped. Check the repository before using a new request.",
    );
    serde_json::to_string(&Err::<(), _>(error))
}

fn pull_unknown_json() -> Result<String, serde_json::Error> {
    let error = crate::api::command_error(
        crate::api::Reason::UnknownOutcome,
        "Git pull may have changed the repository before the host stopped. Check the repository before using a new request.",
    );
    serde_json::to_string(&Err::<(), _>(error))
}

fn client_settings_unknown_json() -> Result<String, serde_json::Error> {
    let error = crate::api::command_error(
        crate::api::Reason::UnknownOutcome,
        "Client settings may have changed before the host stopped. Check settings before using a new request.",
    );
    serde_json::to_string(&Err::<(), _>(error))
}

pub async fn reserve_client_settings(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
) -> Result<CheckoutReservation, ()> {
    reserve_git_mutation(
        keys,
        key,
        args,
        client_settings_unknown_json().map_err(|_| ())?,
    )
    .await
}

pub async fn finish_client_settings(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: Result<&crate::api::CommandValue, &crate::api::CommandError>,
) -> Result<(), ()> {
    finish_git_mutation(
        keys,
        key,
        args,
        reply,
        client_settings_unknown_json().map_err(|_| ())?,
    )
    .await
}

pub async fn reserve_checkout(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
) -> Result<CheckoutReservation, ()> {
    reserve_git_mutation(keys, key, args, checkout_unknown_json().map_err(|_| ())?).await
}

pub async fn reserve_git_pull(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
) -> Result<CheckoutReservation, ()> {
    reserve_git_mutation(keys, key, args, pull_unknown_json().map_err(|_| ())?).await
}

async fn reserve_git_mutation(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    unknown: String,
) -> Result<CheckoutReservation, ()> {
    let store = store(keys)?.ok_or(())?;
    let key = request_hash(key);
    let digest = store.digest(args);
    tokio::task::spawn_blocking(move || store.with_db(|db| {
        let changed = db.execute("INSERT INTO command_receipts (request_hash, args_digest, reply, expires_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(request_hash) DO UPDATE SET args_digest=excluded.args_digest, reply=excluded.reply, expires_at=excluded.expires_at WHERE command_receipts.expires_at <= ?5", params![key, digest, unknown, i64::MAX, now_ms()])?;
        if changed == 1 { return Ok(CheckoutReservation::Fresh); }
        let (saved, reply): (String, String) = db.query_row("SELECT args_digest, reply FROM command_receipts WHERE request_hash = ?1", params![key], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if saved != digest { return Ok(CheckoutReservation::Conflict); }
        serde_json::from_str(&reply).map(|reply| CheckoutReservation::Replay(Box::new(reply))).map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e)))
    })).await.map_err(|_| ())?.map_err(|_| ())
}

pub async fn finish_checkout(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: Result<&crate::api::CommandValue, &crate::api::CommandError>,
) -> Result<(), ()> {
    finish_git_mutation(
        keys,
        key,
        args,
        reply,
        checkout_unknown_json().map_err(|_| ())?,
    )
    .await
}

pub async fn finish_git_pull(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: Result<&crate::api::CommandValue, &crate::api::CommandError>,
) -> Result<(), ()> {
    finish_git_mutation(keys, key, args, reply, pull_unknown_json().map_err(|_| ())?).await
}

async fn finish_git_mutation(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: Result<&crate::api::CommandValue, &crate::api::CommandError>,
    unknown: String,
) -> Result<(), ()> {
    let store = store(keys)?.ok_or(())?;
    let key = request_hash(key);
    let digest = store.digest(args);
    let reply = serde_json::to_string(&reply).map_err(|_| ())?;
    tokio::task::spawn_blocking(move || store.with_db(|db| {
        let changed = db.execute("UPDATE command_receipts SET reply = ?1 WHERE request_hash = ?2 AND args_digest = ?3 AND reply = ?4", params![reply, key, digest, unknown])?;
        if changed != 1 { return Err(rusqlite::Error::InvalidQuery); }
        Ok(())
    })).await.map_err(|_| ())?.map_err(|_| ())
}

#[derive(Debug)]
pub enum RawFound {
    Replay(Value),
    Conflict,
}

fn request_hash(key: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"goat2:command-receipt:v1\0");
    hash.update(key.as_bytes());
    format!("{:x}", hash.finalize())
}

fn store(keys: &KeysHandle) -> Result<Option<std::sync::Arc<crate::mcp::keys::KeyStore>>, ()> {
    match &keys.0 {
        Keys::Memory => Ok(None),
        Keys::Unavailable => Err(()),
        Keys::Durable(_) => Ok(keys.durable().cloned()),
    }
}

pub async fn lookup(keys: &KeysHandle, key: &str, args: &Value) -> Result<Option<Found>, ()> {
    let Some(store) = store(keys)? else {
        return Ok(None);
    };
    let key = request_hash(key);
    let digest = store.digest(args);
    let args = args.clone();
    tokio::task::spawn_blocking(move || {
        store.with_db(|db| {
            let row: Option<(String, String)> = db.query_row(
                "SELECT args_digest, reply FROM command_receipts WHERE request_hash = ?1 AND expires_at > ?2",
                params![key, now_ms()], |row| Ok((row.get(0)?, row.get(1)?))
            ).optional()?;
            match row {
                None => Ok(None),
                Some((saved, _)) if saved != digest => Ok(Some(Found::Conflict)),
                Some((_, reply)) => serde_json::from_str(&reply)
                    .map(|reply| Some(Found::Replay(Box::new(with_folder_path(reply, &args)))))
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(e))),
            }
        })
    }).await.map_err(|_| ())?.map_err(|_| ())
}

pub async fn record_parts(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: Result<&crate::api::CommandValue, &crate::api::CommandError>,
) -> Result<(), ()> {
    let Some(store) = store(keys)? else {
        return Ok(());
    };
    let key = request_hash(key);
    let digest = store.digest(args);
    let reply = serde_json::to_string(&reply).map_err(|_| ())?;
    tokio::task::spawn_blocking(move || {
        store.with_db(|db| {
            db.execute("INSERT INTO command_receipts (request_hash, args_digest, reply, expires_at)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(request_hash) DO UPDATE SET args_digest=excluded.args_digest,
                reply=excluded.reply, expires_at=excluded.expires_at WHERE command_receipts.expires_at <= ?5",
                params![key, digest, reply, now_ms() + RETENTION_MS, now_ms()])?;
            Ok(())
        })
    }).await.map_err(|_| ())?.map_err(|_| ())
}

/// Atomically checks for an existing unexpired receipt for `(key, args)` and, if absent, inserts
/// `pending_reply` BEFORE the caller performs any side effect. Fails closed (`Err(())`) when the
/// durable key store is unavailable or encounters an I/O error.
pub async fn reserve_raw(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    pending_reply: &Value,
) -> Result<Option<RawFound>, ()> {
    let Some(store) = store(keys)? else {
        return Ok(None);
    };
    let key = request_hash(key);
    let digest = store.digest(args);
    let pending = serde_json::to_string(pending_reply).map_err(|_| ())?;
    tokio::task::spawn_blocking(move || {
        store.with_db(|db| {
            let now = now_ms();
            let row: Option<(String, String)> = db
                .query_row(
                    "SELECT args_digest, reply FROM command_receipts WHERE request_hash = ?1 AND expires_at > ?2",
                    params![key, now],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((saved, reply)) = row {
                if saved != digest {
                    return Ok(Some(RawFound::Conflict));
                }
                return serde_json::from_str::<Value>(&reply)
                    .map(|v| Some(RawFound::Replay(v)))
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    });
            }
            db.execute(
                "INSERT INTO command_receipts (request_hash, args_digest, reply, expires_at)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(request_hash) DO UPDATE SET args_digest=excluded.args_digest,
                reply=excluded.reply, expires_at=excluded.expires_at WHERE command_receipts.expires_at <= ?5",
                params![key, digest, pending, now + RETENTION_MS, now],
            )?;
            Ok(None)
        })
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())
}

/// Replaces a pending raw receipt with its final serialized outcome. Fails closed (`Err(())`) if
/// the durable store is unavailable or the reserved row cannot be updated.
pub async fn finalize_raw(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    final_reply: &Value,
) -> Result<(), ()> {
    let Some(store) = store(keys)? else {
        return Ok(());
    };
    let key = request_hash(key);
    let digest = store.digest(args);
    let reply = serde_json::to_string(final_reply).map_err(|_| ())?;
    tokio::task::spawn_blocking(move || {
        store.with_db(|db| {
            let now = now_ms();
            let updated = db.execute(
                "UPDATE command_receipts SET reply = ?1, expires_at = ?2
                WHERE request_hash = ?3 AND args_digest = ?4",
                params![reply, now + RETENTION_MS, key, digest],
            )?;
            if updated == 0 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            Ok(())
        })
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())
}

#[cfg(test)]
pub async fn record(
    keys: &KeysHandle,
    key: &str,
    args: &Value,
    reply: &CommandReply,
) -> Result<(), ()> {
    record_parts(keys, key, args, reply.as_ref()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_unknown_receipt_points_to_the_issue() {
        let error = unknown_pr_reply(&serde_json::json!({"type":"issue_write"})).unwrap_err();
        assert_eq!(error.reason, "unknown_outcome");
        assert!(error.message.contains("issue"));
        assert!(!error.retryable);
    }

    #[test]
    fn issue_capability_and_candidate_reads_do_not_reserve_write_receipts() {
        for input in [
            serde_json::json!({"kind":"capabilities"}),
            serde_json::json!({"kind":"candidates"}),
        ] {
            let mut frame = serde_json::json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","issue":{"host":"github.com","repository":"org/repo","number":1},"input":input});
            if frame["input"]["kind"] == "candidates" {
                frame["expectedAccountId"] = serde_json::json!("viewer-1");
            }
            let command: Command = serde_json::from_value(frame).unwrap();
            assert!(!is_durable_receipt_command(&command));
            assert!(!is_pr_write(&command));
        }
    }
    use crate::api::{CommandValue, Reason, command_error};
    use crate::mcp::keys::KeyStore;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn git_pull_reservation_survives_restart_after_real_git_mutation() {
        use goat2_host_testkit as _;
        // Windows sets USERPROFILE, not HOME.
        let root = goat2_engine_api::install_lock::user_home()
            .expect("user home")
            .join(".cache/goat2/scratch/pr_host_methods/pull_receipts");
        if root.exists() {
            std::fs::remove_dir_all(&root).unwrap();
        }
        let source = root.join("source");
        let repo = root.join("repo");
        let remote = root.join("remote.git");
        let data = root.join("data");
        for path in [&source, &repo, &remote, &data] {
            std::fs::create_dir_all(path).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let git = |cwd: &std::path::Path, args: &[&str]| {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let output = std::process::Command::new("git")
                .no_console_window()
                .current_dir(cwd)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&remote, &["init", "--bare", "-q"]);
        git(&source, &["init", "-q"]);
        std::fs::write(source.join("file"), "before").unwrap();
        git(&source, &["add", "file"]);
        git(&source, &["commit", "-qm", "before"]);
        git(
            &source,
            &[
                "push",
                "-q",
                remote.to_str().unwrap(),
                "HEAD:refs/heads/main",
            ],
        );
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&repo, &["fetch", "-q", "origin"]);
        git(
            &repo,
            &["switch", "-q", "-c", "main", "--track", "origin/main"],
        );
        std::fs::write(source.join("file"), "after").unwrap();
        git(&source, &["commit", "-qam", "after"]);
        git(
            &source,
            &[
                "push",
                "-q",
                remote.to_str().unwrap(),
                "HEAD:refs/heads/main",
            ],
        );
        let args = json!({"type":"git_pull", "cwd":repo, "threadId":"t"});
        let changed = json!({"type":"git_pull", "cwd":repo, "threadId":"other"});
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(&data, now_ms()).unwrap(),
        )));
        assert!(matches!(
            reserve_git_pull(&keys, "pull-request", &args)
                .await
                .unwrap(),
            CheckoutReservation::Fresh
        ));
        git(&repo, &["pull", "--ff-only", "-q"]);
        assert_eq!(std::fs::read_to_string(repo.join("file")).unwrap(), "after");
        drop(keys);
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(&data, now_ms()).unwrap(),
        )));
        assert!(matches!(
            reserve_git_pull(&keys, "pull-request", &changed)
                .await
                .unwrap(),
            CheckoutReservation::Conflict
        ));
        let CheckoutReservation::Replay(reply) = reserve_git_pull(&keys, "pull-request", &args)
            .await
            .unwrap()
        else {
            panic!("expected unknown pull outcome")
        };
        let error = reply.unwrap_err();
        assert_eq!(error.reason, "unknown_outcome");
        assert!(!error.retryable);
        assert!(error.message.contains("Git pull"));
        keys.durable().unwrap().prune(i64::MAX - 1).unwrap();
        assert!(
            matches!(reserve_git_pull(&keys, "pull-request", &args).await.unwrap(), CheckoutReservation::Replay(found) if found.is_err())
        );
    }

    #[tokio::test]
    async fn checkout_reservation_survives_restart_and_crash_after_git_mutation() {
        use goat2_host_testkit as _;
        let root = goat2_engine_api::install_lock::user_home()
            .expect("user home")
            .join(".cache/goat2/scratch/pr_host_methods/review_receipts");
        if root.exists() {
            std::fs::remove_dir_all(&root).unwrap();
        }
        let repo = root.join("repo");
        let data = root.join("data");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let git = |args: &[&str]| {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let output = std::process::Command::new("git")
                .no_console_window()
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("file"), "before").unwrap();
        git(&["add", "file"]);
        git(&["commit", "-qm", "before"]);
        let args = json!({"type":"git_prepare_pull_request_thread", "cwd":repo, "reference":"7", "mode":"local"});
        let changed = json!({"type":"git_prepare_pull_request_thread", "cwd":repo, "reference":"8", "mode":"local"});
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(&data, now_ms()).unwrap(),
        )));
        assert!(matches!(
            reserve_checkout(&keys, "request", &args).await.unwrap(),
            CheckoutReservation::Fresh
        ));
        std::fs::write(repo.join("file"), "after").unwrap();
        git(&["commit", "-qam", "after"]);
        drop(keys);
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(&data, now_ms()).unwrap(),
        )));
        assert!(matches!(
            reserve_checkout(&keys, "request", &changed).await.unwrap(),
            CheckoutReservation::Conflict
        ));
        let CheckoutReservation::Replay(reply) =
            reserve_checkout(&keys, "request", &args).await.unwrap()
        else {
            panic!("expected unknown reservation")
        };
        let error = reply.unwrap_err();
        assert_eq!(error.reason, "unknown_outcome");
        assert!(!error.retryable);
        assert_eq!(std::fs::read_to_string(repo.join("file")).unwrap(), "after");
        keys.durable().unwrap().prune(i64::MAX - 1).unwrap();
        assert!(
            matches!(reserve_checkout(&keys, "request", &args).await.unwrap(), CheckoutReservation::Replay(found) if found.is_err())
        );
        assert!(matches!(
            reserve_checkout(&keys, "completed", &args).await.unwrap(),
            CheckoutReservation::Fresh
        ));
        let reply: CommandReply = Ok(CommandValue {
            deduped: Some(true),
            ..Default::default()
        });
        finish_checkout(&keys, "completed", &args, reply.as_ref())
            .await
            .unwrap();
        drop(keys);
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(&data, now_ms()).unwrap(),
        )));
        assert!(
            matches!(reserve_checkout(&keys, "completed", &args).await.unwrap(), CheckoutReservation::Replay(found) if *found == reply)
        );
    }

    #[tokio::test]
    async fn command_receipts_round_trip_conflict_expiry_and_memory() {
        let dir = crate::server::test_support::private_tempdir();
        let args = json!({"type":"stop_thread", "threadId":"thread"});
        let other = json!({"type":"stop_thread", "threadId":"other"});
        let reply: CommandReply = Ok(CommandValue {
            thread_id: Some("thread".into()),
            ..Default::default()
        });
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(dir.path(), now_ms()).unwrap(),
        )));
        record(&keys, "request", &args, &reply).await.unwrap();
        drop(keys);
        let store = Arc::new(KeyStore::open(dir.path(), now_ms()).unwrap());
        let keys = KeysHandle(Keys::Durable(store.clone()));
        match lookup(&keys, "request", &args).await.unwrap().unwrap() {
            Found::Replay(found) => assert_eq!(*found, reply),
            Found::Conflict => panic!("unexpected conflict"),
        }
        assert!(matches!(
            lookup(&keys, "request", &other).await.unwrap(),
            Some(Found::Conflict)
        ));
        let error: CommandReply = Err(command_error(Reason::InvalidRequest, "bad request"));
        record(&keys, "error", &args, &error).await.unwrap();
        assert!(
            matches!(lookup(&keys, "error", &args).await.unwrap(), Some(Found::Replay(found)) if *found == error)
        );
        store.prune(now_ms() + RETENTION_MS + 1).unwrap();
        assert!(lookup(&keys, "request", &args).await.unwrap().is_none());
        let memory = KeysHandle(Keys::Memory);
        record(&memory, "request", &args, &reply).await.unwrap();
        assert!(lookup(&memory, "request", &args).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn client_settings_reservation_fails_closed_after_restart() {
        let dir = crate::server::test_support::private_tempdir();
        let args = json!({"type":"client_settings_update","patch":{"onboardingCompletedAt":"2026-12-05T00:00:00Z"}});
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(dir.path(), now_ms()).unwrap(),
        )));
        assert!(matches!(
            reserve_client_settings(&keys, "settings-key", &args)
                .await
                .unwrap(),
            CheckoutReservation::Fresh
        ));
        drop(keys);
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(dir.path(), now_ms()).unwrap(),
        )));
        let CheckoutReservation::Replay(reply) =
            reserve_client_settings(&keys, "settings-key", &args)
                .await
                .unwrap()
        else {
            panic!("pending receipt must replay");
        };
        assert_eq!(reply.unwrap_err().reason, "unknown_outcome");
        let reply: CommandReply = Ok(CommandValue::default());
        finish_client_settings(&keys, "settings-key", &args, reply.as_ref())
            .await
            .unwrap();
        assert!(
            matches!(reserve_client_settings(&keys, "settings-key", &args).await.unwrap(), CheckoutReservation::Replay(found) if *found == reply)
        );
        assert!(matches!(
            reserve_client_settings(&keys, "settings-key", &json!({"different":true}))
                .await
                .unwrap(),
            CheckoutReservation::Conflict
        ));
    }

    /// New folder is a reserved write: the key is reserved before the folder is made, so a host that stops in between
    /// answers an unknown outcome to the retry (the folder may have been moved away since) instead of making it again;
    /// a finished receipt keeps no path, and its replay rebuilds the path from the retry's own arguments.
    #[tokio::test]
    async fn a_new_folder_is_reserved_before_it_is_made_and_its_receipt_keeps_no_path() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let open = || {
            KeysHandle(Keys::Durable(Arc::new(
                KeyStore::open(&data, now_ms()).unwrap(),
            )))
        };
        let made: Command = serde_json::from_value(json!({"type":"workspace_create_directory","reqId":"r","clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"a/b"})).unwrap();
        assert!(is_reserved_write(&made) && is_durable_receipt_command(&made));
        let stopped = json!({"type":"workspace_create_directory","clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"a/b"});
        let keys = open();
        assert!(
            reserve_pr_write(&keys, "stopped", &stopped)
                .await
                .unwrap()
                .is_none()
        );
        drop(keys);
        // The host stopped before it answered: the retry never runs the create again.
        let keys = open();
        let Some(Found::Replay(reply)) =
            reserve_pr_write(&keys, "stopped", &stopped).await.unwrap()
        else {
            panic!("the reservation answers the retry");
        };
        let error = (*reply).unwrap_err();
        assert_eq!(error.reason, "unknown_outcome");
        assert_eq!(
            error.message,
            "The folder may have been made. Check the folder before trying again."
        );
        let (parent, full) = if cfg!(windows) {
            (r"C:\srv\", r"C:\srv\app")
        } else {
            ("/srv/", "/srv/app")
        };
        let browsed = json!({"type":"create_directory","clientRequestId":"b","parentPath":parent,"name":"app"});
        assert!(
            reserve_pr_write(&keys, "browsed", &browsed)
                .await
                .unwrap()
                .is_none()
        );
        let value = CommandValue {
            directory_created: Some(Box::new(goat2_contracts::browse::DirectoryBrowseEntry {
                name: "app".into(),
                full_path: full.into(),
            })),
            ..Default::default()
        };
        finish_pr_write(&keys, "browsed", &browsed, Ok(&value))
            .await
            .unwrap();
        let saved: String = keys
            .durable()
            .unwrap()
            .with_db(|db| {
                db.query_row(
                    "SELECT reply FROM command_receipts WHERE reply LIKE '%directoryCreated%'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert!(!saved.contains("srv") && !saved.contains("app"), "{saved}");
        let Some(Found::Replay(replayed)) = lookup(&keys, "browsed", &browsed).await.unwrap()
        else {
            panic!("the receipt answers the retry");
        };
        assert_eq!(
            (*replayed).unwrap().directory_created,
            value.directory_created
        );
    }

    #[test]
    fn command_receipts_classification() {
        let checkout: Command = serde_json::from_value(json!({"type":"git_prepare_pull_request_thread", "reqId":"req", "clientRequestId":"key", "cwd":"/repo", "reference":"7", "mode":"local"})).unwrap();
        assert!(is_durable_receipt_command(&checkout));
        // New folder: a late repeat replays the first answer, never a second folder.
        for frame in [
            json!({"type":"workspace_create_directory","reqId":"r","clientRequestId":"k","cwd":"/repo","threadId":"t","relativePath":"a"}),
            json!({"type":"create_directory","reqId":"r","clientRequestId":"k","parentPath":"/repo","name":"a"}),
        ] {
            let command: Command = serde_json::from_value(frame).unwrap();
            assert!(is_durable_receipt_command(&command));
        }
        let common = || ("req".to_owned(), "key".to_owned(), "thread".into());
        let (req_id, client_request_id, thread_id) = common();
        assert!(is_durable_receipt_command(&Command::ForkThread {
            capabilities: None,
            req_id,
            client_request_id,
            thread_id,
            parent: None,
            run_id: None,
            title: None,
            worktree: None,
            machine: None
        }));
        let (req_id, client_request_id, _) = common();
        assert!(is_durable_receipt_command(&Command::CreateProject {
            req_id,
            client_request_id,
            title: serde_json::from_value(json!("project")).unwrap(),
            workspace_root: None,
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        }));
        let (req_id, client_request_id, thread_id) = common();
        assert!(is_durable_receipt_command(&Command::StopThread {
            machine: None,
            req_id,
            client_request_id,
            thread_id
        }));
        let (req_id, client_request_id, thread_id) = common();
        assert!(is_durable_receipt_command(&Command::PromoteToSteer {
            machine: None,
            req_id,
            client_request_id,
            thread_id,
            input_id: "input".into()
        }));
        let (req_id, client_request_id, thread_id) = common();
        assert!(!is_durable_receipt_command(&Command::StopAgents {
            machine: None,
            req_id,
            client_request_id,
            thread_id,
            targets: vec![]
        }));
        let (req_id, client_request_id, thread_id) = common();
        assert!(!is_durable_receipt_command(&Command::GetTurnItem {
            machine: None,
            req_id,
            client_request_id,
            thread_id,
            item_id: "item".into(),
            run_id: None
        }));
        let send: Command = serde_json::from_value(json!({"type":"send_input", "reqId":"req", "clientRequestId":"key", "threadId":"thread", "text":"hello", "mode":"followup"})).unwrap();
        assert!(!is_durable_receipt_command(&send));
    }

    #[tokio::test]
    async fn reserve_raw_and_finalize_raw_fail_closed_and_replay_exact_value() {
        let unavailable = KeysHandle(Keys::Unavailable);
        assert!(
            reserve_raw(
                &unavailable,
                "k1",
                &json!({"a":1}),
                &json!({"pending":true})
            )
            .await
            .is_err()
        );
        assert!(
            finalize_raw(&unavailable, "k1", &json!({"a":1}), &json!({"ok":true}))
                .await
                .is_err()
        );

        let dir = crate::server::test_support::private_tempdir();
        let keys = KeysHandle(Keys::Durable(Arc::new(
            KeyStore::open(dir.path(), now_ms()).unwrap(),
        )));
        let args = json!({"type":"patch_provider_instance","instanceId":"codex","enabled":false});
        assert!(
            reserve_raw(&keys, "k1", &args, &json!({"pending":true}))
                .await
                .unwrap()
                .is_none()
        );
        // Same key + same args while still pending -> Replay({"pending": true}).
        assert!(matches!(
            reserve_raw(&keys, "k1", &args, &json!({"pending":true}))
                .await
                .unwrap(),
            Some(RawFound::Replay(v)) if v["pending"] == true
        ));
        // Same key + different args -> Conflict.
        assert!(matches!(
            reserve_raw(
                &keys,
                "k1",
                &json!({"type":"patch_provider_instance","instanceId":"codex","enabled":true}),
                &json!({"pending":true})
            )
            .await
            .unwrap(),
            Some(RawFound::Conflict)
        ));
        // Finalize -> subsequent reserve_raw replays finalized value.
        finalize_raw(
            &keys,
            "k1",
            &args,
            &json!({"outcome":"ok","enabled":false,"code_mode":"off"}),
        )
        .await
        .unwrap();
        assert!(matches!(
            reserve_raw(&keys, "k1", &args, &json!({"pending":true}))
                .await
                .unwrap(),
            Some(RawFound::Replay(v)) if v["enabled"] == false && v["code_mode"] == "off"
        ));
    }
}

#[cfg(test)]
mod git_pull_receipt_classification_tests {
    use super::*;
    #[test]
    fn git_pull_requires_durable_reservation() {
        let frame: Command = serde_json::from_value(serde_json::json!({"type":"git_pull","reqId":"r","clientRequestId":"c","cwd":"/repo","threadId":"t"})).unwrap();
        assert!(is_durable_receipt_command(&frame));
    }

    #[test]
    fn a_cloud_agent_start_keeps_its_outcome_and_a_read_does_not() {
        let step = |request: Value| -> Command {
            serde_json::from_value(serde_json::json!({
                "type": "cloud_agent", "reqId": "r", "clientRequestId": "c", "request": request,
            }))
            .unwrap()
        };
        let input = serde_json::json!({ "providerId": "devinCloud", "prompt": "Fix it" });
        let spawn = step(serde_json::json!({ "kind": "spawn", "input": input }));
        let stop = serde_json::json!({ "kind": "stop" });
        let stop = step(serde_json::json!({ "kind": "control", "id": "s", "control": stop }));
        for write in [spawn, stop] {
            assert!(is_durable_receipt_command(&write));
            assert!(is_reserved_write(&write) && is_unknown_on_drop(&write));
        }
        for kind in ["overview", "sessions"] {
            let read = step(serde_json::json!({ "kind": kind }));
            assert!(!is_durable_receipt_command(&read));
            assert!(!is_reserved_write(&read) && !is_unknown_on_drop(&read));
        }
    }
}
