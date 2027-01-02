//! Mutual HMAC-SHA256 authentication, per-host-start bridge secrets, per-profile pairing store,
//! and strict origin / extension ID validation for the Chrome MV3 bridge.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroize;

use super::framing::{FramingError, reject_duplicate_json_object_keys};
use super::ipc::ensure_secure_run_dir;
use super::{CHALLENGE_TTL_MS, CHUNK_THRESHOLD_BYTES, MAX_CLOCK_SKEW_MS, MAX_HOST_FRAME_BYTES};
use super::{MAX_PRE_AUTH_FRAME_BYTES, PROTOCOL_VERSION};

type HmacSha256 = Hmac<Sha256>;

/// Filename inside `<data_dir>/run/` holding the per-host-start 256-bit bridge secret.
pub const BRIDGE_TOKEN_FILENAME: &str = "chrome-bridge.token";

/// Filename inside `<data_dir>/chrome-bridge/` holding per-profile persistent pairing keys.
pub const PAIR_STORE_FILENAME: &str = "pairs.json";

/// 256-bit secret wiped on drop and redacted in `Debug` / `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct BridgeSecret([u8; 32]);

impl Drop for BridgeSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl BridgeSecret {
    /// Generate a fresh CSPRNG 256-bit secret.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// Construct from exact 32-byte key material.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Decode from base64url (no padding) representation.
    pub fn from_base64url(encoded: &str) -> Result<Self, AuthError> {
        let decoded = URL_SAFE_NO_PAD
            .decode(encoded.trim())
            .map_err(|_| AuthError::InvalidSecret)?;
        let bytes: [u8; 32] = decoded.try_into().map_err(|_| AuthError::InvalidSecret)?;
        Ok(Self(bytes))
    }

    /// Encode as base64url (no padding) solely for writing to a `0600` file or trusted bootstrap.
    pub fn to_base64url(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for BridgeSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BridgeSecret([REDACTED])")
    }
}

impl fmt::Display for BridgeSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Structured errors from bridge authentication and secret storage.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("invalid bridge secret encoding")]
    InvalidSecret,
    #[error("insecure secret file or directory permissions: {0}")]
    InsecurePermissions(&'static str),
    #[error("pre-auth frame rejected: {0}")]
    Framing(#[from] FramingError),
    #[error("invalid extension ID or origin")]
    InvalidExtensionId,
    #[error("invalid instanceId or nonce")]
    InvalidIdentity,
    #[error("extension update required (protocol {found} < {expected})")]
    ExtensionUpdateRequired { found: u32, expected: u32 },
    #[error("host update required (protocol {found} > {expected})")]
    HostUpdateRequired { found: u32, expected: u32 },
    #[error("authentication challenge expired")]
    ChallengeExpired,
    #[error("clock skew exceeded 30s limit")]
    ClockSkewExceeded,
    #[error("invalid HMAC proof")]
    InvalidProof,
    #[error("shim authentication failed")]
    ShimAuthFailed,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl AuthError {
    /// Wire error code reported to the peer or host diagnosis.
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::Framing(FramingError::DuplicateJsonKey) => "duplicate_json_key",
            Self::Framing(_) => "invalid_frame",
            Self::InvalidExtensionId => "invalid_extension_id",
            Self::InvalidIdentity => "invalid_identity",
            Self::ExtensionUpdateRequired { .. } => "extension_update_required",
            Self::HostUpdateRequired { .. } => "host_update_required",
            Self::ChallengeExpired => "challenge_expired",
            Self::ClockSkewExceeded => "clock_skew_exceeded",
            Self::InvalidProof | Self::ShimAuthFailed | Self::InvalidSecret => "invalid_proof",
            Self::InsecurePermissions(_) => "insecure_ipc",
            Self::Io(_) => "internal_io_error",
        }
    }
}

/// Validate a Chrome extension ID: exactly 32 lowercase ASCII letters in `'a'..='p'`.
pub fn validate_extension_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Validate and extract the extension ID from a Chrome origin `chrome-extension://<32-[a-p]>/`.
pub fn parse_extension_origin(origin: &str) -> Option<&str> {
    let rest = origin.strip_prefix("chrome-extension://")?;
    let id = rest.strip_suffix('/')?;
    validate_extension_id(id).then_some(id)
}

/// Validate a per-profile persistent `instanceId` (32 lowercase hex characters).
pub fn validate_instance_id(instance_id: &str) -> bool {
    instance_id.len() == 32
        && instance_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validate a base64url nonce (16..=128 URL-safe base64 characters).
pub fn validate_nonce(nonce: &str) -> bool {
    (16..=128).contains(&nonce.len())
        && nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// How the broker names the profile of a valid instance id (Chrome default).
pub fn profile_key(instance_id: &str) -> String {
    profile_key_for_family("chrome", instance_id)
}

/// How the broker names the profile of a valid instance id for a given browser family.
pub fn profile_key_for_family(browser_family: &str, instance_id: &str) -> String {
    let prefix = if browser_family.eq_ignore_ascii_case("aside") {
        "aside"
    } else {
        "chrome"
    };
    format!("{prefix}:{}", instance_id.get(..8).unwrap_or(instance_id))
}

/// Sanitize a user-editable profile label, falling back to `"Profile <short-id>"`.
pub fn sanitize_profile_label(raw: &str, instance_id: &str) -> String {
    let trimmed: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    if trimmed.is_empty() {
        let short = &instance_id[..instance_id.len().min(6)];
        format!("Profile {short}")
    } else {
        trimmed
    }
}

/// Generate a fresh 32-byte base64url nonce.
pub fn generate_nonce() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Generate a fresh 32-hex epoch identifier.
pub fn generate_epoch() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Borrowed transcript inputs for bridge HMAC-SHA256 derivation and verification.
#[derive(Debug, Clone, Copy)]
pub struct HmacContext<'a> {
    pub extension_id: &'a str,
    pub instance_id: &'a str,
    pub client_nonce: &'a str,
    pub server_nonce: &'a str,
    pub epoch: &'a str,
}

/// Compute the per-connection bridge HMAC tag (base64url no-pad).
pub fn derive_hmac_tag(
    secret: &BridgeSecret,
    ctx: &HmacContext<'_>,
    role: &str,
) -> Result<String, AuthError> {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| AuthError::InvalidSecret)?;
    let msg = format!(
        "goat2-chrome-bridge-v1|{}|{}|{}|{}|{}|{role}",
        ctx.extension_id, ctx.instance_id, ctx.client_nonce, ctx.server_nonce, ctx.epoch
    );
    mac.update(msg.as_bytes());
    Ok(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

/// Verify an HMAC tag using constant-time MAC verification.
pub fn verify_hmac_tag(
    secret: &BridgeSecret,
    ctx: &HmacContext<'_>,
    role: &str,
    candidate_tag: &str,
) -> bool {
    let Ok(decoded) = URL_SAFE_NO_PAD.decode(candidate_tag.as_bytes()) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    let msg = format!(
        "goat2-chrome-bridge-v1|{}|{}|{}|{}|{}|{role}",
        ctx.extension_id, ctx.instance_id, ctx.client_nonce, ctx.server_nonce, ctx.epoch
    );
    mac.update(msg.as_bytes());
    mac.verify_slice(&decoded).is_ok()
}

/// Derive deterministic `sessionId` for the handshake (`role = "session"`).
pub fn derive_session_id(
    secret: &BridgeSecret,
    ctx: &HmacContext<'_>,
) -> Result<String, AuthError> {
    derive_hmac_tag(secret, ctx, "session")
}

/// Local shim -> broker IPC preamble proving possession of the per-host-start bridge secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShimAuthPreamble {
    pub v: u32,
    pub t: String,
    pub extension_origin: String,
    pub nonce: String,
    pub token_proof: String,
}

impl ShimAuthPreamble {
    pub fn build(secret: &BridgeSecret, extension_origin: &str) -> Result<Self, AuthError> {
        if parse_extension_origin(extension_origin).is_none() {
            return Err(AuthError::InvalidExtensionId);
        }
        let nonce = generate_nonce();
        let token_proof = derive_shim_proof(secret, extension_origin, &nonce)?;
        Ok(Self {
            v: PROTOCOL_VERSION,
            t: "shim.auth".to_owned(),
            extension_origin: extension_origin.to_owned(),
            nonce,
            token_proof,
        })
    }

    pub fn verify(&self, secret: &BridgeSecret) -> Result<String, AuthError> {
        if self.v != PROTOCOL_VERSION || self.t != "shim.auth" {
            return Err(AuthError::ShimAuthFailed);
        }
        let ext_id =
            parse_extension_origin(&self.extension_origin).ok_or(AuthError::InvalidExtensionId)?;
        if !validate_nonce(&self.nonce) {
            return Err(AuthError::ShimAuthFailed);
        }
        if !verify_shim_proof(
            secret,
            &self.extension_origin,
            &self.nonce,
            &self.token_proof,
        ) {
            return Err(AuthError::ShimAuthFailed);
        }
        Ok(ext_id.to_owned())
    }
}

fn derive_shim_proof(
    secret: &BridgeSecret,
    extension_origin: &str,
    nonce: &str,
) -> Result<String, AuthError> {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| AuthError::InvalidSecret)?;
    let msg = format!("goat2-chrome-shim-v1|{extension_origin}|{nonce}");
    mac.update(msg.as_bytes());
    Ok(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

fn verify_shim_proof(
    secret: &BridgeSecret,
    extension_origin: &str,
    nonce: &str,
    proof: &str,
) -> bool {
    let Ok(decoded) = URL_SAFE_NO_PAD.decode(proof.as_bytes()) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    let msg = format!("goat2-chrome-shim-v1|{extension_origin}|{nonce}");
    mac.update(msg.as_bytes());
    mac.verify_slice(&decoded).is_ok()
}

/// Step 1: Extension -> Host `hello` frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloFrame {
    pub v: u32,
    pub t: String,
    pub extension_id: String,
    pub extension_version: String,
    pub protocol_version: u32,
    pub browser_family: String,
    pub chrome_version: String,
    pub instance_id: String,
    pub profile_label: String,
    pub client_nonce: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Whether the person allows file URLs. Absent from an older extension and a browser without the switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_scheme_access: Option<bool>,
}

/// Step 2: Host -> Extension `auth.challenge` frame.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthChallengeFrame {
    pub v: u32,
    pub t: String,
    pub host_version: String,
    pub epoch: String,
    pub server_nonce: String,
    pub issued_at_ms: u64,
    pub expires_in_ms: u64,
    pub negotiated_capabilities: Vec<String>,
    /// Present only on first-time trusted local Native Messaging pairing for an unseen `instanceId`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bootstrap_pair_key: Option<String>,
}

impl fmt::Debug for AuthChallengeFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthChallengeFrame")
            .field("v", &self.v)
            .field("t", &self.t)
            .field("host_version", &self.host_version)
            .field("epoch", &self.epoch)
            .field("server_nonce", &self.server_nonce)
            .field("issued_at_ms", &self.issued_at_ms)
            .field("expires_in_ms", &self.expires_in_ms)
            .field("negotiated_capabilities", &self.negotiated_capabilities)
            .field(
                "bootstrap_pair_key",
                &self.bootstrap_pair_key.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

/// Step 3: Extension -> Host `auth.response` frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthResponseFrame {
    pub v: u32,
    pub t: String,
    pub epoch: String,
    pub instance_id: String,
    pub session_id: String,
    pub responded_at_ms: u64,
    pub client_proof: String,
}

/// Step 4: Host -> Extension `auth.ok` frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthOkFrame {
    pub v: u32,
    pub t: String,
    pub epoch: String,
    pub session_id: String,
    pub profile_key: String,
    pub server_proof: String,
    pub max_host_frame_bytes: usize,
    pub chunk_threshold_bytes: usize,
}

/// Host capabilities supported by `goat2-host`.
const HOST_CAPABILITIES: &[&str] = &[
    "cdp_flat_session_125",
    "tab_groups",
    "human_yield_overlay",
    "dynamic_downloads",
    "script_catalog",
];

/// Parse a pre-auth JSON frame with strict `<= 16 KiB` cap and duplicate-key rejection.
pub fn parse_pre_auth_frame<T: for<'de> Deserialize<'de>>(raw: &[u8]) -> Result<T, AuthError> {
    if raw.len() > MAX_PRE_AUTH_FRAME_BYTES {
        return Err(AuthError::Framing(FramingError::FrameTooLarge {
            actual: raw.len(),
            max: MAX_PRE_AUTH_FRAME_BYTES,
        }));
    }
    reject_duplicate_json_object_keys(raw)?;
    serde_json::from_slice(raw)
        .map_err(|_| AuthError::Framing(FramingError::InvalidJson("pre-auth schema mismatch")))
}

/// Active server-side challenge state awaiting Step 3 (`auth.response`).
#[derive(Debug)]
pub struct PendingChallenge {
    pub extension_id: String,
    pub extension_version: String,
    pub browser_family: String,
    pub chrome_version: String,
    pub instance_id: String,
    pub profile_label: String,
    pub client_nonce: String,
    pub server_nonce: String,
    pub epoch: String,
    pub issued_at_ms: u64,
    pub negotiated_capabilities: Vec<String>,
    pub file_scheme_access: Option<bool>,
    pub pair_secret: BridgeSecret,
}

/// Verified authenticated session metadata produced after Step 4.
#[derive(Debug, Clone)]
pub struct VerifiedSession {
    pub extension_id: String,
    pub extension_version: String,
    pub browser_family: String,
    pub chrome_version: String,
    pub instance_id: String,
    pub profile_key: String,
    pub profile_label: String,
    pub session_id: String,
    pub epoch: String,
    pub negotiated_capabilities: Vec<String>,
    pub file_scheme_access: Option<bool>,
}

/// Validate `hello` before any secret lookup or persistence.
pub fn validate_hello(
    hello: &HelloFrame,
    expected_extension_id: Option<&str>,
) -> Result<(), AuthError> {
    if hello.v != PROTOCOL_VERSION || hello.t != "hello" {
        return Err(AuthError::Framing(FramingError::InvalidJson(
            "expected v=1 hello frame",
        )));
    }
    if !validate_extension_id(&hello.extension_id) {
        return Err(AuthError::InvalidExtensionId);
    }
    if let Some(expected) = expected_extension_id
        && expected != hello.extension_id
    {
        return Err(AuthError::InvalidExtensionId);
    }
    if hello.protocol_version < PROTOCOL_VERSION {
        return Err(AuthError::ExtensionUpdateRequired {
            found: hello.protocol_version,
            expected: PROTOCOL_VERSION,
        });
    }
    if hello.protocol_version > PROTOCOL_VERSION {
        return Err(AuthError::HostUpdateRequired {
            found: hello.protocol_version,
            expected: PROTOCOL_VERSION,
        });
    }
    if !validate_instance_id(&hello.instance_id) || !validate_nonce(&hello.client_nonce) {
        return Err(AuthError::InvalidIdentity);
    }
    Ok(())
}

/// Validate `hello` and issue `auth.challenge` (Step 1 -> Step 2).
pub fn begin_handshake(
    hello: HelloFrame,
    expected_extension_id: Option<&str>,
    host_version: &str,
    epoch: &str,
    pair_secret: BridgeSecret,
    bootstrap_pair_key: Option<String>,
    now_ms: u64,
) -> Result<(PendingChallenge, AuthChallengeFrame), AuthError> {
    validate_hello(&hello, expected_extension_id)?;
    let negotiated_capabilities: Vec<String> = hello
        .capabilities
        .into_iter()
        .filter(|cap| HOST_CAPABILITIES.contains(&cap.as_str()))
        .collect();
    let server_nonce = generate_nonce();
    let profile_label = sanitize_profile_label(&hello.profile_label, &hello.instance_id);
    let challenge = AuthChallengeFrame {
        v: PROTOCOL_VERSION,
        t: "auth.challenge".to_owned(),
        host_version: host_version.to_owned(),
        epoch: epoch.to_owned(),
        server_nonce: server_nonce.clone(),
        issued_at_ms: now_ms,
        expires_in_ms: CHALLENGE_TTL_MS,
        negotiated_capabilities: negotiated_capabilities.clone(),
        bootstrap_pair_key,
    };
    let pending = PendingChallenge {
        extension_id: hello.extension_id,
        extension_version: hello.extension_version,
        browser_family: hello.browser_family,
        chrome_version: hello.chrome_version,
        instance_id: hello.instance_id,
        profile_label,
        client_nonce: hello.client_nonce,
        server_nonce,
        epoch: epoch.to_owned(),
        issued_at_ms: now_ms,
        negotiated_capabilities,
        file_scheme_access: hello.file_scheme_access,
        pair_secret,
    };
    Ok((pending, challenge))
}

/// Verify `auth.response` and build `auth.ok` (Step 3 -> Step 4).
pub fn complete_handshake(
    pending: PendingChallenge,
    response: AuthResponseFrame,
    now_ms: u64,
) -> Result<(VerifiedSession, AuthOkFrame), AuthError> {
    if response.v != PROTOCOL_VERSION || response.t != "auth.response" {
        return Err(AuthError::Framing(FramingError::InvalidJson(
            "expected v=1 auth.response frame",
        )));
    }
    if now_ms < pending.issued_at_ms || now_ms - pending.issued_at_ms > CHALLENGE_TTL_MS {
        return Err(AuthError::ChallengeExpired);
    }
    let skew = now_ms.abs_diff(response.responded_at_ms);
    if skew > MAX_CLOCK_SKEW_MS {
        return Err(AuthError::ClockSkewExceeded);
    }
    if response.epoch != pending.epoch || response.instance_id != pending.instance_id {
        return Err(AuthError::InvalidProof);
    }
    let hmac_ctx = HmacContext {
        extension_id: &pending.extension_id,
        instance_id: &pending.instance_id,
        client_nonce: &pending.client_nonce,
        server_nonce: &pending.server_nonce,
        epoch: &pending.epoch,
    };
    if !verify_hmac_tag(
        &pending.pair_secret,
        &hmac_ctx,
        "session",
        &response.session_id,
    ) {
        return Err(AuthError::InvalidProof);
    }
    if !verify_hmac_tag(
        &pending.pair_secret,
        &hmac_ctx,
        "client",
        &response.client_proof,
    ) {
        return Err(AuthError::InvalidProof);
    }
    let expected_session_id = response.session_id;
    let server_proof = derive_hmac_tag(&pending.pair_secret, &hmac_ctx, "server")?;
    let profile_key = profile_key_for_family(&pending.browser_family, &pending.instance_id);
    let ok = AuthOkFrame {
        v: PROTOCOL_VERSION,
        t: "auth.ok".to_owned(),
        epoch: pending.epoch.clone(),
        session_id: expected_session_id.clone(),
        profile_key: profile_key.clone(),
        server_proof,
        max_host_frame_bytes: MAX_HOST_FRAME_BYTES,
        chunk_threshold_bytes: CHUNK_THRESHOLD_BYTES,
    };
    let session = VerifiedSession {
        extension_id: pending.extension_id,
        extension_version: pending.extension_version,
        browser_family: pending.browser_family,
        chrome_version: pending.chrome_version,
        instance_id: pending.instance_id,
        profile_key,
        profile_label: pending.profile_label,
        session_id: expected_session_id,
        epoch: pending.epoch,
        negotiated_capabilities: pending.negotiated_capabilities,
        file_scheme_access: pending.file_scheme_access,
    };
    Ok((session, ok))
}

/// Client-side helper to compute `auth.response` from `auth.challenge` (used in tests & clients).
pub fn build_client_auth_response(
    secret: &BridgeSecret,
    extension_id: &str,
    instance_id: &str,
    client_nonce: &str,
    challenge: &AuthChallengeFrame,
    responded_at_ms: u64,
) -> Result<AuthResponseFrame, AuthError> {
    let hmac_ctx = HmacContext {
        extension_id,
        instance_id,
        client_nonce,
        server_nonce: &challenge.server_nonce,
        epoch: &challenge.epoch,
    };
    let session_id = derive_session_id(secret, &hmac_ctx)?;
    let client_proof = derive_hmac_tag(secret, &hmac_ctx, "client")?;
    Ok(AuthResponseFrame {
        v: PROTOCOL_VERSION,
        t: "auth.response".to_owned(),
        epoch: challenge.epoch.clone(),
        instance_id: instance_id.to_owned(),
        session_id,
        responded_at_ms,
        client_proof,
    })
}

/// Client-side helper to verify `auth.ok.serverProof` in constant time.
pub fn verify_server_auth_ok(
    secret: &BridgeSecret,
    extension_id: &str,
    instance_id: &str,
    client_nonce: &str,
    server_nonce: &str,
    ok: &AuthOkFrame,
) -> bool {
    let hmac_ctx = HmacContext {
        extension_id,
        instance_id,
        client_nonce,
        server_nonce,
        epoch: &ok.epoch,
    };
    verify_hmac_tag(secret, &hmac_ctx, "server", &ok.server_proof)
}

/// Path to the per-host-start bridge token (`<data_dir>/run/chrome-bridge.token`).
pub fn bridge_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("run").join(BRIDGE_TOKEN_FILENAME)
}

/// Generate a fresh per-host-start 256-bit secret and write it atomically with `0600` permissions.
pub fn write_fresh_bridge_secret(data_dir: &Path) -> Result<BridgeSecret, AuthError> {
    let secret = BridgeSecret::generate();
    write_bridge_secret(data_dir, &secret)?;
    Ok(secret)
}

/// Write the token of a running host. A symlink in its place is removed, never followed.
pub(super) fn write_bridge_secret(data_dir: &Path, secret: &BridgeSecret) -> Result<(), AuthError> {
    let run_dir = data_dir.join("run");
    ensure_secure_run_dir(&run_dir).map_err(|_| {
        AuthError::InsecurePermissions("run directory failed security verification")
    })?;
    let target = bridge_token_path(data_dir);
    if std::fs::symlink_metadata(&target).is_ok_and(|meta| meta.file_type().is_symlink()) {
        std::fs::remove_file(&target)?;
    }
    write_secret_file_atomic(&run_dir, &target, &secret.to_base64url())
}

/// Read the active per-host-start bridge secret, verifying directory and file permissions first.
pub fn read_bridge_secret(data_dir: &Path) -> Result<BridgeSecret, AuthError> {
    let run_dir = data_dir.join("run");
    ensure_secure_run_dir(&run_dir).map_err(|_| {
        AuthError::InsecurePermissions("run directory failed security verification")
    })?;
    let path = bridge_token_path(data_dir);
    let content = read_secret_file_checked(&path)?;
    BridgeSecret::from_base64url(&content)
}

/// Persistent `0600` store of per-profile `(extensionId:instanceId -> BridgeSecret)` pairing keys.
#[derive(Debug, Default)]
pub struct PairKeyStore {
    path: PathBuf,
    entries: HashMap<String, BridgeSecret>,
}

#[derive(Serialize, Deserialize, Default)]
struct PairStoreDisk {
    version: u32,
    pairs: HashMap<String, String>,
}

impl PairKeyStore {
    pub fn load(data_dir: &Path) -> Result<Self, AuthError> {
        let dir = data_dir.join("chrome-bridge");
        ensure_secure_run_dir(&dir).map_err(|_| {
            AuthError::InsecurePermissions("chrome-bridge dir failed security verification")
        })?;
        let path = dir.join(PAIR_STORE_FILENAME);
        let mut entries = HashMap::new();
        let mut aside = None;
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {
                let (readable, intact) = parse_pair_store(&path)?;
                let mut kept_aside = None;
                if !intact {
                    // The next pairing rewrites this file, which would erase every pairing in it
                    // for good. Refuse to start unless the original is safely out of the way.
                    let kept = set_aside_corrupt(&path)?;
                    tracing::warn!(
                        backup = %kept.display(),
                        recovered = readable.len(),
                        "chrome bridge pairing store is corrupt; kept the original aside, profiles missing from it must pair again"
                    );
                    kept_aside = Some(kept);
                }
                entries = readable;
                aside = kept_aside;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(AuthError::Io(err)),
        }
        let store = Self { path, entries };
        // The pairs that could be read live only in memory now: write them back at once, or put the
        // original back so that the next start can try again.
        if let Some(kept) = aside
            && !store.entries.is_empty()
            && let Err(err) = store.save()
        {
            std::fs::rename(&kept, &store.path)?;
            return Err(err);
        }
        Ok(store)
    }

    /// Look up an already-persisted pair secret without modifying disk.
    pub fn get(&self, extension_id: &str, instance_id: &str) -> Option<BridgeSecret> {
        let key = format!("{extension_id}:{instance_id}");
        self.entries.get(&key).cloned()
    }

    /// Persist a verified newly bootstrapped pair secret (only called after `complete_handshake`).
    pub fn insert_verified(
        &mut self,
        extension_id: &str,
        instance_id: &str,
        secret: BridgeSecret,
    ) -> Result<(), AuthError> {
        let key = format!("{extension_id}:{instance_id}");
        self.entries.insert(key, secret);
        self.save()
    }

    fn save(&self) -> Result<(), AuthError> {
        let parent = self
            .path
            .parent()
            .ok_or(AuthError::InsecurePermissions("missing pair store parent"))?;
        let mut pairs = HashMap::with_capacity(self.entries.len());
        for (k, v) in &self.entries {
            pairs.insert(k.clone(), v.to_base64url());
        }
        let disk = PairStoreDisk { version: 1, pairs };
        let json = serde_json::to_string(&disk).map_err(|_| AuthError::InvalidSecret)?;
        write_secret_file_atomic(parent, &self.path, &json)
    }
}

/// Reads the pairing store: its usable pairs, and whether every part of the file could be read.
fn parse_pair_store(path: &Path) -> Result<(HashMap<String, BridgeSecret>, bool), AuthError> {
    let raw = match read_secret_file_checked(path) {
        Ok(raw) => raw,
        // Not UTF-8, so not JSON either.
        Err(AuthError::Io(err)) if err.kind() == std::io::ErrorKind::InvalidData => {
            return Ok((HashMap::new(), false));
        }
        Err(err) => return Err(err),
    };
    let Ok(disk) = serde_json::from_str::<PairStoreDisk>(&raw) else {
        return Ok((HashMap::new(), false));
    };
    let stored = disk.pairs.len();
    let pairs: HashMap<String, BridgeSecret> = disk
        .pairs
        .into_iter()
        .filter_map(|(key, value)| Some((key, BridgeSecret::from_base64url(&value).ok()?)))
        .collect();
    let intact = pairs.len() == stored;
    Ok((pairs, intact))
}

/// Most corrupt pairing stores kept side by side; past that the store refuses to load.
const MAX_CORRUPT_BACKUPS: usize = 16;

/// Moves a corrupt pairing store to `<name>.corrupt` (then `.corrupt.1`, ...) with one rename, so its
/// bytes and 0600 mode survive and an earlier backup is never replaced.
fn set_aside_corrupt(path: &Path) -> Result<PathBuf, AuthError> {
    for n in 0..MAX_CORRUPT_BACKUPS {
        let suffix = if n == 0 {
            ".corrupt".to_owned()
        } else {
            format!(".corrupt.{n}")
        };
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let backup = PathBuf::from(name);
        match std::fs::symlink_metadata(&backup) {
            Ok(_) => continue,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::rename(path, &backup)?;
                return Ok(backup);
            }
            Err(err) => return Err(AuthError::Io(err)),
        }
    }
    Err(AuthError::Io(std::io::Error::other(
        "too many corrupt pairing store backups",
    )))
}

fn write_secret_file_atomic(dir: &Path, target: &Path, contents: &str) -> Result<(), AuthError> {
    use std::io::Write as _;

    if let Ok(meta) = std::fs::symlink_metadata(target)
        && meta.file_type().is_symlink()
    {
        return Err(AuthError::InsecurePermissions(
            "secret target must not be a symlink",
        ));
    }

    let tmp = dir.join(format!(
        ".tmp-bridge-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).inspect_err(
            |_| {
                let _ = std::fs::remove_file(&tmp);
            },
        )?;
    }

    std::fs::rename(&tmp, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

fn read_secret_file_checked(path: &Path) -> Result<String, AuthError> {
    use std::io::Read as _;

    let lmeta = std::fs::symlink_metadata(path)?;
    if lmeta.file_type().is_symlink() || !lmeta.is_file() {
        return Err(AuthError::InsecurePermissions(
            "secret file must be a regular non-symlink file",
        ));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(AuthError::InsecurePermissions(
            "secret file must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mode = meta.mode() & 0o777;
        if mode != 0o600 {
            return Err(AuthError::InsecurePermissions(
                "secret file permissions must be 0600",
            ));
        }
        // SAFETY: `geteuid` has no arguments or memory safety preconditions.
        let euid = unsafe { libc::geteuid() };
        if meta.uid() != euid {
            return Err(AuthError::InsecurePermissions(
                "secret file owner must match effective UID",
            ));
        }
    }
    let mut buf = String::new();
    file.read_to_string(&mut buf)?;
    Ok(buf)
}
