//! A Slack credential held only as long as it is needed: wiped from memory when dropped
//! (`zeroize`) and never printed by `Debug`.

use std::fmt;

use zeroize::Zeroizing;

/// A bot, app or user token. Its bytes are zeroed on drop; `Debug` shows no part of it.
pub struct SecretToken(Zeroizing<String>);

impl SecretToken {
    pub fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// The token itself, for the one header or request field that carries it.
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }

    /// `Bearer <token>` as a header value marked sensitive (hidden from HTTP debug output).
    pub fn bearer(&self) -> Option<reqwest::header::HeaderValue> {
        let line = Zeroizing::new(format!("Bearer {}", self.expose()));
        let mut value = reqwest::header::HeaderValue::from_str(line.as_str()).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

impl fmt::Debug for SecretToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretToken([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_token_and_the_header_is_sensitive() {
        let token = SecretToken::new("xoxb-1-secret".into());
        assert_eq!(format!("{token:?}"), "SecretToken([redacted])");
        let header = token.bearer().expect("valid header");
        assert!(header.is_sensitive());
        assert_eq!(header.to_str().expect("ascii"), "Bearer xoxb-1-secret");
        assert!(SecretToken::new("bad\nvalue".into()).bearer().is_none());
    }
}
