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

fn check_head(b: &Body) -> Result<(), MeshError> {
    if (b.v != 1 && b.v != EPOCH_SHARED) || b.n < 1 {
        return fail("mesh: body v or n");
    }
    let Some(prev) = &b.prev else {
        return fail("mesh: body has no prev");
    };
    for (i, h) in prev.iter().enumerate() {
        if !valid_hash(h) || prev[..i].contains(h) {
            return fail("mesh: bad prev");
        }
    }
    Ok(())
}

fn check_body(b: &mut Body, keys: &[String], ch: ChannelTag) -> Result<(), MeshError> {
    check_head(b)?;
    let has = |name: &str| keys.iter().any(|k| k == name);
    let has_card = b.card.is_some();
    let has_revoke = b.subjects.is_some() || b.compromised.is_some();
    let has_name = !b.subject.is_empty() || !b.name.is_empty();
    let has_keys = b.keys.is_some() || b.user.is_some();
    let has_account_id = b.account_id.is_some() || has("accountId");
    let has_account_only = b.login_url.is_some()
        || b.login_key.is_some()
        || b.sub.is_some()
        || b.provider.is_some()
        || has("loginUrl")
        || has("loginKey")
        || has("sub")
        || has("provider");
    let has_lock = b.on.is_some();
    let has_via = b.via.is_some() || b.email.is_some() || b.assertion.is_some();
    let has_addrs = b.addrs.is_some() || has("addrs");
    let has_owner_only = b.owner_name.is_some()
        || b.avatar.is_some()
        || b.lamport.is_some()
        || b.updated_at.is_some()
        || has("ownerName")
        || has("avatar")
        || has("lamport")
        || has("updatedAt");
    let has_account = has_account_only || (has_account_id && b.typ != TYPE_OWNER);
    let has_owner = has_owner_only || (has_account_id && b.typ == TYPE_OWNER);
    let extras = [
        has_card,
        has_revoke,
        has_name,
        has_keys,
        has_account,
        has_lock,
        has_addrs,
        has_owner,
    ]
    .iter()
    .filter(|x| **x)
    .count();
    if extras > 1 {
        return fail("mesh: body mixes record types");
    }
    if b.typ == TYPE_FOUND {
        if b.mesh != FOUND_MESH || !b.prev().is_empty() || b.n != 1 {
            return fail("mesh: found must have mesh \"-\", no prev and n 1");
        }
    } else if b.mesh == FOUND_MESH || b.prev().is_empty() || b.prev().len() > MAX_PREV {
        return fail("mesh: record mesh or prev count");
    }
    match b.typ.as_str() {
        TYPE_FOUND | TYPE_ADMIT => {
            let Some(card) = b.card.as_mut() else {
                return fail("mesh: missing card");
            };
            card.verify(ch)?;
            let c = &card.c;
            if b.typ == TYPE_FOUND {
                if c.mesh != FOUND_MESH || c.inviter != FOUND_MESH || c.sign_pub != b.by {
                    return fail(
                        "mesh: founder card must be the signer's with mesh and inviter \"-\"",
                    );
                }
            } else {
                let Some(by) = b64::decode_key(&b.by) else {
                    return fail(format!("ident: bad key {:?}", b.by));
                };
                if c.mesh != b.mesh || c.inviter != identity::node_id(&by) {
                    return fail("mesh: admit card does not name this mesh and signer");
                }
                if has_via {
                    check_via(b)?;
                }
            }
        }
        TYPE_REVOKE => {
            let subjects = b.subjects();
            if b.compromised.is_none() || subjects.is_empty() || subjects.len() > MAX_SUBJECTS {
                return fail("mesh: revoke needs 1 to 16 subjects and compromised");
            }
            for (i, s) in subjects.iter().enumerate() {
                if b64::decode_key(s).is_none() || subjects[..i].contains(s) {
                    return fail("mesh: bad revoke subject");
                }
            }
        }
        TYPE_NAME => {
            if b64::decode_key(&b.subject).is_none() || !identity::valid_node_name(&b.name) {
                return fail("mesh: bad name record");
            }
        }
        TYPE_HOST_KEYS => {
            let keys = b.keys.as_deref().unwrap_or(&[]);
            if !has_keys || keys.len() > MAX_HOST_KEYS {
                return fail("mesh: hostkeys needs 0 to 8 keys");
            }
            if let Some(k) = keys.iter().find(|k| !valid_host_key(k)) {
                return fail(format!("mesh: bad host key {k:?}"));
            }
            if let Some(u) = &b.user
                && !valid_user(u)
            {
                return fail(format!("mesh: bad hostkeys user {u:?}"));
            }
        }
        TYPE_ACCOUNT => {
            account_of(b, keys)?;
        }
        TYPE_LOCK => {
            if b.on.is_none() {
                return fail("mesh: lock needs on");
            }
        }
        TYPE_ADDRS => {
            let Some(addrs) = &b.addrs else {
                return fail("mesh: addrs needs 0 to 8 addresses");
            };
            if addrs.len() > MAX_ADDRS {
                return fail("mesh: addrs needs 0 to 8 addresses");
            }
            for (i, a) in addrs.iter().enumerate() {
                if !valid_addr(a) || addrs[..i].contains(a) {
                    return fail(format!("mesh: bad direct address {a:?}"));
                }
            }
        }
        TYPE_OWNER => {
            if b.v < EPOCH_SHARED {
                return fail(owner::ERR_OWNER_REQUIRES_V2);
            }
            let (Some(name), Some(lamport), Some(updated_at)) =
                (&b.owner_name, b.lamport, b.updated_at)
            else {
                return fail("mesh: owner needs ownerName, lamport and updatedAt");
            };
            if !owner::valid_owner_name(name) {
                return fail("mesh: invalid owner name");
            }
            if has("accountId")
                && !b
                    .account_id
                    .as_deref()
                    .is_some_and(owner::valid_owner_account_id)
            {
                return fail("mesh: invalid owner accountId");
            }
            if has("avatar") && !b.avatar.as_deref().is_some_and(owner::valid_owner_avatar) {
                return fail("mesh: invalid owner avatar");
            }
            if lamport < 1 {
                return fail("mesh: owner lamport must be at least 1");
            }
            if updated_at < 0 {
                return fail("mesh: owner updatedAt must be non-negative");
            }
        }
        t => return fail(format!("mesh: unknown record type {t:?}")),
    }
    let t = b.typ.as_str();
    let is_card_type = t == TYPE_FOUND || t == TYPE_ADMIT;
    if (!is_card_type && has_card)
        || (t != TYPE_REVOKE && has_revoke)
        || (t != TYPE_NAME && has_name)
        || (t != TYPE_HOST_KEYS && has_keys)
        || (t != TYPE_ACCOUNT && has_account)
        || (t != TYPE_LOCK && has_lock)
        || (t != TYPE_ADMIT && has_via)
        || (t != TYPE_ADDRS && has_addrs)
        || (t != TYPE_OWNER && has_owner)
    {
        return fail("mesh: field does not belong to this record type");
    }
    Ok(())
}

fn check_via(b: &Body) -> Result<(), MeshError> {
    let (Some(via), Some(email), Some(assertion)) = (&b.via, &b.email, &b.assertion) else {
        return fail("mesh: an admit via google needs via, email and assertion");
    };
    if via != VIA_GOOGLE {
        return fail("mesh: an admit via google needs via, email and assertion");
    }
    if email.is_empty() || email.len() > MAX_EMAIL || !valid_hash(assertion) {
        return fail("mesh: admit email or assertion hash");
    }
    Ok(())
}

/// `accountOf`: an account record's binding; `None` is an unbind (`{"sub":null}`).
pub(crate) fn account_of(b: &Body, keys: &[String]) -> Result<Option<Account>, MeshError> {
    let has = |name: &str| keys.iter().any(|k| k == name);
    let Some(sub) = &b.sub else {
        return fail("mesh: account needs sub");
    };
    let has_login_url = b.login_url.is_some() || has("loginUrl");
    let has_login_key = b.login_key.is_some() || has("loginKey");
    let has_account_id = b.account_id.is_some() || has("accountId");
    let has_provider = b.provider.is_some() || has("provider");
    if *sub == Value::Null {
        if has_login_url || has_login_key || has_account_id || has_provider {
            return fail("mesh: an unbind has only sub null");
        }
        return Ok(None);
    }
    let Value::String(sub) = sub else {
        return fail("mesh: account sub");
    };
    if sub.is_empty() || sub.len() > MAX_SUB {
        return fail("mesh: account sub");
    }
    let (Some(login_url), Some(login_key)) = (&b.login_url, &b.login_key) else {
        return fail("mesh: account needs loginUrl and loginKey");
    };
    if !valid_login_url(login_url) {
        return fail("mesh: account needs loginUrl and loginKey");
    }
    let kid_ok = b64::decode_key(&login_key.pub_key)
        .is_some_and(|k| crate::login::login_kid(&k) == login_key.kid);
    if !kid_ok {
        return fail("mesh: account loginKey kid does not match its key");
    }
    let mut account_id = String::new();
    if has_account_id {
        match &b.account_id {
            Some(a) if crate::login::valid_account_id(a) => account_id.clone_from(a),
            _ => return fail("mesh: account accountId"),
        }
    }
    let mut provider = String::new();
    if has_provider {
        match &b.provider {
            Some(p) if crate::login::valid_provider(p) => provider.clone_from(p),
            _ => return fail("mesh: account provider"),
        }
    }
    Ok(Some(Account {
        login_url: login_url.clone(),
        login_key: login_key.clone(),
        sub: sub.clone(),
        account_id,
        provider,
    }))
}

/// `validLoginURL`: an https URL with no path beyond "/" (http only for loopback test services).
pub fn valid_login_url(s: &str) -> bool {
    if s.len() > MAX_LOGIN_URL {
        return false;
    }
    let Some(u) = gourl::parse(s) else {
        return false;
    };
    if u.host.is_empty()
        || !u.raw_query.is_empty()
        || !u.fragment.is_empty()
        || u.user
        || !(u.path.is_empty() || u.path == "/")
    {
        return false;
    }
    u.scheme == "https" || (u.scheme == "http" && gourl::loopback(u.hostname()))
}

/// `ValidAddr`: a canonical "ip:port" or "[ipv6]:port" with no zone, port 1 to 65535, not an IPv4-mapped IPv6 address.
pub fn valid_addr(s: &str) -> bool {
    let Ok(sa) = s.parse::<std::net::SocketAddr>() else {
        return false;
    };
    if sa.port() == 0 {
        return false;
    }
    if let std::net::SocketAddr::V6(v6) = sa
        && (v6.scope_id() != 0 || v6.flowinfo() != 0 || v6.ip().to_ipv4_mapped().is_some())
    {
        return false;
    }
    sa.to_string() == s
}

/// `ValidUser`: a hostkeys login name, `[a-z_][a-z0-9_.-]{0,31}`.
pub fn valid_user(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    for (i, c) in s.chars().enumerate() {
        let lower = c.is_ascii_lowercase() || c == '_';
        if i == 0 && !lower {
            return false;
        }
        if !lower && !c.is_ascii_digit() && c != '.' && c != '-' {
            return false;
        }
    }
    true
}

fn valid_host_key(k: &str) -> bool {
    if k.is_empty() || k.len() > MAX_HOST_KEY_LINE || k.contains(['\r', '\n', '\0']) {
        return false;
    }
    let mut f = k.split_whitespace();
    let (Some(first), Some(_)) = (f.next(), f.next()) else {
        return false;
    };
    first.starts_with("ssh-") || first.starts_with("ecdsa-") || first.starts_with("sk-")
}

/// A record's type-specific members (Go's `Fields`).
#[derive(Debug, Clone, Default)]
pub struct RecordFields {
    pub card: Option<Card>,
    pub subjects: Option<Vec<String>>,
    pub compromised: bool,
    pub subject: String,
    pub name: String,
    pub keys: Option<Vec<String>>,
    pub user: String,
    /// An account record's binding; `None` signs an unbind.
    pub bind: Option<Account>,
    pub on: bool,
    pub addrs: Option<Vec<String>>,
    pub via: String,
    pub email: String,
    pub assertion: String,
    pub owner_name: String,
    pub account_id: String,
    pub avatar: String,
    pub lamport: u64,
    pub updated_at: i64,
}

fn push_nonempty(m: &mut Vec<(String, Value)>, k: &str, v: &str) {
    if !v.is_empty() {
        m.push((k.into(), Value::str(v)));
    }
}

/// `SignV`: builds, signs and verifies a record body of `version` (1 or [`EPOCH_SHARED`]).
#[allow(clippy::too_many_arguments)] // reason: Go's SignV signature, one argument per body head member
pub fn sign_v(
    version: i64,
    id: &PenIdentity,
    ch: ChannelTag,
    mesh: &str,
    typ: &str,
    n: u64,
    prev: Option<&[String]>,
    at: i64,
    f: &RecordFields,
) -> Result<Record, MeshError> {
    let printable = crate::login::is_printable;
    if !printable(&f.email) || f.bind.as_ref().is_some_and(|b| !printable(&b.sub)) {
        return fail("mesh: an email or sub with a control character");
    }
    let mut m: Vec<(String, Value)> = vec![
        ("v".into(), Value::int(version)),
        ("mesh".into(), Value::str(mesh)),
        ("type".into(), Value::str(typ)),
        ("by".into(), Value::str(id.sign_pub_b64())),
        ("n".into(), Value::int(n)),
        ("prev".into(), Value::strings(Some(prev.unwrap_or(&[])))),
        ("at".into(), Value::int(at)),
    ];
    let card = || f.card.as_ref().map_or(Value::Null, Card::to_value);
    match typ {
        TYPE_FOUND => m.push(("card".into(), card())),
        TYPE_ADMIT => {
            m.push(("card".into(), card()));
            push_nonempty(&mut m, "via", &f.via);
            push_nonempty(&mut m, "email", &f.email);
            push_nonempty(&mut m, "assertion", &f.assertion);
        }
        TYPE_ACCOUNT => match &f.bind {
            None => m.push(("sub".into(), Value::Null)),
            Some(a) => {
                m.push(("loginUrl".into(), Value::str(&a.login_url)));
                m.push(("loginKey".into(), a.login_key.to_value()));
                m.push(("sub".into(), Value::str(&a.sub)));
                push_nonempty(&mut m, "accountId", &a.account_id);
                push_nonempty(&mut m, "provider", &a.provider);
            }
        },
        TYPE_LOCK => m.push(("on".into(), Value::Bool(f.on))),
        TYPE_REVOKE => {
            m.push(("subjects".into(), Value::strings(f.subjects.as_deref())));
            m.push(("compromised".into(), Value::Bool(f.compromised)));
        }
        TYPE_NAME => {
            m.push(("subject".into(), Value::str(&f.subject)));
            m.push(("name".into(), Value::str(&f.name)));
        }
        TYPE_HOST_KEYS => {
            m.push((
                "keys".into(),
                Value::strings(Some(f.keys.as_deref().unwrap_or(&[]))),
            ));
            push_nonempty(&mut m, "user", &f.user);
        }
        TYPE_ADDRS => m.push((
            "addrs".into(),
            Value::strings(Some(f.addrs.as_deref().unwrap_or(&[]))),
        )),
        TYPE_OWNER => {
            if version < EPOCH_SHARED {
                return fail(owner::ERR_OWNER_REQUIRES_V2);
            }
            if !owner::valid_owner_name(&f.owner_name) {
                return fail("mesh: invalid owner name");
            }
            if !f.account_id.is_empty() && !owner::valid_owner_account_id(&f.account_id) {
                return fail("mesh: invalid owner accountId");
            }
            if !f.avatar.is_empty() && !owner::valid_owner_avatar(&f.avatar) {
                return fail("mesh: invalid owner avatar");
            }
            if f.lamport < 1 {
                return fail("mesh: owner lamport must be at least 1");
            }
            let updated_at = if f.updated_at == 0 { at } else { f.updated_at };
            m.push(("ownerName".into(), Value::str(&f.owner_name)));
            push_nonempty(&mut m, "accountId", &f.account_id);
            push_nonempty(&mut m, "avatar", &f.avatar);
            m.push(("lamport".into(), Value::int(f.lamport)));
            m.push(("updatedAt".into(), Value::int(updated_at)));
        }
        t => return fail(format!("mesh: unknown record type {t:?}")),
    }
    let body = strictjson::encode(&Value::Object(m));
    let sig = ed25519_sign(id, &digest(&record_prefix(ch), &body));
    let mut r = Record::new(body, sig);
    r.verify(ch)?;
    Ok(r)
}

/// `Sign`: a version 1 record.
#[allow(clippy::too_many_arguments)] // reason: Go's Sign signature, one argument per body head member
pub fn sign(
    id: &PenIdentity,
    ch: ChannelTag,
    mesh: &str,
    typ: &str,
    n: u64,
    prev: Option<&[String]>,
    at: i64,
    f: &RecordFields,
) -> Result<Record, MeshError> {
    sign_v(1, id, ch, mesh, typ, n, prev, at, f)
}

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
