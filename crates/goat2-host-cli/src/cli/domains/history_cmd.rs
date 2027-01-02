//! `goat2 doctor --reindex-threads` and `goat2 import goat1` (#5518).
//!
//! The reindex rebuilds `cards.sqlite` from the thread folders and runs only while no GOAT 2 holds
//! the data folder (the host keeps the store locked; its own start already indexes thread folders
//! the index has no row for). The import goes through the running host (`import_goat1_threads`),
//! which owns the store and the projects.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::ClientFrame;
use goat2_thread_store::{IndexOutcome, Store, StoreError, StoreOptions};
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::{DoctorAudit, DoctorCommand, ImportCommand};
use crate::cli::client::HostClient;

/// The host answers an import once every GOAT 1 thread is read and installed.
const IMPORT_TIMEOUT: Duration = Duration::from_secs(60 * 60);

const HOST_RUNNING: &str = "GOAT 2 is running on this data folder: quit it and run this again \
     (its next start also indexes thread folders the index has no row for)";

/// `goat2 doctor ...`.
pub async fn execute_doctor(data_dir: &Path, command: &DoctorCommand) -> CliOutcome {
    match command {
        DoctorCommand::Check => super::doctor_check::execute(data_dir).await,
        DoctorCommand::Audit {
            audit: DoctorAudit::Prompt,
            cwd,
        } => {
            super::prompt_audit_cmd::execute(
                data_dir,
                cwd.as_deref(),
                super::prompt_audit_cmd::PromptAuditRunMode::Audit,
            )
            .await
        }
        DoctorCommand::Audit { audit, cwd } => {
            super::doctor_check::audits::execute(data_dir, *audit, cwd.as_deref()).await
        }
        DoctorCommand::PromptAudit { cwd, mode } => {
            super::prompt_audit_cmd::execute(data_dir, cwd.as_deref(), mode.clone().into()).await
        }
        DoctorCommand::ReindexThreads => {
            let dir = data_dir.to_path_buf();
            tokio::task::spawn_blocking(move || reindex_threads(&dir))
                .await
                .unwrap_or_else(|e| {
                    CliOutcome::error("reindex_failed", format!("the reindex stopped: {e}"))
                })
        }
        DoctorCommand::Storage { dry_run, days } => {
            super::doctor_storage::execute(data_dir, *dry_run, *days).await
        }
    }
}

/// Rebuild the card index of `data_dir` from its thread folders.
pub fn reindex_threads(data_dir: &Path) -> CliOutcome {
    if !data_dir.join("threads").is_dir() {
        return CliOutcome::error(
            "no_threads",
            "this data folder has no threads folder (name the GOAT 2 data folder with --data-dir)",
        );
    }
    match Store::lock_held(data_dir) {
        Ok(true) => return CliOutcome::error("host_running", HOST_RUNNING),
        Ok(false) => {}
        Err(e) => return CliOutcome::error("reindex_failed", e.to_string()),
    }
    let (store, report) = match Store::open_reindexing(data_dir, StoreOptions::default()) {
        Ok(opened) => opened,
        Err(StoreError::Locked) => return CliOutcome::error("host_running", HOST_RUNNING),
        Err(e) => return CliOutcome::error("reindex_failed", e.to_string()),
    };
    if let Some(problem) = &report.read_only {
        return CliOutcome::error("read_only", problem.clone());
    }
    let complete = matches!(report.index, IndexOutcome::Rebuilt { complete: true, .. });
    let unindexed: Vec<Value> = report
        .unindexed
        .iter()
        .map(|p| json!({"threadId": p.thread_id, "detail": p.detail}))
        .collect();
    let value = json!({
        "threads": report.threads,
        "complete": complete,
        "unindexed": unindexed,
        "repaired": report.repaired.len(),
        "settled": report.settled.len(),
    });
    if let Err(e) = store.close() {
        return CliOutcome::error("reindex_failed", e.to_string());
    }
    CliOutcome::Applied(value)
}

/// `goat2 import goat1 ...` through the running host.
pub async fn execute_import(data_dir: &Path, command: &ImportCommand) -> CliOutcome {
    let ImportCommand::Goat1 { from, dry_run } = command;
    // The host takes an absolute folder: a relative one is the caller's, from here.
    let from = match from {
        Some(path) => match std::path::absolute(path) {
            Ok(path) => Some(path.to_string_lossy().into_owned()),
            Err(_) => {
                return CliOutcome::error("invalid_arguments", "--from cannot be resolved");
            }
        },
        None => None,
    };
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(err) => return err,
    };
    let req_id = client.next_id("goat1-import");
    let frame = ClientFrame::ImportGoat1Threads {
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        from,
        dry_run: *dry_run,
    };
    let result = client.send_command(&req_id, &frame, IMPORT_TIMEOUT).await;
    client.close().await;
    match result {
        Err(err) => err,
        Ok(value) => match value.and_then(|v| v.goat1_import) {
            Some(report) => match serde_json::to_value(*report) {
                Ok(report) => CliOutcome::Applied(report),
                Err(e) => CliOutcome::error("unexpected_reply", e.to_string()),
            },
            None => CliOutcome::error(
                "unexpected_reply",
                "the host answered without an import report",
            ),
        },
    }
}

fn count(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// Human output of `goat2 doctor --reindex-threads`.
pub(crate) fn render_doctor_human(value: &Value) -> Option<String> {
    let threads = value.get("threads")?.as_u64()?;
    let mut lines = vec![format!(
        "Rebuilt the thread index from the thread folders: {threads} threads."
    )];
    for problem in value
        .get("unindexed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = problem
            .get("threadId")
            .and_then(Value::as_str)
            .unwrap_or("-");
        let detail = problem.get("detail").and_then(Value::as_str).unwrap_or("-");
        lines.push(format!("Not indexed: {id}: {detail}"));
    }
    if value.get("complete").and_then(Value::as_bool) == Some(false) {
        lines.push("The index stays incomplete; the next start tries those folders again.".into());
    }
    Some(lines.join("\n"))
}

/// Human output of `goat2 import goat1`.
pub(crate) fn render_import_human(value: &Value) -> Option<String> {
    let dry_run = value.get("dryRun")?.as_bool()?;
    let mut lines = vec![
        format!(
            "{} {} of {} GOAT 1 threads ({} runs, {} items, {} attachments).",
            if dry_run {
                "Dry run: would import"
            } else {
                "Imported"
            },
            count(value, "threadsImported"),
            count(value, "threadsFound"),
            count(value, "runsImported"),
            count(value, "itemsImported"),
            count(value, "attachmentsCopied"),
        ),
        format!(
            "Already in GOAT 2: {}. Failed: {}. Left out: {} items, {} attachments.",
            count(value, "threadsAlreadyPresent"),
            count(value, "threadsFailed"),
            count(value, "itemsSkipped"),
            count(value, "attachmentsSkipped"),
        ),
        format!(
            "Projects: {} matched, {} {}.",
            count(value, "projectsMatched"),
            count(value, "projectsCreated"),
            if dry_run { "to create" } else { "created" },
        ),
    ];
    let problems = value.get("problems").and_then(Value::as_array);
    if problems.is_some_and(|p| !p.is_empty()) {
        lines.push("Problems:".into());
        for problem in problems.into_iter().flatten() {
            let id = problem
                .get("threadId")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let detail = problem.get("detail").and_then(Value::as_str).unwrap_or("-");
            lines.push(format!("  {id}: {detail}"));
        }
        if value.get("problemsTruncated").and_then(Value::as_bool) == Some(true) {
            lines.push("  (more problems happened than are listed)".into());
        }
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::args::{CliCommand, parse};

    fn parsed(args: &[&str]) -> Result<CliCommand, String> {
        parse(args.iter().map(|a| a.to_string()))
            .map(|p| p.command)
            .map_err(|e| format!("{}: {}", e.code, e.message))
    }

    #[test]
    fn doctor_and_import_parse() {
        assert_eq!(
            parsed(&["doctor", "--json"]),
            Ok(CliCommand::Doctor(DoctorCommand::Check))
        );
        assert_eq!(
            parsed(&["doctor", "--reindex-threads"]),
            Ok(CliCommand::Doctor(DoctorCommand::ReindexThreads))
        );
        assert_eq!(
            parsed(&[
                "--json",
                "import",
                "goat1",
                "--from",
                "/g1/userdata",
                "--dry-run"
            ]),
            Ok(CliCommand::Import(ImportCommand::Goat1 {
                from: Some("/g1/userdata".into()),
                dry_run: true
            }))
        );
        assert_eq!(
            parsed(&["migrate", "goat1", "--from=/g1"]),
            Ok(CliCommand::Import(ImportCommand::Goat1 {
                from: Some("/g1".into()),
                dry_run: false
            }))
        );
        assert_eq!(
            parsed(&["import", "goat1"]),
            Ok(CliCommand::Import(ImportCommand::Goat1 {
                from: None,
                dry_run: false
            }))
        );
        for bad in [
            &["doctor", "--reindex"][..],
            &["doctor", "now"],
            &["import"],
            &["import", "goat2"],
            &["import", "goat1", "--from"],
            &["import", "goat1", "--from="],
            &["import", "goat1", "--force"],
        ] {
            let err = parsed(bad).unwrap_err();
            assert!(err.starts_with("invalid_arguments"), "{bad:?}: {err}");
        }
    }

    fn thread_created(title: &str) -> goat2_contracts::ThreadCreated {
        serde_json::from_value(json!({
            "kind": "user", "title": title, "followUpMode": "steer",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "m"},
                "runtimeMode": "full-access", "cwd": "/work"
            }
        }))
        .unwrap()
    }

    #[test]
    fn reindex_rebuilds_the_index_and_refuses_a_held_folder() {
        let dir = tempfile::tempdir().unwrap();
        let missing = reindex_threads(dir.path());
        assert!(
            matches!(&missing, CliOutcome::Error { code, .. } if code == "no_threads"),
            "{missing:?}"
        );

        let id = goat2_contracts::ThreadId::new("t-one");
        {
            let (store, _) = Store::open(dir.path(), StoreOptions::default()).unwrap();
            store
                .create_thread(Some(id.clone()), thread_created("one"))
                .unwrap();
            let held = reindex_threads(dir.path());
            assert!(
                matches!(&held, CliOutcome::Error { code, .. } if code == "host_running"),
                "{held:?}"
            );
            store.close().unwrap();
        }
        // A damaged index is rebuilt from the folders: the thread's card comes back.
        damage_index(dir.path());
        let outcome = reindex_threads(dir.path());
        let CliOutcome::Applied(value) = &outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(value["threads"], 1);
        assert_eq!(value["complete"], true);
        let human = render_doctor_human(value).unwrap();
        assert!(human.starts_with("Rebuilt the thread index"), "{human}");
        let (store, report) = Store::open(dir.path(), StoreOptions::default()).unwrap();
        assert!(matches!(report.index, IndexOutcome::Loaded));
        assert!(store.card(&id).unwrap().is_some());
    }

    /// Replace `cards.sqlite` with garbage, as a damaged copy would leave it.
    fn damage_index(dir: &Path) {
        for suffix in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(dir.join(format!("cards.sqlite{suffix}")));
        }
        std::fs::write(dir.join("cards.sqlite"), vec![0x5a; 4096]).unwrap();
    }

    #[test]
    fn import_reports_render_for_people() {
        let report = json!({
            "dryRun": false, "threadsFound": 4, "threadsImported": 2, "threadsAlreadyPresent": 1,
            "threadsFailed": 1, "runsImported": 5, "itemsImported": 9, "itemsSkipped": 2,
            "projectsMatched": 1, "projectsCreated": 1, "attachmentsCopied": 3,
            "attachmentsSkipped": 0, "problems": [{"threadId": "t-9", "detail": "boom"}],
            "problemsTruncated": true,
        });
        let human = render_import_human(&report).unwrap();
        assert_eq!(
            human,
            "Imported 2 of 4 GOAT 1 threads (5 runs, 9 items, 3 attachments).\n\
             Already in GOAT 2: 1. Failed: 1. Left out: 2 items, 0 attachments.\n\
             Projects: 1 matched, 1 created.\n\
             Problems:\n  t-9: boom\n  (more problems happened than are listed)"
        );
        let mut dry = report.clone();
        dry["dryRun"] = json!(true);
        dry["problems"] = json!([]);
        let human = render_import_human(&dry).unwrap();
        assert!(human.starts_with("Dry run: would import 2 of 4"), "{human}");
        assert!(human.contains("1 to create"), "{human}");
        assert!(!human.contains("Problems"), "{human}");
    }
}
