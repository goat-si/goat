//! `code_join_start.address` as the host checks it before anything reaches Pen (Pen CONTRACT v1.18 "Code join", by
//! MagicDNS name). Pure: no I/O, no DNS.
//!
//! Two forms, nothing else:
//! - a bare canonical IP literal (the host adds the channel's direct port) inside Pen's code join ranges: RFC 1918,
//!   Tailscale's 100.64.0.0/10 and ULA fc00::/7, as Pen's `validateCodeJoinAddress`; loopback, unspecified,
//!   link-local, multicast, IPv4-mapped and public addresses are refused here instead of being left to Pen;
//! - a Tailscale MagicDNS name and port, `<node>.<tailnet>.ts.net:<port>`, by the rules of Pen's
//!   `magicdns.SplitHostPort` (LDH labels of 1 to 63, at least four labels, at most 253 bytes, case and one trailing
//!   dot ignored, port 1 to 65535 without leading zeros), restricted further to ASCII letters, digits, dots, hyphens
//!   and one colon: no brackets, userinfo, path, scheme or whitespace. It is sent only to a Pen whose `status` lists
//!   [MAGICDNS_FEATURE]; that Pen resolves the name only at Tailscale's resolver and dials only tailnet addresses.
//!
//! Any port is taken with a name, as Pen's contract takes it: the name already pins the dial to tailnet addresses and
//! the code shown on both screens authenticates the machine reached.

use std::net::IpAddr;

use serde_json::{Value, json};

use crate::{CommandError, Reason, command_error};

/// The `status` feature of a Pen that takes a MagicDNS name in `join.code` (Pen v1.18).
pub const MAGICDNS_FEATURE: &str = "join.code.magicdns/1";

const MAGICDNS_SUFFIX: &str = ".ts.net";
const MAX_NAME: usize = 253;

/// Where a code join goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeJoinTarget {
    /// A LAN or tailnet IP; Pen dials it on the channel's direct port.
    Ip(IpAddr),
    /// A MagicDNS name (lowercase, no trailing dot) and the port given with it.
    MagicDns { name: String, port: u16 },
}

impl CodeJoinTarget {
    /// `join.code`'s `address`.
    pub fn pen_address(&self, direct_port: u16) -> String {
        match self {
            Self::Ip(ip) => std::net::SocketAddr::new(*ip, direct_port).to_string(),
            Self::MagicDns { name, port } => format!("{name}:{port}"),
        }
    }

    /// Whether Pen must list [MAGICDNS_FEATURE] for this target.
    pub fn needs_magicdns(&self) -> bool {
        matches!(self, Self::MagicDns { .. })
    }
}

/// Why the host refuses a code join address; [CodeJoinRefusal::code] is the stable `details.refusal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeJoinRefusal {
    /// Not an IP literal nor `name:port`: whitespace, userinfo, a path, a scheme, brackets, a non-canonical IP or an
    /// IP with a port.
    Malformed,
    /// A MagicDNS name without `:<port>`.
    MissingPort,
    /// A port that is not 1 to 65535 written without leading zeros.
    BadPort,
    /// A name that is not `<node>.<tailnet>.ts.net`.
    NotMagicDns,
    /// An IP outside the private LAN and tailnet ranges.
    NotAllowed,
    /// This machine's Pen does not list [MAGICDNS_FEATURE].
    PenTooOld,
}

impl CodeJoinRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Malformed => "code_join_address_malformed",
            Self::MissingPort => "code_join_address_missing_port",
            Self::BadPort => "code_join_address_bad_port",
            Self::NotMagicDns => "code_join_address_not_magicdns",
            Self::NotAllowed => "code_join_address_not_allowed",
            Self::PenTooOld => "code_join_pen_too_old",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::Malformed => {
                "Enter the other machine's Tailscale IP, or its MagicDNS name and port (studio.tail1234.ts.net:47021), with no spaces, scheme or path."
            }
            Self::MissingPort => {
                "Add the port after the MagicDNS name, as in studio.tail1234.ts.net:47021."
            }
            Self::BadPort => "The port must be a number from 1 to 65535.",
            Self::NotMagicDns => {
                "Only Tailscale MagicDNS names (<machine>.<tailnet>.ts.net) can be joined by name; use the machine's Tailscale IP otherwise."
            }
            Self::NotAllowed => {
                "That address is not on your tailnet or a private LAN; use the other machine's Tailscale IP (100.x) or its MagicDNS name."
            }
            Self::PenTooOld => {
                "This machine's Pen is too old to join by MagicDNS name; update GOAT, or join with the other machine's Tailscale IP."
            }
        }
    }

    fn reason(self) -> Reason {
        match self {
            Self::PenTooOld => Reason::NotAvailable,
            _ => Reason::InvalidRequest,
        }
    }

    /// The command error: reason, advice and `details: {"refusal": code}`.
    pub fn command_error(self) -> CommandError {
        let mut err = command_error(self.reason(), self.message());
        err.details = Some(json!({ "refusal": self.code() }));
        err
    }
}

/// Reads `code_join_start.address`.
pub fn parse_code_join_address(raw: &str) -> Result<CodeJoinTarget, CodeJoinRefusal> {
    if raw.is_empty()
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    {
        return Err(CodeJoinRefusal::Malformed);
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        if ip.to_string() != raw {
            return Err(CodeJoinRefusal::Malformed);
        }
        return if allowed_ip(ip) {
            Ok(CodeJoinTarget::Ip(ip))
        } else {
            Err(CodeJoinRefusal::NotAllowed)
        };
    }
    // Not an IP: an IPv6-looking or other text with more than one colon is nothing the host sends.
    let looks_ipv4 = |s: &str| s.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let (host, port) = match raw.split_once(':') {
        _ if looks_ipv4(raw.split(':').next().unwrap_or_default()) => {
            return Err(CodeJoinRefusal::Malformed);
        }
        None => {
            magicdns_name(raw)?;
            return Err(CodeJoinRefusal::MissingPort);
        }
        Some((_, p)) if p.contains(':') => return Err(CodeJoinRefusal::Malformed),
        Some(parts) => parts,
    };
    let name = magicdns_name(host)?;
    let port = match port.parse::<u16>() {
        Ok(p) if p != 0 && p.to_string() == port => p,
        _ => return Err(CodeJoinRefusal::BadPort),
    };
    Ok(CodeJoinTarget::MagicDns { name, port })
}

/// Pen's `magicdns.ValidName` on ASCII input: the canonical name.
fn magicdns_name(raw: &str) -> Result<String, CodeJoinRefusal> {
    let name = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    let labels: Vec<&str> = name.split('.').collect();
    let ok = name.len() <= MAX_NAME
        && name.ends_with(MAGICDNS_SUFFIX)
        && labels.len() >= 4
        && labels.iter().all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if ok {
        Ok(name)
    } else {
        Err(CodeJoinRefusal::NotMagicDns)
    }
}

/// Pen's code join ranges (`validateCodeJoinAddress`): RFC 1918, 100.64.0.0/10 and fc00::/7 only.
fn allowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || (u32::from(v4) & 0xffc0_0000) == 0x6440_0000,
        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_none() && (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// Whether this machine's Pen `status` answer lets the host send target: a name needs [MAGICDNS_FEATURE] in a
/// `features` array of strings only; anything else (absent, not an array, a non-string entry, another spelling)
/// reads as an older Pen.
pub fn check_pen_supports(target: &CodeJoinTarget, status: &Value) -> Result<(), CodeJoinRefusal> {
    if !target.needs_magicdns() {
        return Ok(());
    }
    let listed = status
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|f| {
            f.iter().all(Value::is_string) && f.iter().any(|v| v.as_str() == Some(MAGICDNS_FEATURE))
        });
    if listed {
        Ok(())
    } else {
        Err(CodeJoinRefusal::PenTooOld)
    }
}

#[cfg(test)]
#[path = "code_join_address_tests.rs"]
mod tests;
