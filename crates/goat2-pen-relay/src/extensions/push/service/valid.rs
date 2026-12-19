//! Identifier checks the push service, its store and its handlers share. All are byte checks over ASCII, as in Go
//! (a string with any non-ASCII byte fails each of them).

/// `maxAccountIDLen` and `maxEntitlementClaimLen` (`entitlement.go:22-25`).
const MAX_ID_LEN: usize = 128;

fn id_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':')
}

/// `ValidAccountID` (`entitlement.go:56-72`): 1..=128 bytes, the first in [A-Za-z0-9], the rest in
/// [A-Za-z0-9._:-], no "..". A private port: P3-C owns the entitlement code, and the wiring may switch to its copy.
pub(crate) fn valid_account_id(id: &str) -> bool {
    let b = id.as_bytes();
    match b.first() {
        Some(first) if b.len() <= MAX_ID_LEN && first.is_ascii_alphanumeric() => {
            !id.contains("..") && b[1..].iter().all(|&c| id_byte(c))
        }
        _ => false,
    }
}

/// `ValidJTI` (`entitlement.go:75-87`): 1..=128 bytes of [A-Za-z0-9._:-], no "..". A private port of P3-C's
/// function (push event ids use it, `push.go:1517-1518`); the wiring PR dedupes the two.
pub(crate) fn valid_jti(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_LEN && !id.contains("..") && id.bytes().all(id_byte)
}

/// `validPushEventID`.
pub(crate) fn valid_push_event_id(id: &str) -> bool {
    valid_jti(id)
}

/// `validPushDeviceID` (`push.go:1504-1515`): 1..=128 bytes of [A-Za-z0-9._-], no "..".
pub(crate) fn valid_push_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

/// `validPushPlatform`.
pub(crate) fn valid_push_platform(s: &str) -> bool {
    s == crate::extensions::push::provider::PUSH_PLATFORM_IOS
        || s == crate::extensions::push::provider::PUSH_PLATFORM_ANDROID
}

/// `validPushEnv`.
pub(crate) fn valid_push_env(s: &str) -> bool {
    s == crate::extensions::push::provider::PUSH_ENV_PRODUCTION
        || s == crate::extensions::push::provider::PUSH_ENV_SANDBOX
}

/// `validPushToken` (`push.go:1524-1536`): 1..=512 bytes of [A-Za-z0-9._:-] (APNs hex tokens, FCM registration
/// tokens).
pub(crate) fn valid_push_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && s.bytes().all(id_byte)
}

/// `validPushOpaqueID` (`push_http.go:75-87`): a thread, bot or environment id: 1..=128 bytes of [A-Za-z0-9._-],
/// not starting with '.', no "..".
pub(crate) fn valid_push_opaque_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID_LEN
        && !s.starts_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_identifier_checks_match_go() {
        let max = "a".repeat(128);
        let over = "a".repeat(129);
        for ok in ["a", "acct_push_1", "A:b.c-d_e", max.as_str()] {
            assert!(valid_account_id(ok), "{ok}");
        }
        for bad in ["", "_a", ".a", ":a", "a..b", "a b", "é", over.as_str()] {
            assert!(!valid_account_id(bad), "{bad}");
        }
        for ok in ["e", "_e", ".e", ":e:1", max.as_str()] {
            assert!(valid_jti(ok) && valid_push_event_id(ok), "{ok}");
        }
        for bad in ["", "a..b", "a/b", "a b", over.as_str()] {
            assert!(!valid_jti(bad), "{bad}");
        }
        for ok in ["dev-1", ".dev", "_x", "a.b", max.as_str()] {
            assert!(valid_push_device_id(ok), "{ok}");
        }
        for bad in ["", "..", "a..b", "a:b", "a/b", "a%2Fb", over.as_str()] {
            assert!(!valid_push_device_id(bad), "{bad}");
        }
        let token_max = "f".repeat(512);
        let token_over = "f".repeat(513);
        for ok in ["fcm:token-1", "a..b", token_max.as_str()] {
            assert!(valid_push_token(ok), "{ok}");
        }
        for bad in ["", "tok en", "a/b", token_over.as_str()] {
            assert!(!valid_push_token(bad), "{bad}");
        }
        for ok in ["thr_abc", "main", "a.b-c", max.as_str()] {
            assert!(valid_push_opaque_id(ok), "{ok}");
        }
        for bad in ["", ".thr", "a..b", "a:b", "chat text", over.as_str()] {
            assert!(!valid_push_opaque_id(bad), "{bad}");
        }
        assert!(
            valid_push_platform("ios")
                && valid_push_platform("android")
                && !valid_push_platform("IOS")
        );
        assert!(
            valid_push_env("production") && valid_push_env("sandbox") && !valid_push_env("prod")
        );
    }
}
