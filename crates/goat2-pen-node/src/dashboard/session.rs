//! The one-time token and the bearer sessions of the page.
//!
//! Op `dashboard` mints a token (only its SHA-256 is kept) and writes the redirect page `dashboard.html` (0600) that
//! opens `http://127.0.0.1:<port>/#t=<token>`: the token rides in the fragment, so it never reaches a server log. The
//! page trades it once, within 10 minutes, for a bearer secret (`POST /api/session`); the redirect file goes as soon as
//! the token is used, expires, is replaced or the dashboard stops. At most 16 sessions live at once (the oldest goes),
//! and each answer to a request carrying a bearer names that session's server id, HMAC-SHA256 over the bearer with a
//! key that never leaves the daemon, so a program that takes the port after the dashboard stops cannot pass for it.
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/daemon/dashboard.go` (`DashboardFile`, `DashboardTokenTTL`,
//! `dashMaxSessions`, `DashboardReply`, `redirectPage`, `randomB64`, `mint`, `expire`, `dropTokenLocked`, `exchange`,
//! `serverID`, `authorized`, `logout`, `close`).

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_pen_store::Home;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use tokio::task::AbortHandle;

/// `DashboardFile`: the redirect page `goat2-pen dashboard` opens; it holds the one-time token.
pub const DASHBOARD_FILE: &str = "dashboard.html";
/// `DashboardTokenTTL`.
pub const TOKEN_TTL: Duration = Duration::from_secs(10 * 60);
/// `dashMaxSessions`.
pub const MAX_SESSIONS: usize = 16;

/// `redirectPage`; `URL` is replaced by the escaped fragment URL.
const REDIRECT_PAGE: &str = "<!doctype html>\n<meta charset=\"utf-8\">\n<meta name=\"referrer\" content=\"no-referrer\">\n<meta http-equiv=\"refresh\" content=\"0; url=URL\">\n<title>goat2-pen dashboard</title>\n<p><a href=\"URL\">goat2-pen dashboard 열기 · open the goat2-pen dashboard</a></p>\n";

/// `DashboardReply`, the answer of op `dashboard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DashboardReply {
    /// Carries the one-time token in its fragment.
    pub url: String,
    pub file: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: i64,
}

/// `randomB64`: 32 random bytes, base64url without padding (43 characters).
pub fn random_b64() -> String {
    let b: [u8; 32] = rand::random();
    URL_SAFE_NO_PAD.encode(b)
}

/// `html.EscapeString`.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            c => out.push(c),
        }
    }
    out
}

/// The redirect page for `url`.
pub fn redirect_page(url: &str) -> String {
    REDIRECT_PAGE.replace("URL", &html_escape(url))
}

/// `serverID`: HMAC-SHA256(key, bearer), base64url (RFC 2104 over SHA-256's 64-byte block; the key is 32 bytes).
pub fn server_id(key: &[u8; 32], bearer: &str) -> String {
    let mut block = [0u8; 64];
    block[..32].copy_from_slice(key);
    let pad = |b: u8| block.map(|k| k ^ b);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(bearer.as_bytes())
        .finalize();
    let outer = Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize();
    URL_SAFE_NO_PAD.encode(outer)
}

fn sha(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}

struct Token {
    hash: [u8; 32],
    expires_ms: i64,
}

/// The outstanding token and the live sessions (bearer hashes with their creation order).
#[derive(Default)]
pub(crate) struct Sessions {
    token: Option<Token>,
    expiry: Option<AbortHandle>,
    sessions: HashMap<[u8; 32], u64>,
    next: u64,
}

impl Sessions {
    /// The part of `mint` after the redirect file is written: `tok` replaces the outstanding token. Returns its hash,
    /// which the expiry timer names.
    pub fn set_token(&mut self, tok: &str, expires_ms: i64) -> [u8; 32] {
        let hash = sha(tok);
        self.token = Some(Token { hash, expires_ms });
        if let Some(old) = self.expiry.take() {
            old.abort();
        }
        hash
    }

    /// The timer that expires the token just set.
    pub fn set_expiry(&mut self, timer: AbortHandle) {
        if let Some(old) = self.expiry.replace(timer) {
            old.abort();
        }
    }

    /// `expire`: drops the token only if it is still the one the timer was set for.
    pub fn expire(&mut self, hash: &[u8; 32], home: &Home) {
        if self.token.as_ref().is_some_and(|t| &t.hash == hash) {
            self.drop_token(home);
        }
    }

    /// `dropTokenLocked`.
    fn drop_token(&mut self, home: &Home) {
        self.token = None;
        if let Some(t) = self.expiry.take() {
            t.abort();
        }
        let _ = std::fs::remove_file(home.path(DASHBOARD_FILE));
    }

    /// `exchange`: the token for a bearer secret, once, before it expires.
    pub fn exchange(&mut self, tok: &str, now_ms: i64, home: &Home) -> Option<String> {
        let h = sha(tok);
        let expires_ms = match &self.token {
            Some(t) if bool::from(t.hash.ct_eq(&h)) => t.expires_ms,
            _ => return None,
        };
        self.drop_token(home);
        if now_ms >= expires_ms {
            return None;
        }
        let bearer = random_b64();
        if self.sessions.len() >= MAX_SESSIONS
            && let Some(oldest) = self
                .sessions
                .iter()
                .min_by_key(|(_, n)| **n)
                .map(|(k, _)| *k)
        {
            self.sessions.remove(&oldest);
        }
        self.next += 1;
        self.sessions.insert(sha(&bearer), self.next);
        Some(bearer)
    }

    /// `authorized`.
    pub fn authorized(&self, bearer: &str) -> bool {
        self.sessions.contains_key(&sha(bearer))
    }

    /// `logout`.
    pub fn logout(&mut self, bearer: &str) {
        self.sessions.remove(&sha(bearer));
    }

    /// `close`'s part: every session and the token go.
    pub fn close(&mut self, home: &Home) {
        self.sessions.clear();
        self.drop_token(home);
    }

    /// How many sessions live.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Whether a token is outstanding.
    #[cfg(test)]
    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_pen_proto::wire::ChannelTag;

    fn home() -> (tempfile::TempDir, Home) {
        let d = tempfile::tempdir().unwrap();
        let h = Home::open_dir_with(ChannelTag::Release, &d.path().join("pen"), Some(d.path()))
            .unwrap();
        (d, h)
    }

    #[test]
    fn a_token_trades_once_and_only_before_it_expires() {
        let (_d, h) = home();
        let mut s = Sessions::default();
        h.write_atomic(DASHBOARD_FILE, b"x", 0o600).unwrap();
        s.set_token("tok", 1_000);
        assert_eq!(s.exchange("other", 0, &h), None);
        assert!(
            h.path(DASHBOARD_FILE).exists(),
            "a wrong token leaves the link in place"
        );
        let b = s.exchange("tok", 999, &h).unwrap();
        assert_eq!(b.len(), 43);
        assert!(s.authorized(&b));
        assert!(
            !h.path(DASHBOARD_FILE).exists(),
            "the link goes once it is used"
        );
        assert_eq!(s.exchange("tok", 999, &h), None, "a token trades once");
        s.set_token("late", 1_000);
        assert_eq!(
            s.exchange("late", 1_000, &h),
            None,
            "an expired token trades for nothing"
        );
        assert!(!s.has_token(), "and is gone");
        s.logout(&b);
        assert!(!s.authorized(&b));
    }

    #[test]
    fn the_oldest_session_goes_past_sixteen() {
        let (_d, h) = home();
        let mut s = Sessions::default();
        let mut bearers = Vec::new();
        for i in 0..=MAX_SESSIONS {
            s.set_token(&format!("t{i}"), 10);
            bearers.push(s.exchange(&format!("t{i}"), 0, &h).unwrap());
        }
        assert_eq!(s.len(), MAX_SESSIONS);
        assert!(!s.authorized(&bearers[0]));
        assert!(bearers[1..].iter().all(|b| s.authorized(b)));
        s.close(&h);
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn the_redirect_page_escapes_its_url_as_go_does() {
        assert_eq!(html_escape(r#"a&'<>"b"#), "a&amp;&#39;&lt;&gt;&#34;b");
        let p = redirect_page("http://127.0.0.1:1/#t=x");
        assert!(p.contains("content=\"0; url=http://127.0.0.1:1/#t=x\""));
        assert!(p.ends_with("open the goat2-pen dashboard</a></p>\n"));
    }

    #[test]
    fn server_ids_differ_by_bearer_and_key() {
        let a = server_id(&[1; 32], "b");
        assert_eq!(a.len(), 43);
        assert_ne!(a, server_id(&[1; 32], "c"));
        assert_ne!(a, server_id(&[2; 32], "b"));
        // the hmac crate (Go's crypto/hmac) agrees
        use hmac::{Hmac, Mac as _};
        let mut m = <Hmac<Sha256>>::new_from_slice(&[7; 32]).unwrap();
        m.update(b"bearer");
        assert_eq!(
            server_id(&[7; 32], "bearer"),
            URL_SAFE_NO_PAD.encode(m.finalize().into_bytes())
        );
    }
}
