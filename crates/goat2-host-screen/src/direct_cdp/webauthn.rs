//! Headless virtual WebAuthn authenticator setup.
//!
//! Installs a CTAP2 internal virtual authenticator with `isUserVerified: false` and
//! `automaticPresenceSimulation: true` before headless session navigation so WebAuthn / passkey
//! sheets fail fast (~20 ms `NotAllowedError`) instead of hanging indefinitely.

use super::transport::{CdpError, CdpTarget, CdpTransport};
use serde_json::{Value, json};
use tokio::time::Instant;

/// Parameters for `WebAuthn.addVirtualAuthenticator` on headless sessions.
pub(crate) fn virtual_authenticator_params() -> Value {
    json!({
        "options": {
            "protocol": "ctap2",
            "transport": "internal",
            "hasResidentKey": true,
            "hasUserVerification": true,
            "isUserVerified": false,
            "automaticPresenceSimulation": true,
        }
    })
}

/// Enables `WebAuthn` with UI disabled and adds a non-verified virtual authenticator so passkey
/// prompts reject immediately instead of blocking headless runs.
///
/// Protocol-level unsupported errors (`CdpError::Protocol`) return `Ok(None)` so older shells or
/// minimal test transports keep working; transport/timeout failures propagate.
pub(crate) async fn install_headless_virtual_authenticator(
    transport: &dyn CdpTransport,
    target: &CdpTarget,
    deadline: Instant,
) -> Result<Option<String>, CdpError> {
    match transport
        .call(
            target,
            "WebAuthn.enable",
            json!({"enableUI": false}),
            deadline,
        )
        .await
    {
        Ok(_) => {}
        Err(CdpError::Protocol { .. }) => return Ok(None),
        Err(err) => return Err(err),
    }

    match transport
        .call(
            target,
            "WebAuthn.addVirtualAuthenticator",
            virtual_authenticator_params(),
            deadline,
        )
        .await
    {
        Ok(res) => Ok(res
            .get("authenticatorId")
            .and_then(Value::as_str)
            .map(str::to_owned)),
        Err(CdpError::Protocol { .. }) => Ok(None),
        Err(err) => Err(err),
    }
}
