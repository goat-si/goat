//! The DNS message codec of the MagicDNS lookup: one question out, A and AAAA answers in. It follows the parser Go's
//! `resolve.go` uses (`golang.org/x/net/dns/dnsmessage` v0.60.0, `message.go`) step for step, so the same bytes are
//! accepted, skipped or refused: names follow compression pointers (at most 10), refuse reserved label types and
//! labels holding a dot, and stop at 254 bytes; an A or AAAA body reads its 4 or 16 bytes and then advances by the
//! record's declared length; other records are skipped by that length.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::Error;
use super::name::tailnet;

/// DNS type A.
pub const TYPE_A: u16 = 1;
/// DNS type AAAA.
pub const TYPE_AAAA: u16 = 28;
/// DNS class IN.
pub const CLASS_INET: u16 = 1;

const HEADER_LEN: usize = 12;
const BIT_QR: u16 = 1 << 15;
const BIT_TC: u16 = 1 << 9;
const BIT_RD: u16 = 1 << 8;
const RCODE_SUCCESS: u16 = 0;
const RCODE_NAME_ERROR: u16 = 3;
/// `nonEncodedNameMax` (`message.go:1920`).
const NAME_MAX: usize = 254;
const MAX_POINTERS: usize = 10;

/// The query `resolve.go` `buildQuery` packs for name (canonical, without the trailing dot): id, RD set, one question
/// of type qtype and class IN.
pub fn build_query(name: &str, qtype: u16, id: u16) -> Result<Vec<u8>, Error> {
    // dnsmessage.NewName refuses a name over 255 bytes; Name.pack refuses empty and long labels.
    if name.len() + 1 > 255 {
        return Err(Error::InvalidName);
    }
    let mut out = Vec::with_capacity(HEADER_LEN + name.len() + 6);
    for v in [id, BIT_RD, 1, 0, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(Error::InvalidName);
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out.extend_from_slice(&qtype.to_be_bytes());
    out.extend_from_slice(&CLASS_INET.to_be_bytes());
    Ok(out)
}

#[derive(Debug, Clone, Copy)]
struct Header {
    id: u16,
    bits: u16,
    questions: u16,
    answers: u16,
}

fn u16_at(msg: &[u8], off: usize) -> Result<u16, Error> {
    match msg.get(off..off.saturating_add(2)) {
        Some(b) => Ok(u16::from_be_bytes([b[0], b[1]])),
        None => Err(Error::Resolver(
            "insufficient data for base length type".into(),
        )),
    }
}

fn header(msg: &[u8]) -> Result<Header, Error> {
    if msg.len() < HEADER_LEN {
        return Err(Error::Resolver(
            "unpacking header: insufficient data for base length type".into(),
        ));
    }
    Ok(Header {
        id: u16_at(msg, 0)?,
        bits: u16_at(msg, 2)?,
        questions: u16_at(msg, 4)?,
        answers: u16_at(msg, 6)?,
    })
}

/// `Name.unpack`: the name's text (labels each followed by a dot, "." for the root) and the offset after it.
fn unpack_name(msg: &[u8], off: usize) -> Result<(Vec<u8>, usize), Error> {
    let bad = |what: &str| Err(Error::Resolver(format!("unpacking name: {what}")));
    let mut curr = off;
    let mut new_off = off;
    let mut ptr = 0usize;
    let mut name = Vec::new();
    loop {
        let Some(&c) = msg.get(curr) else {
            return bad("insufficient data for base length type");
        };
        curr += 1;
        match c & 0xC0 {
            0x00 => {
                if c == 0 {
                    break;
                }
                let end = curr + c as usize;
                if end > msg.len() {
                    return bad("insufficient data for calculated length type");
                }
                if msg[curr..end].contains(&b'.') {
                    return bad("invalid name");
                }
                if name.len() + (end - curr) >= NAME_MAX {
                    return bad("name too long");
                }
                name.extend_from_slice(&msg[curr..end]);
                name.push(b'.');
                curr = end;
            }
            0xC0 => {
                let Some(&c1) = msg.get(curr) else {
                    return bad("invalid pointer");
                };
                curr += 1;
                if ptr == 0 {
                    new_off = curr;
                }
                ptr += 1;
                if ptr > MAX_POINTERS {
                    return bad("too many pointers (>10)");
                }
                curr = ((c as usize ^ 0xC0) << 8) | c1 as usize;
            }
            _ => return bad("segment prefix is reserved"),
        }
    }
    if name.is_empty() {
        name.push(b'.');
    }
    if ptr == 0 {
        new_off = curr;
    }
    Ok((name, new_off))
}

/// `skipName`: the offset after a name, without following its pointer.
fn skip_name(msg: &[u8], off: usize) -> Result<usize, Error> {
    let mut new_off = off;
    loop {
        let Some(&c) = msg.get(new_off) else {
            return Err(Error::Resolver(
                "skipping name: insufficient data for base length type".into(),
            ));
        };
        new_off += 1;
        match c & 0xC0 {
            0x00 => {
                if c == 0 {
                    return Ok(new_off);
                }
                new_off += c as usize;
                if new_off > msg.len() {
                    return Err(Error::Resolver(
                        "skipping name: insufficient data for calculated length type".into(),
                    ));
                }
            }
            0xC0 => return Ok(new_off + 1),
            _ => {
                return Err(Error::Resolver(
                    "skipping name: segment prefix is reserved".into(),
                ));
            }
        }
    }
}

/// Go's `strings.EqualFold(got, want)` where want is ASCII: runes of got compare under simple case folding, so only
/// ASCII letters, U+212A (k) and U+017F (s) can match; invalid UTF-8 never does.
fn equal_fold(got: &[u8], want: &str) -> bool {
    let text = super::super::directaddrs::lossy(got);
    let mut w = want.chars();
    for g in text.chars() {
        let Some(c) = w.next() else {
            return false;
        };
        let ok = g == c
            || (g.is_ascii() && g.eq_ignore_ascii_case(&c))
            || (g == '\u{212A}' && c.eq_ignore_ascii_case(&'k'))
            || (g == '\u{17F}' && c.eq_ignore_ascii_case(&'s'));
        if !ok {
            return false;
        }
    }
    w.next().is_none()
}

/// Whether raw answers our query: our id, the response bit, and exactly our question (`resolve.go` `answers`).
pub(crate) fn answers(raw: &[u8], id: u16, name: &str, qtype: u16) -> bool {
    let Ok(h) = header(raw) else {
        return false;
    };
    // AllQuestions reads exactly h.questions entries, and any count but one fails the check.
    if h.id != id || h.bits & BIT_QR == 0 || h.questions != 1 {
        return false;
    }
    let Ok((qname, off)) = unpack_name(raw, HEADER_LEN) else {
        return false;
    };
    let (Ok(t), Ok(class)) = (u16_at(raw, off), u16_at(raw, off + 2)) else {
        return false;
    };
    t == qtype && class == CLASS_INET && equal_fold(&qname, &format!("{name}."))
}

/// Whether a response has the truncation bit (UDP answers are then asked again over TCP).
pub(crate) fn truncated(raw: &[u8]) -> bool {
    header(raw).map(|h| h.bits & BIT_TC != 0).unwrap_or(false)
}

/// Reads the addresses of a response (`resolve.go` `parseAnswer`): NXDOMAIN is `NotFound`, any other error code
/// fails, and every A or AAAA record in the answer section must be a tailnet address (`NotTailnet` otherwise).
/// Records of other types (a CNAME) are skipped; A or AAAA records of the other type or another owner name are
/// checked but not returned. IPv4-mapped AAAA answers come back as IPv4.
pub fn parse_answer(raw: &[u8], id: u16, name: &str, qtype: u16) -> Result<Vec<IpAddr>, Error> {
    if !answers(raw, id, name, qtype) {
        return Err(Error::Resolver(
            "the answer does not match the question".into(),
        ));
    }
    let h = header(raw)?;
    if h.bits & BIT_TC != 0 {
        return Err(Error::Resolver("truncated answer over TCP".into()));
    }
    match h.bits & 0xF {
        RCODE_SUCCESS => {}
        RCODE_NAME_ERROR => return Err(Error::NotFound),
        rcode => {
            return Err(Error::Resolver(format!(
                "tailnet resolver answered rcode {rcode}"
            )));
        }
    }
    let mut off = HEADER_LEN;
    for _ in 0..h.questions {
        off = skip_name(raw, off)?;
        if off + 4 > raw.len() {
            return Err(Error::Resolver(
                "skipping question: insufficient data for base length type".into(),
            ));
        }
        off += 4;
    }
    let want = format!("{name}.");
    let mut out = Vec::new();
    for _ in 0..h.answers {
        let (owner, next) = unpack_name(raw, off)?;
        let rtype = u16_at(raw, next)?;
        let _class = u16_at(raw, next + 2)?;
        if next + 8 > raw.len() {
            return Err(Error::Resolver(
                "unpacking TTL: insufficient data for base length type".into(),
            ));
        }
        let length = u16_at(raw, next + 8)? as usize;
        off = next + 10;
        let ip = match rtype {
            TYPE_A => {
                let b = raw
                    .get(off..off + 4)
                    .ok_or_else(|| Error::Resolver("A body: insufficient data".into()))?;
                IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3]))
            }
            TYPE_AAAA => {
                let b = raw
                    .get(off..off + 16)
                    .ok_or_else(|| Error::Resolver("AAAA body: insufficient data".into()))?;
                let mut a = [0u8; 16];
                a.copy_from_slice(b);
                IpAddr::V6(Ipv6Addr::from(a))
            }
            _ => {
                if off + length > raw.len() {
                    return Err(Error::Resolver(
                        "skipping answer: too small resource length".into(),
                    ));
                }
                off += length;
                continue;
            }
        };
        // dnsmessage advances by the declared length after reading the fixed-size body, without a bound check.
        off += length;
        if !tailnet(ip) {
            return Err(Error::NotTailnet(ip));
        }
        if rtype == qtype && equal_fold(&owner, &want) {
            out.push(ip.to_canonical());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(id: u16, records: &[(u16, &[u8])]) -> Vec<u8> {
        let mut m = Vec::new();
        for v in [id, BIT_QR | BIT_RD, 1, records.len() as u16, 0, 0] {
            m.extend_from_slice(&v.to_be_bytes());
        }
        m.extend_from_slice(&build_query("a.b.ts.net", TYPE_A, 0).unwrap()[HEADER_LEN..]);
        for (t, body) in records {
            m.extend_from_slice(&[0xC0, 12]);
            m.extend_from_slice(&t.to_be_bytes());
            m.extend_from_slice(&[0, 1, 0, 0, 0, 60]);
            m.extend_from_slice(&(body.len() as u16).to_be_bytes());
            m.extend_from_slice(body);
        }
        m
    }

    #[test]
    fn parses_tailnet_answers_and_refuses_rebinding() {
        let ok = answer(7, &[(5, b"\x01x\x00"), (TYPE_A, &[100, 64, 1, 2])]);
        assert_eq!(
            parse_answer(&ok, 7, "a.b.ts.net", TYPE_A).unwrap(),
            vec!["100.64.1.2".parse::<IpAddr>().unwrap()]
        );
        let bad = answer(7, &[(TYPE_A, &[100, 64, 1, 2]), (TYPE_A, &[127, 0, 0, 1])]);
        assert!(matches!(
            parse_answer(&bad, 7, "a.b.ts.net", TYPE_A),
            Err(Error::NotTailnet(_))
        ));
        assert!(parse_answer(&ok, 8, "a.b.ts.net", TYPE_A).is_err());
        assert!(!answers(&ok, 7, "a.b.ts.net", TYPE_AAAA));
    }

    #[test]
    fn pointer_loops_stop() {
        let mut m = answer(1, &[]);
        m[6..8].copy_from_slice(&1u16.to_be_bytes());
        let at = m.len() as u16;
        m.extend_from_slice(&(0xC000 | at).to_be_bytes());
        assert!(parse_answer(&m, 1, "a.b.ts.net", TYPE_A).is_err());
    }
}
