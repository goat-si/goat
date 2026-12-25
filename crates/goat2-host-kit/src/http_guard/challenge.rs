//! The runtime challenge of layer 4: single-use, short-lived proofs bound to the token, method and path.

use super::*;

/// JSON payload returned by `POST /mcp/runtime-challenge`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeChallenge {
    pub challenge_id: String,
    pub nonce: String,
    pub algorithm: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub ttl_ms: u64,
}

/// Why an `/mcp` runtime challenge verification failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeError {
    MissingChallengeId,
    MissingChallengeMac,
    DuplicateChallengeHeader,
    MalformedHeader,
    UnknownChallenge,
    ExpiredChallenge,
    TokenMismatch,
    InvalidMac,
}

impl ChallengeError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::MissingChallengeId => "missing_challenge_id",
            Self::MissingChallengeMac => "missing_challenge_mac",
            Self::DuplicateChallengeHeader => "duplicate_challenge_header",
            Self::MalformedHeader => "malformed_challenge_header",
            Self::UnknownChallenge => "unknown_or_replayed_challenge",
            Self::ExpiredChallenge => "expired_challenge",
            Self::TokenMismatch => "challenge_token_mismatch",
            Self::InvalidMac => "invalid_challenge_mac",
        }
    }

    pub fn into_response(self) -> Response {
        guard_error_response(
            StatusCode::UNAUTHORIZED,
            "invalid_runtime_challenge",
            self.reason(),
        )
    }
}

/// Failure returned by [`McpChallengeStore::precheck_headers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengePrecheckError {
    Required,
    Invalid(ChallengeError),
}

impl ChallengePrecheckError {
    pub fn into_response(self) -> Response {
        match self {
            Self::Required => challenge_required_response(),
            Self::Invalid(err) => err.into_response(),
        }
    }
}

/// Response returned when strict mode is enabled and `/mcp` received no challenge headers.
pub fn challenge_required_response() -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({
            "error": "runtime_challenge_required",
            "reason": "runtime_challenge_required",
            "challengeEndpoint": MCP_RUNTIME_CHALLENGE_PATH,
            "algorithm": CHALLENGE_ALGORITHM,
        })),
    )
        .into_response();
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static(HEADER_CHALLENGE_REQUIRED),
        HeaderValue::from_static(CHALLENGE_ALGORITHM),
    );
    response
}

struct StoredChallenge {
    nonce: String,
    token_fingerprint: [u8; 32],
    issued_at: Instant,
    expires_at: Instant,
}

/// In-memory store for single-use, short-lived `/mcp/runtime-challenge` entries.
///
/// Raw caller tokens are never stored; each challenge records only an ephemeral-keyed HMAC
/// fingerprint of the bearer token that requested it.
pub struct McpChallengeStore {
    server_key: [u8; 32],
    ttl: Duration,
    max_entries: usize,
    entries: Mutex<HashMap<String, StoredChallenge>>,
}

impl std::fmt::Debug for McpChallengeStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpChallengeStore")
            .field("ttl", &self.ttl)
            .field("max_entries", &self.max_entries)
            .finish_non_exhaustive()
    }
}

impl Default for McpChallengeStore {
    fn default() -> Self {
        Self::new()
    }
}

impl McpChallengeStore {
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_CHALLENGE_TTL, MAX_PENDING_CHALLENGES)
    }

    pub fn with_limits(ttl: Duration, max_entries: usize) -> Self {
        let mut server_key = [0u8; 32];
        rand::rng().fill_bytes(&mut server_key);
        Self {
            server_key,
            ttl,
            max_entries: max_entries.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn fingerprint(&self, token: &str) -> [u8; 32] {
        let mut mac =
            HmacSha256::new_from_slice(&self.server_key).expect("HMAC accepts 32-byte key");
        mac.update(token.as_bytes());
        mac.finalize().into_bytes().into()
    }

    /// Mint a fresh single-use runtime challenge bound to `token`.
    pub fn issue(&self, token: &str) -> RuntimeChallenge {
        let now = Instant::now();
        let expires_at = now + self.ttl;
        let issued_at_ms = now_unix_ms();
        let ttl_ms = u64::try_from(self.ttl.as_millis()).unwrap_or(u64::MAX);
        let expires_at_ms = issued_at_ms.saturating_add(ttl_ms);

        let challenge_id = random_hex(16);
        let nonce = random_hex(32);
        let token_fingerprint = self.fingerprint(token);

        let mut entries = self.entries.lock().expect("mcp challenges");
        entries.retain(|_, entry| entry.expires_at > now);
        while entries.len() >= self.max_entries {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.issued_at)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            entries.remove(&oldest);
        }
        entries.insert(
            challenge_id.clone(),
            StoredChallenge {
                nonce: nonce.clone(),
                token_fingerprint,
                issued_at: now,
                expires_at,
            },
        );
        drop(entries);

        RuntimeChallenge {
            challenge_id,
            nonce,
            algorithm: CHALLENGE_ALGORITHM.to_owned(),
            issued_at_ms,
            expires_at_ms,
            ttl_ms,
        }
    }

    /// Consume and verify a runtime challenge proof in constant time.
    ///
    /// Atomically removes the challenge entry before checking expiry, token binding, and MAC so
    /// neither replay nor repeated guessing against one challenge is possible.
    pub fn verify(
        &self,
        challenge_id: &str,
        presented_mac_hex: &str,
        token: &str,
        method: &str,
        path: &str,
    ) -> Result<(), ChallengeError> {
        if challenge_id.is_empty()
            || challenge_id.len() > 128
            || !challenge_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ChallengeError::MalformedHeader);
        }
        let presented_mac =
            decode_hex_32(presented_mac_hex).ok_or(ChallengeError::MalformedHeader)?;

        // Single-use atomic remove: prevents concurrent replay and online oracle retries.
        let entry = {
            let mut entries = self.entries.lock().expect("mcp challenges");
            entries.remove(challenge_id)
        };
        let Some(entry) = entry else {
            return Err(ChallengeError::UnknownChallenge);
        };

        if Instant::now() > entry.expires_at {
            return Err(ChallengeError::ExpiredChallenge);
        }

        // Verify caller bearer token matches the token that requested this challenge.
        let mut fp_mac =
            HmacSha256::new_from_slice(&self.server_key).expect("HMAC accepts 32-byte key");
        fp_mac.update(token.as_bytes());
        if fp_mac.verify_slice(&entry.token_fingerprint).is_err() {
            return Err(ChallengeError::TokenMismatch);
        }

        // Verify HMAC-SHA256(token, canonical_message) in constant time.
        let mut proof_mac =
            HmacSha256::new_from_slice(token.as_bytes()).map_err(|_| ChallengeError::InvalidMac)?;
        update_challenge_message(&mut proof_mac, challenge_id, &entry.nonce, method, path);
        proof_mac
            .verify_slice(&presented_mac)
            .map_err(|_| ChallengeError::InvalidMac)
    }

    /// Inspect `/mcp` request headers and verify a runtime challenge when present or required.
    ///
    /// - Neither header present + `!require_challenge`: returns `Ok(())` (non-breaking for
    ///   existing local MCP clients).
    /// - Neither header present + `require_challenge`: returns `Err(ChallengePrecheckError::Required)`.
    /// - Either header present: enforces strict single-use HMAC verification fail-closed.
    pub fn precheck_headers(
        &self,
        headers: &HeaderMap,
        token: &str,
        method: &Method,
        path: &str,
        require_challenge: bool,
    ) -> Result<(), ChallengePrecheckError> {
        let id_name = HeaderName::from_static(HEADER_CHALLENGE_ID);
        let mac_name = HeaderName::from_static(HEADER_CHALLENGE_MAC);

        let id_count = headers.get_all(&id_name).iter().count();
        let mac_count = headers.get_all(&mac_name).iter().count();
        if id_count > 1 || mac_count > 1 {
            return Err(ChallengePrecheckError::Invalid(
                ChallengeError::DuplicateChallengeHeader,
            ));
        }
        if id_count == 0 && mac_count == 0 {
            return if require_challenge {
                Err(ChallengePrecheckError::Required)
            } else {
                Ok(())
            };
        }
        let id = headers
            .get(&id_name)
            .ok_or(ChallengePrecheckError::Invalid(
                ChallengeError::MissingChallengeId,
            ))?
            .to_str()
            .map_err(|_| ChallengePrecheckError::Invalid(ChallengeError::MalformedHeader))?
            .trim();
        let mac_hex = headers
            .get(&mac_name)
            .ok_or(ChallengePrecheckError::Invalid(
                ChallengeError::MissingChallengeMac,
            ))?
            .to_str()
            .map_err(|_| ChallengePrecheckError::Invalid(ChallengeError::MalformedHeader))?
            .trim();

        self.verify(id, mac_hex, token, method.as_str(), path)
            .map_err(ChallengePrecheckError::Invalid)
    }
}

/// Compute the lowercase hex HMAC-SHA256 proof for an `/mcp/runtime-challenge` response.
pub fn compute_runtime_challenge_mac(
    token: &str,
    challenge_id: &str,
    nonce: &str,
    method: &str,
    path: &str,
) -> String {
    let mut mac = HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC accepts any key");
    update_challenge_message(&mut mac, challenge_id, nonce, method, path);
    encode_hex(&mac.finalize().into_bytes())
}

fn update_challenge_message(
    mac: &mut HmacSha256,
    challenge_id: &str,
    nonce: &str,
    method: &str,
    path: &str,
) {
    mac.update(CHALLENGE_DOMAIN.as_bytes());
    mac.update(b"\n");
    mac.update(challenge_id.as_bytes());
    mac.update(b"\n");
    mac.update(nonce.as_bytes());
    mac.update(b"\n");
    mac.update(method.to_ascii_uppercase().as_bytes());
    mac.update(b"\n");
    mac.update(path.as_bytes());
}

fn random_hex(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    rand::rng().fill_bytes(&mut bytes);
    encode_hex(&bytes)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in bytes.chunks_exact(2).enumerate() {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
