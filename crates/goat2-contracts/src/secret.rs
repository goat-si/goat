//! Secure-input requests (Part 3, lane P3-V, stages 0-2).
//!
//! Source: GOAT v1 @ 916b5ccc1b2: `packages/contracts/src/orchestrationV2.ts:1432-1453`
//! (`OrchestrationV2SecretRequestStatus`, `...Delivery`, `...Fields`),
//! `packages/contracts/src/secretRequest.ts:44-90` (`SecretRequestAnswerInput`, failure reasons),
//! `packages/contracts/src/secretReference.ts:9-12` (`SecretReference`). GOAT 2 asks go to the
//! composer dock as a request, so the request is keyed by `requestId` (v1 `turnItemId`), and v1's
//! `requestKind` (login / card) becomes `kind` with `code` and `secret` (PRD `secrets.md`).
//!
//! A request carries no value. An answer carries the value from the UI to the host only: it never
//! goes to the model, `goat.jsonl`, logs, screenshots, phone mirrors or fixtures with real values,
//! and its `Debug` output is redacted.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{RequestId, ThreadId};

crate::open_enum! {
    /// What the person is asked to enter.
    pub enum SecretRequestKind => SecretRequestKindKnown {
    /// Username and password, optionally an authenticator setup key.
    Login => "login",
    /// A one-time code from a text message or email.
    Code => "code",
    /// One value on one line.
    Secret => "secret",
    /// A payment card.
    Card => "card",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2SecretRequestStatus`.
    pub enum SecretRequestStatus {
    Pending => "pending",
    Saved => "saved",
    Declined => "declined",
    Cancelled => "cancelled",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2SecretRequestDelivery`: `file` puts the value in an owner-only file the
    /// agent's shell commands can read.
    pub enum SecretDelivery {
    File => "file",
    }
}

/// A secure-input request as the dock shows it (v1 secret request fields). No value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequest {
    pub request_id: RequestId,
    pub kind: SecretRequestKind,
    pub label: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery: Option<SecretDelivery>,
    /// v1 `secretStatus`.
    pub status: SecretRequestStatus,
    /// The http(s) origin the value may be filled into; required for `login`, `code` and `card`
    /// fills (v1 `siteOrigin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub site_origin: Option<String>,
    /// The thread that asked.
    pub requested_by: ThreadId,
    /// The machine the value is stored on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
}

/// v1 `SecretReference`: a pointer into a password manager (stage 2), e.g. a 1Password `op://` path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretReference {
    pub provider: String,
    pub reference: String,
}

/// v1 `SecretRequestAnswerInput.answer`. A client command: closed, unknown tags are refused.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SecretRequestAnswer {
    Save {
        secret: String,
    },
    SaveLogin {
        username: String,
        password: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        authenticator_setup_key: Option<String>,
    },
    SaveCard {
        number: String,
        expiry_month: String,
        expiry_year: String,
        cvc: String,
        name: String,
    },
    Decline,
    Reference {
        reference: SecretReference,
    },
}

impl std::fmt::Debug for SecretRequestAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tag = match self {
            Self::Save { .. } => "Save",
            Self::SaveLogin { .. } => "SaveLogin",
            Self::SaveCard { .. } => "SaveCard",
            Self::Decline => "Decline",
            Self::Reference { .. } => "Reference",
        };
        write!(f, "SecretRequestAnswer::{tag}(<redacted>)")
    }
}

/// v1 `SecretRequestAnswerInput`: the person's answer, sent from the dock to the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretRequestAnswerInput {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub answer: SecretRequestAnswer,
}

crate::open_enum! {
    /// v1 `SecretRequestFailureReason` (`secretRequest.ts:53-84`). Copy is the host's.
    pub enum SecretRequestFailureReason {
    AnswerMismatch => "answer_mismatch",
    LoginRef => "login_ref",
    CardRef => "card_ref",
    InvalidCard => "invalid_card",
    InvalidAuthenticatorSetupKey => "invalid_authenticator_setup_key",
    LoadFailed => "load_failed",
    NotFound => "not_found",
    AlreadyAnswered => "already_answered",
    AgentStopped => "agent_stopped",
    StoreFailed => "store_failed",
    ReferenceUnreadable => "reference_unreadable",
    RecordFailed => "record_failed",
    InvalidRef => "invalid_ref",
    ReadFailed => "read_failed",
    RefUnavailable => "ref_unavailable",
    RefExpired => "ref_expired",
    ConsumeFailed => "consume_failed",
    NotAFileRequest => "not_a_file_request",
    OriginRequired => "origin_required",
    OriginMismatch => "origin_mismatch",
    OriginBound => "origin_bound",
    TooShortForSignIn => "too_short_for_sign_in",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_values() {
        let answer = SecretRequestAnswer::SaveLogin {
            username: "user-marker".into(),
            password: "pw-marker".into(),
            authenticator_setup_key: Some("key-marker".into()),
        };
        let input = SecretRequestAnswerInput {
            thread_id: "t".into(),
            request_id: "r".into(),
            answer,
        };
        let text = format!("{input:?} {input:#?}");
        for marker in ["user-marker", "pw-marker", "key-marker"] {
            assert!(!text.contains(marker), "{text}");
        }
    }

    #[test]
    fn unknown_answer_type_is_refused() {
        let value =
            serde_json::json!({"threadId": "t", "requestId": "r", "answer": {"type": "future"}});
        assert!(serde_json::from_value::<SecretRequestAnswerInput>(value).is_err());
    }
}
