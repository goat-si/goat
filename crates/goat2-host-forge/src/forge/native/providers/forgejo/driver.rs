//! Credential admission and link identity from `apps/forge-helper/src/drivers/forgejo.ts`.

use super::super::v1_bridge::{Failure, FailureReason};
use crate::forge::{ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;

/// `admitted`, `forgejo.ts:19-30`.
pub(super) fn admit(
    identity: &CredentialIdentity,
    token: &SecretValue,
    host: &str,
    repository: Option<&str>,
) -> Result<String, ForgeError> {
    let origin = url::Url::parse(identity.origin()).map_err(|_| ForgeError::Unavailable)?;
    let authority = match origin.port() {
        Some(port) => format!("{}:{port}", origin.host().ok_or(ForgeError::Unavailable)?),
        None => origin.host().ok_or(ForgeError::Unavailable)?.to_string(),
    };
    let repo = repository.unwrap_or("status/probe");
    let parts: Vec<_> = repo.split('/').collect();
    if identity.provider() != "forgejo"
        || !matches!(origin.scheme(), "http" | "https")
        || origin.origin().ascii_serialization() != identity.origin()
        || !authority.eq_ignore_ascii_case(host)
        || token.expose().is_empty()
        || !token
            .expose()
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte))
        || parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || *part == "."
                || *part == ".."
                || part
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '?' | '#'))
        })
    {
        return Err(ForgeError::Unavailable);
    }
    Ok(host.to_owned())
}

/// `execute`, `forgejo.ts:48-61`.
pub(super) fn forge_error(failure: Failure, list: bool) -> ForgeError {
    match failure.reason {
        FailureReason::RateLimited => ForgeError::RateLimited {
            retry_at: failure.retry_at,
        },
        FailureReason::Unauthenticated if list => ForgeError::Unauthenticated,
        FailureReason::Forbidden if list => ForgeError::Forbidden,
        FailureReason::Unauthenticated => ForgeError::Unavailable,
        FailureReason::NotFound => ForgeError::NotFound,
        _ => ForgeError::Transport,
    }
}

fn decode_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = char::from(*bytes.get(index + 1)?).to_digit(16)?;
            let low = char::from(*bytes.get(index + 2)?).to_digit(16)?;
            out.push(u8::try_from(high * 16 + low).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `checkLink`, `forgejo.ts:33-42`.
pub(super) fn check_link(
    origin: &str,
    repository: &str,
    number: u32,
    value: &str,
) -> Result<(), ForgeError> {
    let url = url::Url::parse(value).map_err(|_| ForgeError::Transport)?;
    let origin = url::Url::parse(origin).map_err(|_| ForgeError::Transport)?;
    let path = decode_path(url.path()).ok_or(ForgeError::Transport)?;
    if url.origin() != origin.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || path.trim_end_matches('/') != format!("/{repository}/pulls/{number}")
    {
        return Err(ForgeError::Transport);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_must_identify_the_requested_pull_request() {
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://example.test/o/r/pulls/7/"
            )
            .is_ok()
        );
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://other.test/o/r/pulls/7"
            )
            .is_err()
        );
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://example.test/o/r/pulls/8"
            )
            .is_err()
        );
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://user@example.test/o/r/pulls/7"
            )
            .is_err()
        );
    }

    #[test]
    fn list_auth_failures_remain_distinct() {
        let auth = Failure::new(FailureReason::Unauthenticated);
        assert_eq!(forge_error(auth, true), ForgeError::Unauthenticated);
        assert_eq!(forge_error(auth, false), ForgeError::Unavailable);
        let forbidden = Failure::new(FailureReason::Forbidden);
        assert_eq!(forge_error(forbidden, true), ForgeError::Forbidden);
        assert_eq!(forge_error(forbidden, false), ForgeError::Transport);
    }
}
