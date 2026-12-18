//! The pairing group's error mapping and input decoding (part of `pen_pairing_ffi`): typed core errors become the Go
//! bridge's JS codes with constant messages, and secrets are decoded straight into `Zeroizing` buffers.

use super::records::{invalid, shut_down};
use super::{APPLE_SIGN_IN_FAILED, MAX_PEN_SERVICE_TIMEOUT_MS, PenServiceError, codes};
use goat2_mobile_transport::pen::client::PenClientError;
use goat2_mobile_transport::pen::identity::{PenIdentity, decode_b64url};
use goat2_mobile_transport::pen::wire::close_code;
use goat2_mobile_transport::svc::login::{AccountAdmitError, AccountPhoneAdmit, LoginServiceError};
use goat2_mobile_transport::svc::pairing::PairingError;
use goat2_mobile_transport::svc::push::PushError;
use goat2_mobile_transport::svc::room::RoomError;
use std::time::Duration;
use zeroize::Zeroizing;

// ---- Error mapping (constant messages only) ----

/// A dial failure as the Go bridge's `openFailure` code and message (`go/refused.go`).
pub fn dial_failure(e: &PenClientError) -> PenServiceError {
    let open = |m: &str| PenServiceError::new(codes::OPEN, format!("{}: {m}", codes::OPEN));
    match e {
        PenClientError::Refused {
            authenticated_reason: Some(reason),
            ..
        } if reason == "unlisted" => PenServiceError::new(
            codes::REFUSED,
            "ERR_PEN_REFUSED: ERR_PEN_UNLISTED: this device is no longer listed (4401)",
        ),
        PenClientError::Refused {
            authenticated_reason: Some(reason),
            ..
        } if reason == "unregistered" => PenServiceError::new(
            codes::REFUSED,
            "ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: the machine is not registered right now (4401)",
        ),
        PenClientError::Refused { code, .. } if *code == close_code::NOT_ADMITTED => {
            PenServiceError::new(
                codes::REFUSED,
                "ERR_PEN_REFUSED: the node refused this phone (4401)",
            )
        }
        PenClientError::Refused { code, .. } => open(&format!("refused ({code})")),
        PenClientError::OverCap => PenServiceError::new(
            codes::OVER_CAP,
            "ERR_PEN_OVER_CAP: the account monthly metered relay cap is reached (4430)",
        ),
        PenClientError::Offline => open("machine offline (4404)"),
        PenClientError::Timeout => open("timed out (4408)"),
        PenClientError::RelayAuth(_) => open("relay refused the connection (4403)"),
        PenClientError::DirectFailed => open("no direct path answered"),
        PenClientError::Closed { code, .. } => open(&format!("connection closed ({code})")),
        PenClientError::Canceled => shut_down(),
        PenClientError::Backpressure
        | PenClientError::MessageTooLarge
        | PenClientError::Transport(_) => open("connection failed"),
    }
}

pub(super) fn pair_open_failure(e: PairingError) -> PenServiceError {
    match e {
        PairingError::Dial(d) => dial_failure(&d),
        PairingError::Canceled => shut_down(),
        _ => PenServiceError::new(codes::OPEN, "ERR_PEN_OPEN: the pairing stream failed"),
    }
}

pub(super) fn pair_request_failure(e: PairingError) -> PenServiceError {
    let message = match e {
        PairingError::Canceled => return shut_down(),
        PairingError::Dial(d) => return dial_failure(&d),
        PairingError::Closed => "pairing: the pairing stream is closed",
        PairingError::Timeout => "pairing: timed out",
        PairingError::InvalidMethod => "pairing: unsupported method",
        PairingError::InvalidPath => "pairing: invalid path",
        PairingError::InvalidTimeout => "pairing: invalid timeout",
        PairingError::ResponseTooLarge => "pairing: response exceeds the limit",
        PairingError::Http(_)
        | PairingError::InvalidResponse
        | PairingError::InvalidRefusal
        | PairingError::UnexpectedStatus(_) => "pairing: the pairing stream failed",
    };
    PenServiceError::new(codes::PAIR_REQUEST, message)
}

pub(super) fn login_failure(e: LoginServiceError) -> PenServiceError {
    let message = match e {
        // The transport's text can quote the OS or TLS stack: only its kind crosses.
        LoginServiceError::Transport(_) => {
            "login: the login service could not be reached".to_owned()
        }
        // Every other variant's text is constant (a status number or a closed conflict code at most).
        other => other.to_string(),
    };
    PenServiceError::new(codes::ACCOUNT_LOGIN, message)
}

pub(super) fn apple_failure() -> PenServiceError {
    PenServiceError::new(codes::APPLE_SIGN_IN, APPLE_SIGN_IN_FAILED)
}

pub(super) fn admit_failure(e: AccountAdmitError) -> PenServiceError {
    match e {
        AccountAdmitError::Dial(d) => dial_failure(&d),
        AccountAdmitError::Canceled => shut_down(),
        AccountAdmitError::Write(_) | AccountAdmitError::Read(_) => PenServiceError::new(
            codes::OPEN,
            "ERR_PEN_OPEN: account admit: the admission stream failed",
        ),
        other => PenServiceError::new(codes::OPEN, format!("{}: {other}", codes::OPEN)),
    }
}

/// The room's error texts that are constant (safe to show); anything else is reported by kind only.
pub(super) fn room_message(e: &RoomError) -> String {
    match e {
        RoomError::Socket(_) | RoomError::Https(_) | RoomError::Http(_) => {
            "account room: connection interrupted".to_owned()
        }
        RoomError::Dial(d) => dial_failure(d).message().to_owned(),
        other => other.to_string(),
    }
}

pub(super) fn room_key_failure(e: RoomError) -> PenServiceError {
    match e {
        RoomError::Dial(d) => dial_failure(&d),
        RoomError::Canceled => shut_down(),
        other => PenServiceError::new(
            codes::OPEN,
            format!("{}: {}", codes::OPEN, room_message(&other)),
        ),
    }
}

pub(super) fn room_failure(e: RoomError) -> PenServiceError {
    PenServiceError::new(codes::ACCOUNT_ROOM, room_message(&e))
}

/// An event's error text from the room core: forwarded only when it is one of the room's constant texts.
pub(super) fn safe_room_event_message(message: &str) -> String {
    const KNOWN: [&str; 12] = [
        "account room: malformed account room envelope",
        "account room: account room decryption failed",
        "account room: malformed presence payload",
        "account room: unknown presence message type",
        "account room: malformed account room challenge",
        "account room: early frame buffer limit exceeded",
        "account room: authentication timed out",
        "account room: pong timeout",
        "account room: write timed out",
        "account room: connection dropped",
        "account room: socket closed",
        "account room: account room not connected",
    ];
    if KNOWN.contains(&message) || message.starts_with("account room: websocket upgrade refused: ")
    {
        message.to_owned()
    } else {
        "account room: connection interrupted".to_owned()
    }
}

pub(super) fn push_failure(e: PushError) -> PenServiceError {
    let message = match e {
        // "push: <op> answered <status>" is what the registrar logs (the status only).
        PushError::Transport { op, .. } => format!("push: {op} failed"),
        other => other.to_string(),
    };
    PenServiceError::new(codes::PUSH, message)
}

// ---- Input decoding ----

pub(super) fn decode_key_32(
    b64: &str,
    what: &'static str,
) -> Result<Zeroizing<[u8; 32]>, PenServiceError> {
    let raw = Zeroizing::new(decode_b64url(b64.trim()).map_err(|_| invalid(what))?);
    if raw.len() != 32 {
        return Err(invalid(what));
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&raw);
    Ok(out)
}

/// The phone identity of a noise key: 32 bytes (`phoneFromNoiseKey`) or a 64-byte `sign_seed || noise_priv` secret.
pub(super) fn identity_from_key(b64: &str) -> Result<PenIdentity, PenServiceError> {
    let raw = Zeroizing::new(decode_b64url(b64.trim()).map_err(|_| invalid("noise key"))?);
    match raw.len() {
        32 => {
            let mut key = Zeroizing::new([0u8; 32]);
            key.copy_from_slice(&raw);
            PenIdentity::from_phone_noise_key(*key).map_err(|_| invalid("noise key"))
        }
        64 => PenIdentity::from_secret_64(&raw).map_err(|_| invalid("noise key")),
        _ => Err(invalid("noise key")),
    }
}

pub(super) fn timeout_of(timeout_ms: u64) -> Result<Duration, PenServiceError> {
    if (1..=MAX_PEN_SERVICE_TIMEOUT_MS).contains(&timeout_ms) {
        Ok(Duration::from_millis(timeout_ms))
    } else {
        Err(invalid("timeout (1..=120000 ms)"))
    }
}

pub(super) fn one_line(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\n') && !s.contains('\r')
}

/// A queued admission as the Go bridge's JSON (`AccountPhoneAdmitResult`; Go oracle `pen/internal/phoneoracle/admit.go`).
pub(super) fn admission_json(a: &AccountPhoneAdmit) -> String {
    serde_json::json!({
        "requestId": a.request_id,
        "code": a.code,
        "machineName": a.machine_name,
        "nodeId": a.node_id,
        "noisePub": a.noise_pub,
        "expiresAt": a.expires_at,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mobile_transport::pen::wire::close_code;

    #[test]
    fn refusal_markers_come_only_from_the_authenticated_reason() {
        let unlisted = PenClientError::Refused {
            code: close_code::NOT_ADMITTED,
            reason: "node refused: unlisted".into(),
            authenticated_reason: Some("unlisted".into()),
        };
        assert_eq!(dial_failure(&unlisted).code(), codes::REFUSED);
        assert!(
            dial_failure(&unlisted)
                .message()
                .starts_with("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: ")
        );
        let unregistered = PenClientError::Refused {
            code: close_code::NOT_ADMITTED,
            reason: "x".into(),
            authenticated_reason: Some("unregistered".into()),
        };
        assert!(
            dial_failure(&unregistered)
                .message()
                .starts_with("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: ")
        );
        // A relay's unauthenticated reason text never becomes a marker and never crosses.
        let spoofed = PenClientError::Refused {
            code: close_code::NOT_ADMITTED,
            reason: "ERR_PEN_UNLISTED: SENTINEL-relay-text".into(),
            authenticated_reason: None,
        };
        let e = dial_failure(&spoofed);
        assert_eq!(e.code(), codes::REFUSED);
        assert_eq!(
            e.message(),
            "ERR_PEN_REFUSED: the node refused this phone (4401)"
        );
        // Another authenticated reason is a plain refusal; its text does not cross.
        let other = PenClientError::Refused {
            code: close_code::NOT_ADMITTED,
            reason: "node refused: SENTINEL".into(),
            authenticated_reason: Some("SENTINEL".into()),
        };
        assert!(!dial_failure(&other).message().contains("SENTINEL"));
        // 4400 (crypto) is not a refusal (Go: only 4401).
        let crypto = PenClientError::Refused {
            code: close_code::CRYPTO,
            reason: "message 2 did not verify".into(),
            authenticated_reason: None,
        };
        assert_eq!(dial_failure(&crypto).code(), codes::OPEN);
        assert_eq!(
            dial_failure(&PenClientError::OverCap).code(),
            codes::OVER_CAP
        );
        assert!(
            dial_failure(&PenClientError::Offline)
                .message()
                .contains("(4404)")
        );
        for e in [
            PenClientError::RelayAuth("SENTINEL".into()),
            PenClientError::Transport("SENTINEL".into()),
            PenClientError::Closed {
                code: 4000,
                reason: "SENTINEL".into(),
            },
        ] {
            let mapped = dial_failure(&e);
            assert_eq!(mapped.code(), codes::OPEN);
            assert!(!mapped.message().contains("SENTINEL"), "{mapped:?}");
        }
        assert_eq!(
            dial_failure(&PenClientError::Canceled).code(),
            codes::RS_SHUT_DOWN
        );
    }

    #[test]
    fn service_errors_never_carry_peer_or_os_text() {
        let e = pair_request_failure(PairingError::Http("SENTINEL".into()));
        assert_eq!(e.code(), codes::PAIR_REQUEST);
        assert!(!e.message().contains("SENTINEL"));
        let e = login_failure(LoginServiceError::Transport(
            goat2_mobile_transport::svc::login::HttpsError::Connect("SENTINEL".into()),
        ));
        assert_eq!(e.code(), codes::ACCOUNT_LOGIN);
        assert!(!e.message().contains("SENTINEL"));
        let e = admit_failure(AccountAdmitError::Read("SENTINEL".into()));
        assert!(!e.message().contains("SENTINEL"));
        let e = room_key_failure(RoomError::Http("SENTINEL".into()));
        assert!(!e.message().contains("SENTINEL"));
        let e = room_failure(RoomError::Socket("SENTINEL".into()));
        assert_eq!(e.code(), codes::ACCOUNT_ROOM);
        assert!(!e.message().contains("SENTINEL"));
        let e = push_failure(PushError::Transport {
            op: "register",
            error: goat2_mobile_transport::svc::login::HttpsError::Tls("SENTINEL".into()),
        });
        assert_eq!(e.message(), "push: register failed");
        let e = push_failure(PushError::Answered {
            op: "register",
            status: 403,
        });
        assert_eq!(e.message(), "push: register answered 403");
        assert_eq!(
            safe_room_event_message("account room: SENTINEL"),
            "account room: connection interrupted"
        );
        assert_eq!(
            safe_room_event_message("account room: pong timeout"),
            "account room: pong timeout"
        );
    }

    #[test]
    fn an_admission_crosses_with_the_go_bridge_field_names() {
        let a = AccountPhoneAdmit {
            request_id: "req-1".into(),
            code: "123456".into(),
            machine_name: "Studio".into(),
            node_id: "n".into(),
            noise_pub: "p".into(),
            expires_at: "2026-12-18T00:00:00Z".into(),
        };
        let v: serde_json::Value = serde_json::from_str(&admission_json(&a)).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"requestId":"req-1","code":"123456","machineName":"Studio","nodeId":"n",
                "noisePub":"p","expiresAt":"2026-12-18T00:00:00Z"})
        );
    }
}
