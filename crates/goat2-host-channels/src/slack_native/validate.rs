//! Shape checks shared by the native Slack runtime: Slack ids, message timestamps, event ids,
//! emoji names, and JavaScript string semantics (UTF-16 length, `String.prototype.trim`).

/// `^[A-Z0-9]{2,32}$`: team, channel, user and bot ids.
pub fn is_slack_id(value: &str) -> bool {
    (2..=32).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// `^\d{1,12}\.\d{1,9}$`: a message timestamp.
pub fn is_slack_ts(value: &str) -> bool {
    let Some((secs, frac)) = value.split_once('.') else {
        return false;
    };
    (1..=12).contains(&secs.len())
        && (1..=9).contains(&frac.len())
        && secs.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
}

/// `^Ev[A-Za-z0-9]{4,64}$`: an Events API event id.
pub fn is_slack_event_id(value: &str) -> bool {
    value.strip_prefix("Ev").is_some_and(|rest| {
        (4..=64).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// `^[a-z0-9_+'-]{1,100}$`: an emoji name without colons.
pub fn is_emoji_name(value: &str) -> bool {
    (1..=100).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_+'-".contains(&b))
}

/// JavaScript `string.length`: UTF-16 code units.
pub fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// JavaScript `String.prototype.trim` (Unicode whitespace plus the BOM).
pub fn js_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$`: a lowercase DNS name.
pub fn is_dns_hostname(host: &str) -> bool {
    !host.is_empty()
        && host.split('.').all(|label| {
            let bytes = label.as_bytes();
            bytes
                .first()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && bytes
                    .last()
                    .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        })
}
