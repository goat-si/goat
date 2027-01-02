//! The `secrets` host module (lane P3-V, PRD `secrets.md`): stage 1 secure input.
//!
//! A person answers a secure-input request in the composer dock; the value is stored on this
//! machine behind a one-use ref ([requests::SecretRequests]) and only the request's status reaches
//! the thread. Ported from GOAT v1 `apps/server/src/secrets/` and
//! `apps/server/src/auth/ServerSecretStore.ts` @ 916b5ccc1b2 (see `docs/PROVENANCE.md`).
//!
//! Values never reach the thread side ([requests::SecretRequestLedger] only ever receives the
//! value-free `SecretRequest`, so nothing reaches `goat.jsonl`), logs, `Debug` output or error
//! texts (fixed strings). `tests/secrets_canary.rs` checks exactly those with marker values
//! (including a card security code). The phone surface reserves plain refs through
//! [requests::SecretRequests::use_device_secret] (`phone.fillSecret`, goat2-host-screen
//! `phone_engine.rs`), whose canary lives in goat2-host-screen `phone_fill_secret_tests.rs`. The model
//! and screenshot surfaces are not wired to this module yet; the canary covers each when it is.

pub mod approval_values;
pub mod authenticator;
/// AWS Secrets Manager `aws://` references through the local AWS CLI (P15-PR5).
pub mod aws_secrets_manager;
pub mod blocked_hosts;
pub mod file_lock;
/// The host's reader: `op://` to 1Password, `aws://` to AWS Secrets Manager.
pub mod host_reader;
/// Where the vault's master keys live: the system keyring or a configured backend.
pub mod keyring;
#[cfg(target_os = "linux")]
mod keyring_linux;
#[cfg(target_os = "macos")]
mod keyring_macos;
#[cfg(windows)]
mod keyring_windows;
mod keyring_wrapped;
pub mod mcp_env_ref;
pub mod mcp_oauth_sealed;
pub mod mcp_oauth_store;
/// Plaintext to sealed records, and one master key to the next.
mod migration;
pub mod one_password;
/// Opaque `[otp-handle:<id>]` tokens with snapshot-pinned approval and origin binding.
pub mod otp_handle;
pub mod outbound_egress_guard;
mod outbound_upload_archive;
mod outbound_upload_binary;
mod outbound_upload_compressed;
pub mod outbound_upload_guard;
mod outbound_upload_path;
mod outbound_upload_pdf;
mod outbound_upload_tar;
mod outbound_upload_zip_meta;
pub mod passkeys;
#[cfg(unix)]
mod peer_check;
/// Core dumps, debuggers and swap.
pub mod process_hardening;
/// Project secrets: validation, process-start resolution and the per-host check (P15-PR5).
pub mod project_env;
/// The 1Password accounts that a person edits in Settings.
pub mod provider_accounts;
pub mod public_suffix;
/// Reads with options (budget, profile, account, vault) and value-free reasons.
pub mod read_options;
/// The single redaction ruleset (crates/goat2-secret-redaction over packages/secret-redaction).
pub mod redact;
pub mod requests;
/// The person's Vault items that fit a secret request.
pub mod saved_items;
pub mod secret_fetch;
/// AEAD sealing for consent-gated, origin-scoped browser state handoff.
pub mod state_seal;
pub mod store;
mod value_cache;
pub mod vault;
pub mod vault_commands;

// Moved out of goat2-host (PART_HOT Wave 1a): the old in-crate paths `crate::secrets::...` and
// `crate::test_self_exe` keep resolving in this crate's tests and in
// `redact`'s walkers moved from goat2-host `control/mod.rs` (Wave 2 W2-ports).
use crate as secrets;
#[cfg(all(test, unix))]
use goat2_host_testkit::test_self_exe;

// Every platform's test binary needs the testkit's isolation (no real keyring).
#[cfg(test)]
use goat2_host_testkit as _;

#[cfg(test)]
mod tests;

pub use aws_secrets_manager::{AWS_READ_TIMEOUT, AwsSecretsManagerReader, parse_aws_reference};
pub use blocked_hosts::{
    BLOCKED_HOST_CODE, BlockedActionKind, BlockedHostCategory, BlockedHostRule, HostAccessDecision,
    HostMatchScope, HumanHandoffSignal, IDENTITY_PROVIDER_HOSTS, NEEDS_HUMAN_STATUS,
    PAYMENT_CHECKOUT_HOSTS, PAYMENT_HOST_COUNT, enforce_url_allowed, evaluate_passkey_rp_id,
    evaluate_url, is_blocked_host,
};
pub use host_reader::{HostReferenceReader, SecretSource};
pub use keyring::{
    KEYCHAIN_WAIT_NOTICE_THRESHOLD, KeychainProbeFailure, KeychainProbeOutcome,
    KeychainWaitCallback, KeychainWaitNotice, KeychainWaitPhase, KeychainWaitSubscription,
    VaultBackend, VaultMasterKey, classify_linux_secret_service_error, classify_macos_status,
    classify_windows_cred_error, probe_system_keychain, run_with_keychain_wait_notice,
    set_keychain_wait_callback, subscribe_keychain_wait_notices,
};
pub use mcp_oauth_sealed::{
    MCP_OAUTH_SEALED_FILENAME, SealedMcpOAuthStore, open_oauth_bundle, seal_oauth_bundle,
};
pub use one_password::{OnePasswordReader, UNNAMED_PROVIDER};
pub use otp_handle::{
    OtpApprovalReceipt, OtpHandle, OtpHandleError, OtpHandleStore, OtpSnapshotPin, OtpUseError,
};
pub use outbound_egress_guard::{
    ERR_OUTBOUND_SECRET_EGRESS_HELD, EgressHoldObserverGuard, EgressHoldStatus,
    EgressReplayCallback, EgressSecretKind, OutboundEgressHold, attach_egress_hold_replay,
    canonical_jsonrpc_egress_payload, clear_egress_hold_replays, clear_vault_dir_fingerprints,
    decide_egress_hold, grant_approved_egress_once, has_outbound_secret, is_vault_dir_hydrated,
    list_pending_egress_holds, mark_vault_dir_hydrated, recent_egress_holds,
    register_egress_hold_observer, register_vault_secret_fingerprint,
    remove_vault_entry_fingerprint, safe_stream_prefix_len, scan_outbound_egress,
    scan_outbound_egress_with_receipt_key, sync_vault_entry_fingerprints,
};
pub use outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, OutboundUploadLocation,
    OutboundUploadViolation, check_outbound_upload_bytes, check_outbound_upload_file,
    check_outbound_upload_filename, check_outbound_upload_path, check_outbound_upload_text,
};
#[cfg(unix)]
pub use passkeys::UnixSocketMacPasskeyBridge;
pub use passkeys::{
    AttestationConveyance, MAC_PASSKEY_BRIDGE_VERSION, MAX_PASSKEY_BRIDGE_MESSAGE_BYTES,
    MacPasskeyBridge, MacPasskeyBridgeRequest, MacPasskeyBridgeResponse, MacPasskeyBridgeWireError,
    MacPasskeyBridgeWireRequest, MacPasskeyBridgeWireResponse, PASSKEY_BRIDGE_SOCKET_ENV,
    PASSKEY_BRIDGE_TOKEN_ENV, PasskeyAssertionRequest, PasskeyAssertionResponse, PasskeyBackend,
    PasskeyBackendMac, PasskeyBackendStatus, PasskeyError, PasskeyPlatform,
    PasskeyRegistrationRequest, PasskeyRegistrationResponse, ResidentKeyRequirement,
    UnsupportedPasskeyBackend, UserVerificationRequirement, default_passkey_backend,
    validate_assertion_request, validate_assertion_response, validate_registration_request,
    validate_registration_response,
};
pub use process_hardening::{HardeningReport, harden_process};
pub use project_env::{
    LiveSecrets, ProjectSecretCheck, ProjectSecretEnv, ProjectSecretsNotReady, SecretCheckStatus,
    check_project_secrets, resolve_project_env, validate_project_secrets,
};
pub use provider_accounts::items::{OnePasswordItem, OnePasswordItems, OnePasswordItemsError};
pub use provider_accounts::{ProviderAccountList, ProviderAccounts, ProviderAccountsError};
pub use read_options::{
    GatedReader, PROCESS_START_BUDGET, ReadBudget, ReadFailure, ReadFailureCode, ReadOptions,
    read_reference_with,
};
pub use requests::{
    AppLoginSecret, Clock, FillTarget, HeldStore, LedgerError, LedgerRequest, LoginDelivery,
    LoginItem, PASSWORD_AFTER_USERNAME_MS, ReferenceReader, SECRET_FILE_TTL_MS, SECRET_REF_TTL_MS,
    SecretRef, SecretRequestError, SecretRequestLedger, SecretRequests, SecretValue, UseError,
    ZeroizingString, normalize_secret_origin, other_vault_scope, read_reference, system_clock,
};
pub use saved_items::{Offer, SavedItems, ThreadMayUseVault};
pub use secret_fetch::{
    HostResolver, ManagedSecretsVaultAdapter, SecretBinding, SecretFetchError, SecretFetchRequest,
    SecretFetchResponse, SecretFetchVault, SystemHostResolver, fetch_secret,
};
pub use state_seal::{
    BrowserCookieRecord, BrowserStatePayload, OriginStorageRecords, STATE_SEAL_SCHEMA_VERSION,
    SealedBrowserStateEnvelope, StateSealError, StateSealKey, open_browser_state,
    seal_browser_state,
};
pub use store::{FileSecretStore, SecretStore, StoreError};
pub use vault::{
    AgentCreateLoginInput, AgentCustomFieldInput, AgentLoginField, AgentSaveMode, AgentSaveOutcome,
    AgentSiteBindingAttempt, AgentUpdateInput, AgentVaultError, AgentVaultMutationSummary,
    CreateManagedSecretInput, DecodedTotpQr, FILL_MARKER_ERROR_MESSAGE, FILL_MARKER_GUIDANCE,
    FILL_MARKER_REFUSED_CODE, FillMarkerError, MAX_MANAGED_SECRETS, MAX_VIEWPORT_DIMENSION,
    MAX_VIEWPORT_IMAGE_BYTES, ManagedSecretsVault, PasswordGenError, PasswordGenerationSpec,
    ResolveSecretError, ResolvedLoginField, TotpEnrollError, TotpEnrollTarget,
    TotpEnrollmentSummary, VaultError, VaultStatus, contains_vault_fill_marker,
    decode_totp_qr_from_image, generate_password, refuse_vault_fill_marker, saved_for_origin,
    validate_generation_spec,
};

/// Command input and output an engine reports are text an agent ran, and can quote a credential:
/// a process listing shows another program's argv tokens, a curl line its Authorization header
/// (incident 2026-12-01). Every command item the host stores, publishes or reads back from an
/// engine passes the shared ruleset ([redact]) first, so neither goat.jsonl, a blob, a client nor
/// a later model context (fork history, summaries) ever holds the value. The engine's own model
/// saw its tool's output before GOAT did; that is the engine's turn, not something GOAT can undo.
pub fn redact_tool_outputs(events: &mut [goat2_contracts::LogEvent]) {
    for event in events {
        if let goat2_contracts::LogEvent::ItemCompleted(completed) = event {
            redact_item(&mut completed.item.body);
        }
    }
}

/// [redact_tool_outputs] for one item body.
pub fn redact_item(body: &mut goat2_contracts::TurnItemBody) {
    match body {
        goat2_contracts::TurnItemBody::CommandExecution { input, output, .. } => {
            redact_in_place(input);
            if let Some(output) = output {
                redact_in_place(output);
            }
        }
        goat2_contracts::TurnItemBody::Handoff {
            summary: Some(summary),
            ..
        } => {
            redact_in_place(summary);
        }
        _ => {}
    }
}

/// The shared ruleset over one string, in place.
pub fn redact_in_place(text: &mut String) {
    let redacted = redact::redact_text(text);
    if redacted != *text {
        *text = redacted;
    }
}

#[cfg(test)]
mod tool_output_tests {
    use goat2_contracts::{ItemCompleted, LogEvent, TurnItemBody};

    const ARGV: &str = "ubuntu 4242 /opt/cursor/exec-daemon --port 50051 --auth-token cxd_9fK2mQ7xLp4vR8sT1uWz3yA6bC0dE5gH --pty-auth-token=ptyk_7Hq2Lm9Xc4Vb1Nn8Zz3Ss6Dd0Ff5Gg2 --trace-auth-token trk_1Aa2Bb3Cc4Dd5Ee6Ff7Gg8Hh9Ii0Jj --trace-endpoint https://api2.cursor.sh/v1/traces";

    fn command(input: &str, output: &str) -> LogEvent {
        let completed: ItemCompleted = serde_json::from_value(serde_json::json!({
            "runId": "run-1",
            "item": {
                "id": "item-2", "threadId": "thr-1", "runId": "run-1",
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": 1, "status": "completed", "title": null,
                "startedAt": null, "completedAt": "2026-12-01T00:00:00Z",
                "updatedAt": "2026-12-01T00:00:00Z",
                "type": "command_execution", "input": input, "output": output, "exitCode": 0
            },
            "engineLocator": null
        }))
        .unwrap();
        LogEvent::ItemCompleted(Box::new(completed))
    }

    // Incident 2026-12-01: a process listing in a command's output carried another program's
    // argv tokens. A stored command item keeps the listing and loses the values.
    #[test]
    fn a_stored_command_keeps_the_listing_and_loses_argv_tokens() {
        let mut events = vec![command(
            "curl -H 'Authorization: Bearer abcdefgh12345678' https://x.example",
            ARGV,
        )];
        super::redact_tool_outputs(&mut events);
        let LogEvent::ItemCompleted(completed) = &events[0] else {
            unreachable!()
        };
        let TurnItemBody::CommandExecution { input, output, .. } = &completed.item.body else {
            panic!("a command item");
        };
        let output = output.as_deref().unwrap();
        for value in [
            "cxd_9fK2mQ7xLp4vR8sT1uWz3yA6bC0dE5gH",
            "ptyk_7Hq2Lm9Xc4Vb1Nn8Zz3Ss6Dd0Ff5Gg2",
            "trk_1Aa2Bb3Cc4Dd5Ee6Ff7Gg8Hh9Ii0Jj",
        ] {
            assert!(!output.contains(value), "{value} survived");
        }
        assert!(output.contains("/opt/cursor/exec-daemon --port 50051 --auth-token [REDACTED]"));
        assert!(output.contains("--trace-endpoint https://api2.cursor.sh/v1/traces"));
        assert!(!input.contains("abcdefgh12345678"));
        assert!(input.contains("Bearer [REDACTED]"));
    }
}
