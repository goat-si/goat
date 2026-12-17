//! The in-band `auth:<seq>:<token>` entitlement renewal strings.
//!
//! Owner: lane P1-A (proto). Ports: `pen/internal/wire/authrefresh.go` (the four strings), the node's side
//! `pen/internal/relay/uplink.go:412-416,560-617` (`RefreshAuth`, `authReply`) and `pen/internal/relay/socket.go:178-189`
//! (`printableReason`), and the relay's side `pen/internal/relayserver/authrefresh.go:42-110` (`renewUplinkAuth`).
//!
//! After authentication a relay that takes renewals sends [`CAP`]; the node then sends `auth:<seq>:<token>` on the
//! live uplink, and the relay answers `auth-ok:<seq>:<exp>` or `auth-no:<seq>:<reason>` (contract "Entitlement renewal on
//! the uplink", v1.21).

use std::time::Duration;

/// The relay's capability text (`wire.AuthRefreshCap`).
pub const CAP: &str = "cap:1:auth-refresh";
/// The node's renewal prefix (`wire.AuthRefreshPrefix`).
pub const PREFIX: &str = "auth:";
/// The relay's acceptance prefix (`wire.AuthRefreshOK`).
pub const OK_PREFIX: &str = "auth-ok:";
/// The relay's refusal prefix (`wire.AuthRefreshNo`).
pub const NO_PREFIX: &str = "auth-no:";

/// The bound on the write of one renewal (`uplink.go:546-547`).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// The most digits a sequence number may have (`authrefresh.go:29`).
pub const MAX_SEQ_DIGITS: usize = 20;
/// The least time between two renewals of one uplink on the relay (`authrefresh.go:33`).
pub const RELAY_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// `printableReason` keeps at most this many bytes (`relay/socket.go:154-156`).
pub const MAX_REASON: usize = 123;

/// `RefreshAuth` refuses a token that is empty after trimming or holds CR, LF or ':' (`uplink.go:565-568`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAToken;

impl std::fmt::Display for NotAToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("relay: not an entitlement token")
    }
}

impl std::error::Error for NotAToken {}

/// The node's renewal line for sequence number `seq` (the node numbers renewals from 1 on each socket,
/// `uplink.go:574`). The token is trimmed of white space as Go does.
pub fn request(seq: u64, token: &str) -> Result<String, NotAToken> {
    let token = token.trim_matches(go_space);
    if token.is_empty() || token.contains(['\r', '\n', ':']) {
        return Err(NotAToken);
    }
    Ok(format!("{PREFIX}{seq}:{token}"))
}

/// A renewal line as the relay reads it (`authrefresh.go:43-48`): the sequence number (1 to 20 ASCII digits, kept as
/// text) and the token (everything after the second ':'). `None` for a text without the `auth:` prefix (not a renewal
/// at all) or with a bad sequence number, on which the relay closes the uplink 1003 (`CodeUnsupported`).
pub fn parse_request(text: &str) -> Option<(&str, &str)> {
    // The relay dispatches on the prefix before it parses (`relayserver.go:1821`): no prefix, no renewal.
    let rest = text.strip_prefix(PREFIX)?;
    let (seq, token) = rest.split_once(':')?;
    if seq.is_empty() || seq.len() > MAX_SEQ_DIGITS || !seq.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((seq, token))
}

/// The relay's acceptance, with the new expiry in Unix seconds (`authrefresh.go:109`).
pub fn ok_line(seq: &str, expires_at: i64) -> String {
    format!("{OK_PREFIX}{seq}:{expires_at}")
}

/// The relay's refusal (`authrefresh.go:49`).
pub fn no_line(seq: &str, reason: &str) -> String {
    format!("{NO_PREFIX}{seq}:{reason}")
}

/// A text message a node reads on its uplink, as `readLoop` sorts it (`uplink.go:404-417`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayText<'a> {
    /// [`CAP`]: the uplink may renew in band.
    Cap,
    /// An answer to the renewal numbered `seq` (the text up to the first ':' after the prefix).
    Reply { seq: &'a str, outcome: Reply<'a> },
    /// Anything else (`pong` and unknown texts), which the node ignores.
    Other,
}

/// The outcome of one renewal as `RefreshAuth` reads it (`uplink.go:590-597`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply<'a> {
    /// `auth-ok`: the relay took the token.
    Ok,
    /// `auth-no`: refused; `reason` is the raw text after the second ':' (empty when there is none).
    No { reason: &'a str },
}

/// Sort one relay text (`uplink.go:404-417`, `authReply` at `:600-617`).
pub fn parse_relay_text(text: &str) -> RelayText<'_> {
    if text == CAP {
        return RelayText::Cap;
    }
    let (rest, ok) = if let Some(rest) = text.strip_prefix(OK_PREFIX) {
        (rest, true)
    } else if let Some(rest) = text.strip_prefix(NO_PREFIX) {
        (rest, false)
    } else {
        return RelayText::Other;
    };
    // authReply strips the ok prefix and then the no prefix (so "auth-ok:auth-no:..." loses both) and cuts at the
    // first ':'; RefreshAuth cuts the reason after it.
    let rest = if ok {
        rest.strip_prefix(NO_PREFIX).unwrap_or(rest)
    } else {
        rest
    };
    let seq = rest.split_once(':').map_or(rest, |(s, _)| s);
    let outcome = if ok {
        Reply::Ok
    } else {
        let after = text.strip_prefix(NO_PREFIX).unwrap_or(text);
        Reply::No {
            reason: after.split_once(':').map_or("", |(_, r)| r),
        }
    };
    RelayText::Reply { seq, outcome }
}

/// The error text `RefreshAuth` returns for a refusal (`uplink.go:596`).
pub fn refused_error(reason: &str) -> String {
    format!(
        "relay refused the renewed entitlement: {}",
        printable_reason(reason)
    )
}

/// `printableReason` (`relay/socket.go:178-189`): printable ASCII bytes only, at most [`MAX_REASON`], `refused` when none.
pub fn printable_reason(reason: &str) -> String {
    let kept: String = reason
        .bytes()
        .filter(|b| (0x20..0x7f).contains(b))
        .take(MAX_REASON)
        .map(char::from)
        .collect();
    if kept.is_empty() {
        "refused".to_owned()
    } else {
        kept
    }
}

/// `unicode.IsSpace`, which `strings.TrimSpace` uses; it equals Rust's White_Space property.
fn go_space(c: char) -> bool {
    c.is_whitespace()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_request_lines() {
        assert_eq!(request(1, " tok.en \t").as_deref(), Ok("auth:1:tok.en"));
        for bad in ["", " \n ", "a:b", "a\rb", "a\nb"] {
            assert_eq!(request(7, bad), Err(NotAToken), "{bad:?}");
        }
    }

    #[test]
    fn relay_reads_requests_like_renew_uplink_auth() {
        assert_eq!(parse_request("auth:12:x:y"), Some(("12", "x:y")));
        assert_eq!(parse_request("auth:12:"), Some(("12", "")));
        assert_eq!(
            parse_request("auth:01234567890123456789:t"),
            Some(("01234567890123456789", "t"))
        );
        for bad in [
            "auth::t",
            "auth:1a:t",
            "auth:+1:t",
            "auth:12",
            "auth:012345678901234567890:t",
        ] {
            assert_eq!(parse_request(bad), None, "{bad:?}");
        }
        assert_eq!(ok_line("3", 1_700_000_000), "auth-ok:3:1700000000");
        assert_eq!(no_line("3", "too soon"), "auth-no:3:too soon");
    }

    #[test]
    fn node_sorts_relay_texts_like_read_loop() {
        assert_eq!(parse_relay_text(CAP), RelayText::Cap);
        assert_eq!(parse_relay_text("pong"), RelayText::Other);
        assert_eq!(parse_relay_text("cap:1:auth-refresh "), RelayText::Other);
        assert_eq!(
            parse_relay_text("auth-ok:4:1700000000"),
            RelayText::Reply {
                seq: "4",
                outcome: Reply::Ok
            }
        );
        assert_eq!(
            parse_relay_text("auth-no:5:entitlement node mismatch"),
            RelayText::Reply {
                seq: "5",
                outcome: Reply::No {
                    reason: "entitlement node mismatch"
                }
            }
        );
        assert_eq!(
            parse_relay_text("auth-no:6"),
            RelayText::Reply {
                seq: "6",
                outcome: Reply::No { reason: "" }
            }
        );
        assert_eq!(
            parse_relay_text("auth-ok:auth-no:7:x"),
            RelayText::Reply {
                seq: "7",
                outcome: Reply::Ok
            }
        );
        assert_eq!(
            parse_relay_text("auth-no:auth-no:8:x"),
            RelayText::Reply {
                seq: "auth-no",
                outcome: Reply::No { reason: "8:x" }
            }
        );
        assert_eq!(
            refused_error("bad\u{7}x"),
            "relay refused the renewed entitlement: badx"
        );
        assert_eq!(printable_reason("\u{1}\u{2}"), "refused");
        assert_eq!(printable_reason(&"a".repeat(200)).len(), MAX_REASON);
    }
}
