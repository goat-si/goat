//! The per-type body rules of Go's `checkBody` and the field validators they use.

use super::*;

pub(super) fn check_head(b: &Body) -> Result<(), MeshError> {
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

pub(super) fn check_body(b: &mut Body, keys: &[String], ch: ChannelTag) -> Result<(), MeshError> {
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
