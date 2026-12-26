//! Compatibility and reply conversion for thread commands and remote file reads.
//! The caller handles authentication, attachment transfer and asset storage.

use goat2_contracts::{ClientFrame, CommandError, MachineRef, ModelSelection, RuntimeMode};
use goat2_host_peer::client::PeerRpcClient;
use goat2_host_peer::rpc::{PeerRpcResponse, outdated_if_bad_frame};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api::{ErrorCode, Reason, SurfaceResult, command_error};

/// A forwarded thread command's answer on `/mesh/rpc`: the owner's own command reply.
pub fn encode_ui_reply(req_id: String, reply: crate::api::CommandReply) -> PeerRpcResponse {
    match serde_json::to_value(reply) {
        Ok(value) => PeerRpcResponse::ok(req_id, value),
        Err(_) => PeerRpcResponse::err(
            req_id,
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The result could not be encoded; retry with the same request key",
            true,
        ),
    }
}

pub fn ui_reply_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(serde_json::to_value(value).unwrap_or_default()),
        Err(error) => SurfaceResult::err(error.code, error.reason, error.message, error.retryable),
    }
}

/// Whether a forwarded change or start turns Plan on by any route the host reads as Plan: an
/// explicit interactionMode, a Plan option, or a legacy Plan runtime mode or option value
/// (`is_plan_mode_selection`). Peers without Plan enforcement must not receive any of them.
pub fn selects_plan(
    interaction_mode: Option<&goat2_contracts::ProviderInteractionMode>,
    runtime_mode: Option<&RuntimeMode>,
    model_selection: Option<&ModelSelection>,
) -> bool {
    interaction_mode
        .is_some_and(|mode| !matches!(mode, goat2_contracts::ProviderInteractionMode::Default))
        || runtime_mode.is_some_and(|mode| {
            matches!(mode, RuntimeMode::Unknown(raw) if crate::core::mcp_ops::is_plan_mode_key(raw))
        })
        || model_selection.is_some_and(|selection| {
            crate::core::is_plan_mode_selection(
                runtime_mode.unwrap_or(&RuntimeMode::FullAccess),
                selection,
            )
        })
}

fn surface_error(result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        },
        _ => command_error(Reason::Internal, "Invalid peer error"),
    }
}

pub fn connection_error(frame: &ClientFrame, label: &str, result: SurfaceResult) -> CommandError {
    let artifact_command = matches!(
        goat2_host_peer::thread_commands::forwarded_kind(frame),
        Some(
            goat2_host_peer::thread_commands::ThreadCommandKind::Artifacts
                | goat2_host_peer::thread_commands::ThreadCommandKind::ArtifactLibrary
        )
    );
    let mut error = surface_error(result);
    if artifact_command && error.code == ErrorCode::Unavailable {
        error.reason = "not_available".into();
    }
    if error.reason == "remote_outdated" {
        error.message = format!("Update GOAT 2 on {label}");
    }
    error
}

pub fn outdated(message: &str) -> CommandError {
    CommandError {
        code: ErrorCode::FailedPrecondition,
        reason: "remote_outdated".into(),
        message: message.into(),
        retryable: false,
        details: None,
    }
}

/// Only one command can be in flight on the stream. Its reply may need a
/// compatibility translation, an integrity check, or local receipt filtering.
pub enum ThreadReply {
    Send { context: bool, model_override: bool },
    Detach,
    Delete,
    ArtifactRead,
    Other,
}

impl ThreadReply {
    #[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
    pub fn prepare(
        client: &PeerRpcClient,
        label: &str,
        frame: &mut ClientFrame,
    ) -> Result<Self, CommandError> {
        if !client.supports_ui_thread_control {
            return Err(outdated(&format!("Update GOAT 2 on {label}")));
        }
        // An older peer would refuse the frame shape; say so instead of an opaque refusal (checked before the
        // machine is cleared, so nothing is sent).
        let Some((_, kind)) = goat2_host_peer::thread_commands::thread_command_machine(frame)
        else {
            return Err(command_error(
                Reason::InvalidRequest,
                "Unsupported remote command",
            ));
        };
        if let Some(message) = client.outdated_for(kind, label) {
            return Err(outdated(&message));
        }
        // An owner without Plan enforcement on change would take a Plan change and keep running
        // Default with writes: refuse it here, before anything is sent.
        if let ClientFrame::ChangeThread {
            interaction_mode,
            runtime_mode,
            model_selection,
            ..
        } = frame
            && selects_plan(
                interaction_mode.as_ref(),
                runtime_mode.as_ref(),
                model_selection.as_ref(),
            )
            && !client.supports_ui_thread_interaction
        {
            return Err(outdated(&format!(
                "Update GOAT 2 on {label} to turn on Plan mode for its threads from another machine"
            )));
        }
        // A typed decision answer (outcome answered with text, no answers or option) is new with
        // remote_dispatch.decisions/1: an older machine's actor refuses it, so say so before sending.
        if let ClientFrame::ResolveRequest {
            outcome,
            text,
            answers,
            option_id,
            ..
        } = frame
            && *outcome == goat2_contracts::RequestOutcome::Answered
            && text.is_some()
            && answers.is_none()
            && option_id.is_none()
            && !client.supports_remote_decisions
        {
            return Err(outdated(&format!(
                "Update GOAT 2 on {label} to answer its decisions in your own words; pick an option instead"
            )));
        }
        // A peer without the bot model policy would ignore a one-reply override and answer on the
        // thread's own model: refuse it here, before anything is sent.
        if matches!(
            frame,
            ClientFrame::SendInput {
                model_override: Some(_),
                ..
            }
        ) && !client.supports_bot_model_policy
        {
            return Err(command_error(
                Reason::NotAvailable,
                format!(
                    "{label} does not run one-reply model overrides; send the message without one"
                ),
            ));
        }
        if !client.supports_quoted_reply {
            goat2_contracts::write_quote_as_text(frame);
        }
        // An older owner refuses the field: its Stop goes without the fence.
        if let ClientFrame::StopThread {
            expected_run_id, ..
        } = frame
            && !client.supports(goat2_host_peer::peer::MESH_CAP_STOP_FENCE)
        {
            *expected_run_id = None;
        }

        Ok(match frame {
            ClientFrame::SendInput {
                context_records,
                model_override,
                ..
            } => {
                // A closed older peer rejects even an empty contextRecords key.
                if context_records.as_ref().is_some_and(Vec::is_empty) {
                    *context_records = None;
                }
                Self::Send {
                    context: context_records.is_some(),
                    model_override: model_override.is_some(),
                }
            }
            ClientFrame::SetThreadParent {
                detach: Some(true), ..
            } => Self::Detach,
            ClientFrame::DeleteThread { .. } => Self::Delete,
            ClientFrame::ArtifactReadText { .. } => Self::ArtifactRead,
            _ => Self::Other,
        })
    }

    #[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
    pub fn decode(
        self,
        machine: &MachineRef,
        response: PeerRpcResponse,
    ) -> crate::api::CommandReply {
        if !response.ok {
            let error = response.error.ok_or_else(|| {
                command_error(
                    Reason::UnknownOutcome,
                    "The remote machine returned no result; retry with the same request key",
                )
            })?;

            let outdated = match self {
                Self::Send {
                    context,
                    model_override,
                } => translate_send_input_bad_frame_if_outdated(
                    &error,
                    machine,
                    context,
                    model_override,
                ),
                Self::Detach => outdated_if_bad_frame(&error, machine, "detach its threads"),
                _ => None,
            };
            if let Some(outdated_err) = outdated {
                return Err(outdated_err);
            }
            return Err(CommandError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: None,
            });
        }
        let reply: crate::api::CommandReply = serde_json::from_value(
            response.value.unwrap_or(Value::Null),
        )
        .map_err(|_| {
            command_error(
                Reason::UnknownOutcome,
                "The remote machine returned an invalid result; retry with the same request key",
            )
        })?;
        if matches!(self, Self::ArtifactRead)
            && let Ok(value) = &reply
            && !verify_artifact_text(value)
        {
            return Err(CommandError {
                code: ErrorCode::FailedPrecondition,
                reason: "integrity_failed".into(),
                message: "The remote artifact text failed its integrity check".into(),
                retryable: false,
                details: None,
            });
        }
        // A delete receipt names the owning machine's recovery shelf; this host cannot restore it, so
        // a client must not offer Undo against it here.
        reply.map(|mut value| {
            if matches!(self, Self::Delete) {
                value.delete_receipt = None;
            }
            value
        })
    }
}

pub fn retry_hint(frame: &ClientFrame) -> &'static str {
    // A secret answer has no replay (the owner keeps no receipt for it): after a lost reply the
    // person checks the request, which says whether the answer arrived.
    if matches!(
        frame,
        ClientFrame::AnswerSecretRequest { .. } | ClientFrame::AnswerSecretEnvelope { .. }
    ) {
        "The remote machine may have taken this answer; check the request before answering again"
    } else {
        "The remote machine may have applied this command; retry with the same request key"
    }
}

pub fn send_error(result: SurfaceResult, retry_hint: &str) -> CommandError {
    if matches!(&result, SurfaceResult::Error { error } if error.reason == "payload_too_large" || (error.code == ErrorCode::Internal && error.reason == "internal"))
    {
        return surface_error(result);
    }
    let mut error = command_error(Reason::UnknownOutcome, retry_hint);
    error.retryable = true;
    error
}

/// Refuse text which does not match the version metadata returned by the owner.
fn verify_artifact_text(value: &crate::api::CommandValue) -> bool {
    value.artifact_text.as_ref().is_some_and(|item| {
        let digest = Sha256::digest(item.text.as_bytes());
        item.text.len() as u64 <= goat2_contracts::ARTIFACT_MAX_TEXT_BYTES
            && format!("{digest:x}") == item.version.content_sha256
    })
}

/// Peers before #4450 reject `send_input` carrying `contextRecords` or `modelOverride` during
/// `PeerRpcRequest` deserialization with `InvalidRequest` / `"bad_frame"` (before anything runs on
/// that machine). Surface an actionable `remote_outdated` error instead of an opaque frame refusal.
fn translate_send_input_bad_frame_if_outdated(
    error: &goat2_host_peer::rpc::PeerRpcError,
    machine: &MachineRef,
    has_context_records: bool,
    has_model_override: bool,
) -> Option<CommandError> {
    let feature = match (has_context_records, has_model_override) {
        (true, true) => "send context mentions and one-reply model overrides to its threads",
        (true, false) => "send context mentions to its threads",
        (false, true) => "send one-reply model overrides to its threads",
        (false, false) => return None,
    };
    outdated_if_bad_frame(error, machine, feature)
}

pub fn asset_connection_error(result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        },
        _ => command_error(Reason::Internal, "Invalid peer error"),
    }
}

#[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
pub fn prepare_asset(
    client: &PeerRpcClient,
    label: &str,
    frame: &mut ClientFrame,
) -> Result<(), CommandError> {
    if !client.supports_ui_assets {
        return Err(CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "remote_outdated".into(),
            message: format!("Update GOAT 2 on {label} to show its images and files here"),
            retryable: false,
            details: None,
        });
    }
    match frame {
        ClientFrame::CreateAssetUrl { machine, .. }
        | ClientFrame::WorkspaceAssetUrl { machine, .. } => *machine = None,
        _ => {
            return Err(command_error(
                Reason::InvalidRequest,
                "not an asset URL request",
            ));
        }
    }

    Ok(())
}

#[allow(clippy::result_large_err)] // reason: return the shared CommandError directly to the host command handler
pub fn decode_asset_url(
    response: PeerRpcResponse,
) -> Result<goat2_contracts::mcp_app::AssetUrl, CommandError> {
    if !response.ok {
        let error = response.error.ok_or_else(|| {
            command_error(Reason::Internal, "The remote machine returned no result")
        })?;
        return Err(CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        });
    }
    serde_json::from_value(response.value.unwrap_or(Value::Null)).map_err(|_| {
        command_error(
            Reason::Internal,
            "The remote machine returned an invalid asset URL",
        )
    })
}

#[cfg(test)]
mod artifact_integrity_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remote_artifact_text_must_match_version_hash() {
        let hash = format!("{:x}", Sha256::digest(b"hello"));
        let mut value: crate::api::CommandValue = serde_json::from_value(json!({
            "artifactText": {
                "artifact": {"artifactId":"art_00000000000000000000000000000000", "title":"a", "kind":"html", "status":"active", "latestVersion":1, "latestVersionId":"artv_00000000000000000000000000000000", "createdAtMs":1, "updatedAtMs":1},
                "version": {"artifactId":"art_00000000000000000000000000000000", "version":1, "versionId":"artv_00000000000000000000000000000000", "contentSha256":hash, "rawBytes":5, "storedBytes":5, "pinned":false, "change":"create", "createdAtMs":1},
                "text":"hello"
            }
        })).unwrap();
        assert!(verify_artifact_text(&value));
        value.artifact_text.as_mut().unwrap().text = "tampered".into();
        assert!(!verify_artifact_text(&value));
        assert!(!verify_artifact_text(&Default::default()));
    }
}

#[cfg(test)]
mod send_input_outdated_tests {
    use super::*;
    use goat2_host_peer::rpc::PeerRpcError;

    #[test]
    fn translates_older_peer_bad_frame_for_context_records_and_model_override() {
        let machine = MachineRef {
            node_id: "cc-09".into(),
            name: "cc-09".into(),
        };
        let bad_frame = PeerRpcError {
            code: ErrorCode::InvalidRequest,
            reason: "bad_frame".into(),
            message: "Invalid peer RPC request".into(),
            retryable: false,
        };

        let ctx_only =
            translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, true, false)
                .expect("contextRecords bad_frame translates to remote_outdated");
        assert_eq!(ctx_only.code, ErrorCode::FailedPrecondition);
        assert_eq!(ctx_only.reason, "remote_outdated");
        assert!(!ctx_only.retryable);
        assert!(ctx_only.message.contains("Update GOAT 2 on cc-09"));
        assert!(ctx_only.message.contains("context mentions"));

        let ov_only = translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, false, true)
            .expect("modelOverride bad_frame translates to remote_outdated");
        assert_eq!(ov_only.reason, "remote_outdated");
        assert!(ov_only.message.contains("one-reply model overrides"));

        let both = translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, true, true)
            .expect("both fields bad_frame translates to remote_outdated");
        assert_eq!(both.reason, "remote_outdated");
        assert!(both.message.contains("context mentions"));
        assert!(both.message.contains("one-reply model overrides"));

        // Plain send_input without either field keeps the raw peer error untouched.
        assert!(
            translate_send_input_bad_frame_if_outdated(&bad_frame, &machine, false, false)
                .is_none()
        );

        // Non-bad_frame errors (e.g. validation invalid_request) are never rewritten.
        let validation_err = PeerRpcError {
            code: ErrorCode::InvalidRequest,
            reason: "invalid_request".into(),
            message: "contextRecords[0].mentionId must be non-empty".into(),
            retryable: false,
        };
        assert!(
            translate_send_input_bad_frame_if_outdated(&validation_err, &machine, true, true)
                .is_none()
        );
    }
}
