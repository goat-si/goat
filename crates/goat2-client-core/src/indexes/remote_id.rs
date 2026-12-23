// Parity-Pair: packages/goat2-client/src/threadIdentity.ts
//! Runtime thread ids of remote machines, exactly as `packages/goat2-client/src/threadIdentity.ts` writes and reads them:
//! `goat2-remote:<encodeURIComponent(nodeId)>:<threadId>`, and the one canonical child-list key a reader's parent
//! id names (`childListKey` / `childListKeyOf` in `packages/client-runtime/src/goat2/threadRegistry.ts`).

/// The prefix of a remote machine's runtime thread id.
pub const REMOTE_MACHINE_ID_PREFIX: &str = "goat2-remote:";

/// The machine and thread a remote runtime id names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteThreadId {
    pub node_id: String,
    pub thread_id: String,
}

/// ECMAScript `encodeURIComponent`: every byte of the UTF-8 form except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as
/// `%XX` with upper-case hex. (A Rust string holds no lone surrogate, the one input JavaScript refuses.)
pub fn encode_uri_component(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        let unreserved = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unreserved {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// ECMAScript `decodeURIComponent`, or `None` where it throws `URIError`: a `%` not followed by two hex
/// digits, or escapes that do not form well-formed UTF-8 (a stray continuation byte, a cut sequence, an overlong form,
/// a surrogate or a code point above U+10FFFF). JavaScript decodes each run of escapes on its own and a raw character
/// never continues a sequence; a raw character's UTF-8 form starts with an ASCII or lead byte, so checking the whole
/// byte string gives the same answer.
pub fn decode_uri_component(text: &str) -> Option<String> {
    if !text.contains('%') {
        return Some(text.to_owned());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let high = hex_value(*bytes.get(at + 1)?)?;
            let low = hex_value(*bytes.get(at + 2)?)?;
            out.push(high << 4 | low);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The runtime id of thread `thread_id` on machine `node_id` (`encodeRemoteMachineThreadId`).
pub fn encode_remote_machine_thread_id(node_id: &str, thread_id: &str) -> String {
    format!(
        "{REMOTE_MACHINE_ID_PREFIX}{}:{thread_id}",
        encode_uri_component(node_id)
    )
}

/// The machine and thread a runtime id names, or `None` for a local id or a malformed remote one
/// (`decodeRemoteMachineThreadId`): the machine part ends at the first `:`, and both parts must be non-empty.
pub fn decode_remote_machine_thread_id(id: &str) -> Option<RemoteThreadId> {
    let rest = id.strip_prefix(REMOTE_MACHINE_ID_PREFIX)?;
    let sep = rest.find(':')?;
    // ':' is one byte and one UTF-16 unit, so "first or last character" reads the same in both.
    if sep == 0 || sep == rest.len() - 1 {
        return None;
    }
    let node_id = decode_uri_component(&rest[..sep])?;
    let thread_id = &rest[sep + 1..];
    (!node_id.is_empty() && !thread_id.is_empty()).then(|| RemoteThreadId {
        node_id,
        thread_id: thread_id.to_owned(),
    })
}

/// The child-list key a reader's parent id names: a remote id in its one canonical encoding (`childListKey`), so
/// `goat2-remote:uuid%2Dx:t` and `goat2-remote:uuid-x:t` read and are told as the same list.
pub fn child_list_key(parent_thread_id: &str) -> String {
    match decode_remote_machine_thread_id(parent_thread_id) {
        Some(remote) => encode_remote_machine_thread_id(&remote.node_id, &remote.thread_id),
        None => parent_thread_id.to_owned(),
    }
}

/// The list key whose reader is answered with children of thread `thread_id` on machine `node_id` (`None`: the
/// connected host), or `None` when no parent id reads back as that pair (`childListKeyOf`): a local id that itself
/// decodes as remote, or a machine or thread part that does not survive the round trip.
pub(crate) fn child_list_key_of(node_id: Option<&str>, thread_id: &str) -> Option<String> {
    let Some(node_id) = node_id else {
        return decode_remote_machine_thread_id(thread_id)
            .is_none()
            .then(|| thread_id.to_owned());
    };
    let key = encode_remote_machine_thread_id(node_id, thread_id);
    let decoded = decode_remote_machine_thread_id(&key)?;
    (decoded.node_id == node_id && decoded.thread_id == thread_id).then_some(key)
}

/// ECMAScript white space and line terminators (`String.prototype.trim`): unlike Rust's `char::is_whitespace`
/// it includes U+FEFF and excludes U+0085.
pub(crate) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{A}' | '\u{B}' | '\u{C}' | '\u{D}' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `text.trim()` as JavaScript trims it.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// `text?.trim() || null`: the trimmed text, or `None` when it is missing or blank.
pub(crate) fn trimmed_non_empty(text: Option<&str>) -> Option<&str> {
    text.map(js_trim).filter(|t| !t.is_empty())
}
