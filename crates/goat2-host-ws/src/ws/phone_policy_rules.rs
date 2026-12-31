//! What a policy is, how it is checked against what a pairing holds, and the policy of the Vault commands.

use goat2_contracts::ClientFrame;

use super::phone_frame_policy;

/// Scope/policy requirement for one [ClientFrame] on a Pen phone/device WebSocket connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneFramePolicy {
    /// Connection-level protocol control (`pong`, `unsubscribe`) allowed for any live pairing.
    SessionControl,
    /// Requires this GOAT 1 scope (`AuthEnvironmentScope`) in the pairing record's scopes.
    Scope(&'static str),
    /// Requires every listed scope.
    Scopes(&'static [&'static str]),
    /// Requires an owner-lineage pairing (`PhoneTrustLevel::Owner`: a phone on this host's phone
    /// list or verified against the mesh's bound account) holding every listed scope. A temporary
    /// web session never passes, whatever scopes it holds.
    OwnerScopes(&'static [&'static str]),
    /// Strictly local-UI-only by explicit product or security decision (never allowed over Pen).
    LocalUiOnly,
}

/// Whether a phone needs owner trust for this frame, on top of its scopes: a chat approval, and the click that approves
/// a change to GOAT itself.
pub(in crate::ws) fn needs_owner_trust(frame: &ClientFrame) -> bool {
    match frame {
        ClientFrame::SendChatApproval { .. } => true,
        ClientFrame::ResolveRequest { request_id, .. } => {
            goat2_contracts::is_control_approval(request_id)
        }
        _ => false,
    }
}

/// The commands that show a value, open the Vault or are about a page of this computer stay here. The rest is for the
/// owner's own phone. A browser that is only signed in to the account has owner trust as well, so
/// PhoneSession::frame_allowed refuses it.
pub(super) fn vault_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        ClientFrame::VaultTotpCode { .. }
        | ClientFrame::HoldComposerSecret { .. }
        | ClientFrame::ScrubThreadSecret { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
        }
        ClientFrame::LockVault { .. }
        | ClientFrame::UpdateSecretMetadata { .. }
        | ClientFrame::CreateVaultItem { .. }
        | ClientFrame::ChangeVaultPassword { .. }
        | ClientFrame::ListVaultAudit { .. } => PhoneFramePolicy::OwnerScopes(&["settings:write"]),
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}

/// Checks whether `frame` is authorized for an owner-paired Pen session holding `scopes`.
pub fn phone_frame_allowed_for_scopes<S: AsRef<str>>(frame: &ClientFrame, scopes: &[S]) -> bool {
    phone_frame_allowed_for_grant(frame, goat2_contracts::PhoneTrustLevel::Owner, scopes)
}

/// Checks whether `frame` is authorized for a paired Pen session with this live trust level and
/// `scopes` (the pairing's current grant).
pub fn phone_frame_allowed_for_grant<S: AsRef<str>>(
    frame: &ClientFrame,
    trust: goat2_contracts::PhoneTrustLevel,
    scopes: &[S],
) -> bool {
    let holds_all = |required: &[&str]| {
        required
            .iter()
            .all(|scope| scopes.iter().any(|s| s.as_ref() == *scope))
    };
    match phone_frame_policy(frame) {
        PhoneFramePolicy::SessionControl => true,
        PhoneFramePolicy::Scope(required) => scopes.iter().any(|s| s.as_ref() == required),
        PhoneFramePolicy::Scopes(required) => holds_all(required),
        PhoneFramePolicy::OwnerScopes(required) => {
            trust == goat2_contracts::PhoneTrustLevel::Owner && holds_all(required)
        }
        PhoneFramePolicy::LocalUiOnly => false,
    }
}

/// Checks whether `frame` is authorized for a standard owner-paired Pen session
/// (`AUTH_STANDARD_CLIENT_SCOPES`).
pub fn phone_frame_allowed(frame: &ClientFrame) -> bool {
    phone_frame_allowed_for_scopes(frame, goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_vault_command_has_its_policy() {
        let operate = PhoneFramePolicy::OwnerScopes(&["orchestration:operate"]);
        let settings = PhoneFramePolicy::OwnerScopes(&["settings:write"]);
        for (kind, policy) in [
            ("reveal_secret_field", PhoneFramePolicy::LocalUiOnly),
            ("unlock_vault", PhoneFramePolicy::LocalUiOnly),
            ("vault_totp_code", operate),
            ("hold_composer_secret", operate),
            ("scrub_thread_secret", operate),
            ("lock_vault", settings),
            ("update_secret_metadata", settings),
            ("list_vault_audit", settings),
            ("create_vault_item", settings),
            ("change_vault_password", settings),
            ("save_vault_login", PhoneFramePolicy::LocalUiOnly),
            ("check_vault_login", PhoneFramePolicy::LocalUiOnly),
        ] {
            let frame = serde_json::json!({"type": kind, "reqId": "r", "clientRequestId": "c", "id": "s",
                "field": "password", "patch": {}, "threadId": "t", "value": "v", "password": "p", "replace": false,
                "login": {"origin": "https://a.example", "username": "u", "password": "p"},
                "item": {"name": "n", "content": {"type": "api_key", "value": "v"}}});
            let frame: ClientFrame = serde_json::from_value(frame).unwrap();
            assert_eq!(
                (frame.is_vault(), phone_frame_policy(&frame)),
                (true, policy),
                "{kind}"
            );
        }
    }
}
