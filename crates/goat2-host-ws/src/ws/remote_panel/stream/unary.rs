//! Unary remote panel commands and reads over `/mesh/rpc`.

use super::*;

pub(in crate::ws::remote_panel) async fn forward_unary(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    frame: Box<ClientFrame>,
) {
    let is_vcs_commits = matches!(*frame, ClientFrame::VcsCommits { .. });
    let is_vcs_diff = matches!(*frame, ClientFrame::VcsDiff { .. });
    let is_commit_diff =
        matches!(&*frame, ClientFrame::VcsDiff { scope, .. } if scope.as_str() == "commit");
    let is_vcs_patch = matches!(*frame, ClientFrame::VcsPatch { .. });
    let is_vcs_file_contents = matches!(*frame, ClientFrame::VcsDiffFileContents { .. });
    let is_restore = matches!(*frame, ClientFrame::CheckpointRestore { .. });
    let is_redo = matches!(*frame, ClientFrame::CheckpointRedo { .. });
    // Answered by their own frame, or by `error` naming the request.
    let frame_answer = is_vcs_commits
        || is_vcs_diff
        || is_vcs_patch
        || is_vcs_file_contents
        || is_restore
        || is_redo;
    let req_id = match &*frame {
        ClientFrame::VcsCommits { req_id, .. }
        | ClientFrame::VcsDiff { req_id, .. }
        | ClientFrame::VcsPatch { req_id, .. }
        | ClientFrame::VcsDiffFileContents { req_id, .. }
        | ClientFrame::CheckpointRestore { req_id, .. }
        | ClientFrame::CheckpointRedo { req_id, .. } => req_id.clone(),
        _ => match serde_json::to_value(&*frame)
            .ok()
            .and_then(|v| v.get("reqId").and_then(Value::as_str).map(str::to_owned))
        {
            Some(id) => id,
            None => {
                error(&tx, None, None, "bad_frame", "missing reqId");
                return;
            }
        },
    };
    let thread_id = match panel_thread_id(&frame) {
        Some(id) => id.clone(),
        None => {
            let err = command_error(
                Reason::InvalidRequest,
                "remote panel request requires threadId",
            );
            if frame_answer {
                error(&tx, None, Some(req_id), &err.reason, &err.message);
            } else {
                send(&tx, HostFrame::command_err(req_id, err));
            }
            return;
        }
    };

    if let ClientFrame::VcsDiff {
        scope, commit_sha, ..
    } = &*frame
        && let Err((code, message)) =
            crate::checkpoint::validate_commit_selector(scope, commit_sha.as_deref())
    {
        error(&tx, None, Some(req_id), code, message);
        return;
    }
    match Box::pin(host.remote_panel_rpc(&machine, *frame)).await {
        Ok((value, actual_machine)) => {
            if is_vcs_commits {
                match serde_json::from_value(value) {
                    Ok(list) => send(
                        &tx,
                        HostFrame::VcsCommits {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            list,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid commits response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_vcs_diff {
                match serde_json::from_value::<goat2_contracts::DiffList>(value) {
                    Ok(diff)
                        if is_commit_diff
                            && diff.message.as_deref()
                                == Some("The commit scope is not available yet.") =>
                    {
                        error(
                            &tx,
                            None,
                            Some(req_id),
                            "unsupported",
                            "The remote host does not support commit diffs; update it to use this feature.",
                        )
                    }
                    Ok(diff) => {
                        if diff.state == goat2_contracts::DiffListState::Unavailable {
                            tracing::warn!(
                                target: "goat2_host_ws::remote_panel",
                                machine = %actual_machine.node_id,
                                thread = %thread_id,
                                message = diff.message.as_deref().unwrap_or("unavailable"),
                                "remote checkpoint diff returned unavailable"
                            );
                        }
                        send(
                            &tx,
                            HostFrame::VcsDiff {
                                machine: Some(actual_machine),
                                req_id,
                                thread_id,
                                diff,
                            },
                        );
                    }
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid diff response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_vcs_patch {
                match serde_json::from_value(value) {
                    Ok(patch) => send(
                        &tx,
                        HostFrame::VcsPatch {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            patch,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid patch response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_vcs_file_contents {
                match serde_json::from_value(value) {
                    Ok(contents) => send(
                        &tx,
                        HostFrame::VcsDiffFileContents {
                            machine: Some(actual_machine),
                            req_id,
                            thread_id,
                            contents,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid diff file contents response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else if is_restore || is_redo {
                match serde_json::from_value(value) {
                    Ok(answer) if is_restore => send(
                        &tx,
                        HostFrame::CheckpointRestore {
                            req_id,
                            thread_id,
                            answer,
                        },
                    ),
                    Ok(answer) => send(
                        &tx,
                        HostFrame::CheckpointRedo {
                            req_id,
                            thread_id,
                            answer,
                        },
                    ),
                    Err(_) => error(
                        &tx,
                        None,
                        Some(req_id),
                        "remote_error",
                        format!(
                            "{} returned an invalid restore response",
                            machine_label(&machine)
                        ),
                    ),
                }
            } else {
                match serde_json::from_value::<CommandValue>(value) {
                    Ok(cmd_val) => send(&tx, HostFrame::command_ok(req_id, cmd_val)),
                    Err(_) => send(
                        &tx,
                        HostFrame::command_err(
                            req_id,
                            command_error(
                                Reason::Internal,
                                format!(
                                    "{} returned an invalid panel response",
                                    machine_label(&machine)
                                ),
                            ),
                        ),
                    ),
                }
            }
        }
        Err(err) => {
            if is_vcs_diff {
                tracing::warn!(
                    target: "goat2_host_ws::remote_panel",
                    machine = %machine.node_id,
                    thread = %thread_id,
                    reason = %err.reason,
                    message = %err.message,
                    "remote checkpoint diff read failed"
                );
            }
            if frame_answer {
                error(&tx, None, Some(req_id), &err.reason, &err.message);
            } else {
                send(&tx, HostFrame::command_err(req_id, err));
            }
        }
    }
}
