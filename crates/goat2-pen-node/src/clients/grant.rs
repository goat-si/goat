//! The temporary web grant a phone signs for a browser (`TempWebGrantV1`): its canonical transcript and the signature
//! check against the phone key the goat2 registration pinned, and the grant's fixed bounds.
//!
//! Owner: lane P2-H (phones and browsers). Ports `TempWebGrantV1Transcript` and `VerifyTempWebGrantV1Signature`
//! (`pen/internal/login/qr_transcript.go:165-244`) and the bounds of `pen/internal/daemon/temp_web.go:20-31`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_pen_proto::identity::verify_ed25519;
use goat2_pen_proto::login::TempWebGrantV1;
use goat2_pen_proto::tokens::service::decode_key32;
use subtle::ConstantTimeEq as _;

/// The grant's only scope (`login.TempWebScope`).
pub const TEMP_WEB_SCOPE: &str = "temporary_web_session";
const GRANT_PREFIX: &[u8] = b"goat2-temp-web-grant/v1\x00";

/// A session lives 1 to 4 hours and idles out after 5 to 30 minutes.
pub const MIN_TTL_MS: u64 = 3_600_000;
pub const MAX_TTL_MS: u64 = 4 * 3_600_000;
pub const MIN_IDLE_MS: u64 = 300_000;
pub const MAX_IDLE_MS: u64 = 1_800_000;
/// A first use is fresh from 60 s before to 120 s after the grant's issue time.
pub const INITIAL_PAST_MS: i64 = 60_000;
pub const INITIAL_FORWARD_MS: i64 = 120_000;
/// Tombstones and replay guards are pruned 120 s after their expiry.
pub const PRUNE_GRACE_MS: u64 = 120_000;
/// At most this many live temporary web sessions.
pub const MAX_ACTIVE: usize = 64;

fn append_lp(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&u32::try_from(s.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// `TempWebGrantV1Transcript`: the length-prefixed transcript the phone signed, or why there is none.
pub fn transcript(g: &TempWebGrantV1) -> Result<Vec<u8>, &'static str> {
    if g.v != 1 {
        return Err("login: unsupported temp web grant version");
    }
    if g.scope != TEMP_WEB_SCOPE {
        return Err("login: invalid temp web grant scope");
    }
    if [
        &g.account_id,
        &g.mesh_id,
        &g.target_node_id,
        &g.grant_id,
        &g.session_id,
        &g.nonce,
        &g.origin,
        &g.approver_phone_id,
    ]
    .iter()
    .any(|s| s.is_empty())
    {
        return Err("login: temp web grant required fields must be non-empty");
    }
    let web_sign =
        decode_key32(&g.web_sign_pub).ok_or("login: webSignPub is not a canonical key")?;
    let web_noise =
        decode_key32(&g.web_noise_pub).ok_or("login: webNoisePub is not a canonical key")?;
    let approver = decode_key32(&g.approver_sign_pub)
        .ok_or("login: approverSignPub is not a canonical key")?;
    let mut out = Vec::with_capacity(GRANT_PREFIX.len() + 320);
    out.extend_from_slice(GRANT_PREFIX);
    for s in [
        &g.account_id,
        &g.mesh_id,
        &g.target_node_id,
        &g.grant_id,
        &g.session_id,
        &g.nonce,
        &g.origin,
    ] {
        append_lp(&mut out, s);
    }
    out.extend_from_slice(&web_sign);
    out.extend_from_slice(&web_noise);
    append_lp(&mut out, TEMP_WEB_SCOPE);
    out.extend_from_slice(&g.issued_at_ms.to_be_bytes());
    out.extend_from_slice(&g.expires_at_ms.to_be_bytes());
    out.extend_from_slice(&g.idle_timeout_ms.to_be_bytes());
    append_lp(&mut out, &g.approver_phone_id);
    out.extend_from_slice(&approver);
    Ok(out)
}

/// `VerifyTempWebGrantV1Signature`: the grant's claimed approver key must be the pinned one (in constant time) and its
/// canonical 64-byte signature must verify over the transcript with it.
pub fn verify(g: &TempWebGrantV1, pinned: &[u8; 32]) -> Result<(), &'static str> {
    let claimed = decode_key32(&g.approver_sign_pub)
        .ok_or("login: approverSignPub is not a canonical key")?;
    if !bool::from(claimed.ct_eq(pinned)) {
        return Err("login: approverSignPub does not match pinned phone key");
    }
    if g.sig.len() != 86 {
        return Err("login: signature must be 86 canonical base64url characters");
    }
    let sig = URL_SAFE_NO_PAD
        .decode(&g.sig)
        .ok()
        .filter(|s| s.len() == 64)
        .ok_or("login: signature is not canonical 64-byte base64url")?;
    let t = transcript(g)?;
    verify_ed25519(pinned, &t, &sig).map_err(|_| "login: temp web grant signature invalid")
}

#[cfg(test)]
pub(crate) mod tests {
    use goat2_pen_proto::identity::{PenIdentity, encode_b64url};

    use super::*;

    /// A grant signed by `phone` for `web_noise`.
    pub(crate) fn signed(
        phone: &PenIdentity,
        web_noise: &[u8; 32],
        f: impl FnOnce(&mut TempWebGrantV1),
    ) -> TempWebGrantV1 {
        let mut g = TempWebGrantV1 {
            v: 1,
            grant_id: "g1".into(),
            account_id: "acc1".into(),
            mesh_id: "m".into(),
            target_node_id: "n".into(),
            session_id: "s1".into(),
            nonce: "nn".into(),
            origin: "https://app.trygoat.ai".into(),
            web_sign_pub: encode_b64url(&[3; 32]),
            web_noise_pub: encode_b64url(web_noise),
            scope: TEMP_WEB_SCOPE.into(),
            issued_at_ms: 1_700_000_000_000,
            expires_at_ms: 1_700_003_600_000,
            idle_timeout_ms: 300_000,
            approver_phone_id: "p".into(),
            approver_sign_pub: phone.sign_pub_b64(),
            ..TempWebGrantV1::default()
        };
        f(&mut g);
        let t = transcript(&g).unwrap();
        g.sig = encode_b64url(&phone.sign_ed25519(&t).unwrap());
        g
    }

    /// The transcript of Go's fixed fields, byte for byte (`qr_transcript_test.go` layout), and the pinned key check.
    #[test]
    fn transcript_and_pinned_signature() {
        let phone = PenIdentity::generate().unwrap();
        let g = signed(&phone, &[4; 32], |_| {});
        let t = transcript(&g).unwrap();
        assert!(t.starts_with(b"goat2-temp-web-grant/v1\x00\x00\x00\x00\x04acc1\x00\x00\x00\x01m"));
        assert_eq!(&t[t.len() - 32..], phone.sign_pub());
        assert!(verify(&g, phone.sign_pub()).is_ok());
        let other = PenIdentity::generate().unwrap();
        assert!(
            verify(&g, other.sign_pub()).is_err(),
            "a substituted approver key"
        );
        let mut bad = g.clone();
        bad.idle_timeout_ms += 1;
        assert!(verify(&bad, phone.sign_pub()).is_err(), "a changed field");
        let mut padded = g.clone();
        padded.sig.push('=');
        assert!(verify(&padded, phone.sign_pub()).is_err());
        let mut v2 = g;
        v2.v = 2;
        assert!(transcript(&v2).is_err());
    }
}
