//! v1 `FAILURE_CLASSES` (packages/contracts/src/agentSurface/envelope.ts @916b5ccc1b2, lifted
//! verbatim with its comments), plus the reasons only GOAT 2's agent surface returns: what a
//! failure proves about a keyed call (owner, gaps row E2-MCPKEYS: v1 `nothingRan` instead of
//! the `retryable` stand-in).

use crate::api::ErrorCode::{self, *};

/// v1 `FailureClass`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailureClass {
    pub code: ErrorCode,
    /// The failure proves nothing ran, so even a write without a key may be repeated.
    pub nothing_ran: bool,
    /// Nothing ran and the caller can fix the cause, so the same key may run once it is fixed.
    pub releases_key: bool,
}

/// v1 `c`: a failure that proves nothing about effects.
pub const fn c(code: ErrorCode) -> FailureClass {
    FailureClass {
        code,
        nothing_ran: false,
        releases_key: false,
    }
}

/// v1 `before`: refused before anything ran.
const fn before(code: ErrorCode) -> FailureClass {
    FailureClass {
        code,
        nothing_ran: true,
        releases_key: false,
    }
}

/// v1 `{ code, nothingRan: true, releasesKey: true }`.
const fn fixable(code: ErrorCode) -> FailureClass {
    FailureClass {
        code,
        nothing_ran: true,
        releases_key: true,
    }
}

/// The class of a failure literal (its reason), if known.
pub fn class_of(reason: &str) -> Option<FailureClass> {
    Some(match reason {
        "save_panel_restricted" | "security_prompt" | "foreground_denied" => {
            before(PermissionDenied)
        }
        "pointer_busy" => before(Conflict),
        // OrchestratorMcpFailure
        "capability_denied" => before(PermissionDenied),
        "runtime_mode_escalation_denied" => before(PermissionDenied),
        "interaction_mode_escalation_denied" => before(PermissionDenied),
        "plan_mode_read_only" => before(PermissionDenied),
        "thread_credential_required" => before(Unauthenticated),
        "task_not_found" => before(NotFound),
        "thread_not_found" => before(NotFound),
        "run_not_found" => before(FailedPrecondition),
        "not_found" => before(NotFound),
        "parent_not_active" => before(Conflict),
        "task_not_cancellable" => before(Conflict),
        "thread_not_sendable" => before(Conflict),
        "thread_not_interruptible" => before(Conflict),
        "not_home" => before(Conflict),
        "conflict" => before(Conflict),
        // An approval ended between the check and the start of a control plan: ask again under the same key.
        "approval_ended" => fixable(Conflict),
        // Consent-gated browser state handoff refused before mutation: release key so caller can retry once approved.
        "state_handoff_consent_required" => fixable(PermissionDenied),
        "bot_challenge" => fixable(FailedPrecondition),
        // Circuit breaker refused the call before invoking the downstream tool/provider.
        "circuit_open" => before(Unavailable),
        "provider_unavailable" => before(Unavailable),
        // A launch refused because the provider's CLI is missing there; install it, then retry.
        "provider_cli_missing" => fixable(FailedPrecondition),
        "session_receipt_pending" => before(Unavailable),
        "model_unavailable" => before(Unavailable),
        // A routed call may have reached the remote before it stopped answering.
        "host_unavailable" => c(Unavailable),
        // Failed before sending any RPC frame to the remote peer (unknown, offline, or refused handshake).
        "peer_unreachable" => before(Unavailable),
        // A peer that cannot record a call's key refuses it before changing anything.
        "receipt_store_unavailable" => before(Unavailable),
        "vault_unavailable" => before(Unavailable),
        "vault_locked" => fixable(FailedPrecondition),
        // The value is gone. A repeat could delete one that a person saved under the name since.
        "partly_deleted" => c(Conflict),
        "remote_hosts_unavailable" => before(Unavailable),
        "machine_not_found" => before(NotFound),
        "ambiguous_host" => before(InvalidRequest),
        "host_pressure" => before(ResourceExhausted),
        // A channel workstream's descendant budget is full; admission refused before any launch.
        "capacity_exceeded" => before(ResourceExhausted),
        // Placement admission (goat_thread_launch with placement). Only a refusal decided from the
        // target's reservation row, or of a key it never admitted, proves nothing ran.
        "placement_full" => before(ResourceExhausted),
        "placement_cordoned" => before(Unavailable),
        "placement_placer_bound" => before(ResourceExhausted),
        "placement_future" => before(InvalidRequest),
        "placement_invalid" => before(InvalidRequest),
        "placement_no_message" => before(InvalidRequest),
        "placement_off" => before(FailedPrecondition),
        "placement_not_started" => before(FailedPrecondition),
        "placement_expired" => c(UnknownOutcome),
        "placement_conflicting" => c(UnknownOutcome),
        "placement_pending" => c(UnknownOutcome),
        "placement_attachment_unavailable" => c(UnknownOutcome),
        "placement_store_unavailable" => c(UnknownOutcome),
        // Automatic memory cleanup already ran; repeating fails until a person frees space.
        "memory_store_full" => before(FailedPrecondition),
        "invalid_request" => before(InvalidRequest),
        "target_required" => before(InvalidRequest),
        // thread.launch to another host without cwd, projectId or scratch: true.
        "remote_target_folder_required" => before(InvalidRequest),
        "orchestration_error" => c(Internal),
        // The MCP layer refused the arguments before the tool ran.
        "invalid_params" => before(InvalidRequest),
        // SSH dispatch (OrchestratorMcpFailure reason)
        "ssh_failed" => c(Unavailable),
        // Classified by remoteCode when the remote sent a known one.
        "remote_refused" => c(FailedPrecondition),
        "remote_outdated" => before(FailedPrecondition),
        "caller_changed" => before(Conflict),
        "duplicate_task" => before(Conflict),
        // Provider accounts. The owning machine keeps a refused edit under its key, so the key is not released.
        "account_paused" => before(FailedPrecondition),
        "preflight_blocked" => before(FailedPrecondition),
        "account_mismatch" => before(FailedPrecondition),
        "identity_unconfirmed" => before(FailedPrecondition),
        "account_disabled" => before(FailedPrecondition),
        "ambiguous_account" => before(InvalidRequest),
        // No account of the driver takes work now. Nothing was started, so the same key may start it later.
        "no_open_account" => fixable(FailedPrecondition),
        // The provider closed the named account's sign-in. The same key may start the work after a new one.
        "account_closed" => fixable(FailedPrecondition),
        // The provider had accepted the sign-in, and the entry may have been signed out again.
        "duplicate_account" => c(Conflict),
        // The discard kept ownership and skips an absent file, so repeating it is safe.
        "attachment_remove_failed" => before(Unavailable),
        // Linked hosts (OrchestratorMcpFailure reason)
        "link_refused" => before(PermissionDenied),
        // OpenCodex Child setup (ChildReadyFailureCode); remote_outdated, storage_failed and
        // interrupted are classified elsewhere in this table.
        "permission_denied" => before(PermissionDenied),
        "destination_changed" => before(Conflict),
        "stale_configuration" => before(Conflict),
        "setup_approval_stale" => before(Conflict),
        // Approval can be withdrawn while a step runs; the step's recorded progress stays.
        "setup_approval_revoked" => c(PermissionDenied),
        "purpose_expired" => before(Expired),
        "proof_expired" => before(Expired),
        "instance_changed" => before(Conflict),
        "instance_busy" => before(Conflict),
        "link_changed" => c(Conflict),
        "probe_unsupported" => before(FailedPrecondition),
        "ocx_unusable" => before(FailedPrecondition),
        "platform_unsupported" => before(FailedPrecondition),
        "route_unverified" => c(FailedPrecondition),
        "attribution_unproven" => c(FailedPrecondition),
        "installation_failed" => c(Internal),
        "catalog_sync_failed" => c(Unavailable),
        "startup_failed" => c(Unavailable),
        "unreachable" => c(Unavailable),
        // The probe's model request may have run and used Home's quota.
        "probe_failed" => c(Unavailable),
        "probe_timeout" => c(Timeout),
        "phase_timeout" => c(Timeout),
        // Cloud machines (CloudMachineErrorReason)
        "not_configured" => before(FailedPrecondition),
        "invalid_key" => before(Unauthenticated),
        "scope_denied" => before(PermissionDenied),
        "billing_required" => before(FailedPrecondition),
        "limit_reached" => before(ResourceExhausted),
        "snapshot_expired" => before(Expired),
        "stopped" => before(FailedPrecondition),
        "not_ready" => before(FailedPrecondition),
        "readiness_timeout" => c(Timeout),
        "ssh_config_failed" => c(Internal),
        "ssh_config_overridden" => c(FailedPrecondition),
        "forget_refused" => before(FailedPrecondition),
        "protocol_error" => c(Internal),
        "transport_error" => c(Unavailable),
        "storage_failed" => c(Internal),
        // Handoffs (HandoffErrorReason) and provider host sync (ProviderHostSyncErrorCode)
        "expired" => before(Expired),
        // Operations (OperationErrorReason): not_found and expired are classified above.
        "not_cancellable" => before(FailedPrecondition),
        "unavailable" => c(Unavailable),
        "denied" => before(PermissionDenied),
        "start_failed" => c(Internal),
        // SecretRequestError
        "load_failed" => c(Internal),
        "already_answered" => before(Conflict),
        "agent_stopped" => before(Cancelled),
        "store_failed" => c(Internal),
        "record_failed" => c(Internal),
        "invalid_ref" => before(InvalidRequest),
        "read_failed" => c(Internal),
        "ref_unavailable" => before(NotFound),
        "ref_expired" => before(Expired),
        "consume_failed" => c(Internal),
        // SSH hosts (SshHostErrorCode)
        "host_unknown" => before(NotFound),
        "host_unreachable" => c(Unavailable),
        "alias_conflict" => before(Conflict),
        "unsupported" => before(FailedPrecondition),
        "declined" => before(Cancelled),
        "cancelled" => c(Cancelled),
        "operation_failed" => c(Internal),
        // SSH workspace handoff (SshWorkspaceCode)
        "invalid_target" => before(InvalidRequest),
        "project_not_found" => before(NotFound),
        "thread_project_mismatch" => before(InvalidRequest),
        "thread_busy" => before(Conflict),
        "caller_not_authorized" => before(PermissionDenied),
        "thread_worktree_invalid" => before(FailedPrecondition),
        "not_git_repository" => before(FailedPrecondition),
        "project_not_repo_root" => before(FailedPrecondition),
        "project_read_failed" => c(Internal),
        "remote_unsupported" => before(FailedPrecondition),
        "environment_mismatch" => before(FailedPrecondition),
        "invalid_remote_response" => c(Internal),
        "snapshot_failed" => c(Internal),
        "unsupported_snapshot" => before(FailedPrecondition),
        "head_changed" => before(Conflict),
        "secret_candidate" => before(FailedPrecondition),
        "foreign_path" => before(InvalidRequest),
        "remote_init_failed" => c(Internal),
        "push_failed" => c(Internal),
        "push_ref_conflict" => c(Conflict),
        "push_oid_mismatch" => c(Conflict),
        "launch_refused" => before(FailedPrecondition),
        // The thread may have started; the error's message names the read that settles it.
        "launch_uncertain" => c(UnknownOutcome),
        // clientRequestId reservations (docs/internals/agent-surface.md#idempotency); nothing runs.
        "in_progress" => before(Conflict),
        "idempotency_mismatch" => before(Conflict),
        // The first call started and never recorded an outcome; details.reconcile names the read.
        "outcome_unknown" => c(UnknownOutcome),
        "invalid_branch" => before(InvalidRequest),
        "source_not_found" => before(NotFound),
        "source_ambiguous" => before(InvalidRequest),
        "fetch_failed" => c(Unavailable),
        // Worktrees (WorktreeMcpFailure). Only Part 5 `worktree.handoff` returns
        // `handoff_in_progress` (before any git/worktree mutation), so releasing the key lets the
        // caller retry once the concurrent handoff finishes.
        "already_in_worktree" => before(Conflict),
        "handoff_in_progress" => fixable(Conflict),
        // Fleet rescheduling refusals
        "no_capacity" => before(ResourceExhausted),
        "host_still_answers" => before(FailedPrecondition),
        "budget" => before(ResourceExhausted),
        "no_resume_point" => before(FailedPrecondition),
        "unsupported_remote" => before(FailedPrecondition),
        "not_allowed" => before(PermissionDenied),
        // Computer use refusals
        "disabled" => before(FailedPrecondition),
        "held" => before(Conflict),
        "not_unattended" => before(FailedPrecondition),
        // The host cannot detect private fields or human input.
        "detection_unsupported" => before(FailedPrecondition),
        // Required desktop permissions are missing.
        "not_granted" => before(FailedPrecondition),
        "unknown_app" => before(InvalidRequest),
        "app_not_allowed" => before(PermissionDenied),
        "model_provider_not_allowed" => before(PermissionDenied),
        "workflow_sandbox_required" => before(PermissionDenied),
        "workflow_script_hash_mismatch" => before(PermissionDenied),
        "workflow_toctou_detected" => before(PermissionDenied),
        "workflow_symlink_rejected" => before(PermissionDenied),
        "workflow_payload_too_large" => before(InvalidRequest),
        "workflow_invalid_input" => before(InvalidRequest),
        "workflow_output_cap_exceeded" => c(ResourceExhausted),
        "workflow_timeout" => c(Timeout),
        // A newer, different request from the same thread replaced this one before anyone answered.
        "superseded" => before(Cancelled),
        // Browser preview control (PreviewAutomationControlReason)
        "agentMismatch" => before(Conflict),
        "humanControl" => before(Conflict),
        "blocked_url" => before(PermissionDenied),
        // A password or passkey field has focus; control returns when it loses focus.
        "privateMode" => before(Conflict),
        "tabRequired" => before(InvalidRequest),
        "closed" => before(NotFound),
        "interrupted" => c(Cancelled),
        "dialogPending" => before(FailedPrecondition),
        "tabLimit" => before(ResourceExhausted),
        "PreviewAutomationUnavailableError" => before(PermissionDenied),
        "McpCapabilityUnavailableError" => before(PermissionDenied),
        "PreviewAutomationNoAvailableHostError" => before(Unavailable),
        "PreviewAutomationUnsupportedClientError" => before(FailedPrecondition),
        "PreviewAutomationTabNotFoundError" => before(NotFound),
        "PreviewAutomationTimeoutError" => c(Timeout),
        "PreviewAutomationExecutionError" => c(Internal),
        "scope_not_found" => before(NotFound),
        "scope_ambiguous" => before(InvalidRequest),
        "stale_ref" => before(FailedPrecondition),
        "revision_required" => before(InvalidRequest),
        "pageChanged" => before(Conflict),
        "output_limit" => before(ResourceExhausted),
        "render_cut" => before(ResourceExhausted),
        "PreviewAutomationInvalidSelectorError" => before(InvalidRequest),
        "PreviewAutomationTargetNotEditableError" => before(InvalidRequest),
        "PreviewAutomationResultTooLargeError" => c(ResourceExhausted),
        "PreviewAutomationClientDisconnectedError" => c(Unavailable),
        "PreviewAutomationRequestQueueClosedError" => before(Unavailable),
        "PreviewAutomationRemoteUnavailableError" => c(Unavailable),
        "PreviewAutomationMalformedResponseError" => c(Internal),
        "PreviewAutomationRecordingTransferError" => c(Internal),
        "PreviewAutomationRecordingDesktopUpdateRequiredError" => before(FailedPrecondition),
        "PreviewAutomationRecordingTooLargeError" => c(ResourceExhausted),
        "PreviewAutomationRecordingDeadlineExpiredError" => c(Timeout),
        "DeviceToolUnavailableError" => before(FailedPrecondition),
        "DeviceHostUnavailableError" => before(Unavailable),
        "DevicePlatformUnavailableError" => before(FailedPrecondition),
        "DeviceNotFoundError" => before(NotFound),
        "disk_space" => c(ResourceExhausted),
        "timeout" => c(Timeout),
        "launch_failed" => c(Internal),
        "helper_missing" => before(FailedPrecondition),
        "command_failed" => c(Internal),
        "invalid_payload" => c(Internal),
        "request_failed" => c(Internal),
        "settings_failed" => c(Internal),
        "hub_rejected" => c(Internal),
        // PullRequestUnavailableError: the host's CLI is missing or signed out; fix the host, then retry.
        "cli-missing" => fixable(FailedPrecondition),
        "cli-unauthenticated" => fixable(Unauthenticated),
        "provider-unsupported" => before(FailedPrecondition),
        "PullRequestUrlInvalidError" => before(InvalidRequest),
        "PullRequestTargetIncompleteError" => before(InvalidRequest),
        "PullRequestHostRequiredError" => before(InvalidRequest),
        "PullRequestUrlUnavailableError" => before(InvalidRequest),
        "PullRequestThreadRequiredError" => before(InvalidRequest),
        "PullRequestThreadNotFoundError" => before(NotFound),
        "PullRequestProjectNotFoundError" => before(NotFound),
        "PullRequestRepositoryAmbiguousError" => before(InvalidRequest),
        "PullRequestRepositoryInvalidError" => before(InvalidRequest),
        "PullRequestReadTooLargeError" => before(InvalidRequest),
        "PullRequestNotOpenError" => before(FailedPrecondition),
        "PullRequestWatchFromSubagentError" => before(FailedPrecondition),
        "PullRequestLinkFailedError" => c(Internal),
        "PullRequestUnlinkFailedError" => c(Internal),
        "PullRequestListFailedError" => c(Internal),
        "PullRequestWatchFailedError" => c(Internal),
        "PullRequestGuideFailedError" => c(Internal),
        "PullRequestReadFailedError" => c(Unavailable),
        "PullRequestWriteFailedError" => c(UnknownOutcome),
        "PullRequestWriteRefusedError" => before(FailedPrecondition),
        // ---- GOAT 2's own reasons (not in v1), classified at their raise sites.
        // The generic internal failure (mcp_ops.rs internal()): proves nothing about effects.
        "internal" => c(Internal),
        // thread.start: refused before the child is created (mcp_ops.rs thread_start). On a
        // retry that repairs an earlier attempt, a missing `child.started` may be appended
        // first; that repair is idempotent and a later retry finds it done (as v1
        // capacity_exceeded: admission refused before any launch).
        // Also releases the key, matching lane E command dedupe (goat2_host_dedupe_transient):
        // a keyed MCP retry and a command retry behave the same.
        "child_budget" => fixable(ResourceExhausted),
        // Worker and local lineage limits are checked before creating a child.
        "depth_limit" | "nesting_depth_exceeded" => before(PermissionDenied),
        // report_result from a thread that is not a worker: the first check.
        "not_a_worker" => before(FailedPrecondition),
        "worker_only" => before(PermissionDenied),
        // A child-addressed call on someone else's thread: refused when the card is read.
        "not_your_child" => before(PermissionDenied),
        // Caller resolution (mcp_ops.rs caller): before any tool runs.
        "no_active_run" => before(FailedPrecondition),
        // The Pool brain fence (GOAT2_POOL=1): refused before anything ran; the same key may run
        // once this machine holds the brain again (or the peer can check the fence).
        "brain_fenced" => fixable(FailedPrecondition),
        "brain_unverified" => fixable(Unavailable),
        "brain_fence_unsupported" => fixable(FailedPrecondition),
        "brain_fence_mismatch" => before(PermissionDenied),
        "unfenced_dispatch" => before(Internal),
        "stale_host_generation" => before(Unauthenticated),
        "stale_process_generation" => before(Unauthenticated),
        // Argument checks before dispatch.
        "unknown_path" => before(InvalidRequest),
        "payload_too_large" => before(InvalidRequest),
        "model_provider" => before(InvalidRequest),
        // request.notify of a kind already sent this run: nothing is sent again.
        "already_sent" => before(Conflict),
        // thread.organize settle on a run the actor no longer knows: nothing armed.
        "run_not_active" => before(FailedPrecondition),
        // The thread log could not be read to check the key, so nothing was written.
        "log_unreadable" => before(Unavailable),
        // thread.wait (a read) passed its 60 s bound.
        "wait_timeout" => before(Timeout),
        // html.render gave up before anything was kept (the run lock and the write come after).
        "render_timeout" => before(Timeout),
        // queued_run.start (core actor check_queued_start): decided by the thread's actor before
        // anything starts.
        "thread_running" => before(FailedPrecondition),
        // A move that stopped halfway: the same key runs again and moves the rest.
        "partly_moved" => FailureClass {
            code: Conflict,
            nothing_ran: false,
            releases_key: true,
        },
        "not_queued" => before(Conflict),
        "resend_held" => before(FailedPrecondition),
        // A fenced thread refuses every write until the host restarts.
        "restart_required" => before(FailedPrecondition),
        // Memory layer failures decided before any file/store mutation commits.
        "memory_disabled" => before(FailedPrecondition),
        "memory_conflict" => before(Conflict),
        "memory_secret_refused" => before(InvalidRequest),
        "memory_shrink_refused" => before(FailedPrecondition),
        "memory_cap_exceeded" => before(FailedPrecondition),
        "memory_path_invalid" => before(InvalidRequest),
        "memory_not_found" => before(NotFound),
        "memory_forgotten" => before(FailedPrecondition),
        "memory_unavailable" => before(Unavailable),
        // Appearance theme & machine accent color writes: validated before persistence and written atomically.
        "AGENT_THEME_DISABLED" => fixable(FailedPrecondition),
        "CSS_TOO_LARGE" => fixable(InvalidRequest),
        "CSS_PARSE_ERROR" => fixable(InvalidRequest),
        "DISALLOWED_RESOURCE_URL" => fixable(InvalidRequest),
        "DISALLOWED_SELECTOR" => fixable(InvalidRequest),
        "PROTECTED_UI_HIDDEN" => fixable(InvalidRequest),
        "NEEDS_CONTRAST_LOW" => fixable(InvalidRequest),
        "appearance_write_failed" => fixable(Internal),
        // Part 5 modular ops: fixable precondition/conflict refusals release clientRequestId so
        // callers can fix the condition and retry with the same key.
        "already_bound" => fixable(Conflict),
        "project_has_active_runs" => fixable(FailedPrecondition),
        "project_has_bot_threads" => fixable(FailedPrecondition),
        "project_not_empty" => fixable(FailedPrecondition),
        // Once git clone starts, partial files may exist on disk, so do not release the key.
        "clone_failed" => c(FailedPrecondition),
        "invalid_base_ref" => fixable(InvalidRequest),
        "empty_repository" => fixable(FailedPrecondition),
        "branch_conflict" => fixable(Conflict),
        "target_dir_outside_projects_root" => fixable(InvalidRequest),
        "not_a_git_repo" => fixable(FailedPrecondition),
        // #4106: a folder that cannot be read (missing or unmounted, refused, failing or
        // stalled); nothing was made, and the same key runs once the folder is back.
        "folder_missing" => fixable(FailedPrecondition),
        "folder_permission_denied" => fixable(PermissionDenied),
        "folder_io_error" => fixable(Unavailable),
        // `worktree.restore` (P5-07, ThreadWorkspaceRestoreFailure): refused before the restore
        // ran. A moved branch refuses the snapshot: the same key may run the same call again once
        // fixed; mode "fresh" is another call and needs a new clientRequestId.
        "snapshot_conflict" => fixable(Conflict),
        "not_a_worktree_thread" => before(FailedPrecondition),
        "project_unavailable" => before(NotFound),
        // human_approval/1 & R4 guided Pen pairing pre-execution refusals: nothing ran, so
        // fixable refusals release clientRequestId and never degrade into outcome_unknown.
        "approval_format_invalid" => fixable(InvalidRequest),
        "approval_action_unlisted" => before(PermissionDenied),
        "approval_offers_full" => fixable(ResourceExhausted),
        "approval_wrong_target" => fixable(PermissionDenied),
        "approval_offer_signature_invalid" => before(PermissionDenied),
        "approval_boot_mismatch" => fixable(PermissionDenied),
        "approval_offer_expired" => fixable(PermissionDenied),
        "approval_offer_replayed" => before(PermissionDenied),
        "approval_request_mismatch" => before(PermissionDenied),
        "approval_state_changed" => fixable(PermissionDenied),
        "approval_offer_mismatch" => before(PermissionDenied),
        "approval_approver_unknown" => fixable(PermissionDenied),
        "approval_signature_invalid" => before(PermissionDenied),
        "approval_uv_method_mismatch" => before(PermissionDenied),
        "approval_user_presence_required" => before(PermissionDenied),
        "approval_self_approval" => before(PermissionDenied),
        "approval_rejected" => before(PermissionDenied),
        "approval_lease_not_allowed" => before(PermissionDenied),
        "approval_lease_not_found" => before(PermissionDenied),
        "approval_lease_mismatch" => before(PermissionDenied),
        "approval_lease_expired" => before(PermissionDenied),
        "approval_lease_revoked" => before(PermissionDenied),
        "approval_grant_missing" => before(PermissionDenied),
        "approval_grant_spent" => before(PermissionDenied),
        "approval_audit_unavailable" => fixable(Internal),
        "pen_unavailable" => fixable(Unavailable),
        "phones_unavailable" => fixable(Unavailable),
        "identity_alert_not_found" => fixable(NotFound),
        "pairing_not_found" => fixable(NotFound),
        "invite_not_live" => fixable(NotFound),
        "machine_ambiguous" => fixable(InvalidRequest),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{before, class_of};
    use crate::api::ErrorCode;

    #[test]
    fn nesting_limit_is_a_pre_spawn_refusal() {
        assert_eq!(
            class_of("nesting_depth_exceeded"),
            Some(before(ErrorCode::PermissionDenied))
        );
    }

    #[test]
    fn run_not_found_is_a_failed_precondition_before_effects() {
        assert_eq!(
            class_of("run_not_found"),
            Some(before(ErrorCode::FailedPrecondition))
        );
    }

    /// #4106: a remote launch refused because the host's folder cannot be read made nothing, so
    /// the same clientRequestId runs once the volume is back.
    #[test]
    fn folder_refusals_release_the_key() {
        for reason in [
            "folder_missing",
            "folder_permission_denied",
            "folder_io_error",
        ] {
            let class = class_of(reason).unwrap_or_else(|| panic!("{reason} has no class"));
            assert!(class.nothing_ran && class.releases_key, "{reason}");
        }
    }

    /// The machine that owns the accounts keeps a refused edit under its key, so a released key would only get
    /// the same refusal again. A sign-in refused as a duplicate had an effect.
    #[test]
    fn account_refusals_say_whether_anything_ran_and_whether_the_key_is_free() {
        let facts = |reason| {
            class_of(reason).map(|class| (class.code, class.nothing_ran, class.releases_key))
        };
        for reason in ["account_paused", "account_disabled"] {
            let expected = Some((ErrorCode::FailedPrecondition, true, false));
            assert_eq!(facts(reason), expected, "{reason}");
        }
        let ambiguous = Some((ErrorCode::InvalidRequest, true, false));
        assert_eq!(facts("ambiguous_account"), ambiguous);
        let none_open = Some((ErrorCode::FailedPrecondition, true, true));
        assert_eq!(facts("no_open_account"), none_open);
        assert_eq!(facts("account_closed"), none_open);
        let duplicate = Some((ErrorCode::Conflict, false, false));
        assert_eq!(facts("duplicate_account"), duplicate);
    }

    #[test]
    fn structured_cua_refusals_are_before_effects() {
        for code in [
            "save_panel_restricted",
            "security_prompt",
            "foreground_denied",
        ] {
            assert_eq!(class_of(code), Some(before(ErrorCode::PermissionDenied)));
        }
        assert_eq!(class_of("pointer_busy"), Some(before(ErrorCode::Conflict)));
    }

    #[test]
    fn circuit_open_is_unavailable_before_effects() {
        assert_eq!(
            class_of("circuit_open"),
            Some(super::FailureClass {
                code: ErrorCode::Unavailable,
                nothing_ran: true,
                releases_key: false,
            })
        );
    }
}
