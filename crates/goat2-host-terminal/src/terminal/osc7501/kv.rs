//! The `key=value` payloads of OSC 7501.
//!
//! One delimiter splits a frame, `;` or `:`, never both. A `;` frame carries plain text, so its values may hold `:` (an
//! id such as `task:7`, a URL). A `:` frame is herdr-core's own grammar: `msg` and `title` are base64, and the rules
//! below are the ones hc 0.1.23 applies, so raw output and hc's `status` events never disagree on one frame.

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

use super::{
    BlockedKind, OSC_MAX_MESSAGE_BYTES, OSC_MAX_TITLE_BYTES, Osc7501Event, OscParseRejectReason,
    build_record, is_disallowed_control,
};

/// Standard base64, with or without its padding.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub(super) fn parse(text: &str) -> Osc7501Event {
    if is_colon_frame(text) {
        parse_colon(text)
    } else {
        parse_semicolon(text)
    }
}

/// Whether `:` delimits this frame. A frame that starts with its state (or `clear`) shows its delimiter right after it.
/// In any other frame it is the one that leaves the state in a field of its own, and `;` when both do.
fn is_colon_frame(text: &str) -> bool {
    let is_state = |field: &str| {
        let field = field.trim();
        field == "clear"
            || field
                .split_once('=')
                .is_some_and(|(key, _)| key.trim() == "state")
    };
    if let Some(at) = text.find([';', ':'])
        && is_state(&text[..at])
    {
        return text[at..].starts_with(':');
    }
    match (text.split(':').any(is_state), text.split(';').any(is_state)) {
        (true, false) => true,
        (false, true) => false,
        _ => text.contains(':') && !text.contains(';'),
    }
}

fn parse_semicolon(text: &str) -> Osc7501Event {
    let mut state: Option<&str> = None;
    let mut blocked_kind: Option<&str> = None;
    let mut id: Option<&str> = None;
    let mut title: Option<&str> = None;
    let mut message: Option<&str> = None;
    let mut progress: Option<u64> = None;
    let mut revision: Option<u64> = None;

    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if part == "clear" {
            state = Some("clear");
            continue;
        }
        let Some((key, val)) = part.split_once('=') else {
            return Osc7501Event::Rejected(OscParseRejectReason::InvalidSyntax);
        };
        match key.trim() {
            "state" => state = Some(val.trim()),
            "kind" | "blockedKind" | "blocked_kind" => blocked_kind = Some(val.trim()),
            "id" => id = Some(val),
            "title" => title = Some(val),
            "msg" | "message" => message = Some(val),
            "progress" => {
                let Ok(n) = val.trim().parse::<u64>() else {
                    return Osc7501Event::Rejected(OscParseRejectReason::InvalidProgress);
                };
                progress = Some(n);
            }
            "rev" | "revision" => {
                let Ok(n) = val.trim().parse::<u64>() else {
                    return Osc7501Event::Rejected(OscParseRejectReason::InvalidRevision);
                };
                revision = Some(n);
            }
            _ => {}
        }
    }

    let Some(state) = state else {
        return Osc7501Event::Rejected(OscParseRejectReason::InvalidState);
    };
    build_record(state, blocked_kind, id, title, message, progress, revision)
}

/// hc's rules: a field without `=`, with an unknown key or with a character no value may have is skipped and the record
/// stays; the last of a repeated field counts; an unknown kind is no kind; text that does not decode rejects the record.
fn parse_colon(text: &str) -> Osc7501Event {
    let mut state: Option<&str> = None;
    let mut blocked_kind: Option<&str> = None;
    let mut id: Option<&str> = None;
    let mut title: Option<&str> = None;
    let mut message: Option<&str> = None;
    let mut progress: Option<u64> = None;

    for part in text.split(':') {
        let part = part.trim();
        if part == "clear" {
            state = Some("clear");
            continue;
        }
        let Some((key, val)) = part.split_once('=') else {
            continue;
        };
        let val = val.trim();
        if val.is_empty() || !val.bytes().all(is_value_byte) {
            continue;
        }
        match key.trim() {
            "state" => state = Some(val),
            "kind" => blocked_kind = Some(val).filter(|kind| BlockedKind::parse(kind).is_some()),
            "id" => id = Some(val),
            "title" => title = Some(val),
            "msg" => message = Some(val),
            "progress" => progress = val.parse::<u64>().ok().filter(|n| *n <= 100),
            _ => {}
        }
    }

    let Some(state) = state else {
        return Osc7501Event::Rejected(OscParseRejectReason::InvalidState);
    };
    let decoded = |field: Option<&str>, max: usize| match field {
        Some(raw) => decode_text(raw, max)
            .map(Some)
            .ok_or(OscParseRejectReason::InvalidSyntax),
        None => Ok(None),
    };
    let texts = decoded(title, OSC_MAX_TITLE_BYTES)
        .and_then(|title| Ok((title, decoded(message, OSC_MAX_MESSAGE_BYTES)?)));
    match texts {
        Ok((title, message)) => build_record(
            state,
            blocked_kind,
            id,
            title.as_deref(),
            message.as_deref(),
            progress,
            None,
        ),
        Err(reason) => Osc7501Event::Rejected(reason),
    }
}

fn is_value_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b'+' | b'=')
}

/// At most `max` bytes of UTF-8 text without control characters. The length is checked before anything is decoded.
fn decode_text(raw: &str, max: usize) -> Option<String> {
    if raw.len() > max.div_ceil(3) * 4 {
        return None;
    }
    let text = String::from_utf8(BASE64.decode(raw).ok()?).ok()?;
    (text.len() <= max && !text.chars().any(is_disallowed_control)).then_some(text)
}
