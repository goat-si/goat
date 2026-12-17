//! A credential string in a control request or reply: wiped when dropped and before every replacement, and never
//! printed by Debug.

use super::godecode::GoDecode;
use super::gojson::{Error, Value};
use serde::{Serialize, Serializer};
use zeroize::{Zeroize, Zeroizing};

/// A credential string (a token, code, key, challenge, signature or a URL that carries one).
///
/// Its bytes are wiped when it is dropped and before a later duplicate member replaces it (Go's last-wins decoding).
/// It serializes as a plain JSON string, so the Go byte-exact encodings stay as they were. Debug prints `<redacted>`,
/// or `""` when it is empty, and never builds a plaintext copy. Read the value through [Deref](std::ops::Deref).
#[derive(Clone, Default, Eq, PartialEq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// The credential is empty (Go's omitempty).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Replace the value with text, wiping the old bytes first.
    fn replace(&mut self, text: &str) {
        self.0.zeroize();
        self.0.reserve_exact(text.len());
        self.0.push_str(text);
    }
}

impl std::ops::Deref for Secret {
    type Target = str;
    fn deref(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for Secret {
    fn as_ref(&self) -> &str {
        self.0.as_str()
    }
}

impl PartialEq<str> for Secret {
    fn eq(&self, other: &str) -> bool {
        self.0.as_str() == other
    }
}

impl PartialEq<&str> for Secret {
    fn eq(&self, other: &&str) -> bool {
        self.0.as_str() == *other
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        let mut secret = Self::default();
        secret.replace(text);
        secret
    }
}

/// Takes the String's buffer as it is, so no unwiped copy is left behind.
impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.is_empty() {
            "\"\""
        } else {
            "<redacted>"
        })
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

/// A Go string field: null leaves it unchanged, a string replaces it (after the old bytes are wiped), anything else is
/// an error.
impl GoDecode for Secret {
    fn go_decode(&mut self, value: &Value) -> Result<(), Error> {
        match value {
            Value::Null => Ok(()),
            Value::String(text) => {
                self.replace(text);
                Ok(())
            }
            _ => Err(Error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_and_serializes_plain() {
        let secret = Secret::from("tok-secret");
        assert_eq!(format!("{secret:?}"), "<redacted>");
        assert_eq!(format!("{:?}", Secret::default()), "\"\"");
        assert_eq!(
            super::super::goencode::marshal(&secret).unwrap(),
            b"\"tok-secret\""
        );
        assert!(secret == "tok-secret" && &*secret == "tok-secret");
    }

    #[test]
    fn decodes_with_go_string_rules() {
        let mut secret = Secret::from("old");
        secret.go_decode(&Value::Null).unwrap();
        assert_eq!(secret, "old");
        secret.go_decode(&Value::String("new".into())).unwrap();
        assert_eq!(secret, "new");
        assert!(secret.go_decode(&Value::Bool(true)).is_err());
        assert_eq!(secret, "new");
    }
}
