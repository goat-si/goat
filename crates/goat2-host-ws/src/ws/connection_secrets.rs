//! Which connection may send a command about secrets, and where the command goes. The sender is what the connection
//! authenticated and never what a frame says.

use goat2_contracts::{ClientFrame, HostFrame};

use crate::api::{CommandReply, Reason, SealedSender, WsHost, command_error};

pub(super) enum SecretRoute {
    Refused(&'static str),
    Sealed(SealedSender),
    Vault(SealedSender),
}

/// None for a command that takes the ordinary way.
pub(super) fn route(frame: &ClientFrame, sender: &SealedSender) -> Option<SecretRoute> {
    let own_device = sender.may_pick_saved_item();
    match frame {
        ClientFrame::AnswerSecretRequest { answer, .. }
            if !own_device && answer.picks_saved_item() =>
        {
            Some(SecretRoute::Refused(
                "a saved item can only be chosen in GOAT on this computer or on your own phone",
            ))
        }
        ClientFrame::OpenSecretIntake { .. }
        | ClientFrame::AnswerSecretEnvelope { .. }
        | ClientFrame::RemoteVault { .. } => Some(SecretRoute::Sealed(sender.clone())),
        frame if frame.is_local_window_vault() => Some(match sender {
            SealedSender::LocalWindow => SecretRoute::Sealed(SealedSender::LocalWindow),
            _ => SecretRoute::Refused("open GOAT on this computer to do this"),
        }),
        frame if frame.is_vault() => Some(if own_device {
            SecretRoute::Vault(sender.clone())
        } else {
            SecretRoute::Refused("open GOAT on this computer or on your own phone to do this")
        }),
        _ => None,
    }
}

pub(super) async fn serve(
    host: &dyn WsHost,
    route: SecretRoute,
    frame: ClientFrame,
) -> CommandReply {
    match route {
        SecretRoute::Refused(why) => Err(command_error(Reason::NotAllowed, why)),
        SecretRoute::Sealed(sender) => host.sealed_secret_command(sender, frame).await,
        SecretRoute::Vault(sender) => host.vault_command(sender, frame).await,
    }
}

/// A test can bring up a 1Password prompt, so this is for the person's own devices, also when it is about another machine.
pub(super) fn provider_refusal(frame: &ClientFrame, own_device: bool) -> Option<HostFrame> {
    let ClientFrame::SecretProviders { req_id, .. } = frame else {
        return None;
    };
    (!own_device).then(|| {
        let error = command_error(
            Reason::NotAllowed,
            "open GOAT on this computer or a paired phone to change its accounts",
        );
        HostFrame::command_err(req_id.clone(), error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_connection_reaches_the_vault() {
        let sent = |kind: &str, sender: &SealedSender| {
            let frame = format!(
                r#"{{"type":"{kind}","reqId":"r","clientRequestId":"c","id":"s","field":"password"}}"#
            );
            match route(&serde_json::from_str(&frame).unwrap(), sender).unwrap() {
                SecretRoute::Refused(_) => "refused",
                SecretRoute::Sealed(_) => "sealed",
                SecretRoute::Vault(_) => "vault",
            }
        };
        let (id, noise_pub) = ("p".into(), "n".into());
        for (sender, reveal, code) in [
            (SealedSender::LocalWindow, "sealed", "vault"),
            (SealedSender::Phone { id, noise_pub }, "refused", "vault"),
            (SealedSender::WebSession, "refused", "refused"),
            (SealedSender::Browser, "refused", "refused"),
            (SealedSender::AccountBrowser, "refused", "refused"),
        ] {
            assert_eq!(sent("reveal_secret_field", &sender), reveal, "{sender:?}");
            assert_eq!(sent("unlock_vault", &sender), reveal, "{sender:?}");
            for kind in ["vault_totp_code", "lock_vault", "list_vault_audit"] {
                assert_eq!(sent(kind, &sender), code, "{kind} {sender:?}");
            }
        }
    }
}
