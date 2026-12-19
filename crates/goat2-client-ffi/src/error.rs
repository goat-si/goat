//! The one error every fallible engine call returns.

/// Why an engine call was refused. Swift and Kotlin see it as a thrown error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum ClientCoreError {
    /// `ingest_batch` got more frames than `EngineConfig::max_ingest_frames`; split the batch.
    #[error("a batch of {frames} frames is over the limit of {max}")]
    BatchTooLarge { frames: u64, max: u64 },
    /// `subscribe` while a change listener is set: the queue has one drainer. Unsubscribe the old one first.
    #[error("a change listener is already subscribed")]
    ChangeListenerTaken,
    /// `subscribe_activity` with `EngineConfig::max_listeners` heartbeat listeners already held.
    #[error("{max} listeners are already subscribed")]
    TooManyListeners { max: u64 },
    /// `route_subscription` with `MAX_ROUTES` subscriptions already routed.
    #[error("{max} subscriptions are already routed")]
    TooManyRoutes { max: u64 },
    /// An `EngineConfig` value is out of range.
    #[error("invalid engine config: {reason}")]
    InvalidConfig { reason: String },
    /// A panic inside the engine left its state unknown. The engine refuses every later call: drop it, build a
    /// new one and resync the open scopes.
    #[error("the engine stopped after an internal panic; rebuild it and resync")]
    Poisoned,
}

const MAX_REDACTED_ERROR_BYTES: usize = 512;

/// Strip query/fragment from a path or URL for safe `Debug` logging without leaking tickets/tokens.
pub(crate) fn strip_url_query(s: &str) -> &str {
    s.split(['?', '#']).next().unwrap_or(s)
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=' | b'~' | b'%')
}

fn is_key_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn normalize_key(key: &str) -> String {
    key.bytes()
        .filter(|&b| b != b'_' && b != b'-')
        .map(|b| b.to_ascii_lowercase() as char)
        .collect()
}

fn is_sensitive_key(key_norm: &str, from_query_param: bool) -> bool {
    matches!(
        key_norm,
        "token"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "identitytoken"
            | "pushtoken"
            | "authtoken"
            | "xauthtoken"
            | "ticket"
            | "paircode"
            | "devicecode"
            | "authorizationcode"
            | "authcode"
            | "secret"
            | "invitesecret"
            | "clientsecret"
            | "entitlement"
            | "assertion"
            | "handoff"
            | "nonce"
            | "noisekey"
            | "noisekeyb64"
            | "localnoisekey"
            | "localnoisekeyb64"
            | "signkey"
            | "signkeyb64"
            | "localsignkey"
            | "localsignkeyb64"
            | "privatekey"
            | "privatekeyb64"
            | "roomkey"
            | "roomkeyb64"
            | "authorization"
            | "cookie"
            | "setcookie"
            | "password"
            | "passwd"
            | "apikey"
            | "xapikey"
    ) || (from_query_param && key_norm == "code")
}

fn is_horizontal_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn is_value_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'&' | b';' | b',' | b')' | b']' | b'}' | b'"' | b'\'' | b'#' | b'<' | b'>'
        )
}

/// Redact bearer/DPoP/GOAT tokens, JWTs, URL credentials, query secrets, cookies, and pair-codes
/// from transport/listener error strings before they cross the UniFFI boundary.
pub(crate) fn redact_error_message(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_REDACTED_ERROR_BYTES));
    let bytes = raw.as_bytes();
    let mut i = 0;

    while i < bytes.len() && out.len() < MAX_REDACTED_ERROR_BYTES {
        // 1. URL userinfo: `://user:pass@host` -> `://<redacted>@host`
        if bytes[i..].starts_with(b"://") {
            out.push_str("://");
            i += 3;
            let rest = &bytes[i..];
            let mut end_host = 0;
            let mut at_pos = None;
            while end_host < rest.len()
                && !rest[end_host].is_ascii_whitespace()
                && !matches!(rest[end_host], b'/' | b'?' | b'#' | b'"' | b'\'')
            {
                if rest[end_host] == b'@' {
                    at_pos = Some(end_host);
                }
                end_host += 1;
            }
            if let Some(at) = at_pos {
                out.push_str("<redacted>@");
                i += at + 1;
            }
            continue;
        }

        // 2. Known GOAT token prefixes: `goat_at_`, `goat_rt_`, `goat_pat_`
        let at_word_boundary = i == 0 || !is_key_byte(bytes[i - 1]);
        if at_word_boundary
            && (bytes[i..].starts_with(b"goat_at_")
                || bytes[i..].starts_with(b"goat_rt_")
                || bytes[i..].starts_with(b"goat_pat_"))
        {
            out.push_str("<redacted>");
            while i < bytes.len() && is_token_byte(bytes[i]) {
                i += 1;
            }
            continue;
        }

        // 3. JWT-like 3-segment base64url starting with `eyJ` (even when followed by sentence punctuation `.`)
        if at_word_boundary && bytes[i..].starts_with(b"eyJ") {
            let mut end = i;
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            // Strip any trailing sentence punctuation ('.') outside the 3rd JWT segment.
            let mut jwt_end = end;
            while jwt_end > i && bytes[jwt_end - 1] == b'.' {
                jwt_end -= 1;
            }
            let jwt_slice = &bytes[i..jwt_end];
            let dots = jwt_slice.iter().filter(|&&b| b == b'.').count();
            if dots == 2 && jwt_slice.len() >= 16 && !jwt_slice.contains(&b'/') {
                out.push_str("<redacted>");
                i = jwt_end;
                continue;
            }
        }

        // 4. Auth schemes: `Bearer <val>`, `Basic <val>`, `DPoP <val>` (space or tab separated)
        if at_word_boundary {
            let mut matched_scheme: Option<&str> = None;
            for scheme in ["bearer", "basic", "dpop"] {
                let slen = scheme.len();
                if i + slen < bytes.len()
                    && bytes[i..i + slen].eq_ignore_ascii_case(scheme.as_bytes())
                    && is_horizontal_space(bytes[i + slen])
                {
                    matched_scheme = Some(&raw[i..i + slen]);
                    break;
                }
            }
            if let Some(scheme_orig) = matched_scheme {
                out.push_str(scheme_orig);
                i += scheme_orig.len();
                while i < bytes.len() && is_horizontal_space(bytes[i]) {
                    out.push(bytes[i] as char);
                    i += 1;
                }
                while i < bytes.len() && !is_value_delimiter(bytes[i]) {
                    i += 1;
                }
                out.push_str("<redacted>");
                continue;
            }
        }

        // 5. Key-value secrets: `key=val`, `key: val`, `"key":"val"`, `Cookie: a=1; b=2`,
        // `password="my secret pass"`, `?code=val`, `&code=val`
        if is_key_byte(bytes[i]) && at_word_boundary {
            let from_query_param = i > 0 && matches!(bytes[i - 1], b'?' | b'&');
            let key_start = i;
            let mut key_end = i;
            while key_end < bytes.len() && is_key_byte(bytes[key_end]) {
                key_end += 1;
            }
            let key_str = &raw[key_start..key_end];
            let key_norm = normalize_key(key_str);
            if is_sensitive_key(&key_norm, from_query_param) {
                let mut sep = key_end;
                let mut had_closing_quote = false;
                if sep < bytes.len() && matches!(bytes[sep], b'"' | b'\'') {
                    had_closing_quote = true;
                    sep += 1;
                }
                while sep < bytes.len() && is_horizontal_space(bytes[sep]) {
                    sep += 1;
                }
                if sep < bytes.len() && matches!(bytes[sep], b'=' | b':') {
                    let sep_char = bytes[sep] as char;
                    sep += 1;
                    out.push_str(key_str);
                    if had_closing_quote {
                        out.push(bytes[key_end] as char);
                    }
                    out.push(sep_char);
                    while sep < bytes.len() && is_horizontal_space(bytes[sep]) {
                        out.push(bytes[sep] as char);
                        sep += 1;
                    }
                    let val_quote = if sep < bytes.len() && matches!(bytes[sep], b'"' | b'\'') {
                        let q = bytes[sep] as char;
                        out.push(q);
                        sep += 1;
                        Some(q)
                    } else {
                        None
                    };
                    if let Some(q) = val_quote {
                        // Quoted secret value (may contain spaces or semicolons, e.g. password="my secret pass").
                        while sep < bytes.len() && !matches!(bytes[sep], b'\r' | b'\n') {
                            if bytes[sep] == b'\\' && sep + 1 < bytes.len() {
                                sep += 2;
                                continue;
                            }
                            if bytes[sep] as char == q {
                                break;
                            }
                            sep += 1;
                        }
                        out.push_str("<redacted>");
                        if sep < bytes.len() && bytes[sep] as char == q {
                            out.push(q);
                            sep += 1;
                        }
                    } else if matches!(key_norm.as_str(), "cookie" | "setcookie") {
                        // Cookie / Set-Cookie headers carry multiple `; `-separated pairs and may
                        // contain quoted cookie values (e.g. `Cookie: a="1"; b="SECRET"`).
                        while sep < bytes.len() && !matches!(bytes[sep], b'\r' | b'\n') {
                            sep += 1;
                        }
                        out.push_str("<redacted>");
                    } else {
                        // If Authorization header value starts with Bearer/Basic/DPoP, consume the
                        // scheme + horizontal whitespace + credential as one redacted value.
                        if key_norm == "authorization" {
                            for scheme in ["bearer", "basic", "dpop"] {
                                let slen = scheme.len();
                                if sep + slen < bytes.len()
                                    && bytes[sep..sep + slen]
                                        .eq_ignore_ascii_case(scheme.as_bytes())
                                    && is_horizontal_space(bytes[sep + slen])
                                {
                                    sep += slen;
                                    while sep < bytes.len() && is_horizontal_space(bytes[sep]) {
                                        sep += 1;
                                    }
                                    break;
                                }
                            }
                        }
                        while sep < bytes.len() && !is_value_delimiter(bytes[sep]) {
                            sep += 1;
                        }
                        out.push_str("<redacted>");
                    }
                    i = sep;
                    continue;
                }
            }
        }

        // Advance one UTF-8 char safely.
        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }

    if i < bytes.len() {
        out.push_str("...");
    }
    out
}
