//! Live WebSocket subscriptions for pull-request detail, VCS status, and VCS branch.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    CommandError, HostFrame, PullRequestCheckStatus, PullRequestChecksState, PullRequestDetail,
    PullRequestState, ThreadId,
};

use super::super::PullRequestRef;
use super::super::host::{ForgeHost, ForgePollCadence};
use super::super::vcs_broadcaster::{VcsBranchUpdate, VcsStatusUpdate};
use super::{map_forge_error, validate_cwd_and_thread};
use crate::api::WsHost;

fn send_subscription_error(send_frame: &impl Fn(HostFrame), sub_id: String, err: CommandError) {
    send_frame(HostFrame::Error {
        sub_id: Some(sub_id),
        req_id: None,
        code: err.reason,
        message: err.message,
    });
}

fn next_poll_interval(detail: Option<&PullRequestDetail>, cadence: ForgePollCadence) -> Duration {
    let Some(detail) = detail else {
        return cadence.open_interval;
    };
    if detail.summary.state == PullRequestState::Merged {
        return cadence.merged_interval;
    }
    let pending_checks = detail.summary.checks_state == Some(PullRequestChecksState::Pending)
        || detail.checks.as_ref().is_some_and(|checks| {
            checks
                .iter()
                .any(|c| c.status == PullRequestCheckStatus::Pending)
        });
    if pending_checks {
        cadence.checks_pending_interval
    } else {
        cadence.open_interval
    }
}

/// Serve one `subscribe_pull_request` subscription until aborted (`unsubscribe` or disconnect).
///
/// Holds a [`super::super::host::PrSurfaceLease`] for the entire lifetime of the subscription so
/// dropping/aborting the task closes the `ForgeService` surface immediately and guarantees zero
/// background polling once closed.
pub async fn serve_pull_request_subscription(
    host: Arc<dyn WsHost>,
    forge: Arc<ForgeHost>,
    sub_id: String,
    cwd: PathBuf,
    pull_request: goat2_contracts::PullRequestRef,
    thread_id: Option<ThreadId>,
    send_frame: impl Fn(HostFrame) + Send + Sync,
) {
    if let Err(err) = validate_cwd_and_thread(host.as_ref(), cwd.clone(), thread_id.as_ref()).await
    {
        send_subscription_error(&send_frame, sub_id, err);
        return;
    }
    let pr_ref = PullRequestRef {
        cwd,
        host: pull_request.host,
        repository: pull_request.repository,
        number: pull_request.number,
    };
    let lease = match forge.open_pr_surface(pr_ref.clone()).await {
        Ok(lease) => lease,
        Err(err) => {
            send_subscription_error(&send_frame, sub_id, map_forge_error(err));
            return;
        }
    };
    let mut invalidations = forge.subscribe_invalidations();
    let cadence = forge.poll_cadence();
    let mut last_sent: Option<PullRequestDetail> = None;

    loop {
        match lease.read_detail().await {
            Ok(detail) => {
                if last_sent.as_ref() != Some(&detail) {
                    send_frame(HostFrame::PullRequestChanged {
                        sub_id: sub_id.clone(),
                        detail: Box::new(detail.clone()),
                    });
                    last_sent = Some(detail);
                }
            }
            Err(err) => send_subscription_error(&send_frame, sub_id.clone(), map_forge_error(err)),
        }

        let wait = next_poll_interval(last_sent.as_ref(), cadence);
        let sleep = tokio::time::sleep(wait);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                biased;
                recv = invalidations.recv() => {
                    match recv {
                        Ok(ref invalidated) if invalidated == &pr_ref => break,
                        Ok(_) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
                _ = &mut sleep => break,
            }
        }
    }
}

struct VcsStatusEmitCtx<'a, F: Fn(HostFrame)> {
    forge: &'a ForgeHost,
    cwd: &'a Path,
    cwd_wire: &'a str,
    sub_id: &'a str,
    thread_id: Option<&'a ThreadId>,
    include_pr: bool,
    include_branch_changes: bool,
    send_frame: &'a F,
}

async fn emit_vcs_status_update<F: Fn(HostFrame)>(
    ctx: &VcsStatusEmitCtx<'_, F>,
    update: VcsStatusUpdate,
) -> u64 {
    let mut status = update.status;
    if !ctx.include_branch_changes {
        status.branch_changes = None;
    }
    if status.is_repo {
        ctx.forge.attach_publish_pending(ctx.cwd, &mut status).await;
    }
    if ctx.include_pr && status.is_repo {
        ctx.forge
            .enrich_status_pr(ctx.cwd, ctx.thread_id, &mut status)
            .await;
    }
    let revision = update.revision;
    (ctx.send_frame)(HostFrame::VcsStatusChanged {
        machine: None,
        sub_id: ctx.sub_id.to_owned(),
        cwd: ctx.cwd_wire.to_owned(),
        revision,
        update_kind: Some(update.kind),
        status: Box::new(status),
    });
    revision
}

/// Serve one `subscribe_vcs_status` live subscription until aborted (`unsubscribe` or disconnect).
///
/// Holds a [`super::super::vcs_broadcaster::VcsStatusSubscription`] for the entire lifetime of the
/// task so dropping/aborting immediately tears down OS watchers and periodic upstream polling when
/// no other subscriber watches `cwd`.
#[allow(clippy::too_many_arguments)] // reason: subscription parameters match WsHost frame fields
pub async fn serve_vcs_status_subscription(
    host: Arc<dyn WsHost>,
    forge: Arc<ForgeHost>,
    sub_id: String,
    cwd: PathBuf,
    cwd_wire: String,
    thread_id: Option<ThreadId>,
    include_pr: bool,
    include_branch_changes: bool,
    send_frame: impl Fn(HostFrame) + Send + Sync,
) {
    if let Err(err) = validate_cwd_and_thread(host.as_ref(), cwd.clone(), thread_id.as_ref()).await
    {
        send_subscription_error(&send_frame, sub_id, err);
        return;
    }
    let mut sub = match forge
        .subscribe_vcs_status(&cwd, include_branch_changes)
        .await
    {
        Ok(sub) => sub,
        Err(err) => {
            send_subscription_error(&send_frame, sub_id, map_forge_error(err));
            return;
        }
    };

    let emit_ctx = VcsStatusEmitCtx {
        forge: &forge,
        cwd: &cwd,
        cwd_wire: &cwd_wire,
        sub_id: &sub_id,
        thread_id: thread_id.as_ref(),
        include_pr,
        include_branch_changes,
        send_frame: &send_frame,
    };
    let mut last_sent_revision: u64 = 0;
    if let Some(initial) = sub.take_initial() {
        last_sent_revision = emit_vcs_status_update(&emit_ctx, initial).await;
    }

    while let Some(update) = sub.recv().await {
        if update.revision <= last_sent_revision {
            continue;
        }
        last_sent_revision = emit_vcs_status_update(&emit_ctx, update).await;
    }
}

fn emit_vcs_branch_update(
    sub_id: &str,
    cwd_wire: &str,
    update: VcsBranchUpdate,
    send_frame: &impl Fn(HostFrame),
) -> VcsBranchUpdate {
    send_frame(HostFrame::VcsBranchChanged {
        machine: None,
        sub_id: sub_id.to_owned(),
        cwd: cwd_wire.to_owned(),
        ref_name: update.ref_name.clone(),
        is_repo: update.is_repo,
    });
    update
}

/// Serve one lightweight `subscribe_vcs_branch` live subscription until aborted.
pub async fn serve_vcs_branch_subscription(
    host: Arc<dyn WsHost>,
    forge: Arc<ForgeHost>,
    sub_id: String,
    cwd: PathBuf,
    cwd_wire: String,
    thread_id: Option<ThreadId>,
    send_frame: impl Fn(HostFrame) + Send + Sync,
) {
    if let Err(err) = validate_cwd_and_thread(host.as_ref(), cwd.clone(), thread_id.as_ref()).await
    {
        send_subscription_error(&send_frame, sub_id, err);
        return;
    }
    let mut sub = match forge.subscribe_vcs_branch(&cwd).await {
        Ok(sub) => sub,
        Err(err) => {
            send_subscription_error(&send_frame, sub_id, map_forge_error(err));
            return;
        }
    };

    let mut last_sent = None;
    if let Some(initial) = sub.take_initial() {
        last_sent = Some(emit_vcs_branch_update(
            &sub_id,
            &cwd_wire,
            initial,
            &send_frame,
        ));
    }

    while let Some(update) = sub.recv().await {
        if last_sent.as_ref() == Some(&update) {
            continue;
        }
        last_sent = Some(emit_vcs_branch_update(
            &sub_id,
            &cwd_wire,
            update,
            &send_frame,
        ));
    }
}
