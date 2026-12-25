//! `goat2 storage` hygiene command handlers (§2.8).
//!
//! - `goat2 storage audit`: strictly read-only 30-day hygiene report across owned scratch/derived
//!   caches, managed worktrees (report-only), and unused simulators/AVDs (report-only).
//! - `goat2 storage reclaim`: dry-run / approval-gated opt-in reclaim for stale owned scratch &
//!   derived caches ONLY. Refuses overlap with live `<data_dir>` / `~/.goat2*` and never deletes
//!   simulators, AVDs, or worktrees.
//! - "goat2 storage reclaim --build-outputs": [super::storage_build_outputs].

use std::collections::BTreeSet;
use std::path::Path;
use std::time::SystemTime;

use goat2_host_diagnostics::storage_breakdown::{StorageBreakdownService, TraversalLimits};
use goat2_host_diagnostics::storage_hygiene::{
    HygieneRoots, audit_storage_hygiene, reclaim_stale_scratch,
};
use serde_json::json;

use crate::cli::CliOutcome;
use crate::cli::args::StorageCommand;

pub async fn execute(data_dir: &Path, cmd: &StorageCommand) -> CliOutcome {
    if let StorageCommand::BuildOutputs { dry_run, yes } = cmd {
        return super::storage_build_outputs::execute(data_dir, *dry_run, *yes).await;
    }
    let data_dir = data_dir.to_path_buf();
    let cmd = cmd.clone();
    match tokio::task::spawn_blocking(move || execute_blocking(&data_dir, &cmd, SystemTime::now()))
        .await
    {
        Ok(outcome) => outcome,
        Err(err) => CliOutcome::error("storage_task_failed", err.to_string()),
    }
}

pub(crate) fn execute_blocking(
    data_dir: &Path,
    cmd: &StorageCommand,
    now: SystemTime,
) -> CliOutcome {
    let cache_dir = match cmd {
        StorageCommand::Audit { cache_dir, .. }
        | StorageCommand::Breakdown { cache_dir }
        | StorageCommand::Reclaim { cache_dir, .. } => cache_dir.clone(),
        StorageCommand::BuildOutputs { .. } => None,
    };
    let roots = HygieneRoots::discover(data_dir.to_path_buf(), cache_dir);
    execute_with_roots(&roots, cmd, now)
}

pub(crate) fn execute_with_roots(
    roots: &HygieneRoots,
    cmd: &StorageCommand,
    now: SystemTime,
) -> CliOutcome {
    match cmd {
        // Needs the running host ([execute]).
        StorageCommand::BuildOutputs { .. } => CliOutcome::error(
            "host_not_running",
            "build output is reclaimed by the running host",
        ),
        StorageCommand::Audit { days, .. } => {
            let report = audit_storage_hygiene(roots, *days, now);
            match serde_json::to_value(&report) {
                Ok(val) => CliOutcome::Applied(val),
                Err(err) => CliOutcome::error("serialize_error", err.to_string()),
            }
        }
        StorageCommand::Breakdown { .. } => {
            let service = StorageBreakdownService::with_home_dir(
                roots.data_dir.clone(),
                roots.cache_root.clone(),
                roots.home_dir.clone(),
            );
            let report = service.disk_usage_breakdown(TraversalLimits::default(), &BTreeSet::new());
            match serde_json::to_value(&report) {
                Ok(val) => CliOutcome::Applied(val),
                Err(err) => CliOutcome::error("serialize_error", err.to_string()),
            }
        }
        StorageCommand::Reclaim {
            days, dry_run, yes, ..
        } => {
            if !*dry_run && !*yes {
                return match reclaim_stale_scratch(roots, *days, false, now) {
                    Ok(preview) if !preview.entries.is_empty() => {
                        let candidate_bytes: u64 = preview.entries.iter().map(|e| e.bytes).sum();
                        CliOutcome::NeedsApproval {
                            handoff_id: None,
                            message: format!(
                                "Found {} stale scratch/derived item(s) ({} bytes) older than {}d. Re-run with `--yes` to reclaim or `--dry-run` to preview.",
                                preview.entries.len(),
                                candidate_bytes,
                                preview.unused_after_days
                            ),
                            details: serde_json::to_value(&preview).ok(),
                        }
                    }
                    Ok(preview) => CliOutcome::Applied(
                        serde_json::to_value(&preview).unwrap_or_else(|_| json!({})),
                    ),
                    Err(reason) => CliOutcome::error("unsafe_reclaim_root", reason),
                };
            }
            match reclaim_stale_scratch(roots, *days, *yes, now) {
                Ok(result) => match serde_json::to_value(&result) {
                    Ok(val) => CliOutcome::Applied(val),
                    Err(err) => CliOutcome::error("serialize_error", err.to_string()),
                },
                Err(reason) => CliOutcome::error("unsafe_reclaim_root", reason),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn storage_audit_and_reclaim_require_opt_in_and_protect_live_data_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let fake_home = tmp.path().join("home");
        let data_dir = fake_home.join(".goat2");
        let cache_dir = fake_home.join(".cache").join("goat2");
        let stale = cache_dir.join("scratch").join("old-run");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&stale).unwrap();
        let file = stale.join("dump.bin");
        fs::write(&file, vec![0u8; 512]).unwrap();
        let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let now = SystemTime::now() + Duration::from_secs(90 * 86_400);

        let roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(cache_dir.clone()),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(fake_home.clone()),
        };

        // Audit is strictly read-only.
        let audit_out = execute_with_roots(
            &roots,
            &StorageCommand::Audit {
                days: 30,
                cache_dir: Some(cache_dir.clone()),
            },
            now,
        );
        assert_eq!(audit_out.exit_code(), crate::cli::EXIT_OK);
        assert!(stale.exists());

        // Reclaim without --yes or --dry-run exits with code 2 (NeedsApproval) and deletes nothing.
        let needs_yes = execute_with_roots(
            &roots,
            &StorageCommand::Reclaim {
                days: 30,
                cache_dir: Some(cache_dir.clone()),
                dry_run: false,
                yes: false,
            },
            now,
        );
        assert_eq!(needs_yes.exit_code(), crate::cli::EXIT_NEEDS_APPROVAL);
        assert!(stale.exists());

        // Reclaim pointing at data_dir is refused fail-closed.
        let unsafe_roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(data_dir.clone()),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(fake_home),
        };
        let unsafe_out = execute_with_roots(
            &unsafe_roots,
            &StorageCommand::Reclaim {
                days: 30,
                cache_dir: Some(data_dir.clone()),
                dry_run: false,
                yes: true,
            },
            now,
        );
        assert_eq!(unsafe_out.exit_code(), crate::cli::EXIT_ERROR);

        // Reclaim with --yes removes ONLY stale owned scratch entry.
        let applied = execute_with_roots(
            &roots,
            &StorageCommand::Reclaim {
                days: 30,
                cache_dir: Some(cache_dir),
                dry_run: false,
                yes: true,
            },
            now,
        );
        assert_eq!(applied.exit_code(), crate::cli::EXIT_OK);
        #[cfg(unix)]
        assert!(!stale.exists());
        assert!(data_dir.exists());
    }

    #[test]
    fn storage_breakdown_reports_categories_read_only_and_rejects_reclaim_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data_dir = home.join(".goat2");
        let cache_dir = home.join(".cache").join("goat2");
        fs::create_dir_all(data_dir.join("threads/t1/blobs")).unwrap();
        fs::create_dir_all(cache_dir.join("scratch/s1")).unwrap();
        fs::write(data_dir.join("threads/t1/goat.jsonl"), vec![b'a'; 100]).unwrap();
        fs::write(data_dir.join("threads/t1/blobs/b.bin"), vec![b'b'; 50]).unwrap();
        fs::write(cache_dir.join("scratch/s1/c.tmp"), vec![b'c'; 25]).unwrap();
        fs::create_dir_all(data_dir.join("pen")).unwrap();
        fs::write(data_dir.join("pen/daemon.log"), vec![b'p'; 40]).unwrap();

        let roots = HygieneRoots {
            data_dir: data_dir.clone(),
            cache_root: Some(cache_dir.clone()),
            simulators_root: None,
            avds_root: None,
            home_dir: Some(home),
        };
        let out = execute_with_roots(
            &roots,
            &StorageCommand::Breakdown {
                cache_dir: Some(cache_dir),
            },
            SystemTime::now(),
        );
        assert_eq!(out.exit_code(), crate::cli::EXIT_OK);
        let CliOutcome::Applied(val) = out else {
            panic!("expected Applied outcome");
        };
        assert_eq!(val["totalBytes"], 175);
        assert_eq!(val["categories"]["thread_dbs_wal"]["bytes"], 100);
        assert_eq!(val["categories"]["attachments_blobs"]["bytes"], 50);
        assert_eq!(val["categories"]["scratch_caches"]["bytes"], 25);
        // Named parts stand beside the total and never change it.
        assert_eq!(val["details"]["pen_state"]["bytes"], 40);
        assert_eq!(val["details"]["pen_state"]["inTotal"], false);

        // Parser rejects --days / --dry-run / --yes on `storage breakdown`.
        for bad in [
            vec!["goat2", "storage", "breakdown", "--days", "7"],
            vec!["goat2", "storage", "breakdown", "--dry-run"],
            vec!["goat2", "storage", "breakdown", "--yes"],
        ] {
            let owned: Vec<String> = bad.into_iter().map(str::to_owned).collect();
            assert!(
                crate::cli::args::parse(&owned).is_err(),
                "breakdown must reject {owned:?}"
            );
        }
    }
}
