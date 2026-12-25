//! Signed mesh records and member cards: decoding, verification and signing exactly as `pen/internal/mesh/record.go`.
//!
//! A record's identity is its exact signed bytes: the hash, the canonical order and the view all read `body` as Go
//! wrote it, so decoding never re-encodes a body. Verification follows Go step by step: the size and UTF-8 checks,
//! the member-name check (an unknown member makes the record opaque, a case variant of a known one makes it malformed),
//! the common head, then the strict decode and the per-type rules of `checkBody`.

use std::fmt;

use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use sha2::{Digest as _, Sha256};

use super::b64;
use super::gourl;
use super::owner;
use crate::identity::{self, PenIdentity};
use crate::strictjson::{self, Fields, Value};
use crate::wire::ChannelTag;

pub const TYPE_FOUND: &str = "found";
pub const TYPE_ADMIT: &str = "admit";
pub const TYPE_REVOKE: &str = "revoke";
pub const TYPE_NAME: &str = "name";
pub const TYPE_HOST_KEYS: &str = "hostkeys";
pub const TYPE_ACCOUNT: &str = "account";
pub const TYPE_LOCK: &str = "lock";
pub const TYPE_ADDRS: &str = "addrs";
pub const TYPE_OWNER: &str = "owner";

/// An admit made for a Google account assertion.
pub const VIA_GOOGLE: &str = "google";
/// The email of an admit for an account that shares none (Apple lets a person hide it; Go `NoEmail`). Every node refuses
/// an admit via google with an empty email, and older ones always will, so the signer writes this instead and readers
/// show no email ([email_of]).
pub const NO_EMAIL: &str = "-";

/// The account email an admit's email member stands for (empty for [NO_EMAIL]; Go `EmailOf`).
pub fn email_of(signed: &str) -> &str {
    if signed == NO_EMAIL { "" } else { signed }
}

/// The body version of every record of a mesh that shares its record space by admission lineage (ADR-0026).
pub const EPOCH_SHARED: i64 = 2;

pub(crate) const MAX_BODY: usize = 2048;
pub(crate) const MAX_PREV: usize = 64;
const MAX_SUBJECTS: usize = 16;
const MAX_HOST_KEYS: usize = 8;
const MAX_ADDRS: usize = 8;
pub(crate) const FOUND_MESH: &str = "-";
const HASH_LEN: usize = 43;
pub const NONCE_BYTES: usize = 16;
const MAX_HOST_KEY_LINE: usize = 1024;
const MAX_EMAIL: usize = 254;
const MAX_LOGIN_URL: usize = 256;
const MAX_SUB: usize = 255;
/// How many heads an admit via google names.
pub(crate) const MAX_ACCOUNT_ADMIT_PREV: usize = 8;
/// How many heads a record of a shared mesh names (ADR-0026).
pub(crate) const MAX_SHARED_PREV: usize = 8;

/// A mesh error; the text follows Go's where a caller may show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshError(pub String);

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MeshError {}

impl From<strictjson::Error> for MeshError {
    fn from(e: strictjson::Error) -> Self {
        MeshError(format!("mesh: body: {e}"))
    }
}

pub(crate) fn fail<T>(msg: impl Into<String>) -> Result<T, MeshError> {
    Err(MeshError(msg.into()))
}

/// `goat2-pen-mesh/1`, or `goat2-dev-pen-mesh/1` in a Dev build.
pub fn record_prefix(ch: ChannelTag) -> String {
    format!("{}-mesh/1", ch.proto())
}

/// `goat2-pen-mesh/1 card`, or the Dev build's.
pub fn card_prefix(ch: ChannelTag) -> String {
    format!("{}-mesh/1 card", ch.proto())
}

fn digest(prefix: &str, body: &[u8]) -> Vec<u8> {
    let mut out = prefix.as_bytes().to_vec();
    out.extend_from_slice(&Sha256::digest(body));
    out
}

/// Go's `ed25519.Verify`: cofactorless, canonical `S`, small-order keys allowed.
fn ed25519_verify(key: &[u8; 32], msg: &[u8], sig: &[u8]) -> bool {
    let Ok(k) = VerifyingKey::from_bytes(key) else {
        return false;
    };
    let Ok(s) = Signature::from_slice(sig) else {
        return false;
    };
    k.verify(msg, &s).is_ok()
}

fn ed25519_sign(id: &PenIdentity, msg: &[u8]) -> Vec<u8> {
    SigningKey::from_bytes(id.sign_seed())
        .sign(msg)
        .to_bytes()
        .to_vec()
}

/// `ident.NodeID` of a key in its base64url spelling, or "" when it does not decode.
pub fn node_id_of(key: &str) -> String {
    b64::decode_key(key)
        .map(|k| identity::node_id(&k))
        .unwrap_or_default()
}

/// A member card's signed content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardBody {
    pub v: i64,
    pub mesh: String,
    pub inviter: String,
    pub nonce: String,
    pub node_id: String,
    pub sign_pub: String,
    pub noise_pub: String,
    pub name: String,
}

const CARD_NAMES: &[&str] = &[
    "v", "mesh", "inviter", "nonce", "nodeId", "signPub", "noisePub", "name",
];

impl CardBody {
    fn to_value(&self) -> Value {
        Value::Object(vec![
            ("v".into(), Value::int(self.v)),
            ("mesh".into(), Value::str(&self.mesh)),
            ("inviter".into(), Value::str(&self.inviter)),
            ("nonce".into(), Value::str(&self.nonce)),
            ("nodeId".into(), Value::str(&self.node_id)),
            ("signPub".into(), Value::str(&self.sign_pub)),
            ("noisePub".into(), Value::str(&self.noise_pub)),
            ("name".into(), Value::str(&self.name)),
        ])
    }

    /// Go's `json.Unmarshal` of a card body into `CardBody` (no strictness; `StatusOf` reads cards this way).
    pub fn from_value(v: &Value) -> Result<Self, MeshError> {
        let f = Fields::of(v, CARD_NAMES)?;
        Ok(CardBody {
            v: f.i64("v")?,
            mesh: f.string("mesh")?,
            inviter: f.string("inviter")?,
            nonce: f.string("nonce")?,
            node_id: f.string("nodeId")?,
            sign_pub: f.string("signPub")?,
            noise_pub: f.string("noisePub")?,
            name: f.string("name")?,
        })
    }
}

/// A member card signed by its subject: `body` holds the exact signed bytes, `c` the parsed content once verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub body: Vec<u8>,
    pub sig: Vec<u8>,
    pub c: CardBody,
}

/// Go's `UnmarshalNested` checks on an already parsed object: duplicates and case variants of known names refused.
fn check_nested(v: &Value, names: &[&str]) -> Result<(), MeshError> {
    let Value::Object(members) = v else {
        return fail("not an object");
    };
    for (i, (k, _)) in members.iter().enumerate() {
        if members[..i].iter().any(|(p, _)| p == k) {
            return fail(format!("duplicate member {k:?}"));
        }
        if !names.contains(&k.as_str()) && names.iter().any(|n| strictjson::fold_eq(k, n)) {
            return fail(format!("member {k:?} differs only by case"));
        }
    }
    Ok(())
}

/// Go's `strictjson.Unmarshal` checks on an already parsed object: exact names, each once.
fn check_exact(v: &Value, names: &[&str]) -> Result<(), MeshError> {
    let Value::Object(members) = v else {
        return fail("not an object");
    };
    for (i, (k, _)) in members.iter().enumerate() {
        if members[..i].iter().any(|(p, _)| p == k) {
            return fail(format!("duplicate member {k:?}"));
        }
        if !names.contains(&k.as_str()) {
            return fail(format!("unknown member {k:?}"));
        }
    }
    Ok(())
}

const SIGNED_NAMES: &[&str] = &["body", "sig"];

/// `decodeSigned`: `{"body","sig"}` with a lenient base64url body and a 64-byte signature.
fn decode_signed(v: &Value, strict: bool) -> Result<(Vec<u8>, Vec<u8>), MeshError> {
    if strict {
        check_exact(v, SIGNED_NAMES)?;
    } else {
        check_nested(v, SIGNED_NAMES)?;
    }
    let f = Fields::of(v, SIGNED_NAMES)?;
    let body = b64::decode(&f.string("body")?);
    let sig = b64::decode(&f.string("sig")?);
    match (body, sig) {
        (Some(body), Some(sig)) if sig.len() == 64 => Ok((body, sig)),
        _ => fail("mesh: bad body or sig encoding"),
    }
}

fn signed_value(body: &[u8], sig: &[u8]) -> Value {
    Value::Object(vec![
        ("body".into(), Value::str(b64::encode(body))),
        ("sig".into(), Value::str(b64::encode(sig))),
    ])
}

impl Card {
    /// `Card.MarshalJSON`.
    pub fn to_value(&self) -> Value {
        signed_value(&self.body, &self.sig)
    }

    /// `Card.UnmarshalJSON` (call [`Card::verify`] before trusting it).
    pub fn from_value(v: &Value) -> Result<Self, MeshError> {
        let (body, sig) = decode_signed(v, false)?;
        Ok(Card {
            body,
            sig,
            c: CardBody::default(),
        })
    }

    /// `MakeCard`: a card for `id`, signed and verified.
    pub fn make(
        id: &PenIdentity,
        ch: ChannelTag,
        mesh: &str,
        inviter: &str,
        nonce: &str,
        name: &str,
    ) -> Result<Self, MeshError> {
        let cb = CardBody {
            v: 1,
            mesh: mesh.into(),
            inviter: inviter.into(),
            nonce: nonce.into(),
            node_id: id.node_id(),
            sign_pub: id.sign_pub_b64(),
            noise_pub: id.noise_pub_b64(),
            name: name.into(),
        };
        let body = strictjson::encode(&cb.to_value());
        let sig = ed25519_sign(id, &digest(&card_prefix(ch), &body));
        let mut c = Card {
            body,
            sig,
            c: CardBody::default(),
        };
        c.verify(ch)?;
        Ok(c)
    }

    /// `Card.Verify`: parses and checks the body and signature, then fills `c`.
    pub fn verify(&mut self, ch: ChannelTag) -> Result<(), MeshError> {
        if self.body.len() > MAX_BODY {
            return fail("mesh: card body too large");
        }
        let v = strictjson::unmarshal_nested(&self.body, CARD_NAMES)
            .map_err(|e| MeshError(format!("mesh: card: {e}")))?;
        let cb = CardBody::from_value(&v).map_err(|e| MeshError(format!("mesh: card: {e}")))?;
        if cb.v != 1 {
            return fail("mesh: card v");
        }
        let Some(sign_pub) = b64::decode_key(&cb.sign_pub) else {
            return fail(format!("ident: bad key {:?}", cb.sign_pub));
        };
        if b64::decode_key(&cb.noise_pub).is_none() {
            return fail(format!("ident: bad key {:?}", cb.noise_pub));
        }
        if b64::decode(&cb.nonce).is_none_or(|n| n.len() != NONCE_BYTES) {
            return fail("mesh: card nonce");
        }
        if cb.node_id != identity::node_id(&sign_pub) {
            return fail("mesh: card nodeId does not match signPub");
        }
        if !identity::valid_node_name(&cb.name) {
            return fail("mesh: card name");
        }
        if !ed25519_verify(&sign_pub, &digest(&card_prefix(ch), &self.body), &self.sig) {
            return fail("mesh: card signature");
        }
        self.c = cb;
        Ok(())
    }
}

/// A login service key an account record trusts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginKey {
    pub kid: String,
    pub pub_key: String,
}

impl LoginKey {
    fn to_value(&self) -> Value {
        Value::Object(vec![
            ("kid".into(), Value::str(&self.kid)),
            ("pub".into(), Value::str(&self.pub_key)),
        ])
    }

    fn from_value(v: &Value) -> Result<Self, MeshError> {
        const NAMES: &[&str] = &["kid", "pub"];
        check_nested(v, NAMES)?;
        let f = Fields::of(v, NAMES)?;
        Ok(LoginKey {
            kid: f.string("kid")?,
            pub_key: f.string("pub")?,
        })
    }
}

/// A mesh's binding to one account at one login service.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Account {
    pub login_url: String,
    pub login_key: LoginKey,
    pub sub: String,
    pub account_id: String,
    pub provider: String,
}

impl Account {
    /// `Account`'s JSON (`accountId` and `provider` omitted when empty).
    pub fn to_value(&self) -> Value {
        let mut m = vec![
            ("loginUrl".into(), Value::str(&self.login_url)),
            ("loginKey".into(), self.login_key.to_value()),
            ("sub".into(), Value::str(&self.sub)),
        ];
        if !self.account_id.is_empty() {
            m.push(("accountId".into(), Value::str(&self.account_id)));
        }
        if !self.provider.is_empty() {
            m.push(("provider".into(), Value::str(&self.provider)));
        }
        Value::Object(m)
    }
}

/// A record's signed content (Go's `Body`). Pointers are `Option`; `sub` is the raw member (`Some(Value::Null)` is an
/// unbind, `None` an absent member).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Body {
    pub v: i64,
    pub mesh: String,
    pub typ: String,
    pub by: String,
    pub n: u64,
    pub prev: Option<Vec<String>>,
    pub at: i64,
    pub card: Option<Card>,
    pub subjects: Option<Vec<String>>,
    pub compromised: Option<bool>,
    pub subject: String,
    pub name: String,
    pub keys: Option<Vec<String>>,
    pub user: Option<String>,
    pub addrs: Option<Vec<String>>,
    pub login_url: Option<String>,
    pub login_key: Option<LoginKey>,
    pub sub: Option<Value>,
    pub account_id: Option<String>,
    pub provider: Option<String>,
    pub on: Option<bool>,
    pub via: Option<String>,
    pub email: Option<String>,
    pub assertion: Option<String>,
    pub owner_name: Option<String>,
    pub avatar: Option<String>,
    pub lamport: Option<u64>,
    pub updated_at: Option<i64>,
}

impl Body {
    /// The prev list (empty for Go's nil).
    pub fn prev(&self) -> &[String] {
        self.prev.as_deref().unwrap_or(&[])
    }

    /// The revoke subjects (empty for nil).
    pub fn subjects(&self) -> &[String] {
        self.subjects.as_deref().unwrap_or(&[])
    }
}

/// Go's `Body` JSON names, in field order.
pub const BODY_NAMES: &[&str] = &[
    "v",
    "mesh",
    "type",
    "by",
    "n",
    "prev",
    "at",
    "card",
    "subjects",
    "compromised",
    "subject",
    "name",
    "keys",
    "user",
    "addrs",
    "loginUrl",
    "loginKey",
    "sub",
    "accountId",
    "provider",
    "on",
    "via",
    "email",
    "assertion",
    "ownerName",
    "avatar",
    "lamport",
    "updatedAt",
];

const HEAD_NAMES: &[&str] = &["v", "mesh", "type", "by", "n", "prev", "at"];

fn decode_head(v: &Value) -> Result<Body, MeshError> {
    let f = Fields::of(v, HEAD_NAMES)?;
    Ok(Body {
        v: f.i64("v")?,
        mesh: f.string("mesh")?,
        typ: f.string("type")?,
        by: f.string("by")?,
        n: f.u64("n")?,
        prev: f.strings("prev")?,
        at: f.i64("at")?,
        ..Body::default()
    })
}

fn decode_body(v: &Value) -> Result<Body, MeshError> {
    let f = Fields::of(v, BODY_NAMES)?;
    let mut card = None;
    for cv in f.each("card") {
        card = match cv {
            Value::Null => None,
            cv => Some(Card::from_value(cv)?),
        };
    }
    let mut login_key = None;
    for kv in f.each("loginKey") {
        login_key = match kv {
            Value::Null => None,
            kv => Some(LoginKey::from_value(kv)?),
        };
    }
    Ok(Body {
        card,
        subjects: f.strings("subjects")?,
        compromised: f.opt_bool("compromised")?,
        subject: f.string("subject")?,
        name: f.string("name")?,
        keys: f.strings("keys")?,
        user: f.opt_string("user")?,
        addrs: f.strings("addrs")?,
        login_url: f.opt_string("loginUrl")?,
        login_key,
        sub: f.each("sub").last().map(|v| (*v).clone()),
        account_id: f.opt_string("accountId")?,
        provider: f.opt_string("provider")?,
        on: f.opt_bool("on")?,
        via: f.opt_string("via")?,
        email: f.opt_string("email")?,
        assertion: f.opt_string("assertion")?,
        owner_name: f.opt_string("ownerName")?,
        avatar: f.opt_string("avatar")?,
        lamport: f.opt_u64("lamport")?,
        updated_at: f.opt_i64("updatedAt")?,
        ..decode_head(v)?
    })
}

/// A signed mesh record. `body` holds the exact signed bytes; `b`, `hash`, `sum` and `opaque` are filled by
/// [`Record::verify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub body: Vec<u8>,
    pub sig: Vec<u8>,
    pub b: Body,
    pub hash: String,
    /// The raw SHA-256 of `body`; canonical order compares it as unsigned bytes.
    pub sum: [u8; 32],
    /// A record of an unknown type or with unknown members: stored and forwarded, without effect.
    pub opaque: bool,
}

/// `HashOf`: base64url(SHA-256(body)).
pub fn hash_of(body: &[u8]) -> String {
    b64::encode(&Sha256::digest(body))
}

/// `MeshIDOf`: the mesh id a founding record names.
pub fn mesh_id_of(found: &Record) -> String {
    identity::base32_id(&found.body)
}

fn known_type(t: &str) -> bool {
    matches!(
        t,
        TYPE_FOUND
            | TYPE_ADMIT
            | TYPE_REVOKE
            | TYPE_NAME
            | TYPE_HOST_KEYS
            | TYPE_ACCOUNT
            | TYPE_LOCK
            | TYPE_ADDRS
            | TYPE_OWNER
    )
}

pub(crate) fn valid_hash(h: &str) -> bool {
    h.len() == HASH_LEN && b64::decode(h).is_some_and(|b| b.len() == 32)
}

impl Record {
    /// An unverified record from its signed bytes.
    pub fn new(body: Vec<u8>, sig: Vec<u8>) -> Self {
        Record {
            body,
            sig,
            b: Body::default(),
            hash: String::new(),
            sum: [0; 32],
            opaque: false,
        }
    }

    /// `Record.MarshalJSON`.
    pub fn to_value(&self) -> Value {
        signed_value(&self.body, &self.sig)
    }

    /// `Record.UnmarshalJSON`: the wire form, strictly; call [`Record::verify`] before trusting it.
    pub fn from_value(v: &Value) -> Result<Self, MeshError> {
        let (body, sig) = decode_signed(v, true)?;
        Ok(Record::new(body, sig))
    }

    /// The signer key (empty when `by` does not decode).
    pub fn signer(&self) -> Option<[u8; 32]> {
        b64::decode_key(&self.b.by)
    }

    fn seal(&mut self, b: Body, opaque: bool) {
        self.b = b;
        self.opaque = opaque;
        self.sum = Sha256::digest(&self.body).into();
        self.hash = b64::encode(&self.sum);
    }

    /// `Record.Verify`: parses the body and checks it is well formed and signed. It does not check membership.
    pub fn verify(&mut self, ch: ChannelTag) -> Result<(), MeshError> {
        if self.body.len() > MAX_BODY {
            return fail("mesh: body over 2048 bytes");
        }
        if !strictjson::utf8_valid(&self.body) {
            return fail("mesh: body is not UTF-8");
        }
        let keys = strictjson::keys(&self.body)?;
        let mut unknown = false;
        for k in &keys {
            if BODY_NAMES.contains(&k.as_str()) {
                continue;
            }
            if let Some(n) = BODY_NAMES.iter().find(|n| strictjson::fold_eq(k, n)) {
                return fail(format!(
                    "mesh: body: member {k:?} differs from {n:?} only by case"
                ));
            }
            unknown = true;
        }
        let parsed = strictjson::parse(&self.body)?;
        let head = decode_head(&parsed)?;
        if unknown || !known_type(&head.typ) {
            return self.verify_opaque(head, ch);
        }
        let strict = strictjson::unmarshal_exact(&self.body, BODY_NAMES)?;
        let mut b = decode_body(&strict)?;
        check_body(&mut b, &keys, ch)?;
        let Some(by) = b64::decode_key(&b.by) else {
            return fail(format!("ident: bad key {:?}", b.by));
        };
        if !ed25519_verify(&by, &digest(&record_prefix(ch), &self.body), &self.sig) {
            return fail("mesh: record signature");
        }
        self.seal(b, false);
        Ok(())
    }

    fn verify_opaque(&mut self, h: Body, ch: ChannelTag) -> Result<(), MeshError> {
        if h.typ.is_empty() || h.typ == TYPE_FOUND {
            return fail("mesh: unknown record with no type or a found");
        }
        check_head(&h)?;
        if h.mesh == FOUND_MESH
            || h.mesh.is_empty()
            || h.prev().is_empty()
            || h.prev().len() > MAX_PREV
        {
            return fail("mesh: record mesh or prev count");
        }
        let Some(by) = b64::decode_key(&h.by) else {
            return fail(format!("ident: bad key {:?}", h.by));
        };
        if !ed25519_verify(&by, &digest(&record_prefix(ch), &self.body), &self.sig) {
            return fail("mesh: record signature");
        }
        self.seal(h, true);
        Ok(())
    }
}

mod check;
mod sign;

pub(crate) use check::account_of;
use check::{check_body, check_head};
pub use check::{valid_addr, valid_login_url, valid_user};
pub use sign::{RecordFields, sign, sign_v};

#[cfg(test)]
mod tests {
    use super::*;

    fn id(seed: u8) -> PenIdentity {
        PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(1); 32]).expect("identity")
    }

    #[test]
    fn founding_round_trip() {
        let a = id(1);
        let ch = ChannelTag::Release;
        let nonce = b64::encode(&[7; 16]);
        let card = Card::make(&a, ch, "-", "-", &nonce, "alpha").expect("card");
        let f = RecordFields {
            card: Some(card),
            ..RecordFields::default()
        };
        let r = sign(&a, ch, "-", TYPE_FOUND, 1, None, 1000, &f).expect("found");
        assert!(!r.opaque);
        let mut wire = Record::from_value(&r.to_value()).expect("decode");
        wire.verify(ch).expect("verify");
        assert_eq!(wire.hash, r.hash);
        // The other channel never accepts it.
        let mut dev = Record::from_value(&r.to_value()).expect("decode");
        assert!(dev.verify(ChannelTag::Dev).is_err());
    }

    #[test]
    fn addrs_are_canonical() {
        assert!(valid_addr("100.64.1.2:47021"));
        assert!(valid_addr("[fd7a:115c:a1e0::1]:47021"));
        assert!(!valid_addr("[FD7A:115C:A1E0::1]:47021"));
        assert!(!valid_addr("1.2.3.4:0"));
        assert!(!valid_addr("[::ffff:1.2.3.4]:80"));
        assert!(!valid_addr("1.2.3.4:080"));
    }
}
