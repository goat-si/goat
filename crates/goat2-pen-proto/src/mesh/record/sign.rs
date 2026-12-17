//! Building and signing record bodies (Go's `Fields`, `SignV`, `Sign`).

use super::*;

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
