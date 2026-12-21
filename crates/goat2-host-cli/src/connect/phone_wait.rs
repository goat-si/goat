//! Interactive single-command QR phone pairing waiter (`goat2 connect invite --phone --wait`).

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ClientFrame, HostFrame, PhoneInviteEndReason, PhonePairingOutcome};
use serde_json::json;

use super::{
    PendingQrPairing, PhoneTerminal, StdioPhoneTerminal, format_sas_code, normalize_verify_code,
    verify_code_matches,
};
use crate::cli::CliOutcome;
use crate::cli::client::{HostClient, scrub_text};
use crate::connect::DEFAULT_INVITE_TTL_SECS;

const DEFAULT_WAIT_SECS: i64 = 180;
const MIN_WAIT_SECS: i64 = 10;
const MAX_WAIT_SECS: i64 = 610;
const WAIT_EXPIRY_GRACE_SECS: i64 = 5;
const CLEANUP_UNSUB_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitDecision {
    Approve,
    CodeMismatch,
    Decline,
}

fn classify_wait_response(raw_line: Option<&str>, expected_code: &str) -> WaitDecision {
    let Some(raw) = raw_line else {
        return WaitDecision::Decline;
    };
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes") {
        return WaitDecision::Approve;
    }
    if let Some(digits) = normalize_verify_code(trimmed) {
        return if verify_code_matches(expected_code, &digits) {
            WaitDecision::Approve
        } else {
            WaitDecision::CodeMismatch
        };
    }
    WaitDecision::Decline
}

fn deadline_from_rfc3339(expires_at: &str, override_dur: Option<Duration>) -> tokio::time::Instant {
    if let Some(dur) = override_dur {
        return tokio::time::Instant::now() + dur;
    }
    let secs = chrono::DateTime::parse_from_rfc3339(expires_at)
        .ok()
        .map(|dt| {
            let delta = (dt.with_timezone(&chrono::Utc) - chrono::Utc::now()).num_seconds();
            delta
                .saturating_add(WAIT_EXPIRY_GRACE_SECS)
                .clamp(MIN_WAIT_SECS, MAX_WAIT_SECS)
        })
        .unwrap_or(DEFAULT_WAIT_SECS);
    tokio::time::Instant::now() + Duration::from_secs(u64::try_from(secs.max(1)).unwrap_or(1))
}

fn invite_end_reason_label(reason: &PhoneInviteEndReason) -> &'static str {
    match reason {
        PhoneInviteEndReason::Replaced => "replaced by a newer invite",
        PhoneInviteEndReason::Expired => "expired",
        PhoneInviteEndReason::Cancelled => "cancelled",
        PhoneInviteEndReason::Used => "used",
        PhoneInviteEndReason::Ended => "ended",
        PhoneInviteEndReason::Unknown(_) => "ended",
    }
}

fn pairing_outcome_label(outcome: &PhonePairingOutcome) -> &'static str {
    match outcome {
        PhonePairingOutcome::Accepted => "accepted on another surface",
        PhonePairingOutcome::Declined => "declined",
        PhonePairingOutcome::Expired => "expired",
        PhonePairingOutcome::Full => "maximum paired phones reached",
        PhonePairingOutcome::Unknown(_) => "ended",
    }
}

async fn best_effort_unsubscribe(client: &mut HostClient, sub_id: String) {
    let _ = tokio::time::timeout(
        CLEANUP_UNSUB_TIMEOUT,
        client.send_frame(&ClientFrame::Unsubscribe { sub_id }),
    )
    .await;
}

/// Runs `goat2 connect invite --phone --wait` on an interactive terminal.
pub async fn execute_phone_invite_wait(data_dir: &Path, ttl_secs: u64) -> CliOutcome {
    if ttl_secs != DEFAULT_INVITE_TTL_SECS {
        return CliOutcome::error(
            "invalid_arguments",
            "--ttl cannot be combined with --phone (phone pairing invites use a host-managed TTL)",
        );
    }
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let mut term = StdioPhoneTerminal;
    let outcome = run_phone_invite_wait(&mut client, &mut term, None).await;
    client.close().await;
    outcome
}

async fn pump_ws_until_pairing_ends(
    client: &mut HostClient,
    sub_id: &str,
    pairing_id: &str,
    invite_id: &str,
    deadline: tokio::time::Instant,
) -> CliOutcome {
    loop {
        match client.next_host_frame_opt(Some(deadline)).await {
            Ok(HostFrame::PhonePairingEnded {
                sub_id: sid,
                pairing_id: pid,
                outcome,
            }) if sid == sub_id && pid == pairing_id => {
                return CliOutcome::error(
                    "phone_pairing_ended",
                    format!("phone pairing ended ({})", pairing_outcome_label(&outcome)),
                );
            }
            Ok(HostFrame::PhoneInviteEnded {
                sub_id: sid,
                invite_id: iid,
                reason,
            }) if sid == sub_id && iid == invite_id => {
                return CliOutcome::error(
                    "phone_invite_ended",
                    format!("phone invite ended ({})", invite_end_reason_label(&reason)),
                );
            }
            Ok(HostFrame::Error {
                sub_id: Some(sid),
                code,
                message,
                ..
            }) if sid == sub_id => {
                return CliOutcome::error(code, scrub_text(&message, client.secrets()));
            }
            Ok(_) => {}
            Err(err) => return err,
        }
    }
}

pub(crate) async fn run_phone_invite_wait(
    client: &mut HostClient,
    terminal: &mut dyn PhoneTerminal,
    deadline_override: Option<Duration>,
) -> CliOutcome {
    let (sub_id, _phones) = match client.subscribe_phones().await {
        Ok(s) => s,
        Err(err) => return err,
    };

    let invite = match client.create_phone_invite().await {
        Ok(inv) => inv,
        Err(err) => {
            best_effort_unsubscribe(client, sub_id).await;
            return err;
        }
    };

    let mut banner = String::new();
    if let Ok(qr) = crate::qr::QrCode::encode_bytes(invite.qr.as_bytes(), crate::qr::Ecc::Medium) {
        banner.push_str(&qr.to_terminal(4));
        banner.push('\n');
    }
    banner.push_str(&format!(
        "Phone invite ID: {}\nPair URI / QR: {}\nExpires: {}\nWaiting for phone to scan QR...\n",
        invite.invite_id, invite.qr, invite.expires_at
    ));
    terminal.write_stderr(&banner);

    let wait_deadline = deadline_from_rfc3339(&invite.expires_at, deadline_override);
    let pairing = loop {
        match client.next_host_frame_opt(Some(wait_deadline)).await {
            Ok(HostFrame::PhonePairing {
                sub_id: sid,
                pairing_id,
                invite_id,
                code,
                name,
                platform,
                expires_at,
            }) if sid == sub_id && invite_id == invite.invite_id => {
                break PendingQrPairing {
                    pairing_id,
                    invite_id,
                    code,
                    name,
                    platform,
                    expires_at,
                };
            }
            Ok(HostFrame::PhoneInviteEnded {
                sub_id: sid,
                invite_id,
                reason,
            }) if sid == sub_id && invite_id == invite.invite_id => {
                best_effort_unsubscribe(client, sub_id).await;
                return CliOutcome::error(
                    "phone_invite_ended",
                    format!("phone invite ended ({})", invite_end_reason_label(&reason)),
                );
            }
            Ok(HostFrame::Error {
                sub_id: Some(sid),
                code,
                message,
                ..
            }) if sid == sub_id => {
                best_effort_unsubscribe(client, sub_id).await;
                return CliOutcome::error(code, scrub_text(&message, client.secrets()));
            }
            Ok(_) => {}
            Err(CliOutcome::Error { code, .. }) if code == "timeout" => {
                best_effort_unsubscribe(client, sub_id).await;
                return CliOutcome::error("timeout", "timed out waiting for phone pairing request");
            }
            Err(err) => {
                best_effort_unsubscribe(client, sub_id).await;
                return err;
            }
        }
    };

    terminal.write_stderr(&format!(
        "\nIncoming phone pairing request:\n  Device: {} ({})\n  Pairing ID: {}\n  Verification code: {}\n  Expires: {}\n",
        pairing.name,
        pairing.platform,
        pairing.pairing_id,
        format_sas_code(&pairing.code),
        pairing.expires_at
    ));

    let pairing_deadline = deadline_from_rfc3339(&pairing.expires_at, deadline_override);
    let decision = {
        let prompt_fut = terminal.read_line(
            "Confirm the 6-digit code matches the GOAT mobile app. Type the 6-digit code or 'y' to approve, 'n' to decline: ",
        );
        tokio::pin!(prompt_fut);
        tokio::select! {
            line = &mut prompt_fut => Ok(classify_wait_response(line.as_deref(), &pairing.code)),
            ws_err = pump_ws_until_pairing_ends(
                client,
                &sub_id,
                &pairing.pairing_id,
                &invite.invite_id,
                pairing_deadline,
            ) => Err(ws_err),
        }
    };

    let decision = match decision {
        Ok(d) => d,
        Err(err) => {
            best_effort_unsubscribe(client, sub_id).await;
            return err;
        }
    };

    match decision {
        WaitDecision::Approve => {
            let res = client.answer_phone_pairing(&pairing.pairing_id, true).await;
            best_effort_unsubscribe(client, sub_id).await;
            if let Err(err) = res {
                return err;
            }
            CliOutcome::Applied(json!({
                "inviteId": invite.invite_id,
                "pairingId": pairing.pairing_id,
                "deviceName": pairing.name,
                "platform": pairing.platform,
                "accepted": true,
                "decision": "approved",
                "state": "approved",
            }))
        }
        WaitDecision::CodeMismatch => {
            let _ = client
                .answer_phone_pairing(&pairing.pairing_id, false)
                .await;
            best_effort_unsubscribe(client, sub_id).await;
            CliOutcome::error(
                "verification_code_mismatch",
                "verification code did not match; phone pairing declined",
            )
        }
        WaitDecision::Decline => {
            let res = client
                .answer_phone_pairing(&pairing.pairing_id, false)
                .await;
            best_effort_unsubscribe(client, sub_id).await;
            if let Err(err) = res {
                return err;
            }
            CliOutcome::Applied(json!({
                "inviteId": invite.invite_id,
                "pairingId": pairing.pairing_id,
                "deviceName": pairing.name,
                "platform": pairing.platform,
                "accepted": false,
                "decision": "declined",
                "state": "declined",
            }))
        }
    }
}
