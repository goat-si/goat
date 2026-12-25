//! Approval QR parsing and signing transcripts for Swift and Kotlin (`goat2_client_core::links`).
//!
//! For the in-app scanner only: `parse_deep_link_url` keeps refusing the same payloads as OS deep links. Rust builds the
//! exact bytes, the platform signs them behind biometrics; no signing key crosses this boundary.

use std::panic::AssertUnwindSafe;

use goat2_client_core::links::{
    ApprovalQrScan, ApprovalQrTarget, ApprovalTranscriptError, MeshJoinApproveV1,
    MeshJoinQrPayload, TempWebGrantV1, TempWebQrPayload, check_temp_web_origin,
    classify_approval_qr, is_blocked_approval_link, mesh_join_approve_v1_transcript,
    phone_bind_pair_v1_transcript, phone_bind_session_v1_transcript, temp_web_grant_v1_transcript,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApprovalQrTarget {
    MeshJoin,
    TempWeb,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMeshJoinQrPayload {
    pub join_challenge: String,
    pub new_device_pub_key_hash: String,
    pub target_mesh_id: String,
    pub approver_node_id: String,
    pub request_id: String,
    pub exp_sec: u64,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTempWebQrPayload {
    pub qr_session_id: String,
    pub nonce: String,
    pub web_pub_key_hash: String,
    pub origin: String,
    pub exp_sec: u64,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApprovalQrScan {
    MeshJoin {
        payload: FfiMeshJoinQrPayload,
    },
    TempWeb {
        payload: FfiTempWebQrPayload,
    },
    Expired {
        target: FfiApprovalQrTarget,
        exp_sec: u64,
        reason: String,
    },
    Invalid {
        reason: String,
    },
    /// Not an approval code: try it as a pairing code.
    NotApprovalQr,
}

/// A transcript input the signer must not sign. Names the field, never its value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiApprovalTranscriptError {
    #[error("{field} must be exactly 32 bytes, got {actual}")]
    KeyLength { field: String, actual: u64 },
    #[error("{field} exceeds the largest integer every client can sign")]
    IntegerOutOfRange { field: String },
    #[error("{field} is too long for a transcript field")]
    FieldTooLong { field: String },
    #[error("approval transcript could not be built")]
    Internal,
}

/// Fields of a `MeshJoinApproveV1` transcript. Keys are raw 32-byte values. No `Debug`: it holds the verification code.
#[derive(Clone, uniffi::Record)]
pub struct FfiMeshJoinApproveV1 {
    pub mesh_id: String,
    pub account_id: String,
    pub approver_node_id: String,
    pub request_id: String,
    pub join_challenge: String,
    pub qr_expires_at_ms: u64,
    pub new_device_sign_pub: Vec<u8>,
    pub new_device_noise_pub: Vec<u8>,
    pub host_fingerprint: String,
    pub verify_code: String,
    pub approver_phone_id: String,
    pub approver_sign_pub: Vec<u8>,
    pub approved_at_ms: u64,
}

/// Fields of a `TempWebGrantV1` transcript. Keys are raw 32-byte values; the scope is fixed by the protocol.
#[derive(Clone, uniffi::Record)]
pub struct FfiTempWebGrantV1 {
    pub account_id: String,
    pub mesh_id: String,
    pub target_node_id: String,
    pub grant_id: String,
    pub session_id: String,
    pub nonce: String,
    pub origin: String,
    pub web_sign_pub: Vec<u8>,
    pub web_noise_pub: Vec<u8>,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub idle_timeout_ms: u64,
    pub approver_phone_id: String,
    pub approver_sign_pub: Vec<u8>,
}

/// Classifies a string from the in-app scanner as an approval request, an expired or refused one, or no approval code.
#[uniffi::export]
pub fn classify_approval_qr_payload(raw: String, now_ms: u64) -> FfiApprovalQrScan {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        classify_approval_qr(&raw, now_ms).into()
    }))
    .unwrap_or_else(|_| FfiApprovalQrScan::Invalid {
        reason: "QR payload could not be read".into(),
    })
}

/// Whether a link from outside the app asks for an approval, which the app refuses. A failure counts as yes.
#[uniffi::export]
pub fn is_blocked_approval_deep_link(raw: String) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| is_blocked_approval_link(&raw))).unwrap_or(true)
}

/// Why a temporary login may not name this web origin, or `None` when it may. `allow_loopback` is for tests only.
#[uniffi::export]
pub fn approval_temp_web_origin_refusal(origin: String, allow_loopback: bool) -> Option<String> {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        check_temp_web_origin(&origin, allow_loopback).err()
    }))
    .unwrap_or_else(|_| Some("Origin could not be read".into()))
}

/// The bytes a phone signs to approve a computer joining its mesh.
#[uniffi::export]
pub fn approval_mesh_join_approve_v1_transcript(
    approval: FfiMeshJoinApproveV1,
) -> Result<Vec<u8>, FfiApprovalTranscriptError> {
    build(|| {
        mesh_join_approve_v1_transcript(&MeshJoinApproveV1 {
            mesh_id: &approval.mesh_id,
            account_id: &approval.account_id,
            approver_node_id: &approval.approver_node_id,
            request_id: &approval.request_id,
            join_challenge: &approval.join_challenge,
            qr_expires_at_ms: approval.qr_expires_at_ms,
            new_device_sign_pub: &approval.new_device_sign_pub,
            new_device_noise_pub: &approval.new_device_noise_pub,
            host_fingerprint: &approval.host_fingerprint,
            verify_code: &approval.verify_code,
            approver_phone_id: &approval.approver_phone_id,
            approver_sign_pub: &approval.approver_sign_pub,
            approved_at_ms: approval.approved_at_ms,
        })
    })
}

/// The bytes a phone signs to grant a browser a temporary session.
#[uniffi::export]
pub fn approval_temp_web_grant_v1_transcript(
    grant: FfiTempWebGrantV1,
) -> Result<Vec<u8>, FfiApprovalTranscriptError> {
    build(|| {
        temp_web_grant_v1_transcript(&TempWebGrantV1 {
            account_id: &grant.account_id,
            mesh_id: &grant.mesh_id,
            target_node_id: &grant.target_node_id,
            grant_id: &grant.grant_id,
            session_id: &grant.session_id,
            nonce: &grant.nonce,
            origin: &grant.origin,
            web_sign_pub: &grant.web_sign_pub,
            web_noise_pub: &grant.web_noise_pub,
            issued_at_ms: grant.issued_at_ms,
            expires_at_ms: grant.expires_at_ms,
            idle_timeout_ms: grant.idle_timeout_ms,
            approver_phone_id: &grant.approver_phone_id,
            approver_sign_pub: &grant.approver_sign_pub,
        })
    })
}

/// The bytes that bind the phone's approval key during pairing.
#[uniffi::export]
pub fn approval_phone_bind_pair_v1_transcript(
    noise_pub: Vec<u8>,
    handshake_hash: Vec<u8>,
    sign_pub: Vec<u8>,
) -> Result<Vec<u8>, FfiApprovalTranscriptError> {
    build(|| phone_bind_pair_v1_transcript(&noise_pub, &handshake_hash, &sign_pub))
}

/// The bytes that bind the approval key of a phone that is already paired.
#[uniffi::export]
pub fn approval_phone_bind_session_v1_transcript(
    mesh_id: String,
    phone_id: String,
    pairing_gen: u64,
    noise_pub: Vec<u8>,
    sign_pub: Vec<u8>,
) -> Result<Vec<u8>, FfiApprovalTranscriptError> {
    build(|| {
        phone_bind_session_v1_transcript(&mesh_id, &phone_id, pairing_gen, &noise_pub, &sign_pub)
    })
}

fn build(
    transcript: impl FnOnce() -> Result<Vec<u8>, ApprovalTranscriptError>,
) -> Result<Vec<u8>, FfiApprovalTranscriptError> {
    std::panic::catch_unwind(AssertUnwindSafe(transcript))
        .map_err(|_| FfiApprovalTranscriptError::Internal)?
        .map_err(Into::into)
}

impl From<ApprovalTranscriptError> for FfiApprovalTranscriptError {
    fn from(error: ApprovalTranscriptError) -> Self {
        match error {
            ApprovalTranscriptError::KeyLength { field, actual } => Self::KeyLength {
                field: field.into(),
                actual: actual as u64,
            },
            ApprovalTranscriptError::IntegerOutOfRange { field } => Self::IntegerOutOfRange {
                field: field.into(),
            },
            ApprovalTranscriptError::FieldTooLong { field } => Self::FieldTooLong {
                field: field.into(),
            },
        }
    }
}

impl From<ApprovalQrScan> for FfiApprovalQrScan {
    fn from(scan: ApprovalQrScan) -> Self {
        match scan {
            ApprovalQrScan::MeshJoin(payload) => Self::MeshJoin {
                payload: payload.into(),
            },
            ApprovalQrScan::TempWeb(payload) => Self::TempWeb {
                payload: payload.into(),
            },
            ApprovalQrScan::Expired {
                target,
                exp_sec,
                reason,
            } => Self::Expired {
                target: match target {
                    ApprovalQrTarget::MeshJoin => FfiApprovalQrTarget::MeshJoin,
                    ApprovalQrTarget::TempWeb => FfiApprovalQrTarget::TempWeb,
                },
                exp_sec,
                reason,
            },
            ApprovalQrScan::Invalid { reason } => Self::Invalid { reason },
            ApprovalQrScan::NotApprovalQr => Self::NotApprovalQr,
        }
    }
}

impl From<MeshJoinQrPayload> for FfiMeshJoinQrPayload {
    fn from(payload: MeshJoinQrPayload) -> Self {
        Self {
            join_challenge: payload.join_challenge,
            new_device_pub_key_hash: payload.new_device_pub_key_hash,
            target_mesh_id: payload.target_mesh_id,
            approver_node_id: payload.approver_node_id,
            request_id: payload.request_id,
            exp_sec: payload.exp_sec,
            raw: payload.raw,
        }
    }
}

impl From<TempWebQrPayload> for FfiTempWebQrPayload {
    fn from(payload: TempWebQrPayload) -> Self {
        Self {
            qr_session_id: payload.qr_session_id,
            nonce: payload.nonce,
            web_pub_key_hash: payload.web_pub_key_hash,
            origin: payload.origin,
            exp_sec: payload.exp_sec,
            raw: payload.raw,
        }
    }
}
