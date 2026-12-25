//! `goat2 doctor --storage [--dry-run] [--days <n>]`: move idle threads into cold storage (sealed
//! history, packed tool output; every read returns the same bytes afterwards).
//!
//! It asks the host that holds the data folder (`compact_storage`, the pass Settings > Storage
//! runs) until the host reports nothing left it can do. With no host running it refuses: opening
//! the store here would run its startup recovery without the host that reports settled runs.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ClientFrame, StorageCompaction};
use goat2_thread_store::Store;
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::client::HostClient;

/// One host pass works for about 10 s; its answer comes within a minute.
const HOST_PASS_TIMEOUT: Duration = Duration::from_secs(90);
/// Host passes asked at most (each one makes progress or the loop stops).
const MAX_HOST_PASSES: usize = 10_000;

/// `goat2 doctor --storage`.
pub async fn execute(data_dir: &Path, dry_run: bool, days: Option<u32>) -> CliOutcome {
    if !data_dir.join("threads").is_dir() {
        return CliOutcome::error(
            "no_threads",
            "this data folder has no threads folder (name the GOAT 2 data folder with --data-dir)",
        );
    }
    match Store::lock_held(data_dir) {
        Ok(true) => through_host(data_dir, dry_run, days).await,
        // Opening the store here would run its startup recovery (settling interrupted runs)
        // without the host that reports those settlements to parent threads, so the pass only
        // runs inside a host.
        Ok(false) => CliOutcome::error(
            "host_not_running",
            "storage compaction runs inside GOAT 2: open GOAT 2 (or start `goat2 service`) on this data folder and run this again",
        ),
        Err(e) => CliOutcome::error("storage_failed", e.to_string()),
    }
}

async fn through_host(data_dir: &Path, dry_run: bool, days: Option<u32>) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(err) => return err,
    };
    let mut total: Option<StorageCompaction> = None;
    let mut outcome = None;
    for _ in 0..MAX_HOST_PASSES {
        let req_id = client.next_id("storage-compact");
        let frame = ClientFrame::CompactStorage {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            dry_run: dry_run.then_some(true),
            min_idle_days: days,
            build_outputs: None,
        };
        let pass = match client
            .send_command(&req_id, &frame, HOST_PASS_TIMEOUT)
            .await
        {
            Err(err) => {
                outcome = Some(err);
                break;
            }
            Ok(value) => match value.and_then(|v| v.storage_compaction) {
                Some(pass) => *pass,
                None => {
                    outcome = Some(CliOutcome::error(
                        "unexpected_reply",
                        "the host answered without a storage compaction report",
                    ));
                    break;
                }
            },
        };
        let progressed = pass.threads_compacted > 0;
        let more = pass.remaining > 0;
        total = Some(match total {
            None => pass,
            Some(sum) => merge(sum, pass),
        });
        if dry_run || !more || !progressed {
            break;
        }
    }
    client.close().await;
    match (outcome, total) {
        // A failed pass fails the command, after earlier passes too (their work stays done;
        // the host log has their totals).
        (Some(err), _) => err,
        (None, Some(total)) => CliOutcome::Applied(report(&total, days, "running_host")),
        (None, None) => CliOutcome::error("unexpected_reply", "the host ran no pass"),
    }
}

/// Totals of two passes in a row: the first pass counted the idle threads, the last one says
/// what is left.
fn merge(sum: StorageCompaction, next: StorageCompaction) -> StorageCompaction {
    StorageCompaction {
        dry_run: sum.dry_run,
        candidates: sum.candidates,
        threads_compacted: sum.threads_compacted + next.threads_compacted,
        threads_skipped: sum.threads_skipped + next.threads_skipped,
        threads_failed: sum.threads_failed + next.threads_failed,
        remaining: next.remaining,
        log_bytes_before: sum.log_bytes_before + next.log_bytes_before,
        log_bytes_after: sum.log_bytes_after + next.log_bytes_after,
        blobs_packed: sum.blobs_packed + next.blobs_packed,
        blob_bytes_packed: sum.blob_bytes_packed + next.blob_bytes_packed,
        loose_files_removed: sum.loose_files_removed + next.loose_files_removed,
        loose_bytes_removed: sum.loose_bytes_removed + next.loose_bytes_removed,
        pack_bytes: sum.pack_bytes + next.pack_bytes,
        build_outputs: None,
    }
}

fn report(totals: &StorageCompaction, days: Option<u32>, route: &str) -> Value {
    let mut value = serde_json::to_value(totals).unwrap_or_else(|_| json!({}));
    value["minIdleDays"] = json!(days.unwrap_or(DEFAULT_DAYS));
    value["route"] = json!(route);
    value
}

const DEFAULT_DAYS: u32 = 7;

/// Human output of `goat2 doctor --storage`.
pub(crate) fn render_human(value: &Value) -> Option<String> {
    let n = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let days = n("minIdleDays");
    let candidates = value.get("candidates")?.as_u64()?;
    if value.get("dryRun").and_then(Value::as_bool) == Some(true) {
        return Some(format!(
            "Dry run: {candidates} {} idle for {days}+ days and can be compacted.",
            plural(candidates, "thread is", "threads are")
        ));
    }
    let mut lines = vec![format!(
        "Compacted {} of {candidates} {} idle for {days}+ days.",
        n("threadsCompacted"),
        plural(candidates, "thread", "threads")
    )];
    lines.push(format!(
        "History: {} -> {}. Tool output: {} {} ({}) packed; packs now hold {}.",
        bytes(n("logBytesBefore")),
        bytes(n("logBytesAfter")),
        n("looseFilesRemoved"),
        plural(n("looseFilesRemoved"), "file", "files"),
        bytes(n("looseBytesRemoved")),
        bytes(n("packBytes")),
    ));
    if n("threadsSkipped") + n("threadsFailed") > 0 {
        lines.push(format!(
            "Left as they were: {} skipped, {} failed (the host log names them).",
            n("threadsSkipped"),
            n("threadsFailed")
        ));
    }
    if n("remaining") > 0 {
        lines.push(format!(
            "{} idle {} not reached; run it again to continue.",
            n("remaining"),
            plural(n("remaining"), "thread was", "threads were")
        ));
    }
    Some(lines.join("\n"))
}

fn plural<'a>(n: u64, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
#[path = "doctor_storage_tests.rs"]
mod tests;
