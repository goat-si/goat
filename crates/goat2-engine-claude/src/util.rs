//! Small helpers: timestamps, ids, base64.

pub use goat2_engine_api::{
    normalize_rfc3339, now_ms, now_rfc3339, parse_rfc3339_ms, rfc3339_after, rfc3339_ms,
};

/// A random UUID v4 string.
pub fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Diagnostic text without credentials: the GOAT MCP bearer token and any credential recognized
/// by the shared `goat2-secret-redaction` diagnostic ruleset are replaced, as Claude's errors can
/// echo request headers.
pub fn redact_secrets(text: &str, token: &str) -> String {
    redact_secrets_with_extra(text, token, &[])
}

/// Like [redact_secrets], also scrubbing `extra` exact-match secret needles (longest-first,
/// single-pass so replacement text is never re-scanned) before applying the shared diagnostic
/// redaction ruleset.
pub fn redact_secrets_with_extra(text: &str, token: &str, extra: &[String]) -> String {
    let mut needles: Vec<&str> = Vec::with_capacity(extra.len() + usize::from(!token.is_empty()));
    if !token.is_empty() {
        needles.push(token);
    }
    for secret in extra {
        if !secret.is_empty() {
            needles.push(secret.as_str());
        }
    }
    let out = goat2_secret_redaction::redact_exact_needles(text, &needles, "[redacted]");
    let out = goat2_secret_redaction::redact_diagnostic(&out);
    redact_bearer_runs_case_insensitive(&out)
}

/// Scrubs any remaining ASCII case-insensitive `Bearer <run>` (including short or colon-bearing
/// tokens that the general `rules.json` `{8,}` pattern leaves untouched) so Claude error/tool
/// diagnostics never regress vs the previous whole-run Bearer scrubber while fixing its
/// case-sensitivity bug.
fn redact_bearer_runs_case_insensitive(text: &str) -> String {
    let mut out = text.to_string();
    let mut from = 0usize;
    while from < out.len() {
        let bytes = out.as_bytes();
        let Some(rel) = bytes[from..]
            .windows(6)
            .position(|w| w.eq_ignore_ascii_case(b"bearer"))
        else {
            break;
        };
        let word_start = from + rel;
        if word_start > 0 {
            let prev = bytes[word_start - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                from = word_start + 6;
                continue;
            }
        }
        let after_word = word_start + 6;
        let ws_len = out[after_word..]
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        if ws_len == 0 {
            from = after_word;
            continue;
        }
        let start = after_word + ws_len;
        let end = out[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ',' | ';'))
            .map_or(out.len(), |n| start + n);
        if start == end {
            from = start;
            continue;
        }
        let token = &out[start..end];
        if token != "[redacted]" && token != "[REDACTED]" {
            out.replace_range(start..end, "[redacted]");
            from = start + "[redacted]".len();
        } else {
            from = end;
        }
    }
    out
}

/// Reads a regular file without following a symlink at its final component (`O_NOFOLLOW`), so a
/// file swapped for a symlink after the host checked it is refused.
pub fn read_no_follow(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn rfc3339_epoch() {
        assert_eq!(rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
    }

    #[cfg(unix)]
    #[test]
    fn read_no_follow_refuses_a_symlink() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-nofollow-{}", super::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("real.png"), b"png").unwrap();
        std::os::unix::fs::symlink(dir.join("real.png"), dir.join("link.png")).unwrap();
        assert_eq!(
            super::read_no_follow(&dir.join("real.png")).unwrap(),
            b"png"
        );
        assert!(super::read_no_follow(&dir.join("link.png")).is_err());
        assert!(
            super::read_no_follow(&dir).is_err(),
            "a directory is not read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redact_secrets_with_extra_scrubs_real_secrets_without_poisoning_benign_values() {
        let extra = vec![
            "sk-claude-canary-99999".to_string(),
            "linear-claude-header-secret".to_string(),
        ];
        let text = "step 1 in production failed with sk-claude-canary-99999 and linear-claude-header-secret and goat-tok-01234567";
        let scrubbed = redact_secrets_with_extra(text, "goat-tok-01234567", &extra);
        assert_eq!(
            scrubbed,
            "step 1 in production failed with [redacted] and [redacted] and [redacted]"
        );
    }

    #[test]
    fn redact_secrets_applies_shared_diagnostic_rules_case_insensitively() {
        assert_eq!(
            redact_secrets("failed with bearer secret-token-123", ""),
            "failed with bearer [REDACTED]"
        );
        assert_eq!(
            redact_secrets("failed with bearer xyz", ""),
            "failed with bearer [redacted]"
        );
        assert_eq!(
            redact_secrets("failed: Bearer abc123", ""),
            "failed: Bearer [redacted]"
        );
        assert_eq!(
            redact_secrets("header Bearer abcdefgh:ijklmnop end", ""),
            "header Bearer [redacted] end"
        );
        assert_eq!(
            redact_secrets("Authorization: bearer xyz", ""),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact_secrets("error with sk-abcdefgh123", ""),
            "error with [REDACTED]"
        );
        assert_eq!(
            redact_secrets("token ghp_1234567890abcdefghij1234", ""),
            "token [REDACTED]"
        );
        assert_eq!(
            redact_secrets("api_key=abcdefgh123", ""),
            "api_key=[REDACTED]"
        );
        assert_eq!(
            redact_secrets_with_extra(
                "failed with session-tok-1 and extra-secret-xyz and bearer another-token-99",
                "session-tok-1",
                &["extra-secret-xyz".to_string()],
            ),
            "failed with [redacted] and [redacted] and bearer [REDACTED]"
        );
    }
}
