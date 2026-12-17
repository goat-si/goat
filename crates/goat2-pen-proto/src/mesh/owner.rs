//! Mesh owner metadata (Pen 2, shared epoch): validation and the winning owner record, as `pen/internal/mesh/owner.go`.

use unicode_general_category::{GeneralCategory, get_general_category};

use super::gourl;
use super::record::{Record, node_id_of};

/// The longest owner display name, in code points.
pub const MAX_OWNER_NAME_RUNES: usize = 64;
/// The longest owner account id, in bytes.
pub const MAX_OWNER_ACCOUNT_ID_LEN: usize = 255;
/// The longest owner avatar, in bytes.
pub const MAX_OWNER_AVATAR_LEN: usize = 512;
/// The longest non-URL avatar token, in code points.
pub const MAX_OWNER_AVATAR_TOKEN_RUNES: usize = 64;

/// `ErrOwnerRequiresV2`.
pub const ERR_OWNER_REQUIRES_V2: &str = "mesh: owner record requires protocol version 2";

fn cat(c: char) -> GeneralCategory {
    get_general_category(c)
}

/// `unicode.IsControl` (Cc), `Cf`, `Zl` or `Zp`.
fn control_format_or_separator(c: char) -> bool {
    matches!(
        cat(c),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    )
}

/// `ValidOwnerName`.
pub fn valid_owner_name(s: &str) -> bool {
    let n = s.chars().count();
    if !(1..=MAX_OWNER_NAME_RUNES).contains(&n) || s.trim().is_empty() {
        return false;
    }
    !s.chars().any(control_format_or_separator)
}

/// `ValidOwnerAccountID`.
pub fn valid_owner_account_id(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_OWNER_ACCOUNT_ID_LEN {
        return false;
    }
    !s.chars()
        .any(|c| c.is_whitespace() || control_format_or_separator(c))
}

/// `ValidOwnerAvatar`: a safe https URL, or a short token or emoji sequence.
pub fn valid_owner_avatar(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_OWNER_AVATAR_LEN {
        return false;
    }
    if s.starts_with("https://") {
        if s.chars()
            .any(|c| c.is_whitespace() || control_format_or_separator(c))
        {
            return false;
        }
        let Some(u) = gourl::parse(s) else {
            return false;
        };
        return u.scheme == "https"
            && u.opaque.is_empty()
            && !u.user
            && !u.host.is_empty()
            && !u.hostname().is_empty();
    }
    if s.chars().count() > MAX_OWNER_AVATAR_TOKEN_RUNES {
        return false;
    }
    let mut visible = false;
    for r in s.chars() {
        if r == ':'
            || r == '/'
            || r == '\\'
            || r.is_whitespace()
            || matches!(
                cat(r),
                GeneralCategory::Control
                    | GeneralCategory::LineSeparator
                    | GeneralCategory::ParagraphSeparator
            )
        {
            return false;
        }
        if cat(r) == GeneralCategory::Format && r != '\u{200d}' {
            return false;
        }
        if r != '\u{200d}' && r != '\u{fe0f}' {
            visible = true;
        }
    }
    visible
}

/// The mesh's resolved owner metadata from the winning signed owner record (Go's `Owner`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owner {
    pub owner_name: String,
    pub account_id: String,
    pub avatar: String,
    pub lamport: u64,
    pub updated_at: i64,
    pub signer_node_id: String,
    pub sign_pub: String,
    pub record_hash: String,
}

impl Owner {
    /// `Owner`'s JSON in Go's field order (`omitempty` members left out when empty).
    pub fn to_value(&self) -> crate::strictjson::Value {
        use crate::strictjson::Value;
        let mut m = vec![("ownerName".into(), Value::str(&self.owner_name))];
        if !self.account_id.is_empty() {
            m.push(("accountId".into(), Value::str(&self.account_id)));
        }
        if !self.avatar.is_empty() {
            m.push(("avatar".into(), Value::str(&self.avatar)));
        }
        m.push(("lamport".into(), Value::int(self.lamport)));
        m.push(("updatedAt".into(), Value::int(self.updated_at)));
        m.push(("signerNodeId".into(), Value::str(&self.signer_node_id)));
        if !self.sign_pub.is_empty() {
            m.push(("signPub".into(), Value::str(&self.sign_pub)));
        }
        if !self.record_hash.is_empty() {
            m.push(("recordHash".into(), Value::str(&self.record_hash)));
        }
        Value::Object(m)
    }
}

/// `ownerFromRecord`.
pub(crate) fn owner_from_record(r: &Record) -> Option<Owner> {
    let (Some(name), Some(lamport), Some(updated_at)) =
        (&r.b.owner_name, r.b.lamport, r.b.updated_at)
    else {
        return None;
    };
    Some(Owner {
        owner_name: name.clone(),
        account_id: r.b.account_id.clone().unwrap_or_default(),
        avatar: r.b.avatar.clone().unwrap_or_default(),
        lamport,
        updated_at,
        signer_node_id: node_id_of(&r.b.by),
        sign_pub: r.b.by.clone(),
        record_hash: r.hash.clone(),
    })
}

/// `ownerBetter`: (lamport, updatedAt, signerNodeId) larger wins, then the signer counter and the raw hash.
pub(crate) fn owner_better(a: &Record, b: &Record) -> bool {
    let (la, lb) = (a.b.lamport.unwrap_or(0), b.b.lamport.unwrap_or(0));
    if la != lb {
        return la > lb;
    }
    let (ua, ub) = (a.b.updated_at.unwrap_or(0), b.b.updated_at.unwrap_or(0));
    if ua != ub {
        return ua > ub;
    }
    let (na, nb) = (node_id_of(&a.b.by), node_id_of(&b.b.by));
    if na != nb {
        return na > nb;
    }
    if a.b.n != b.b.n {
        return a.b.n > b.b.n;
    }
    a.sum > b.sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_values_as_go() {
        assert!(valid_owner_name("Jun"));
        assert!(!valid_owner_name("  "));
        assert!(!valid_owner_name("a\u{200b}b"));
        assert!(valid_owner_avatar("https://example.com/a.png"));
        assert!(!valid_owner_avatar("javascript:alert(1)"));
        assert!(valid_owner_avatar("\u{1F410}"));
        assert!(!valid_owner_avatar("\u{200d}\u{fe0f}"));
        assert!(!valid_owner_account_id("a b"));
    }
}
