//! The closed set of sessions a phone opens to a node (contract "Sessions", "Service clients", "Service
//! invites", "Direct listener" addresses, and the account phone admission of `pen/internal/phoneoracle/admit.go`).
//!
//! Every phone dial names one [`PenSession`]; [`PenSession::spec`] turns it into the handshake kind, the
//! optional PSK, the message 1 payload and the relay channel, so no caller assembles those by hand.

use crate::pen::noise::{
    KIND_ACCOUNT, KIND_JOIN, KIND_SESSION, NoiseError, SessionPayload, service_invite_id,
    service_psk,
};
use crate::pen::wire::{ChannelTag, is_control_stream};
use zeroize::Zeroizing;

/// The stream of an account phone admission (`pen/internal/phoneoracle/admit.go` `AccountPhoneStream`).
pub const STREAM_ACCOUNT_PHONE: &str = "account-phone";
/// The stream of a direct-address request (contract "Direct listener", direct addresses).
pub const STREAM_ADDRS: &str = "addrs";

/// One phone session to a node. The set is closed: a new kind of session is a new variant here.
#[derive(Clone)]
pub enum PenSession {
    /// A listed client calling a registered service: kind `0x01`, `{"v":1,"stream":"service","name":..}`,
    /// plus `"refusal":1` when the phone asks the node to explain a refusal (contract v1.8).
    Listed { service: String, ask_refusal: bool },
    /// A service invite pairing: kind `0x03` (`Noise_IKpsk2`) with the PSK and invite id derived from the
    /// invite secret, `{"v":1,"stream":"service-pair","invite":..,"name":..}`.
    ServicePair {
        service: String,
        invite_secret: Zeroizing<[u8; 32]>,
    },
    /// An account phone admission: kind `0x04`, `{"v":1,"stream":"account-phone","name":<label>}`. After the
    /// key confirmation the phone sends one raw `phone-admit` record ([`crate::pen::account`]).
    Account { device_label: String },
    /// A direct-address request: kind `0x01`, `{"v":1,"stream":"addrs"}`.
    Addrs,
}

impl std::fmt::Debug for PenSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Listed {
                service,
                ask_refusal,
            } => f
                .debug_struct("Listed")
                .field("service", service)
                .field("ask_refusal", ask_refusal)
                .finish(),
            Self::ServicePair { service, .. } => f
                .debug_struct("ServicePair")
                .field("service", service)
                .finish_non_exhaustive(),
            Self::Account { device_label } => f
                .debug_struct("Account")
                .field("device_label", device_label)
                .finish(),
            Self::Addrs => f.write_str("Addrs"),
        }
    }
}

/// What a dial of one [`PenSession`] sends: the handshake kind, the PSK (kind `0x03` only), the message 1
/// payload (before the PQ and rekey offers the handshake adds) and whether the relay socket is a control one.
pub struct SessionSpec {
    pub kind: u8,
    pub psk: Option<Zeroizing<[u8; 32]>>,
    pub payload: SessionPayload,
    pub control: bool,
}

impl PenSession {
    /// The handshake this session runs with node `node_id` (Noise key `node_noise_pub`) on `channel`.
    pub fn spec(
        &self,
        channel: ChannelTag,
        node_id: &str,
        node_noise_pub: &[u8; 32],
    ) -> Result<SessionSpec, NoiseError> {
        let (kind, psk, payload) = match self {
            Self::Listed {
                service,
                ask_refusal,
            } => (
                KIND_SESSION,
                None,
                SessionPayload::service(service.clone(), *ask_refusal),
            ),
            Self::ServicePair {
                service,
                invite_secret,
            } => {
                let invite = service_invite_id(channel, invite_secret.as_ref());
                let psk = service_psk(
                    channel,
                    invite_secret.as_ref(),
                    node_id,
                    node_noise_pub,
                    service,
                );
                (
                    KIND_JOIN,
                    Some(psk),
                    SessionPayload::service_pair(invite, service.clone()),
                )
            }
            Self::Account { device_label } => (
                KIND_ACCOUNT,
                None,
                SessionPayload {
                    name: Some(device_label.clone()),
                    ..bare_payload(STREAM_ACCOUNT_PHONE)
                },
            ),
            Self::Addrs => (KIND_SESSION, None, bare_payload(STREAM_ADDRS)),
        };
        let control = is_control_stream(&payload.stream, payload.name.as_deref().unwrap_or(""));
        Ok(SessionSpec {
            kind,
            psk,
            payload,
            control,
        })
    }

    /// Whether the node may answer this session with an authenticated explained refusal.
    pub fn asks_refusal(&self) -> bool {
        matches!(
            self,
            Self::Listed {
                ask_refusal: true,
                ..
            }
        )
    }
}

fn bare_payload(stream: &str) -> SessionPayload {
    SessionPayload {
        v: 1,
        stream: stream.into(),
        port: None,
        invite: None,
        name: None,
        refusal: None,
        assertion: None,
        temp_web_grant: None,
        pq: None,
        rekey: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pen::noise::encode_payload_line;

    const NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn line(spec: &SessionSpec) -> String {
        String::from_utf8(encode_payload_line(&spec.payload).expect("encode")).expect("utf8")
    }

    #[test]
    fn each_session_kind_has_its_own_handshake() {
        let key = [7u8; 32];
        let listed = PenSession::Listed {
            service: "goat2".into(),
            ask_refusal: true,
        }
        .spec(ChannelTag::Release, NODE, &key)
        .expect("listed");
        assert_eq!(listed.kind, KIND_SESSION);
        assert!(listed.psk.is_none());
        assert!(listed.control);
        assert_eq!(
            line(&listed),
            "{\"v\":1,\"stream\":\"service\",\"name\":\"goat2\",\"refusal\":1}\n"
        );

        let pair = PenSession::ServicePair {
            service: "goat2".into(),
            invite_secret: Zeroizing::new([9u8; 32]),
        }
        .spec(ChannelTag::Release, NODE, &key)
        .expect("pair");
        assert_eq!(pair.kind, KIND_JOIN);
        assert!(pair.psk.is_some());
        assert!(pair.control);
        assert_eq!(pair.payload.stream, "service-pair");

        let account = PenSession::Account {
            device_label: "Phone".into(),
        }
        .spec(ChannelTag::Release, NODE, &key)
        .expect("account");
        assert_eq!(account.kind, KIND_ACCOUNT);
        assert!(account.control);
        assert_eq!(
            line(&account),
            "{\"v\":1,\"stream\":\"account-phone\",\"name\":\"Phone\"}\n"
        );

        let addrs = PenSession::Addrs
            .spec(ChannelTag::Release, NODE, &key)
            .expect("addrs");
        assert_eq!(addrs.kind, KIND_SESSION);
        assert!(addrs.control);
        assert_eq!(line(&addrs), "{\"v\":1,\"stream\":\"addrs\"}\n");
    }

    #[test]
    fn only_a_listed_session_asks_for_an_explained_refusal() {
        assert!(
            PenSession::Listed {
                service: "goat2".into(),
                ask_refusal: true
            }
            .asks_refusal()
        );
        assert!(
            !PenSession::Listed {
                service: "goat2".into(),
                ask_refusal: false
            }
            .asks_refusal()
        );
        assert!(!PenSession::Addrs.asks_refusal());
        assert!(
            !PenSession::Account {
                device_label: "Phone".into()
            }
            .asks_refusal()
        );
    }

    #[test]
    fn a_service_pair_debug_never_prints_the_secret() {
        let s = PenSession::ServicePair {
            service: "goat2".into(),
            invite_secret: Zeroizing::new([0xAB; 32]),
        };
        let printed = format!("{s:?}");
        assert!(
            !printed.contains("171") && !printed.to_lowercase().contains("ab, "),
            "{printed}"
        );
    }
}
