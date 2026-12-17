//! Host-side token codecs: invite tokens and their relay rules ([`invite`] on the Go `net/url` port [`gourl`]), the
//! bound invite subject and mint ids ([`subject`]), service delivery and the identity lines ([`service`],
//! [`tempweb`]) and the pairing QR writer ([`qr`]). Every rule names the Go (or contract) line it ports.

pub mod golower;
pub mod gourl;
pub mod invite;
pub mod qr;
pub mod service;
pub mod subject;
pub mod tempweb;

pub use invite::{
    InviteToken, RelayError, TokenError, relay_origin, relay_scheme, token_prefix, valid_relay_list,
};
pub use qr::{PairingQrFields, encode_pairing_qr, pairing_qr_direct, pairing_qr_version};
pub use service::{
    MemberIdentity, client_identity_line, decode_key32, decode_secret32, member_identity_line,
    pairing_identity_line, parse_answer, service_challenge_line, service_identity_line,
    service_mac, valid_id, valid_invite_id, valid_service_name,
};
pub use subject::{Subject, valid_mint_id};
pub use tempweb::{TempWebIdentity, temp_web_identity_line, valid_temp_web_origin};
