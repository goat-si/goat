//! Automatic pre-program-call dirty worktree checkpointing before destructive or
//! shell-executing host MCP tools run.

use std::path::PathBuf;

use goat2_host_ports::checkpoint::PreProgramCaptureRequest;

use crate::api::Caller;
use crate::core::Host;

/// Capture best-effort isolated pre-program snapshots across the calling thread's workspace and
/// any tool-specific target directories. Never blocks or fails tool execution on timeout/error,
/// and records only the static tool name (never commands, arguments, env vars, or secrets).
pub(crate) async fn snapshot_before_tool(
    host: &Host,
    caller: &Caller,
    tool_name: &'static str,
    extra_cwds: &[PathBuf],
) {
    let mut candidates: Vec<PathBuf> = Vec::with_capacity(extra_cwds.len() + 1);
    if let Some(card) = host.store().card(&caller.thread_id)
        && let Some(cwd) = card.resolved_cwd_option()
    {
        let trimmed = cwd.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }
    for path in extra_cwds {
        if !path.as_os_str().is_empty() {
            candidates.push(path.clone());
        }
    }
    if candidates.is_empty() {
        return;
    }
    let report = host
        .forge_state()
        .checkpoints()
        .capture_pre_program(PreProgramCaptureRequest::new(tool_name, candidates))
        .await;
    let timed_out = report.timed_out_count();
    if timed_out > 0 {
        tracing::warn!(
            target: "goat2_host_mcp_dispatch::pre_program_checkpoint",
            thread = %caller.thread_id.as_str(),
            tool = %report.tool_name,
            timed_out,
            "pre-program dirty snapshot timed out for one or more repositories; continuing tool execution"
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use goat2_contracts::RuntimeMode::FullAccess;
    use goat2_host_ports::checkpoint::{PRE_PROGRAM_REF_PREFIX, RestoreCheckpointError};
    use serde_json::json;

    use crate::api::SurfaceResult;
    use crate::mcp::extra_dispatch::handle_host;
    use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};

    fn git(cwd: &std::path::Path, args: &[&str]) -> String {
        let mut cmd = goat2_host_testkit::git();
        for kv in ["user.name=T", "user.email=t@e", "commit.gpgsign=false"] {
            cmd.args(["-c", kv]);
        }
        let out = cmd.args(args).current_dir(cwd).output().expect("git runs");
        assert!(out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[tokio::test]
    async fn process_run_captures_dirty_snapshot_with_tool_name_only_and_restores_wiped_edits() {
        let (host, codex, tmp) = make_host().await;
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let read = |p: &str| std::fs::read_to_string(repo.join(p)).unwrap();
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("app.txt"), "base\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "init"]);

        let cwd = repo.to_string_lossy().into_owned();
        let (tid, caller) = start_thread_with_mode(&host, &codex, "pp", &cwd, FullAccess).await;
        std::fs::write(repo.join("app.txt"), "mid-turn work\n").unwrap();
        std::fs::write(repo.join("new.txt"), "untracked\n").unwrap();

        let secret = "sk-live-DO_NOT_LEAK_777888";
        let cmd = format!("SECRET_TOKEN={secret} sh -c 'printf wiped > app.txt; rm -f new.txt'");
        let args = json!({"command": cmd, "label": "Sh", "waitMs": 5000, "clientRequestId": "p1"});
        let res = handle_host(&host, &caller, "process.run", args).await;
        assert!(matches!(res, Some(SurfaceResult::Ok { .. })), "got {res:?}");
        assert_eq!(read("app.txt"), "wiped");
        assert!(!repo.join("new.txt").exists());

        let cp = host.forge_state().checkpoints();
        let snaps = cp.list_pre_program_snapshots(&repo).await.unwrap();
        assert_eq!(snaps.len(), 1);
        let r = &snaps[0].ref_name;
        assert!(r.starts_with(PRE_PROGRAM_REF_PREFIX) && snaps[0].tool_name == "process.run");

        let msg = git(&repo, &["log", "-1", "--format=%B", r]);
        let rlog = git(&repo, &["reflog", "show", "--format=%gs", r]);
        for s in [&msg, &rlog] {
            assert!(s.contains("tool=process.run"));
            assert!(!s.contains(secret) && !s.contains("SECRET_TOKEN") && !s.contains("rm -f"));
        }

        let err = cp.restore_pre_program_snapshot(&repo, &repo, r).await;
        assert!(matches!(err, Err(RestoreCheckpointError::Busy(_))));
        let _ = host.stop_thread(&tid, true).await;
        cp.restore_pre_program_snapshot(&repo, &repo, r)
            .await
            .expect("restore");
        assert_eq!(
            (read("app.txt"), read("new.txt")),
            ("mid-turn work\n".into(), "untracked\n".into())
        );
        host.shutdown().await;
    }
}
