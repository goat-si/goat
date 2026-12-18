//! The login checks a member makes on an account joiner, with Go's refusal texts, and the QR approval transcript.
//!
//! The proto crate parses assertions (`goat2_pen_proto::login::Assertion`), but its errors are its own; a member sends
//! its refusal to the joiner and to the control client, so the checks here reproduce Go's `Key.PubKey`, `Verify` and
//! `Check` (`pen/internal/login/login.go:122-132,348-413`) word for word, and Go's `Assertion.UnmarshalJSON`
//! (`login.go:288-304`), which reads the wire form with the lenient `ident.B64`.
//!
//! Owner: lane P2-G (account), part `admission`.

use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::{encode_b64url, verify_ed25519};
use goat2_pen_proto::login::{
    ASSERTION_LIFETIME_SECS, ASSERTION_SKEW_SECS, Assertion, MAX_EMAIL_BYTES, PROVIDER_GOOGLE,
    is_printable, login_kid, valid_account_id, valid_provider,
};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::strictjson::{self, Fields, Value};
use sha2::{Digest, Sha256};

/// Go's `login.Binding`: a mesh's account binding as the login checks read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    pub login_url: String,
    pub kid: String,
    pub pub_key: String,
    pub sub: String,
    pub account_id: String,
    pub provider: String,
}

/// `binding` (`pen/internal/daemon/account.go:86-98`): the view's account binding in login form.
pub(crate) fn binding(v: &View) -> Option<Binding> {
    let a = v.account.as_ref()?;
    Some(Binding {
        login_url: a.login_url.clone(),
        kid: a.login_key.kid.clone(),
        pub_key: a.login_key.pub_key.clone(),
        sub: a.sub.clone(),
        account_id: a.account_id.clone(),
        provider: a.provider.clone(),
    })
}

/// `ident.DecodeKey` with its error text.
pub(crate) fn decode_key(s: &str) -> Result<[u8; 32], String> {
    b64::decode_key(s).ok_or_else(|| format!("ident: bad key {}", go_quote(s.as_bytes())))
}

/// `Assertion.UnmarshalJSON` (`login.go:288-304`): `{"body","sig"}` read strictly, both decoded with the lenient
/// `ident.B64`; any error is a refusal (the member answers "malformed assertion" for all of them).
pub(crate) fn parse_assertion(raw: &Value) -> Result<Assertion, String> {
    let bytes = strictjson::encode(raw);
    let v = strictjson::unmarshal_exact(&bytes, &["body", "sig"]).map_err(|e| e.to_string())?;
    let f = Fields::of(&v, &["body", "sig"]).map_err(|e| e.to_string())?;
    let body = b64::decode(&f.string("body").map_err(|e| e.to_string())?);
    let sig = b64::decode(&f.string("sig").map_err(|e| e.to_string())?);
    let (Some(body), Some(sig)) = (body, sig) else {
        return Err("login: assertion encoding".into());
    };
    // The canonical spelling of the same bytes, which the proto parser takes; its size and body checks are Go's.
    Assertion::parse_b64(&encode_b64url(&body), &encode_b64url(&sig)).map_err(|e| e.to_string())
}

fn assertion_digest(body: &[u8]) -> Vec<u8> {
    let mut out = b"pen-login/1 assertion".to_vec();
    out.extend_from_slice(&Sha256::digest(body));
    out
}

/// `Assertion.Verify` (`login.go:348-376`) under the binding's key.
pub(crate) fn verify(a: &Assertion, b: &Binding) -> Result<(), String> {
    let key = decode_key(&b.pub_key)?;
    if login_kid(&key) != b.kid {
        return Err("login: key id does not match the key".into());
    }
    let c = &a.claims;
    if c.v != 1 || c.kid != b.kid {
        return Err("login: assertion is not signed by this login key".into());
    }
    if verify_ed25519(&key, &assertion_digest(&a.body), &a.sig).is_err() {
        return Err("login: assertion signature".into());
    }
    if c.sub.is_empty()
        || c.email.len() > MAX_EMAIL_BYTES
        || !is_printable(&c.sub)
        || !is_printable(&c.email)
        || c.exp.wrapping_sub(c.iat) != ASSERTION_LIFETIME_SECS
    {
        return Err("login: assertion body".into());
    }
    if !c.account_id.is_empty() && !valid_account_id(&c.account_id) {
        return Err("login: assertion accountId".into());
    }
    if !c.provider.is_empty() && !valid_provider(&c.provider) {
        return Err("login: assertion provider".into());
    }
    decode_key(&c.sign_pub)?;
    decode_key(&c.noise_pub)?;
    Ok(())
}

/// `Assertion.Check` (`login.go:382-413`) at `now_ms` (Unix ms; Go compares instants, so the second-granular times
/// are scaled up, never `now` down).
pub(crate) fn check(a: &Assertion, b: &Binding, now_ms: i64) -> Result<(), String> {
    verify(a, b)?;
    let c = &a.claims;
    if c.iss != b.login_url {
        return Err("login: assertion from another login service".into());
    }
    if !b.account_id.is_empty() {
        if c.account_id.is_empty() || c.account_id != b.account_id {
            return Err("login: assertion for another account".into());
        }
    } else {
        let a_prov = if c.provider.is_empty() {
            PROVIDER_GOOGLE
        } else {
            &c.provider
        };
        let b_prov = if b.provider.is_empty() {
            PROVIDER_GOOGLE
        } else {
            &b.provider
        };
        if c.sub != b.sub || a_prov != b_prov {
            return Err("login: assertion for another Google account".into());
        }
    }
    let skew_ms = ASSERTION_SKEW_SECS * 1000;
    if c.iat.saturating_mul(1000) > now_ms.saturating_add(skew_ms) {
        return Err(
            "clock skew: the assertion was issued in the future; check this machine's clock".into(),
        );
    }
    if now_ms >= c.exp.saturating_mul(1000).saturating_add(skew_ms) {
        return Err("clock skew or an expired sign-in: the assertion expired; sign in again or check the clocks".into());
    }
    Ok(())
}

/// `base64.RawURLEncoding.Strict()` (`strictB64`): canonical base64url, no padding.
pub(crate) fn strict_b64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .ok()
}

/// `decodeKey32` (`pen/internal/daemon/services.go:77-86`).
pub(crate) fn decode_key32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 43 {
        return None;
    }
    strict_b64_decode(s)?.try_into().ok()
}

/// `login.DevicePubKeyHash` (`pen/internal/login/qr_transcript.go:56-66`): base64url SHA-256 of
/// `signPub || 0x00 || noisePub`.
pub(crate) fn device_pub_key_hash(sign_pub: &[u8; 32], noise_pub: &[u8; 32]) -> String {
    let mut buf = Vec::with_capacity(65);
    buf.extend_from_slice(sign_pub);
    buf.push(0);
    buf.extend_from_slice(noise_pub);
    encode_b64url(&Sha256::digest(&buf))
}

fn append_lp(out: &mut Vec<u8>, s: &str) {
    // Go's uint32(len(s)); every field here is a short identifier.
    out.extend_from_slice(&u32::try_from(s.len()).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// The fields of `login.MeshJoinApproveV1`, in transcript order.
pub(crate) struct JoinApproval<'a> {
    pub mesh_id: &'a str,
    pub account_id: &'a str,
    pub approver_node_id: &'a str,
    pub request_id: &'a str,
    pub join_challenge: &'a str,
    pub qr_expires_at_ms: u64,
    pub new_device_sign_pub: &'a [u8; 32],
    pub new_device_noise_pub: &'a [u8; 32],
    pub host_fingerprint: &'a str,
    pub verify_code: &'a str,
    pub approver_phone_id: &'a str,
    pub approver_sign_pub: &'a [u8; 32],
    pub approved_at_ms: u64,
}

/// `login.MeshJoinApproveV1` (`qr_transcript.go:103-140`): the bytes a trusted phone signs to admit a machine.
pub(crate) fn mesh_join_approve_v1(a: &JoinApproval<'_>) -> Result<Vec<u8>, String> {
    if [
        a.mesh_id,
        a.account_id,
        a.approver_node_id,
        a.request_id,
        a.join_challenge,
        a.host_fingerprint,
        a.verify_code,
        a.approver_phone_id,
    ]
    .iter()
    .any(|s| s.is_empty())
    {
        return Err("login: mesh join approval transcript fields must be non-empty".into());
    }
    let mut out = b"goat2-qr-mesh-join/v1\x00".to_vec();
    append_lp(&mut out, a.mesh_id);
    append_lp(&mut out, a.account_id);
    append_lp(&mut out, a.approver_node_id);
    append_lp(&mut out, a.request_id);
    append_lp(&mut out, a.join_challenge);
    out.extend_from_slice(&a.qr_expires_at_ms.to_be_bytes());
    out.extend_from_slice(a.new_device_sign_pub);
    out.extend_from_slice(a.new_device_noise_pub);
    append_lp(&mut out, a.host_fingerprint);
    append_lp(&mut out, a.verify_code);
    append_lp(&mut out, a.approver_phone_id);
    out.extend_from_slice(a.approver_sign_pub);
    out.extend_from_slice(&a.approved_at_ms.to_be_bytes());
    Ok(out)
}

/// `subtle.ConstantTimeCompare` after Go's length check: equal lengths and equal bytes.
pub(crate) fn same_secret(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq as _;
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
