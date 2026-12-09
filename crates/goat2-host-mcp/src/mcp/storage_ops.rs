//! `storage.usage` and `storage.clean`: GOAT 1's `goat_storage_usage` / `goat_storage_clean`
//! (`apps/server/src/mcp/toolkits/storage/handlers.ts` @916b5ccc1b2) over this host's data-dir storage
//! guard (`goat2_host_diagnostics::storage`). Every call carries a `clientRequestId`. A dry run
//! (the default) deletes nothing. A deletion names exact `{id, token}` items; before the key is reserved the router
//! checks the items against the latest scan and asks a person (`McpHost::authorize_control_write`,
//! every runtime mode, this exact call only), and the handler then spends one consent ticket of the
//! guard, which re-scans and re-checks each file's identity right before deleting it. Only rotated
//! log files are ever removable; threads, blobs, active logs, indexes, keys, worktrees and temp
//! folders are reported and never deleted here.

use goat2_host_diagnostics::{
    StorageCleanSelection, StorageCompactionOutcome, StorageConsentGuard, StorageUsageItem,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::api::{self, Caller, ErrorCode, McpHost, SurfaceResult};

/// Lines of paths the approval card lists before it summarizes the rest.
const APPROVAL_LIST_LINES: usize = 20;

fn unavailable() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "not_available",
        "Storage diagnostics are not available on this host.",
        false,
    )
}

fn worker_failed() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "unavailable",
        "The storage scan did not finish; nothing was deleted. Try again.",
        true,
    )
}

fn refused(code: String, message: String) -> SurfaceResult {
    let message = match code.as_str() {
        "item_not_found" | "stale_token" => {
            format!("{message} They changed or are gone; storage.usage lists them again.")
        }
        _ => message,
    };
    SurfaceResult::err(ErrorCode::FailedPrecondition, code, message, false)
}

fn selections(args: &api::StorageCleanArgs) -> Option<Vec<StorageCleanSelection>> {
    args.items.as_ref().map(|items| {
        items
            .iter()
            .map(|i| StorageCleanSelection {
                id: i.id.clone(),
                token: i.token.clone(),
            })
            .collect()
    })
}

/// The cached scan, or a fresh one when asked or when none is cached.
fn report_of(
    guard: &StorageConsentGuard,
    rescan: bool,
) -> goat2_host_diagnostics::StorageUsageReport {
    match (rescan, guard.latest_report()) {
        (false, Some(report)) => report,
        _ => guard.scan(),
    }
}

/// `storage.usage`: what GOAT's data folder holds on this machine, item by item, with whether the
/// cleanup may remove each and why. Reads only.
pub async fn usage(host: &dyn McpHost, args: api::StorageUsageArgs) -> SurfaceResult {
    let Some(diagnostics) = host.storage_diagnostics() else {
        return unavailable();
    };
    let guard = diagnostics.storage().clone();
    let rescan = args.rescan == Some(true);
    match tokio::task::spawn_blocking(move || report_of(&guard, rescan)).await {
        Ok(report) => SurfaceResult::ok(report),
        Err(_) => worker_failed(),
    }
}

/// The approval scope of one deletion: the exact `(id, token)` pairs and the call's key, so an
/// approval never covers other items, the same items after they changed, or another call.
fn approval_digest(items: &[StorageCleanSelection], key: &str) -> String {
    let mut pairs: Vec<String> = items
        .iter()
        .map(|i| format!("{}\u{0}{}", i.id, i.token))
        .collect();
    pairs.sort();
    let mut hasher = Sha256::new();
    hasher.update(b"storage.clean:v1\n");
    hasher.update(key.as_bytes());
    for pair in pairs {
        hasher.update(b"\n");
        hasher.update(pair.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What the person is shown: every path and size the approval covers (the first
/// [APPROVAL_LIST_LINES], then a count).
fn approval_plan(items: &[StorageUsageItem], bytes: u64) -> String {
    let noun = if items.len() == 1 { "file" } else { "files" };
    let mut lines = vec![format!(
        "{} rotated log {noun} ({bytes} bytes):",
        items.len()
    )];
    for item in items.iter().take(APPROVAL_LIST_LINES) {
        lines.push(format!("{} ({} bytes)", item.path, item.bytes));
    }
    if items.len() > APPROVAL_LIST_LINES {
        lines.push(format!("and {} more", items.len() - APPROVAL_LIST_LINES));
    }
    lines.join("; ")
}

/// Pre-key check of a deletion: `None` for a dry run; otherwise the items must be removable in
/// the latest scan as given, and the answer is the approval target `<digest>|<plan>` for
/// `authorize_control_write("storage.clean", ..)`. Built from the host's own scan, never from
/// caller text.
pub async fn approval_target(
    host: &dyn McpHost,
    args: &api::StorageCleanArgs,
) -> Result<Option<String>, SurfaceResult> {
    if args.is_dry_run() {
        return Ok(None);
    }
    let (Some(items), Some(key)) = (selections(args), args.client_request_id.clone()) else {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "dryRun:false needs items and a clientRequestId",
            false,
        ));
    };
    let Some(diagnostics) = host.storage_diagnostics() else {
        return Err(unavailable());
    };
    let guard = diagnostics.storage().clone();
    let resolve = items.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        guard.request_or_execute(true, Some(resolve), None, "precheck", None)
    })
    .await
    .map_err(|_| worker_failed())?;
    match outcome {
        StorageCompactionOutcome::Preview {
            items: found,
            bytes,
        } => Ok(Some(format!(
            "{}|{}",
            approval_digest(&items, &key),
            approval_plan(&found, bytes)
        ))),
        StorageCompactionOutcome::Refused { code, message } => Err(refused(code, message)),
        _ => Err(worker_failed()),
    }
}

/// `storage.clean`. A dry run previews the named items or the default selection. A deletion runs
/// only after [approval_target] and the person's approval; it asks the gate again here so no other
/// route reaches the delete without that approval.
pub async fn clean(
    host: &dyn McpHost,
    caller: &Caller,
    args: api::StorageCleanArgs,
) -> SurfaceResult {
    if let Err(message) = args.check() {
        return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false);
    }
    let Some(diagnostics) = host.storage_diagnostics() else {
        return unavailable();
    };
    if args.is_dry_run() {
        let guard = diagnostics.storage().clone();
        let chosen = selections(&args);
        let outcome = tokio::task::spawn_blocking(move || {
            guard.request_or_execute(true, chosen, None, "preview", None)
        })
        .await;
        return match outcome {
            Ok(StorageCompactionOutcome::Preview { items, bytes }) => {
                SurfaceResult::ok(json!({ "kind": "preview", "items": items, "bytes": bytes }))
            }
            Ok(StorageCompactionOutcome::Refused { code, message }) => refused(code, message),
            _ => worker_failed(),
        };
    }
    let target = match approval_target(host, &args).await {
        Ok(Some(target)) => target,
        Ok(None) => return worker_failed(),
        Err(result) => return result,
    };
    if let Err(result) = host
        .authorize_control_write(caller, "storage.clean", Some(&target))
        .await
    {
        return result;
    }
    let Some(items) = selections(&args) else {
        return worker_failed();
    };
    let actor = format!("thread:{}", caller.thread_id.as_str());
    let outcome = tokio::task::spawn_blocking(move || {
        let guard = diagnostics.storage();
        let log = Some(diagnostics.host_log());
        let ticket = match guard.request_or_execute(false, Some(items.clone()), None, &actor, log) {
            StorageCompactionOutcome::NeedsConsent { ticket } => ticket,
            other => return other,
        };
        // The person approved exactly these items on the needs-you card just now.
        if let Err(message) = guard.approve_ticket(&ticket.approval_id) {
            return StorageCompactionOutcome::Refused {
                code: "ticket_not_approved".to_owned(),
                message,
            };
        }
        guard.request_or_execute(false, Some(items), Some(&ticket.approval_id), &actor, log)
    })
    .await;
    match outcome {
        Ok(StorageCompactionOutcome::Executed {
            results,
            freed_bytes,
            log_path,
        }) => SurfaceResult::ok(json!({
            "kind": "cleaned",
            "results": results,
            "freedBytes": freed_bytes,
            "logPath": log_path,
        })),
        Ok(StorageCompactionOutcome::Refused { code, message }) => refused(code, message),
        _ => worker_failed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, token: &str) -> StorageCleanSelection {
        StorageCleanSelection {
            id: id.to_owned(),
            token: token.to_owned(),
        }
    }

    #[test]
    fn approval_digest_binds_items_tokens_and_key_but_not_their_order() {
        let a = [
            item("rotated_logs:logs/a.log.1", "t1"),
            item("rotated_logs:logs/b.log.1", "t2"),
        ];
        let swapped = [a[1].clone(), a[0].clone()];
        assert_eq!(approval_digest(&a, "k1"), approval_digest(&swapped, "k1"));
        assert_ne!(approval_digest(&a, "k1"), approval_digest(&a, "k2"));
        assert_ne!(
            approval_digest(&a, "k1"),
            approval_digest(
                &[a[0].clone(), item("rotated_logs:logs/b.log.1", "t3")],
                "k1"
            )
        );
        assert_ne!(approval_digest(&a, "k1"), approval_digest(&a[..1], "k1"));
        assert!(!approval_digest(&a, "k|1").contains('|'));
    }

    #[test]
    fn clean_args_refuse_a_deletion_without_items_or_key_and_bound_the_list() {
        let parse = |v: serde_json::Value| serde_json::from_value::<api::StorageCleanArgs>(v);
        assert!(parse(json!({"dryRun": false, "approvalId": "x"})).is_err());
        assert!(parse(json!({"items": [{"id": "a", "token": "b", "path": "/"}]})).is_err());
        let ok = |v| parse(v).unwrap().check();
        assert!(ok(json!({})).is_err(), "every call needs a key");
        assert!(ok(json!({"clientRequestId": "k"})).is_ok());
        assert!(ok(json!({"dryRun": false, "clientRequestId": "k"})).is_err());
        assert!(ok(json!({"dryRun": false, "items": [{"id": "a", "token": "b"}]})).is_err());
        assert!(ok(json!({"dryRun": false, "items": [{"id": "a", "token": "b"}], "clientRequestId": "k"})).is_ok());
        assert!(ok(json!({"items": [], "clientRequestId": "k"})).is_err());
        let many: Vec<_> = (0..=api::STORAGE_CLEAN_MAX_ITEMS)
            .map(|n| json!({"id": format!("i{n}"), "token": "t"}))
            .collect();
        assert!(ok(json!({"items": many, "clientRequestId": "k"})).is_err());
        assert!(ok(json!({"items": [{"id": " ", "token": "t"}], "clientRequestId": "k"})).is_err());
    }
}
