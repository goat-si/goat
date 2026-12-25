//! `goat2 storage reclaim --build-outputs [--dry-run | --yes]`: the debug output build tools made in
//! idle worktrees. The running host plans, measures and removes with the rules of its automatic
//! cleanup ("compact_storage" with "buildOutputs"), because only it knows which worktrees are in use.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{BUILD_OUTPUT_ROWS_MAX, BuildOutputCleanup, ClientFrame};
use goat2_thread_store::Store;
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::client::HostClient;

/// The host starts no removal after 40 s; one under way can take longer.
const HOST_PASS_TIMEOUT: Duration = Duration::from_secs(180);
/// Host passes asked at most (each one makes progress or the loop stops).
const MAX_HOST_PASSES: usize = 100;
/// Passes in a row that removed nothing but had output left: the first ones may only read sizes.
const MAX_IDLE_PASSES: usize = 3;

pub async fn execute(data_dir: &Path, dry_run: bool, yes: bool) -> CliOutcome {
    match Store::lock_held(data_dir) {
        Ok(true) => {}
        Ok(false) => {
            return CliOutcome::error(
                "host_not_running",
                "only a running GOAT 2 knows which worktrees are in use: open GOAT 2 (or start `goat2 service`) on this data folder and run this again",
            );
        }
        Err(e) => return CliOutcome::error("storage_failed", e.to_string()),
    }
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(err) => return err,
    };
    // Without --yes nothing is removed: the host is only asked what would go.
    let look = !yes;
    let mut total: Option<BuildOutputCleanup> = None;
    let mut failed = None;
    let mut idle = 0usize;
    for _ in 0..MAX_HOST_PASSES {
        let req_id = client.next_id("build-outputs");
        let frame = ClientFrame::CompactStorage {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            dry_run: look.then_some(true),
            min_idle_days: None,
            build_outputs: Some(true),
        };
        let answer = client
            .send_command(&req_id, &frame, HOST_PASS_TIMEOUT)
            .await;
        let pass = match answer {
            Err(err) => {
                failed = Some(with_earlier(explain(err, look), total.as_ref()));
                break;
            }
            Ok(value) => value
                .and_then(|v| v.storage_compaction)
                .and_then(|c| c.build_outputs),
        };
        let Some(pass) = pass else {
            failed = Some(CliOutcome::error(
                "unexpected_reply",
                "the host answered without a build output report",
            ));
            break;
        };
        idle = if pass.removed > 0 { 0 } else { idle + 1 };
        let again = ask_again(look, &pass, idle);
        total = Some(match total {
            None => *pass,
            Some(sum) => merge(sum, *pass),
        });
        if !again {
            break;
        }
    }
    client.close().await;
    match (failed, total) {
        (Some(err), _) => err,
        (None, Some(total)) => outcome(&total, dry_run, yes),
        (None, None) => CliOutcome::error("unexpected_reply", "the host ran no pass"),
    }
}

/// Whether the host has more to do. A look needs no second one once it found something: that would
/// be the same output again.
fn ask_again(look: bool, pass: &BuildOutputCleanup, idle: usize) -> bool {
    pass.remaining > 0 && idle < MAX_IDLE_PASSES && !(look && pass.removed > 0)
}

/// What an error of the host connection means here.
fn explain(error: CliOutcome, look: bool) -> CliOutcome {
    match &error {
        CliOutcome::Error { code, .. } if code == "bad_frame" => CliOutcome::error(
            "host_outdated",
            "the running GOAT 2 does not know this cleanup yet: update GOAT 2 and run this again",
        ),
        CliOutcome::Error { code, .. }
            if !look && matches!(code.as_str(), "timeout" | "connection_closed") =>
        {
            CliOutcome::error(
                "outcome_unknown",
                "the host did not answer in time and may still be removing build output: run this again with --dry-run to see what is left",
            )
        }
        _ => error,
    }
}

/// A failure after passes that did remove something says so.
fn with_earlier(error: CliOutcome, earlier: Option<&BuildOutputCleanup>) -> CliOutcome {
    match (error, earlier) {
        (CliOutcome::Error { code, message, .. }, Some(done)) if done.removed > 0 => {
            CliOutcome::error(
                code,
                format!(
                    "{message} (before that, {} build output(s) were removed and {} bytes freed)",
                    done.removed, done.bytes_freed
                ),
            )
        }
        (error, _) => error,
    }
}

/// Two passes in a row: what both removed, and what the last one left.
fn merge(sum: BuildOutputCleanup, next: BuildOutputCleanup) -> BuildOutputCleanup {
    let mut rows: Vec<_> = sum.rows.into_iter().filter(|row| row.removed).collect();
    rows.extend(next.rows);
    let truncated = sum.truncated || next.truncated || rows.len() > BUILD_OUTPUT_ROWS_MAX;
    rows.truncate(BUILD_OUTPUT_ROWS_MAX);
    BuildOutputCleanup {
        removed: sum.removed + next.removed,
        bytes_freed: sum.bytes_freed + next.bytes_freed,
        kept: next.kept,
        remaining: next.remaining,
        rows,
        truncated,
    }
}

fn outcome(total: &BuildOutputCleanup, dry_run: bool, yes: bool) -> CliOutcome {
    let mut value = serde_json::to_value(total).unwrap_or_else(|_| json!({}));
    value["dryRun"] = json!(!yes);
    if total.removed == 0 && total.remaining > 0 && !yes {
        return CliOutcome::error(
            "not_finished",
            format!(
                "the host had no time to check {} build output(s): run this again in a minute",
                total.remaining
            ),
        );
    }
    if yes || dry_run || total.removed == 0 {
        return CliOutcome::Applied(value);
    }
    CliOutcome::NeedsApproval {
        handoff_id: None,
        message: format!(
            "{} build output(s) in idle worktrees would free {} bytes. Re-run with `--yes` to remove them or `--dry-run` to list them.",
            total.removed, total.bytes_freed
        ),
        details: Some(value),
    }
}

/// Human output of the command.
pub(crate) fn render_human(value: &Value) -> Option<String> {
    let n = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let removed = value.get("removed")?.as_u64()?;
    let dry = value.get("dryRun").and_then(Value::as_bool) == Some(true);
    let mut lines = vec![format!(
        "Build output of idle worktrees: {} {removed} ({} B), kept {}.",
        if dry { "would remove" } else { "removed" },
        n("bytesFreed"),
        n("kept"),
    )];
    for row in value.get("rows").and_then(Value::as_array)? {
        let text = |key: &str| row.get(key).and_then(Value::as_str).unwrap_or("");
        let size = row
            .get("bytes")
            .and_then(Value::as_u64)
            .map_or_else(|| "not measured".to_owned(), |bytes| format!("{bytes} B"));
        let what = match (row.get("removed").and_then(Value::as_bool), dry) {
            (Some(true), true) => "remove",
            (Some(true), false) => "removed",
            _ => "keep",
        };
        lines.push(format!(
            "  {what} {} ({size}): {}",
            text("path"),
            text("reason")
        ));
    }
    if value.get("truncated").and_then(Value::as_bool) == Some(true) {
        lines.push("  (more not listed)".to_owned());
    }
    if n("remaining") > 0 {
        lines.push(format!(
            "{} not reached; run it again to continue.",
            n("remaining")
        ));
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use goat2_contracts::BuildOutputRow;

    use super::*;
    use crate::cli::args::{CliCommand, StorageCommand, parse};

    fn cleanup(removed: u64, bytes: u64, remaining: u64) -> BuildOutputCleanup {
        let row = |removed: bool, bytes| BuildOutputRow {
            path: "/w/target/debug".into(),
            removed,
            bytes,
            reason: "because".into(),
        };
        BuildOutputCleanup {
            removed,
            bytes_freed: bytes,
            kept: 1,
            remaining,
            rows: vec![row(removed > 0, Some(bytes)), row(false, None)],
            truncated: false,
        }
    }

    fn parsed(args: &[&str]) -> Result<CliCommand, String> {
        parse(args.iter().map(|a| (*a).to_owned()))
            .map(|p| p.command)
            .map_err(|e| e.code.to_string())
    }

    #[test]
    fn the_flag_stands_alone() {
        let command = |dry_run, yes| {
            Ok(CliCommand::Storage(StorageCommand::BuildOutputs {
                dry_run,
                yes,
            }))
        };
        let base = ["storage", "reclaim", "--build-outputs"];
        assert_eq!(parsed(&base), command(false, false));
        assert_eq!(
            parsed(&[&base[..], &["--dry-run"]].concat()),
            command(true, false)
        );
        assert_eq!(
            parsed(&[&base[..], &["--yes"]].concat()),
            command(false, true)
        );
        for bad in [
            &["--dry-run", "--yes"][..],
            &["--days", "3"],
            &["--days=30"],
            &["--cache-dir", "/x"],
            &["--cache-dir=/x"],
        ] {
            assert!(parsed(&[&base[..], bad].concat()).is_err(), "{bad:?}");
            let turned = [&["storage", "reclaim"], bad, &["--build-outputs"]].concat();
            assert!(parsed(&turned).is_err(), "{turned:?}");
        }
        assert!(parsed(&["storage", "audit", "--build-outputs"]).is_err());
        assert!(parsed(&["storage", "breakdown", "--build-outputs"]).is_err());
    }

    #[test]
    fn without_yes_it_asks_and_says_how_much() {
        let asks = outcome(&cleanup(2, 700, 0), false, false);
        assert_eq!(asks.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);
        assert!(
            matches!(&asks, CliOutcome::NeedsApproval { message, .. } if message.contains("700 bytes"))
        );
        let nothing = outcome(&cleanup(0, 0, 0), false, false);
        assert_eq!(nothing.exit_code(), crate::cli::EXIT_OK);
        for (dry_run, yes) in [(true, false), (false, true)] {
            let CliOutcome::Applied(value) = outcome(&cleanup(2, 700, 0), dry_run, yes) else {
                panic!("applied");
            };
            assert_eq!(value["dryRun"], json!(dry_run));
            let text = render_human(&value).unwrap();
            assert!(
                text.contains("700 B") && text.contains("not measured"),
                "{text}"
            );
        }
    }

    #[test]
    fn a_look_that_found_nothing_yet_is_not_the_answer() {
        assert!(ask_again(true, &cleanup(0, 0, 2), 1));
        assert!(!ask_again(true, &cleanup(1, 700, 2), 0));
        assert!(!ask_again(true, &cleanup(0, 0, 0), 1));
        assert!(ask_again(false, &cleanup(1, 700, 2), 0));
        assert!(!ask_again(false, &cleanup(0, 0, 2), MAX_IDLE_PASSES));
        for dry_run in [false, true] {
            let unfinished = outcome(&cleanup(0, 0, 2), dry_run, false);
            assert!(
                matches!(&unfinished, CliOutcome::Error { code, .. } if code == "not_finished"),
                "{unfinished:?}"
            );
        }
    }

    #[test]
    fn passes_add_up_and_the_last_one_says_what_is_left() {
        let sum = merge(cleanup(1, 500, 2), cleanup(2, 700, 0));
        assert_eq!((sum.removed, sum.bytes_freed), (3, 1200));
        assert_eq!((sum.kept, sum.remaining), (1, 0));
        assert_eq!(sum.rows.iter().filter(|row| row.removed).count(), 2);
        assert_eq!(sum.rows.len(), 3, "a kept output is listed once");
    }

    #[test]
    fn an_older_host_and_a_lost_answer_are_told_apart() {
        let code = |outcome: CliOutcome| match outcome {
            CliOutcome::Error { code, .. } => code,
            other => panic!("{other:?}"),
        };
        let error = |code: &str| CliOutcome::error(code.to_owned(), "x");
        assert_eq!(code(explain(error("bad_frame"), true)), "host_outdated");
        assert_eq!(code(explain(error("timeout"), false)), "outcome_unknown");
        // A look removes nothing, so nothing is unknown.
        assert_eq!(code(explain(error("timeout"), true)), "timeout");
        assert_eq!(
            code(explain(error("not_available"), false)),
            "not_available"
        );
    }

    #[test]
    fn a_late_failure_keeps_what_was_done() {
        let error = || CliOutcome::error("timeout", "no answer");
        let text = |outcome: CliOutcome| match outcome {
            CliOutcome::Error { code, message, .. } => format!("{code}: {message}"),
            other => panic!("{other:?}"),
        };
        let late = text(with_earlier(error(), Some(&cleanup(2, 700, 1))));
        assert!(
            late.starts_with("timeout: no answer") && late.contains("700 bytes"),
            "{late}"
        );
        for earlier in [None, Some(cleanup(0, 0, 1))] {
            assert_eq!(
                text(with_earlier(error(), earlier.as_ref())),
                "timeout: no answer"
            );
        }
    }

    #[tokio::test]
    async fn without_a_host_it_refuses() {
        let dir = tempfile::tempdir().unwrap();
        for yes in [false, true] {
            let refused = execute(dir.path(), !yes, yes).await;
            assert!(
                matches!(&refused, CliOutcome::Error { code, .. } if code == "host_not_running"),
                "{refused:?}"
            );
        }
    }
}
