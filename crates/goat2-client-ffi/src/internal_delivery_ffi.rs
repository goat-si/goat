//! UniFFI megazord facade for Wave 19-R R-19C:
//! - Exhaustive 87-`HostFrame` router (`route_host_frame_json`, `known_host_frame_wire_types`)
//! - Canonical internal-delivery classifier, envelope stripper, `<remote_reports>` / PR watch /
//!   board wake / `gate_script.rs:102` parsers, assistant sanitizer, and Bot Chat D3 clean-view
//!   suppression (`NO_REPLY`, `[SILENT]`, `Recalled N memories`).

mod delivery_types;
mod host_frame_types;

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::ingest as core_ingest;
use goat2_client_core::internal_delivery as core_delivery;

pub use delivery_types::{
    FfiBoardWakeInfo, FfiBotChatCleanViewDecision, FfiBotChatCleanViewInput, FfiBotChatItemKind,
    FfiBotChatSuppressionReason, FfiGateScriptOutputFrame, FfiInternalDeliveryClassification,
    FfiInternalDeliveryInput, FfiInternalDeliveryKind, FfiPrWatchDetail, FfiPrWatchEvent,
    FfiPrWatchItem, FfiPrWatchStatus, FfiPrWatchWake, FfiRemoteReport, FfiRemoteReportStatus,
    FfiRemoteReportsMessage, FfiStrippedInternalEnvelope,
};
pub use host_frame_types::{
    FfiHostFrameDomain, FfiHostFrameParseError, FfiHostFrameRouteKind, FfiNormalizedHostFrame,
};

/// Decode and route any of the 87 `goat2_contracts::subscribe::HostFrame` variants into a flat,
/// typed UniFFI record (zero silent drops).
#[uniffi::export]
pub fn route_host_frame_json(
    raw_json: String,
) -> Result<FfiNormalizedHostFrame, FfiHostFrameParseError> {
    match catch_unwind(AssertUnwindSafe(|| {
        core_ingest::parse_and_route_host_frame(&raw_json)
            .map(Into::into)
            .map_err(Into::into)
    })) {
        Ok(result) => result,
        Err(_) => Err(FfiHostFrameParseError::InternalError),
    }
}

/// Returns all 87 canonical `snake_case` `HostFrame` wire `"type"` tags known to the Rust router.
#[uniffi::export]
pub fn known_host_frame_wire_types() -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        core_ingest::ALL_HOST_FRAME_ROUTE_KINDS
            .iter()
            .map(|kind| kind.wire_type().to_owned())
            .collect()
    }))
    .unwrap_or_default()
}

/// Classifies a user/system turn item as an automation/internal/watchdog/remote-reports/PR-watch/
/// board-wake/runtime-note/decision/cross-thread delivery vs a real person's message (`None`).
#[uniffi::export]
pub fn classify_internal_delivery(
    input: FfiInternalDeliveryInput,
) -> Option<FfiInternalDeliveryClassification> {
    catch_unwind(AssertUnwindSafe(|| {
        let core_input: core_delivery::InternalDeliveryInput = input.into();
        core_delivery::classify_internal_delivery(&core_input).map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Strips leading host envelope headers (`[GOAT: ...]`, `[GOAT watchdog: ...]`, `[GOAT work queue]`,
/// `[GOAT work ledger: ...]`, `[GOAT runtime note: ...]`) and extracts clean summary/body/sender.
#[uniffi::export]
pub fn strip_internal_envelope(text: String) -> FfiStrippedInternalEnvelope {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::strip_internal_envelope(&text).into()
    }))
    .unwrap_or_else(|_| FfiStrippedInternalEnvelope {
        summary: String::new(),
        body: String::new(),
        sender_label: None,
        sender_thread_id: None,
        sender_machine: None,
    })
}

/// `text` without the `[GOAT runtime note: ...]` lines the host put before a message.
#[uniffi::export]
pub fn strip_leading_runtime_notes(text: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::strip_leading_runtime_notes(&text)
    }))
    .unwrap_or(text)
}

/// Parses `<remote_reports>` blocks into structured report cards (`None` for non-report messages).
#[uniffi::export]
pub fn parse_remote_reports(text: String) -> Option<FfiRemoteReportsMessage> {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::parse_remote_reports(&text).map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Parses a host PR watch wake input (`prWatchWake.ts` parity).
#[uniffi::export]
pub fn parse_pr_watch_wake(text: String) -> Option<FfiPrWatchWake> {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::parse_pr_watch_wake(&text).map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Parses a host `[board wake] ` system input (`threadBoardEntry.ts` parity).
#[uniffi::export]
pub fn parse_board_wake(text: String) -> Option<FfiBoardWakeInfo> {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::parse_board_wake(&text).map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Parses a `gate_script.rs:102` `<gate-script-output-{nonce}>` untrusted pre-check frame.
#[uniffi::export]
pub fn parse_gate_script_output(text: String) -> Option<FfiGateScriptOutputFrame> {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::parse_gate_script_output(&text).map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Strips leaked `<USER_REQUEST>`, `<ADDITIONAL_METADATA>`, and stray `</remote_reports>` blocks
/// outside fenced code blocks.
#[uniffi::export]
pub fn sanitize_assistant_text(text: String, assume_protocol_context: bool) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::sanitize_assistant_text(&text, assume_protocol_context)
    }))
    .unwrap_or(text)
}

/// The text of an assistant reply a person sees: without a silent marker and leaked echo before the
/// answer, and without leaked `<USER_REQUEST>`, `<ADDITIONAL_METADATA>` or `<remote_reports>` envelopes,
/// half-streamed ones included. Check [is_suppressed_assistant_message] first.
#[uniffi::export]
pub fn sanitize_assistant_reply(text: String, streaming: bool) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::sanitize_assistant_reply(&text, streaming)
    }))
    .unwrap_or(text)
}

/// `text` from where its answer starts after a silent marker and a leaked turn echo; any other text is
/// unchanged (`stripLeadingNoReplyEcho` in `botNotifyDedup.ts`).
#[uniffi::export]
pub fn strip_leading_no_reply_echo(text: String) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::strip_leading_no_reply_echo(&text).to_owned()
    }))
    .unwrap_or(text)
}

/// True when an assistant message (streaming or settled) should be suppressed (`NO_REPLY`,
/// `[SILENT]`, or leaked protocol-only tails).
#[uniffi::export]
pub fn is_suppressed_assistant_message(text: String, streaming: bool) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        core_delivery::is_suppressed_assistant_message(&text, streaming)
    }))
    .unwrap_or(false)
}

/// True when a user-role turn must be hidden in Bot Chat (keeps person-facing `Decision` turns).
#[uniffi::export]
pub fn is_hidden_in_bot_chat(input: FfiInternalDeliveryInput) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let core_input: core_delivery::InternalDeliveryInput = input.into();
        core_delivery::is_hidden_in_bot_chat(&core_input)
    }))
    .unwrap_or(false)
}

/// Evaluates Bot Chat D3 clean-view suppression for a feed item (hiding internal deliveries,
/// `NO_REPLY`/`[SILENT]`, and `"Recalled N memories"` / tool rows in Bot Chat while preserving
/// person-facing decisions and coding-thread memory rows).
#[uniffi::export]
pub fn evaluate_bot_chat_clean_view(
    input: FfiBotChatCleanViewInput,
) -> FfiBotChatCleanViewDecision {
    catch_unwind(AssertUnwindSafe(|| {
        let core_input: core_delivery::BotChatCleanViewInput = input.into();
        core_delivery::evaluate_bot_chat_clean_view(&core_input).into()
    }))
    .unwrap_or(FfiBotChatCleanViewDecision {
        hidden: false,
        reason: None,
        sanitized_text: None,
        classification: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_delivery_reply_exports() {
        let leaked = "NO_REPLY\n<USER_REQUEST>x</USER_REQUEST>\nDone.\n<USER_RE".to_owned();
        assert_eq!(
            strip_leading_no_reply_echo(leaked.clone()),
            "Done.\n<USER_RE"
        );
        assert_eq!(sanitize_assistant_reply(leaked.clone(), true), "Done.");
        assert!(!is_suppressed_assistant_message(leaked, true));
        let noted = "[GOAT runtime note: a]\n[GOAT runtime note: b]\n[board wake] Hi".to_owned();
        assert_eq!(strip_leading_runtime_notes(noted), "[board wake] Hi");
    }
}
