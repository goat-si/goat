//! MCP thread control handlers (`user.send`, `fork`, `merge_back`, `organize`, `queued_run_start`).

use goat2_contracts::{LogEvent, ThreadCard, ThreadKind, UserNotified};
use serde_json::json;

use super::helpers::{command_surface, err, internal, mcp_command_key};
use crate::api::{
    Caller, ErrorCode, McpHost, QueuedRunStartArgs, SurfaceError, SurfaceResult, UserSendArgs,
};
use crate::core::Host;
use crate::core::actor::Msg;
use crate::core::commands::ask;
use crate::util::new_id;

impl Host {
    pub(super) async fn op_user_send(&self, caller: &Caller, args: UserSendArgs) -> SurfaceResult {
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let mut first = false;
        if caller.kind == ThreadKind::Bot {
            // A bot run can carry several messages: one ack and one result per message.
            first = crate::bot::guards::may_send(self, &caller.run_id, args.kind.clone());
            if first {
                self.runtime_update(&caller.thread_id, |rt| {
                    rt.notified.insert(args.kind.clone());
                });
            }
        } else {
            self.runtime_update(&caller.thread_id, |rt| {
                first = rt.notified.insert(args.kind.clone())
            });
        }
        if !first {
            return err(
                ErrorCode::Conflict,
                "already_sent",
                "this run already sent that kind of message",
            );
        }
        match self.append(
            &caller.thread_id,
            vec![LogEvent::UserNotified(UserNotified {
                run_id: Some(caller.run_id.clone()),
                kind: args.kind.clone(),
                text: args.text.clone(),
                // Written by the agent's own session (v1 ChannelLedger source "session").
                source: Some(goat2_contracts::NotificationSource::Session),
            })],
        ) {
            Ok(_) => {
                if caller.kind == ThreadKind::Bot {
                    crate::bot::guards::sent(self, &caller.run_id, args.kind, &args.text);
                }
                SurfaceResult::ok(json!({ "sent": true }))
            }
            Err(e) => internal(e),
        }
    }

    pub(super) async fn op_authorize_thread_fork(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadForkArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.thread_id.as_ref())
            .map_err(|e| *e)
    }

    pub(super) async fn op_thread_fork(
        &self,
        caller: &Caller,
        args: crate::api::ThreadForkArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_fork(caller, &args).await {
            return error.into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(e) = self.mcp_fork_target(caller, args.thread_id.as_ref()) {
            return (*e).into();
        }
        // The coordinator asks the source actor only when that source is idle. If it is the
        // caller, this fence keeps its active run published, so that actor is never awaited.
        let run_id = match args.source_point {
            crate::api::MergeBackSourcePoint::LatestStable => None,
            crate::api::MergeBackSourcePoint::Run { run_id } => Some(run_id),
            crate::api::MergeBackSourcePoint::Checkpoint { .. } => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint fork is not available yet",
                );
            }
        };
        let worktree = fork_worktree_options(args.workspace);
        let command = crate::api::Command::ForkThread {
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(caller, "thread.fork", &args.client_request_id),
            thread_id: args.thread_id.unwrap_or_else(|| caller.thread_id.clone()),
            parent: Some(caller.thread_id.clone()),
            run_id,
            // v1 decodes the title as TrimmedNonEmptyString (baseSchemas.ts:10-19): stored trimmed.
            title: args.title.map(|title| title.trim().to_string()),
            worktree,
        };
        command_surface(crate::core::commands::handle(self, command).await)
    }

    pub(super) async fn op_authorize_thread_merge_back(
        &self,
        caller: &Caller,
        args: &crate::api::ThreadMergeBackArgs,
    ) -> Result<(), SurfaceError> {
        self.mcp_fork_target(caller, args.source_thread_id.as_ref())
            .map_err(|e| *e)?;
        self.mcp_fork_target(caller, Some(&args.target_thread_id))
            .map_err(|e| *e)
    }

    pub(super) async fn op_thread_merge_back(
        &self,
        caller: &Caller,
        args: crate::api::ThreadMergeBackArgs,
    ) -> SurfaceResult {
        if let Err(error) = self.authorize_thread_merge_back(caller, &args).await {
            return error.into();
        }
        let run_id = match args.source_point {
            crate::api::MergeBackSourcePoint::LatestStable => None,
            crate::api::MergeBackSourcePoint::Run { run_id } => Some(run_id),
            crate::api::MergeBackSourcePoint::Checkpoint { .. } => {
                return err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint merge-back is not available yet",
                );
            }
        };
        let command = crate::api::Command::MergeBack {
            req_id: "mcp".into(),
            client_request_id: mcp_command_key(
                caller,
                "thread.merge_back",
                &args.client_request_id,
            ),
            thread_id: args
                .source_thread_id
                .unwrap_or_else(|| caller.thread_id.clone()),
            target_thread_id: args.target_thread_id,
            run_id,
        };
        command_surface(
            crate::core::commands::handle_merge_back_for(
                self,
                command,
                Some(crate::core::commands::CallerRun {
                    thread_id: caller.thread_id.clone(),
                    run_id: caller.run_id.clone(),
                    process_generation: caller.process_generation,
                }),
            )
            .await,
        )
    }

    pub(super) async fn op_authorize_thread_organize(
        &self,
        caller: &Caller,
        args: &goat2_contracts::ThreadOrganizeInput,
    ) -> Result<(), crate::api::SurfaceError> {
        self.organize_target(caller, args)
            .map(|_| ())
            .map_err(|result| match *result {
                SurfaceResult::Error { error } => error,
                _ => unreachable!("ownership checks only return errors"),
            })
    }

    /// v1 `goat_thread_organize` (apps/server/src/mcp/toolkits/thread/handlers.ts:452-491).
    /// Settling the caller during its turn arms an end-of-turn settle and answers
    /// `settlesWhenTurnEnds` (v1 ThreadManagementService.ts:1661-1673); other actions
    /// return the card's `appliedSeq` as `sequence`.
    pub(super) async fn op_thread_organize(
        &self,
        caller: &Caller,
        args: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        use crate::thread_actions::OrganizeOp;
        use goat2_contracts::ThreadOrganizeInput as In;
        let (id, own) = match self.organize_target(caller, &args) {
            Ok(target) => target,
            Err(error) => return *error,
        };
        let fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if !own && let Err(error) = self.own_child(caller, &id) {
            return *error;
        }
        // The caller's own actor takes this fence to end its run: waiting on that actor while
        // holding it would deadlock with a run that is ending. Its own thread's actions are
        // ordered by that actor instead (an end-of-turn settle checks the run there).
        let _fenced = if own {
            drop(fenced);
            None
        } else {
            Some(fenced)
        };
        let refused = |r: crate::core::actor::Refusal| {
            let e = crate::api::command_error(r.code, r.message);
            SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
        };
        let sequence =
            |card: &ThreadCard| SurfaceResult::ok(json!({ "sequence": card.applied_seq }));
        let op = match args {
            In::Settle { .. } if own => {
                match ask(self, &id, |tx| Msg::ArmSettleAfter {
                    run_id: caller.run_id.clone(),
                    reply: tx,
                })
                .await
                {
                    Ok(true) => return SurfaceResult::ok(json!({ "settlesWhenTurnEnds": true })),
                    // The actor knows nothing of the calling run (a later run already ended).
                    Ok(false) => {
                        return err(
                            ErrorCode::FailedPrecondition,
                            "run_not_active",
                            "the calling run is no longer the thread's latest run",
                        );
                    }
                    Err(r) => return refused(r),
                }
            }
            In::Settle { .. } => OrganizeOp::Settle {
                settled_at: None,
                expected_latest_run_id: None,
            },
            In::Unsettle { .. } => OrganizeOp::Unsettle,
            In::Snooze { snoozed_until, .. } => OrganizeOp::Snooze {
                snoozed_until: snoozed_until.0,
            },
            In::Unsnooze { .. } => OrganizeOp::Unsnooze,
            In::MarkUnread { .. } => {
                // Read state is the screens' own (lane F readState; lane C C5-2c).
                return err(
                    ErrorCode::FailedPrecondition,
                    "not_available",
                    "mark_unread is not available in this host build yet",
                );
            }
            other => {
                let key = format!("mcp:{}:organize:{}", caller.thread_id, new_id("call"));
                let frame = match other {
                    In::Pin { .. } => crate::api::Command::PinThread {
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                        order_key: None,
                    },
                    In::Unpin { .. } => crate::api::Command::UnpinThread {
                        req_id: key.clone(),
                        client_request_id: key,
                        thread_id: id.clone(),
                    },
                    In::Archive { .. } | In::Unarchive { .. } => {
                        crate::api::Command::ArchiveThread {
                            req_id: key.clone(),
                            client_request_id: key,
                            thread_id: id.clone(),
                            archived: matches!(other, In::Archive { .. }),
                        }
                    }
                    _ => unreachable!("handled above"),
                };
                return match crate::core::commands::handle(self, frame).await {
                    Ok(_) => match self.inner.store.card(&id) {
                        Some(card) => sequence(&card),
                        None => err(ErrorCode::NotFound, "thread_not_found", "thread not found"),
                    },
                    Err(e) => SurfaceResult::err(e.code, e.reason, e.message, e.retryable),
                };
            }
        };
        match self.organize(&id, op).await {
            Ok(card) => sequence(&card),
            Err(r) => refused(r),
        }
    }

    pub(super) async fn op_authorize_queued_run_start(
        &self,
        caller: &Caller,
        args: &QueuedRunStartArgs,
    ) -> Result<(), SurfaceError> {
        self.own_child(caller, &args.thread_id)
            .map(|_| ())
            .map_err(|result| match *result {
                SurfaceResult::Error { error } => error,
                _ => unreachable!("ownership checks only return errors"),
            })
    }

    pub(super) async fn op_queued_run_start(
        &self,
        caller: &Caller,
        args: QueuedRunStartArgs,
    ) -> SurfaceResult {
        match self.own_child(caller, &args.thread_id) {
            Ok(_) => (),
            Err(e) => return *e,
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let card = match self.own_child(caller, &args.thread_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        match self.start_queued_input(&card.id, &args.queued_run_id).await {
            Ok(started) => SurfaceResult::ok(json!({
                "accepted": true,
                "threadId": card.id,
                "queuedRunId": args.queued_run_id,
                "runId": started.run_id,
            })),
            Err(r) => {
                let e = crate::api::command_error(r.code, r.message);
                SurfaceResult::err(e.code, e.reason, e.message, e.retryable)
            }
        }
    }
}

fn fork_worktree_options(
    workspace: Option<crate::api::ForkWorkspace>,
) -> Option<goat2_contracts::ForkWorktreeOptions> {
    match workspace {
        None | Some(crate::api::ForkWorkspace::Current) => None,
        Some(crate::api::ForkWorkspace::Worktree {
            include_uncommitted,
        }) => Some(goat2_contracts::ForkWorktreeOptions {
            include_uncommitted: include_uncommitted.unwrap_or(true),
        }),
    }
}

#[cfg(test)]
mod fork_workspace_tests {
    use super::fork_worktree_options;
    use crate::api::ForkWorkspace;

    #[test]
    fn maps_workspace_options() {
        assert!(fork_worktree_options(None).is_none());
        assert!(fork_worktree_options(Some(ForkWorkspace::Current)).is_none());
        for (input, expected) in [(None, true), (Some(true), true), (Some(false), false)] {
            let options = fork_worktree_options(Some(ForkWorkspace::Worktree {
                include_uncommitted: input,
            }))
            .unwrap();
            assert_eq!(options.include_uncommitted, expected);
        }
    }
}
