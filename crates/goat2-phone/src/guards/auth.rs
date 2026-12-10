//! Authentication challenges and pixel guard.

use super::*;

// ---------------------------------------------------------------------------
// Host-owned wait_auth challenge controller
// ---------------------------------------------------------------------------

pub const DEFAULT_TOP_MASK_RATIO: f32 = 0.25;
pub const DEFAULT_WAIT_AUTH_TIMEOUT_MS: u64 = 120_000;
const MAX_CONSUMED_HISTORY: usize = 64;
static CHALLENGE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// One-time host-owned resume token, zeroized on drop and redacted in `Debug`/`Display`.
pub struct ResumeToken(Vec<u8>);

impl ResumeToken {
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    pub fn sha256_hex(&self) -> String {
        sha256_hex(&self.0)
    }
}

impl Drop for ResumeToken {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(self.0.as_slice());
    }
}

impl fmt::Debug for ResumeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ResumeToken([REDACTED])")
    }
}

impl fmt::Display for ResumeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Public metadata describing a pending human authentication handoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitAuthChallenge {
    pub challenge_id: String,
    pub device_id: String,
    pub intent_digest: String,
    pub reason: String,
    pub issued_at_ms: u64,
    pub timeout_ms: u64,
    pub top_mask_ratio: f32,
    pub require_explicit_resume_token: bool,
}

/// Host-side issuance bundle pairing public challenge metadata with a one-time [`ResumeToken`].
#[derive(Debug)]
pub struct WaitAuthIssue {
    pub challenge: WaitAuthChallenge,
    pub host_resume_token: ResumeToken,
}

/// Structured rejection returned whenever a `resume_wait_auth` attempt fails validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum WaitAuthRejection {
    NoPendingChallenge,
    TokenInvalid,
    TokenAlreadyConsumed,
    IntentDigestMismatch {
        expected: String,
        got: String,
    },
    ChallengeExpired {
        issued_at_ms: u64,
        timeout_ms: u64,
        now_ms: u64,
    },
}

impl WaitAuthRejection {
    pub const fn verdict(&self) -> CommandVerdict {
        CommandVerdict::Refused
    }

    pub const fn effect(&self) -> ActionEffect {
        ActionEffect::NotSent
    }

    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::NoPendingChallenge => "wait_auth_not_pending",
            Self::TokenInvalid => "wait_auth_invalid_token",
            Self::TokenAlreadyConsumed => "wait_auth_token_reused",
            Self::IntentDigestMismatch { .. } => "wait_auth_intent_mismatch",
            Self::ChallengeExpired { .. } => "wait_auth_expired",
        }
    }
}

/// Confirmation returned when a valid one-time [`ResumeToken`] is verified and consumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitAuthResumed {
    pub challenge_id: String,
    pub intent_digest: String,
    pub resumed_at_ms: u64,
    pub black_frames_skipped: u64,
    pub masked_frames_observed: u64,
}

fn compute_intent_digest(
    device_id: &str,
    foreground_bundle: Option<&str>,
    reason: &str,
    nonce: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"agent-iphone.wait-auth.intent.v1\0");
    hasher.update((device_id.len() as u64).to_le_bytes());
    hasher.update(device_id.as_bytes());
    let bundle = foreground_bundle.unwrap_or("<none>");
    hasher.update((bundle.len() as u64).to_le_bytes());
    hasher.update(bundle.as_bytes());
    hasher.update((reason.len() as u64).to_le_bytes());
    hasher.update(reason.as_bytes());
    hasher.update((nonce.len() as u64).to_le_bytes());
    hasher.update(nonce.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn random_hex_32() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    bytes.fill(0);
    std::hint::black_box(&bytes);
    out
}

/// Per-device controller enforcing one-time host resume tokens and SHA-256 intent binding.
#[derive(Debug, Default)]
pub struct WaitAuthController {
    pending: Option<WaitAuthChallenge>,
    expected_token_sha256: Option<String>,
    consumed_token_hashes: VecDeque<String>,
}

impl WaitAuthController {
    pub fn new() -> Self {
        Self::default()
    }

    /// A challenge past its own `timeout_ms` no longer counts as pending, so a handoff whose host
    /// never came back (a cancelled call that lost its token) cannot block the device forever.
    pub fn is_pending(&self) -> bool {
        self.pending_challenge().is_some()
    }

    pub fn pending_challenge(&self) -> Option<&WaitAuthChallenge> {
        self.pending.as_ref().filter(|challenge| {
            now_epoch_ms().saturating_sub(challenge.issued_at_ms) <= challenge.timeout_ms
        })
    }

    /// Drops the pending challenge `challenge_id` without a resume (timed out or abandoned): its
    /// token is recorded as used, so it can never resume a later challenge. Another challenge, or
    /// none, is left alone and returns `false`.
    pub fn withdraw(&mut self, challenge_id: &str) -> bool {
        if self
            .pending
            .as_ref()
            .is_none_or(|pending| pending.challenge_id != challenge_id)
        {
            return false;
        }
        self.pending = None;
        if let Some(spent) = self.expected_token_sha256.take() {
            if self.consumed_token_hashes.len() >= MAX_CONSUMED_HISTORY {
                self.consumed_token_hashes.pop_front();
            }
            self.consumed_token_hashes.push_back(spent);
        }
        true
    }

    pub fn begin(
        &mut self,
        device_id: &str,
        foreground_bundle: Option<&str>,
        reason: &str,
        timeout_ms: u64,
    ) -> WaitAuthIssue {
        let seq = CHALLENGE_SEQUENCE.fetch_add(1, Ordering::SeqCst);
        let challenge_id = format!("wa_{seq:06}");
        let effective_timeout_ms = if timeout_ms == 0 {
            DEFAULT_WAIT_AUTH_TIMEOUT_MS
        } else {
            timeout_ms
        };
        let nonce_hex = random_hex_32();
        let intent_digest = compute_intent_digest(device_id, foreground_bundle, reason, &nonce_hex);
        let token_str = format!("wrt_{}", random_hex_32());
        let host_resume_token = ResumeToken(token_str.into_bytes());
        let expected_hash = host_resume_token.sha256_hex();

        let challenge = WaitAuthChallenge {
            challenge_id,
            device_id: device_id.to_owned(),
            intent_digest,
            reason: reason.to_owned(),
            issued_at_ms: now_epoch_ms(),
            timeout_ms: effective_timeout_ms,
            top_mask_ratio: DEFAULT_TOP_MASK_RATIO,
            require_explicit_resume_token: true,
        };
        self.expected_token_sha256 = Some(expected_hash);
        self.pending = Some(challenge.clone());
        WaitAuthIssue {
            challenge,
            host_resume_token,
        }
    }

    pub fn verify_and_consume(
        &mut self,
        presented_token: &str,
        presented_intent_digest: &str,
    ) -> Result<WaitAuthResumed, WaitAuthRejection> {
        let now_ms = now_epoch_ms();
        let presented_hash = sha256_hex(presented_token.as_bytes());
        if self
            .consumed_token_hashes
            .iter()
            .any(|consumed| ct_eq(consumed.as_bytes(), presented_hash.as_bytes()))
        {
            return Err(WaitAuthRejection::TokenAlreadyConsumed);
        }
        let Some(challenge) = self.pending.clone() else {
            return Err(WaitAuthRejection::NoPendingChallenge);
        };
        if now_ms.saturating_sub(challenge.issued_at_ms) > challenge.timeout_ms {
            self.pending = None;
            self.expected_token_sha256 = None;
            return Err(WaitAuthRejection::ChallengeExpired {
                issued_at_ms: challenge.issued_at_ms,
                timeout_ms: challenge.timeout_ms,
                now_ms,
            });
        }
        if !ct_eq(
            challenge.intent_digest.as_bytes(),
            presented_intent_digest.as_bytes(),
        ) {
            return Err(WaitAuthRejection::IntentDigestMismatch {
                expected: challenge.intent_digest,
                got: presented_intent_digest.to_owned(),
            });
        }
        let Some(expected_hash) = self.expected_token_sha256.as_ref() else {
            return Err(WaitAuthRejection::NoPendingChallenge);
        };
        if presented_token.is_empty() || !ct_eq(expected_hash.as_bytes(), presented_hash.as_bytes())
        {
            return Err(WaitAuthRejection::TokenInvalid);
        }
        if let Some(consumed) = self.expected_token_sha256.take() {
            if self.consumed_token_hashes.len() >= MAX_CONSUMED_HISTORY {
                self.consumed_token_hashes.pop_front();
            }
            self.consumed_token_hashes.push_back(consumed);
        }
        self.pending = None;
        Ok(WaitAuthResumed {
            challenge_id: challenge.challenge_id,
            intent_digest: challenge.intent_digest,
            resumed_at_ms: now_ms,
            black_frames_skipped: 0,
            masked_frames_observed: 0,
        })
    }
}

// ---------------------------------------------------------------------------
// PixelGuard configuration (forwarded to sidecar / kept for API compatibility)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PixelGuardConfig {
    pub top_region_ratio: f32,
    pub privacy_curtain_luma_max: u8,
    pub privacy_curtain_dark_ratio: f32,
    pub privacy_curtain_uniform_variance_max: f32,
    pub incoming_call_pill_ratio_min: f32,
    pub banner_contrast_delta_min: f32,
    pub banner_edge_coverage_min: f32,
}

impl Default for PixelGuardConfig {
    fn default() -> Self {
        Self {
            top_region_ratio: 0.18,
            privacy_curtain_luma_max: 14,
            privacy_curtain_dark_ratio: 0.95,
            privacy_curtain_uniform_variance_max: 4.0,
            incoming_call_pill_ratio_min: 0.0025,
            banner_contrast_delta_min: 35.0,
            banner_edge_coverage_min: 0.55,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PixelGuard {
    pub config: PixelGuardConfig,
}

impl PixelGuard {
    pub fn new(config: PixelGuardConfig) -> Self {
        Self { config }
    }
}
