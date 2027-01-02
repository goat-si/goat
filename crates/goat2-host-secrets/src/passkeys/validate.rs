//! WebAuthn request and response validation: relying-party, origin and payload bounds.

use super::*;

/// Validate a [`PasskeyAssertionRequest`] before invoking any platform bridge.
// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub fn validate_assertion_request(request: &PasskeyAssertionRequest) -> Result<(), PasskeyError> {
    validate_rp_id(&request.rp_id)?;
    validate_origin_and_policy(&request.origin, &request.rp_id)?;
    validate_b64url_bounds(
        &request.challenge_b64url,
        MIN_CHALLENGE_BYTES,
        MAX_CHALLENGE_BYTES,
        "challenge_b64url must be valid unpadded base64url decoding to 16..=1024 bytes",
    )?;
    validate_timeout(request.timeout_ms)?;

    if request.allow_credential_ids_b64url.len() > MAX_ALLOW_CREDENTIALS {
        return Err(PasskeyError::InvalidRequest {
            reason: "allow_credential_ids_b64url exceeds maximum of 64 entries",
        });
    }
    for credential_id in &request.allow_credential_ids_b64url {
        validate_b64url_bounds(
            credential_id,
            1,
            MAX_CREDENTIAL_ID_BYTES,
            "allow_credential_ids_b64url entries must be valid unpadded base64url decoding to 1..=1024 bytes",
        )?;
    }

    Ok(())
}

/// Validate a [`PasskeyRegistrationRequest`] before invoking any platform bridge.
// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub fn validate_registration_request(
    request: &PasskeyRegistrationRequest,
) -> Result<(), PasskeyError> {
    validate_rp_id(&request.rp_id)?;
    validate_origin_and_policy(&request.origin, &request.rp_id)?;
    validate_b64url_bounds(
        &request.challenge_b64url,
        MIN_CHALLENGE_BYTES,
        MAX_CHALLENGE_BYTES,
        "challenge_b64url must be valid unpadded base64url decoding to 16..=1024 bytes",
    )?;
    validate_timeout(request.timeout_ms)?;
    validate_text_field(
        &request.rp_name,
        "rp_name must be non-empty and at most 256 UTF-16 units",
    )?;
    validate_text_field(
        &request.user_name,
        "user_name must be non-empty and at most 256 UTF-16 units",
    )?;
    validate_text_field(
        &request.user_display_name,
        "user_display_name must be non-empty and at most 256 UTF-16 units",
    )?;
    validate_b64url_bounds(
        &request.user_id_b64url,
        1,
        MAX_USER_ID_BYTES,
        "user_id_b64url must be valid unpadded base64url decoding to 1..=64 bytes",
    )?;

    Ok(())
}

/// Validate a [`PasskeyAssertionResponse`] returned by a platform bridge.
// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub fn validate_assertion_response(
    response: &PasskeyAssertionResponse,
) -> Result<(), PasskeyError> {
    validate_response_b64url(&response.credential_id_b64url, MAX_CREDENTIAL_ID_BYTES)?;
    validate_response_b64url(&response.client_data_json_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    validate_response_b64url(&response.authenticator_data_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    validate_response_b64url(&response.signature_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    if let Some(ref user_handle) = response.user_handle_b64url {
        validate_response_b64url(user_handle, MAX_USER_ID_BYTES)?;
    }
    Ok(())
}

/// Validate a [`PasskeyRegistrationResponse`] returned by a platform bridge.
// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub fn validate_registration_response(
    response: &PasskeyRegistrationResponse,
) -> Result<(), PasskeyError> {
    validate_response_b64url(&response.credential_id_b64url, MAX_CREDENTIAL_ID_BYTES)?;
    validate_response_b64url(&response.client_data_json_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    validate_response_b64url(&response.attestation_object_b64url, MAX_RESPONSE_BLOB_BYTES)?;
    Ok(())
}

// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub(super) fn validate_response_b64url(
    encoded: &str,
    max_bytes: usize,
) -> Result<(), PasskeyError> {
    if encoded.is_empty() {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    if decoded.is_empty() || decoded.len() > max_bytes {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    Ok(())
}

/// Validate a WebAuthn Relying Party Identifier (`rp_id`) against hostname, IP, localhost, and PSL rules.
// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub fn validate_rp_id(rp_id: &str) -> Result<(), PasskeyError> {
    if rp_id.is_empty() || rp_id.len() > 253 {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must be a non-empty hostname of at most 253 bytes",
        });
    }
    if rp_id.starts_with('.') || rp_id.ends_with('.') {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not start or end with a dot",
        });
    }
    if !rp_id
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.'))
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must contain only lowercase ASCII hostname characters",
        });
    }
    if rp_id.parse::<IpAddr>().is_ok() {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be an IP address",
        });
    }

    if rp_id == "localhost" {
        return Ok(());
    }
    if rp_id.ends_with(".localhost") {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be a localhost subdomain",
        });
    }

    let labels: Vec<&str> = rp_id.split('.').collect();
    if labels.len() < 2 {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must include at least one dot",
        });
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err(PasskeyError::InvalidRequest {
                reason: "rp_id contains an invalid hostname label",
            });
        }
    }
    let Some(tld) = labels.last() else {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must include a valid top-level domain",
        });
    };
    if !tld.bytes().any(|b| b.is_ascii_alphabetic()) {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be a numeric IP address",
        });
    }

    if super::super::public_suffix::is_public_suffix(rp_id) {
        return Err(PasskeyError::InvalidRequest {
            reason: "rp_id must not be a public suffix",
        });
    }

    Ok(())
}

// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub(super) fn validate_origin_and_policy(origin: &str, rp_id: &str) -> Result<(), PasskeyError> {
    if origin.is_empty() || origin.trim() != origin {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must be a non-empty trimmed https URL",
        });
    }

    if origin.contains(['?', '#', '\\']) {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must contain only scheme, host, and optional port",
        });
    }
    let after_scheme = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .ok_or(PasskeyError::InvalidRequest {
            reason: "origin must use http or https",
        })?;
    if after_scheme
        .find('/')
        .is_some_and(|index| index != after_scheme.len() - 1)
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must contain only scheme, host, and optional port",
        });
    }
    let url = Url::parse(origin).map_err(|_| PasskeyError::InvalidRequest {
        reason: "origin must be a valid URL",
    })?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (url.path() != "/" && !url.path().is_empty())
        || url.port() == Some(0)
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin must contain only scheme, host, and optional port",
        });
    }

    let Some(Host::Domain(domain)) = url.host() else {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin host must be a domain name",
        });
    };
    let origin_host = domain.to_ascii_lowercase();
    if origin_host.is_empty()
        || origin_host.ends_with('.')
        || origin_host.ends_with(".localhost")
        || origin_host.parse::<IpAddr>().is_ok()
        || (url.scheme() == "http" && origin_host != "localhost")
    {
        return Err(PasskeyError::InvalidRequest {
            reason: "origin host must be a canonical domain without trailing dots",
        });
    }

    let matches_rp = origin_host == rp_id
        || (rp_id != "localhost"
            && origin_host.len() > rp_id.len()
            && origin_host.ends_with(rp_id)
            && origin_host.as_bytes()[origin_host.len() - rp_id.len() - 1] == b'.');
    if !matches_rp {
        return Err(PasskeyError::OriginRpIdMismatch);
    }

    if let HostAccessDecision::Blocked(signal) =
        evaluate_url(origin, BlockedActionKind::PasskeyAssertion)
    {
        return Err(PasskeyError::BlockedOrigin { signal });
    }

    if let HostAccessDecision::Blocked(signal) = evaluate_passkey_rp_id(rp_id) {
        return Err(PasskeyError::BlockedOrigin { signal });
    }

    Ok(())
}

// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub(super) fn validate_b64url_bounds(
    encoded: &str,
    min_bytes: usize,
    max_bytes: usize,
    reason: &'static str,
) -> Result<(), PasskeyError> {
    let decoded = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| PasskeyError::InvalidRequest { reason })?;
    if !(min_bytes..=max_bytes).contains(&decoded.len()) {
        return Err(PasskeyError::InvalidRequest { reason });
    }
    Ok(())
}

// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub(super) fn validate_timeout(timeout_ms: u32) -> Result<(), PasskeyError> {
    if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(PasskeyError::InvalidRequest {
            reason: "timeout_ms must be between 5000 and 300000",
        });
    }
    Ok(())
}

// discipline-allow: suppression-reason moved unchanged from passkeys.rs; PasskeyError is the shared error type.
#[allow(clippy::result_large_err)]
pub(super) fn validate_text_field(value: &str, reason: &'static str) -> Result<(), PasskeyError> {
    if value.trim().is_empty() || value.encode_utf16().count() > MAX_TEXT_UTF16_UNITS {
        return Err(PasskeyError::InvalidRequest { reason });
    }
    Ok(())
}
