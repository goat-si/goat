//! PQ policy precedence for [`up_policy`] (D7a, `pen/main.go:65-70`, `pen/internal/cli/up.go:142-149`).
//!
//! 1. Trim Unicode whitespace and lowercase `GOAT2_PEN_PQ` (`GOAT2_DEV_PEN_PQ` in Dev). Empty, `on`
//!    and `prefer` select `prefer`. Accept `require` and `off`. Unknown values force `require` and
//!    report an error (`pen/internal/session/pq.go:58-72`, `main.go:67-69`).
//! 2. `--require-pq` anywhere forces `require` (`pen/internal/cli/pqflag.go:17-34`) and `up` saves
//!    the marker first (`up.go:142-146`).
//! 3. Only an unset or empty variable lets a trimmed `<home>/pq-require` value of `require`
//!    enforce the policy (`pqflag.go:41-52`).

use crate::noise::PqMode;
use crate::wire::ChannelTag;

/// The marker file in a state directory (`pqflag.go:13`).
pub const MARKER_FILE: &str = "pq-require";

/// What `SavePQRequire` writes into [`MARKER_FILE`] (`pqflag.go:36-38`, mode 0600).
pub const MARKER_CONTENTS: &[u8] = b"require\n";

/// The global flag, accepted anywhere and stripped before dispatch (`pqflag.go:17-34`).
pub const REQUIRE_PQ_FLAG: &str = "--require-pq";

/// The line `up` prints on stderr when `--require-pq` is in force (`up.go:150-154`).
pub const REQUIRE_NOTE: &str =
    "goat2-pen: --require-pq: PQ_REQUIRED (classical sessions close 4400)";

/// Channel-specific policy variable (`pen/internal/state/names.go:76-85`).
pub const fn env_name(channel: ChannelTag) -> &'static str {
    match channel {
        ChannelTag::Release => "GOAT2_PEN_PQ",
        ChannelTag::Dev => "GOAT2_DEV_PEN_PQ",
    }
}

/// Go's `PQMode.String` (`pq.go:41-49`).
pub const fn as_str(mode: PqMode) -> &'static str {
    match mode {
        PqMode::Prefer => "prefer",
        PqMode::Require => "require",
        PqMode::Off => "off",
    }
}

/// Unknown values force `require` and retain the raw input for [`unknown_value_error`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvPolicy {
    pub mode: PqMode,
    /// The raw value when it was not one of the known words (`pq.go:71`).
    pub unknown: Option<Vec<u8>>,
}

/// `session.ParsePQMode` (`pq.go:58-72`) over the raw bytes of the variable (an OS value need not be UTF-8).
pub fn parse_env(value: &[u8]) -> EnvPolicy {
    let word = go_to_lower(go_trim_space(value));
    let mode = match word.as_str() {
        "" | "prefer" | "on" => Some(PqMode::Prefer),
        "require" => Some(PqMode::Require),
        "off" => Some(PqMode::Off),
        _ => None,
    };
    match mode {
        Some(mode) => EnvPolicy {
            mode,
            unknown: None,
        },
        None => EnvPolicy {
            mode: PqMode::Require,
            unknown: Some(value.to_vec()),
        },
    }
}

/// `ParsePQMode` error without `main.go`'s `goat2-pen: ` prefix. Pass `quoted` as Go `strconv.Quote` output.
pub fn unknown_value_error(channel: ChannelTag, quoted: &str) -> String {
    format!(
        "{}={quoted} is not off, prefer or require; using require (classical sessions are refused)",
        env_name(channel)
    )
}

/// Quote raw bytes for [`unknown_value_error`] as in `main.go:67-69`.
pub fn unknown_value_message(channel: ChannelTag, value: &[u8]) -> String {
    unknown_value_error(channel, &crate::control::go_quote(value))
}

/// `SavedPQRequire` (`pqflag.go:41-44`): the marker's contents, `None` when it could not be read.
pub fn marker_requires(contents: Option<&[u8]>) -> bool {
    contents.is_some_and(|b| go_trim_space(b) == b"require")
}

/// Apply `--require-pq` after the environment (`None` if unset), before any marker (`main.go:67-70`).
pub fn process_policy(env: Option<&[u8]>, require_flag: bool) -> EnvPolicy {
    let mut policy = parse_env(env.unwrap_or_default());
    if require_flag {
        policy.mode = PqMode::Require;
    }
    policy
}

/// What `up` does with the marker (`up.go:142-149`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpPolicy {
    /// The mode the daemon (or supervisor) runs with.
    pub mode: PqMode,
    /// `--require-pq` was given: write [`MARKER_CONTENTS`] to [`MARKER_FILE`] before anything else runs.
    pub save_marker: bool,
}

/// For `up --foreground` and `up --supervise`, apply [`process_policy`] before the saved marker
/// (`None` if absent or unreadable). Nonempty variables override the marker (`pqflag.go:47-52`).
/// Evaluate before locks, writes or sockets (D7a).
pub fn up_policy(env: Option<&[u8]>, require_flag: bool, marker: Option<&[u8]>) -> UpPolicy {
    let mut mode = process_policy(env, require_flag).mode;
    let save_marker = require_flag;
    let marker = if save_marker {
        Some(MARKER_CONTENTS)
    } else {
        marker
    };
    if env.unwrap_or_default().is_empty() && marker_requires(marker) {
        mode = PqMode::Require;
    }
    UpPolicy { mode, save_marker }
}

/// Go's `strings.TrimSpace` on bytes: Unicode white space is removed from both ends; an invalid UTF-8 byte stops the trim.
fn go_trim_space(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < bytes.len() {
        match first_char(&bytes[start..]) {
            Some(c) if c.is_whitespace() => start += c.len_utf8(),
            _ => break,
        }
    }
    let mut end = bytes.len();
    while end > start {
        match last_char(&bytes[start..end]) {
            Some(c) if c.is_whitespace() => end -= c.len_utf8(),
            _ => break,
        }
    }
    &bytes[start..end]
}

fn first_char(bytes: &[u8]) -> Option<char> {
    let head = &bytes[..bytes.len().min(4)];
    let valid = match std::str::from_utf8(head) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&head[..e.valid_up_to()]).ok()?,
    };
    valid.chars().next()
}

fn last_char(bytes: &[u8]) -> Option<char> {
    let from = bytes.len().saturating_sub(4);
    (from..bytes.len()).find_map(|i| {
        std::str::from_utf8(&bytes[i..])
            .ok()
            .and_then(|s| s.chars().next().filter(|c| c.len_utf8() == bytes.len() - i))
    })
}

/// Go's `strings.ToLower` (`unicode.ToLower` per rune, the simple case mapping; an invalid UTF-8 byte becomes U+FFFD).
fn go_to_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match first_char(rest) {
            Some(c) => {
                out.push(go_lower_rune(c));
                rest = &rest[c.len_utf8()..];
            }
            None => {
                out.push(char::REPLACEMENT_CHARACTER);
                rest = &rest[1..];
            }
        }
    }
    out
}

/// `unicode.ToLower` of Go 1.26.0 (the pinned table of [`crate::tokens::golower`]).
fn go_lower_rune(c: char) -> char {
    crate::tokens::golower::go_simple_lower(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_words_and_trimming() {
        for (v, mode) in [
            (&b""[..], PqMode::Prefer),
            (b"prefer", PqMode::Prefer),
            (b" On\t", PqMode::Prefer),
            (b"REQUIRE\n", PqMode::Require),
            (b"\xc2\xa0off\xe3\x80\x80", PqMode::Off),
            (b"requ\xc4\xb0re", PqMode::Require),
        ] {
            let p = parse_env(v);
            assert_eq!(p.mode, mode, "{v:?}");
            assert_eq!(p.unknown, None, "{v:?}");
        }
    }

    #[test]
    fn unknown_values_are_require_with_an_error() {
        for v in [&b"yes"[..], b"off,", b"\xffoff", b"o ff"] {
            let p = parse_env(v);
            assert_eq!(p.mode, PqMode::Require);
            assert_eq!(p.unknown.as_deref(), Some(v));
        }
        assert_eq!(
            unknown_value_error(ChannelTag::Dev, "\"yes\""),
            "GOAT2_DEV_PEN_PQ=\"yes\" is not off, prefer or require; using require (classical sessions are refused)"
        );
    }

    #[test]
    fn marker_rule_follows_up_go() {
        // Explicit variable wins over the marker, including off.
        assert_eq!(
            up_policy(Some(b"off"), false, Some(b"require\n")).mode,
            PqMode::Off
        );
        assert_eq!(
            up_policy(Some(b"prefer"), false, Some(b"require")).mode,
            PqMode::Prefer
        );
        // Unset or empty: the marker applies.
        assert_eq!(
            up_policy(None, false, Some(b" require \n")).mode,
            PqMode::Require
        );
        assert_eq!(
            up_policy(Some(b""), false, Some(b"require")).mode,
            PqMode::Require
        );
        assert_eq!(
            up_policy(None, false, Some(b"requires")).mode,
            PqMode::Prefer
        );
        assert_eq!(up_policy(None, false, None).mode, PqMode::Prefer);
        // The flag forces require and saves the marker.
        let p = up_policy(Some(b"off"), true, None);
        assert_eq!(
            p,
            UpPolicy {
                mode: PqMode::Require,
                save_marker: true
            }
        );
    }
}
