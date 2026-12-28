//! Which relays carry this node's traffic (primary) and which only take over when every primary is unusable (standby).
//!
//! A role belongs to a relay origin, never to a list: relay lists, invite tokens and pairing codes stay plain URLs, so
//! older builds read them unchanged. A relay without a recorded role is primary.

use std::collections::BTreeMap;

use crate::strictjson::{Fields, Value};
use crate::wire::relay_key;

/// The note after a relay in a compiled list that marks it standby. It sits in the comment, so a reader that knows no
/// roles still reads the plain URL.
pub const STANDBY_NOTE: &str = "role=standby";

/// A relay's role.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RelayRole {
    /// Dialed first, and kept connected by a node that lists it.
    #[default]
    Primary,
    /// Dialed only once every primary failed or stayed silent; a node connects to it only while its primaries are down.
    Standby,
}

/// The recorded roles, by relay origin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayRoles(BTreeMap<String, RelayRole>);

impl RelayRoles {
    /// Every relay primary.
    pub fn new() -> Self {
        Self::default()
    }

    /// The roles a compiled relay list names: standby for a line whose comment holds [`STANDBY_NOTE`].
    pub fn from_list_file(text: &str) -> Self {
        let mut roles = Self::default();
        for line in text.lines() {
            if let Some((url, note)) = line.split_once('#')
                && !url.trim().is_empty()
                && note.split_whitespace().any(|w| w == STANDBY_NOTE)
            {
                roles.set(url.trim(), RelayRole::Standby);
            }
        }
        roles
    }

    /// The role of `url`, whatever its spelling.
    pub fn role(&self, url: &str) -> RelayRole {
        self.0.get(&relay_key(url)).copied().unwrap_or_default()
    }

    /// Whether `url` is a standby relay.
    pub fn is_standby(&self, url: &str) -> bool {
        self.role(url) == RelayRole::Standby
    }

    /// Whether a node configured with `configured` keeps `url` in reserve: it is standby and the node has a primary.
    /// A node that lists standby relays only has nothing to stand by for and uses them as its relays.
    pub fn stands_by(&self, configured: &[String], url: &str) -> bool {
        self.is_standby(url) && configured.iter().any(|u| !self.is_standby(u))
    }

    /// Records a role.
    pub fn set(&mut self, url: &str, role: RelayRole) {
        self.0.insert(relay_key(url), role);
    }

    /// Forgets the recorded role; whether there was one.
    pub fn unset(&mut self, url: &str) -> bool {
        self.0.remove(&relay_key(url)).is_some()
    }

    /// These roles with those of `over` replacing them.
    pub fn overlaid(mut self, over: &Self) -> Self {
        self.0.extend(over.0.iter().map(|(k, r)| (k.clone(), *r)));
        self
    }

    /// The saved form: `{"primary": [..], "standby": [..]}`.
    pub fn to_value(&self) -> Value {
        let of = |role| -> Vec<String> {
            self.0
                .iter()
                .filter(|(_, r)| **r == role)
                .map(|(k, _)| k.clone())
                .collect()
        };
        Value::Object(vec![
            (
                "primary".into(),
                Value::strings(Some(&of(RelayRole::Primary))),
            ),
            (
                "standby".into(),
                Value::strings(Some(&of(RelayRole::Standby))),
            ),
        ])
    }

    /// Reads the saved form.
    pub fn from_value(v: &Value) -> Result<Self, String> {
        let f = Fields::of(v, &["primary", "standby"]).map_err(|e| e.to_string())?;
        let mut roles = Self::default();
        for (name, role) in [
            ("primary", RelayRole::Primary),
            ("standby", RelayRole::Standby),
        ] {
            for u in f
                .strings(name)
                .map_err(|e| e.to_string())?
                .unwrap_or_default()
            {
                roles.set(&u, role);
            }
        }
        Ok(roles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "https://a.example";
    const B: &str = "https://b.example";

    #[test]
    fn a_relay_without_a_role_is_primary_and_a_role_follows_the_origin() {
        let mut r = RelayRoles::new();
        assert_eq!(r.role(A), RelayRole::Primary);
        r.set("wss://B.example:443/", RelayRole::Standby);
        assert!(r.is_standby(B));
        assert!(r.unset(B));
        assert!(!r.is_standby(B) && !r.unset(B));
    }

    #[test]
    fn a_list_note_marks_standby_and_leaves_the_url_readable_for_older_parsers() {
        let r = RelayRoles::from_list_file(&format!(
            "# role=standby is a note, not a relay\n{A}\n{B}  # role=standby second site\n"
        ));
        assert!(!r.is_standby(A) && r.is_standby(B));
        assert_eq!(r.0.len(), 1);
    }

    #[test]
    fn a_standby_relay_is_held_back_only_beside_a_primary() {
        let mut r = RelayRoles::new();
        r.set(B, RelayRole::Standby);
        assert!(r.stands_by(&[A.into(), B.into()], B));
        assert!(!r.stands_by(&[A.into(), B.into()], A));
        assert!(!r.stands_by(&[B.into()], B));
    }

    #[test]
    fn saved_roles_read_back_and_override_the_compiled_ones() {
        let mut compiled = RelayRoles::new();
        compiled.set(A, RelayRole::Standby);
        let mut own = RelayRoles::new();
        own.set(A, RelayRole::Primary);
        own.set(B, RelayRole::Standby);
        let read = RelayRoles::from_value(&own.to_value()).unwrap();
        assert_eq!(read, own);
        let all = compiled.overlaid(&read);
        assert!(!all.is_standby(A) && all.is_standby(B));
    }
}
