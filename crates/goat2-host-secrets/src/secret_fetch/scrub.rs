//! Removes every copy of a secret from a response before anyone can read it, while the response is still arriving.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use zeroize::Zeroizing;

const REDACTION: &[u8] = b"[REDACTED]";
/// The longest escape of one byte: `\u0041` or `&quot;`.
const MAX_ESCAPE: usize = 6;
/// A secret this long is also searched for by halves, in case a service cuts it or masks one end.
const MIN_HALVED_BYTES: usize = 16;

pub struct SecretScrubber {
    /// The secret and its halves. Each byte may arrive as itself or escaped, in any mixture.
    texts: Zeroizing<Vec<Vec<u8>>>,
    /// Encodings that do not map byte by byte, longest first.
    patterns: Zeroizing<Vec<Vec<u8>>>,
    hold: Zeroizing<Vec<u8>>,
    hold_limit: usize,
}

impl fmt::Debug for SecretScrubber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretScrubber")
            .field("hold_limit", &self.hold_limit)
            .finish()
    }
}

impl SecretScrubber {
    pub fn new(secret: &[u8], username: Option<&str>) -> Self {
        let mut texts = Zeroizing::new(vec![secret.to_vec()]);
        if secret.len() >= MIN_HALVED_BYTES {
            let half = secret.len() / 2;
            texts.push(secret[..half].to_vec());
            texts.push(secret[secret.len() - half..].to_vec());
        }
        let mut patterns = Zeroizing::new(Vec::new());
        for text in texts.iter() {
            push_base64(&mut patterns, text);
        }
        if let Some(username) = username {
            let mut basic = Zeroizing::new(Vec::with_capacity(username.len() + 1 + secret.len()));
            basic.extend_from_slice(username.as_bytes());
            basic.push(b':');
            basic.extend_from_slice(secret);
            push_base64(&mut patterns, &basic);
        }
        patterns.sort_by_key(|pattern: &Vec<u8>| std::cmp::Reverse(pattern.len()));
        let hold_limit = patterns
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(secret.len())
            * MAX_ESCAPE;
        Self {
            texts,
            patterns,
            hold: Zeroizing::new(Vec::new()),
            hold_limit,
        }
    }

    /// The same search for header names, which always arrive in lower case.
    pub fn for_header_names(&self) -> Self {
        let lower = |list: &[Vec<u8>]| list.iter().map(|item| item.to_ascii_lowercase()).collect();
        Self {
            texts: Zeroizing::new(lower(&self.texts)),
            patterns: Zeroizing::new(lower(&self.patterns)),
            hold: Zeroizing::new(Vec::new()),
            hold_limit: self.hold_limit,
        }
    }

    /// Takes the next part of a response. The end is held back until it cannot be the start of a secret.
    pub fn push(&mut self, bytes: &[u8], output: &mut Vec<u8>) {
        let mut hold = Zeroizing::new(Vec::with_capacity(self.hold.len() + bytes.len()));
        hold.extend_from_slice(&self.hold);
        hold.extend_from_slice(bytes);
        let safe = hold.len().saturating_sub(self.hold_limit);
        let consumed = self.scrub_until(&hold, safe, output);
        self.hold = Zeroizing::new(hold[consumed..].to_vec());
    }

    /// Ends the response. After a cut the held end is dropped, because it may be part of a secret.
    pub fn finish(&mut self, output: &mut Vec<u8>, truncated: bool) {
        let hold = std::mem::replace(&mut self.hold, Zeroizing::new(Vec::new()));
        if !truncated {
            self.scrub_until(&hold, hold.len(), output);
        }
    }

    pub fn scrub_bytes(&self, bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(bytes.len());
        self.scrub_until(bytes, bytes.len(), &mut output);
        output
    }

    pub fn scrub_text(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.scrub_bytes(text.as_bytes())).into_owned()
    }

    /// Scrubs every match that starts before `limit` and returns how much of the input was used.
    fn scrub_until(&self, input: &[u8], limit: usize, output: &mut Vec<u8>) -> usize {
        let mut index = 0;
        while index < limit {
            if let Some(length) = self.match_at(&input[index..]) {
                output.extend_from_slice(REDACTION);
                index += length;
            } else {
                output.push(input[index]);
                index += 1;
            }
        }
        index
    }

    fn match_at(&self, input: &[u8]) -> Option<usize> {
        let texts = self.texts.iter();
        texts
            .clone()
            .find_map(|text| escaped_length(input, text))
            .or_else(|| texts.clone().find_map(|text| hex_length(input, text)))
            .or_else(|| {
                // Base64 holds slashes, which JSON and URLs may escape.
                self.patterns
                    .iter()
                    .find_map(|pattern| escaped_length(input, pattern))
            })
    }
}

/// The length of `text` at the start of the input when each byte is raw or percent, JSON or HTML escaped.
fn escaped_length(input: &[u8], text: &[u8]) -> Option<usize> {
    if input.starts_with(text) {
        return Some(text.len());
    }
    let mut index = 0;
    for byte in text {
        index += escaped_byte_length(input.get(index..)?, *byte)?;
    }
    Some(index)
}

fn escaped_byte_length(input: &[u8], byte: u8) -> Option<usize> {
    match input {
        [b'%', high, low, ..] if hex_byte(*high, *low) == Some(byte) => Some(3),
        [b'\\', b'u', b'0', b'0', high, low, ..] if hex_byte(*high, *low) == Some(byte) => Some(6),
        // JSON may put a backslash before a slash, a quote or another backslash.
        [b'\\', next, ..] if *next == byte && !byte.is_ascii_alphanumeric() => Some(2),
        [b'+', ..] if byte == b' ' => Some(1),
        [first, ..] if *first == byte && byte != b'&' => Some(1),
        [b'&', ..] => html_length(input, byte).or((byte == b'&').then_some(1)),
        _ => None,
    }
}

fn html_length(input: &[u8], byte: u8) -> Option<usize> {
    let end = input.iter().take(MAX_ESCAPE).position(|b| *b == b';')?;
    let name = std::str::from_utf8(input.get(1..end)?).ok()?;
    let value = match name {
        "amp" => b'&',
        "lt" => b'<',
        "gt" => b'>',
        "quot" => b'"',
        "apos" => b'\'',
        _ => {
            let digits = name.strip_prefix('#')?;
            match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u8::from_str_radix(hex, 16).ok()?,
                None => digits.parse().ok()?,
            }
        }
    };
    (value == byte).then_some(end + 1)
}

fn hex_length(input: &[u8], text: &[u8]) -> Option<usize> {
    let digits = input.get(..text.len() * 2)?;
    digits
        .chunks_exact(2)
        .zip(text)
        .all(|(pair, byte)| hex_byte(pair[0], pair[1]) == Some(*byte))
        .then_some(digits.len())
}

fn hex_byte(high: u8, low: u8) -> Option<u8> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    u8::try_from(digit(high)? * 16 + digit(low)?).ok()
}

/// Base64 packs three bytes into four characters, so the same secret looks different at each of the three positions it can
/// take inside a longer text. Characters shared with the text before or after it are left out of the pattern.
fn push_base64(patterns: &mut Vec<Vec<u8>>, text: &[u8]) {
    for engine in [&STANDARD, &URL_SAFE] {
        patterns.push(engine.encode(text).into_bytes());
        for before in 0..3usize {
            let mut padded = Zeroizing::new(vec![0u8; before]);
            padded.extend_from_slice(text);
            let encoded = Zeroizing::new(engine.encode(&*padded).into_bytes());
            let start = (before * 8).div_ceil(6);
            let end = padded.len() * 8 / 6;
            patterns.push(encoded[start..end].to_vec());
        }
    }
}
