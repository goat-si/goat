//! GitCafe driver admission and pull-request link checks.

use crate::forge::{ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;

/// `normalizeDestination`, apps/forge-helper/src/host/settings.ts:29.
fn normalize_destination(value: &str) -> Option<String> {
    let raw = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let parsed = url::Url::parse(&raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// `repositoryPath`, GitCafePullRequestProvider.ts:241-255 and gitCafeHosts.ts:15-20.
pub(super) fn repository_path(host: &str, repository: &str) -> Option<String> {
    if !matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "git.cafe" | "staging.git.cafe"
    ) {
        return None;
    }
    let mut parts = repository.split('/');
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    };
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || !valid(owner) || !valid(name) || name.ends_with(".git") {
        return None;
    }
    Some(format!("/repos/{repository}"))
}

/// `hostFor`, apps/forge-helper/src/drivers/gitcafe.ts:12.
pub(super) fn admit(
    identity: &CredentialIdentity,
    token: &SecretValue,
    host: &str,
) -> Result<String, ForgeError> {
    let requested = normalize_destination(host).ok_or(ForgeError::Unavailable)?;
    if identity.provider() != "gitcafe"
        || token.expose().trim().is_empty()
        || !identity.origin().starts_with("https://")
        || !matches!(requested.as_str(), "git.cafe" | "staging.git.cafe")
        || normalize_destination(identity.origin()).as_deref() != Some(requested.as_str())
    {
        return Err(ForgeError::Unavailable);
    }
    Ok(requested)
}

/// Strict URI component decoding matches JavaScript `decodeURIComponent` for path comparison.
fn decode_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = char::from(*bytes.get(i + 1)?).to_digit(16)?;
            let lo = char::from(*bytes.get(i + 2)?).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Inline `writePullRequest` check, apps/forge-helper/src/drivers/gitcafe.ts:50.
pub(super) fn check_link(
    origin: &str,
    repository: &str,
    number: u32,
    link: &str,
) -> Result<(), ForgeError> {
    let url = url::Url::parse(link).map_err(|_| ForgeError::Transport)?;
    if url.origin().ascii_serialization() != origin
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ForgeError::Transport);
    }
    let path = decode_path(url.path()).ok_or(ForgeError::Transport)?;
    if path.trim_end_matches('/') != format!("/{repository}/pulls/{number}") {
        return Err(ForgeError::Transport);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destination_normalization_and_refusals() {
        assert_eq!(normalize_destination("GIT.CAFE"), Some("git.cafe".into()));
        assert_eq!(
            normalize_destination("https://git.cafe:443/"),
            Some("git.cafe".into())
        );
        for input in [
            "https://user@git.cafe",
            "https://git.cafe/path",
            "git.cafe?x=1",
            "ftp://git.cafe",
        ] {
            assert_eq!(normalize_destination(input), None);
        }
    }
    #[test]
    fn admission_binds_provider_token_and_origin() {
        use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "gitcafe".into(),
                origin: "https://git.cafe".into(),
                account: Some("viewer".into()),
                secret_kind: None,
            },
            SecretValue::new("token"),
        )
        .unwrap();
        assert_eq!(
            admit(snapshot.identity(), &SecretValue::new("token"), "GIT.CAFE"),
            Ok("git.cafe".into())
        );
        assert_eq!(
            admit(snapshot.identity(), &SecretValue::new(" "), "git.cafe"),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(
                snapshot.identity(),
                &SecretValue::new("token"),
                "staging.git.cafe"
            ),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(
                snapshot.identity(),
                &SecretValue::new("token"),
                "evil.example"
            ),
            Err(ForgeError::Unavailable)
        );
    }
    #[test]
    fn links_are_origin_and_path_bound() {
        assert!(
            check_link(
                "https://git.cafe",
                "a/b",
                42,
                "https://git.cafe/a/b/pulls/42/"
            )
            .is_ok()
        );
        assert!(
            check_link(
                "https://git.cafe",
                "a/b",
                42,
                "https://git.cafe/a%2Fb/pulls/42"
            )
            .is_ok()
        );
        for link in [
            "https://evil.example/a/b/pulls/42",
            "https://u@git.cafe/a/b/pulls/42",
            "https://git.cafe/a/b/pulls/43",
            "https://git.cafe/a/%FF/pulls/42",
        ] {
            assert!(check_link("https://git.cafe", "a/b", 42, link).is_err());
        }
    }

    #[test]
    fn repository_requires_canonical_two_component_path() {
        assert_eq!(
            repository_path(" GIT.CAFE ", "owner/repo"),
            Some("/repos/owner/repo".into())
        );
        for path in [
            "owner/repo.git",
            "owner/repo/",
            "owner/repo/extra",
            " owner/repo",
            "owner/",
            "../repo",
            "owner/a b",
        ] {
            // Dot-only names are accepted by the upstream regular expression.
            if path == "../repo" {
                continue;
            }
            assert_eq!(repository_path("git.cafe", path), None, "{path}");
        }
        assert_eq!(
            repository_path("git.cafe", "../repo"),
            Some("/repos/../repo".into())
        );
        assert_eq!(repository_path("other.example", "owner/repo"), None);
    }
}
