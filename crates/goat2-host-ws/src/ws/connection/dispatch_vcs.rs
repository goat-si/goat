//! Version Control diff/patch reads and checkpoint restore/redo frame dispatch.

use super::super::*;
use crate::checkpoint;
use goat2_host_ports::checkpoint_restore;

fn spawn_vcs_op<F, Fut>(
    cx: &FrameCx<'_>,
    req_id: String,
    unavailable_message: &'static str,
    run: impl FnOnce(Arc<dyn WsHost>, Arc<checkpoint::CheckpointService>) -> Fut,
) where
    F: FnOnce(String) -> HostFrame + Send + 'static,
    Fut: std::future::Future<Output = Result<F, (&'static str, String)>> + Send + 'static,
{
    let Some(svc) = cx.app.host.checkpoints() else {
        error(
            cx.tx,
            None,
            Some(req_id),
            "not_available",
            unavailable_message,
        );
        return;
    };
    let Ok(slot) = Arc::clone(cx.vcs_slots).try_acquire_owned() else {
        error(
            cx.tx,
            None,
            Some(req_id),
            "busy",
            "too many diff reads in flight on this connection",
        );
        return;
    };
    let fut = run(Arc::clone(&cx.app.host), svc);
    let tx = cx.tx.clone();
    tokio::spawn(async move {
        let answer = fut.await;
        tx.wait_drained().await;
        match answer {
            Ok(build) => send(&tx, build(req_id)),
            Err((code, message)) => error(&tx, None, Some(req_id), code, message),
        }
        drop(slot);
    });
}

/// Handles VCS diff/commit/patch and checkpoint restore/redo frames; returns `Some(frame)` otherwise.
pub(super) fn try_dispatch(frame: ClientFrame, cx: &FrameCx<'_>) -> Option<ClientFrame> {
    match frame {
        ClientFrame::VcsCommits {
            req_id,
            thread_id,
            run_id,
            ..
        } => {
            spawn_vcs_op(
                cx,
                req_id,
                "this host serves no diffs",
                |host, svc| async move {
                    let list = checkpoint::serve_commits(
                        host.store().as_ref(),
                        &svc,
                        &thread_id,
                        run_id.as_ref(),
                    )
                    .await?;
                    Ok(move |req_id| HostFrame::VcsCommits {
                        machine: None,
                        req_id,
                        thread_id,
                        list,
                    })
                },
            );
        }
        ClientFrame::VcsDiff {
            req_id,
            thread_id,
            scope,
            run_id,
            ignore_whitespace,
            base_ref,
            commit_sha,
            ..
        } => {
            if let Err((code, message)) =
                checkpoint::validate_commit_selector(&scope, commit_sha.as_deref())
            {
                error(cx.tx, None, Some(req_id), code, message);
                return None;
            }
            spawn_vcs_op(
                cx,
                req_id,
                "this host serves no diffs",
                |host, svc| async move {
                    let store = host.store();
                    let ws = ignore_whitespace.unwrap_or(true);
                    let diff = if let Some(sha) = commit_sha.as_deref() {
                        checkpoint::serve_commit_diff(
                            store.as_ref(),
                            &svc,
                            &thread_id,
                            run_id.as_ref(),
                            sha,
                            ws,
                        )
                        .await?
                    } else {
                        checkpoint::serve_diff(
                            store.as_ref(),
                            &svc,
                            &thread_id,
                            &scope,
                            run_id.as_ref(),
                            ws,
                            base_ref.as_ref().map(|b| b.as_str()),
                        )
                        .await
                        .ok_or(("thread_not_found", "no such thread".to_owned()))?
                    };
                    Ok(move |req_id| HostFrame::VcsDiff {
                        machine: None,
                        req_id,
                        thread_id,
                        diff,
                    })
                },
            );
        }
        ClientFrame::VcsPatch {
            req_id,
            thread_id,
            from,
            to,
            paths,
            ignore_whitespace,
            ..
        } => {
            spawn_vcs_op(
                cx,
                req_id,
                "this host serves no diffs",
                |host, svc| async move {
                    let patch = checkpoint::serve_patch(
                        host.store().as_ref(),
                        &svc,
                        &thread_id,
                        &from,
                        &to,
                        &paths,
                        ignore_whitespace.unwrap_or(true),
                    )
                    .await?;
                    Ok(move |req_id| HostFrame::VcsPatch {
                        machine: None,
                        req_id,
                        thread_id,
                        patch,
                    })
                },
            );
        }
        ClientFrame::VcsDiffFileContents {
            req_id,
            thread_id,
            from,
            to,
            old_path,
            new_path,
            change_type,
            ..
        } => {
            spawn_vcs_op(
                cx,
                req_id,
                "this host serves no diffs",
                |host, svc| async move {
                    let contents = checkpoint::serve_diff_file_contents(
                        host.store().as_ref(),
                        &svc,
                        &thread_id,
                        &from,
                        &to,
                        &old_path,
                        &new_path,
                        change_type,
                    )
                    .await?;
                    Ok(move |req_id| HostFrame::VcsDiffFileContents {
                        machine: None,
                        req_id,
                        thread_id,
                        contents,
                    })
                },
            );
        }
        ClientFrame::CheckpointRestore {
            req_id,
            thread_id,
            checkpoint_id,
            dry_run,
            expected_plan_hash,
            ..
        } => {
            spawn_vcs_op(
                cx,
                req_id,
                "this host serves no checkpoints",
                |host, svc| async move {
                    let answer = checkpoint_restore::serve_checkpoint_restore(
                        host,
                        &svc,
                        &thread_id,
                        &checkpoint_id,
                        dry_run,
                        expected_plan_hash.as_deref(),
                    )
                    .await?;
                    Ok(move |req_id| HostFrame::CheckpointRestore {
                        req_id,
                        thread_id,
                        answer,
                    })
                },
            );
        }
        ClientFrame::CheckpointRedo {
            req_id,
            thread_id,
            redo_id,
            ..
        } => {
            spawn_vcs_op(
                cx,
                req_id,
                "this host serves no checkpoints",
                |host, svc| async move {
                    let answer =
                        checkpoint_restore::serve_checkpoint_redo(host, &svc, &thread_id, &redo_id)
                            .await?;
                    Ok(move |req_id| HostFrame::CheckpointRedo {
                        req_id,
                        thread_id,
                        answer,
                    })
                },
            );
        }
        other => return Some(other),
    }
    None
}
