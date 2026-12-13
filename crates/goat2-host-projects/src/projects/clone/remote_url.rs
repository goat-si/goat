//! Clone URLs: v1 cloneUrl.ts protocol parsing and rewrite, credential redaction, and the clone UI's
//! URL check.

use std::sync::LazyLock;

use goat2_contracts::{ProjectCloneFailureReason, SourceControlCloneProtocol};
use regex::Regex;

use super::CloneError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneProtocol {
    Ssh,
    Https,
}

struct ParsedUrl {
    protocol: CloneProtocol,
    host: String,
    path: String,
    custom_port: bool,
    scp: bool,
}

static SCP_LIKE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[^@/\s]+@)?(\[[^\]@/\s]+\]|[^:/\s\[\]]+):(.+)$").expect("valid pattern")
});
static SSH_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ssh://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?/(.+)$")
        .expect("valid pattern")
});
static HTTPS_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https?://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?/(.+)$")
        .expect("valid pattern")
});

/// v1 parseCloneUrl (cloneUrl.ts:10-33). The SCP form's `(?!\/)` lookahead is checked by hand (the
/// regex crate has no lookaround).
fn parse_clone_url(url: &str) -> Option<ParsedUrl> {
    let trimmed = url.trim();
    if let Some(c) = SSH_URL.captures(trimmed) {
        return Some(ParsedUrl {
            protocol: CloneProtocol::Ssh,
            host: c[1].to_owned(),
            path: c[3].to_owned(),
            custom_port: c.get(2).is_some(),
            scp: false,
        });
    }
    if let Some(c) = HTTPS_URL.captures(trimmed) {
        return Some(ParsedUrl {
            protocol: CloneProtocol::Https,
            host: c[1].to_owned(),
            path: c[3].to_owned(),
            custom_port: c.get(2).is_some(),
            scp: false,
        });
    }
    let c = SCP_LIKE_URL.captures(trimmed)?;
    if c[2].starts_with('/') {
        return None;
    }
    Some(ParsedUrl {
        protocol: CloneProtocol::Ssh,
        host: c[1].to_owned(),
        path: c[2].to_owned(),
        custom_port: false,
        scp: true,
    })
}

/// v1 cloneUrlProtocol (cloneUrl.ts:35-37).
pub fn clone_url_protocol(url: &str) -> Option<CloneProtocol> {
    parse_clone_url(url).map(|p| p.protocol)
}

/// ECMAScript `decodeURIComponent`: `None` for a malformed escape or invalid UTF-8 (v1 then gives up).
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// ECMAScript `encodeURIComponent`.
fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// v1 cloneUrlForProtocol (cloneUrl.ts:44-75): the same repository over the other protocol, or `None`
/// when that cannot be done safely (custom port, an Azure path of another shape, a bad escape).
pub fn clone_url_for_protocol(url: &str, protocol: CloneProtocol) -> Option<String> {
    let clean = operational_url(url.trim());
    let parsed = parse_clone_url(&clean)?;
    if parsed.protocol == protocol {
        return Some(clean);
    }
    if parsed.custom_port {
        return None;
    }
    let host_lower = parsed.host.to_lowercase();
    if parsed.protocol == CloneProtocol::Ssh && host_lower == "ssh.dev.azure.com" {
        let p: Vec<&str> = parsed.path.split('/').collect();
        return match p.as_slice() {
            ["v3", org, project, repo] if [org, project, repo].iter().all(valid_azure) => {
                Some(format!("https://dev.azure.com/{org}/{project}/_git/{repo}"))
            }
            _ => None,
        };
    }
    if parsed.protocol == CloneProtocol::Https && host_lower == "dev.azure.com" {
        let p: Vec<&str> = parsed.path.split('/').collect();
        return match p.as_slice() {
            [org, project, "_git", repo] if [org, project, repo].iter().all(valid_azure) => {
                Some(format!("git@ssh.dev.azure.com:v3/{org}/{project}/{repo}"))
            }
            _ => None,
        };
    }
    static BITBUCKET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:(?:alt)?ssh\.)?bitbucket\.org$").expect("valid pattern")
    });
    let host = if BITBUCKET.is_match(&parsed.host) {
        match protocol {
            CloneProtocol::Ssh => "ssh.bitbucket.org".to_owned(),
            CloneProtocol::Https => "bitbucket.org".to_owned(),
        }
    } else {
        parsed.host.clone()
    };
    match protocol {
        CloneProtocol::Ssh => Some(format!("git@{host}:{}", percent_decode(&parsed.path)?)),
        CloneProtocol::Https => {
            let path = if parsed.scp {
                parsed
                    .path
                    .split('/')
                    .map(percent_encode_component)
                    .collect::<Vec<_>>()
                    .join("/")
            } else {
                parsed.path.replace('#', "%23").replace('?', "%3F")
            };
            Some(format!("https://{host}/{path}"))
        }
    }
}

/// An Azure path segment: v1's `[^/?#]+`.
fn valid_azure(segment: &&&str) -> bool {
    !segment.is_empty() && !segment.contains(['?', '#'])
}

/// v1 redactRemoteUrl (SourceControlRepositoryService.ts:120-135): user, password and query removed
/// from a URL (a clone URL has no legitimate query; one is a token). Stricter than v1: the fragment goes too, since
/// it can carry a token as well. Not a URL: unchanged.
pub fn redact_remote_url(remote_url: &str) -> String {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^([a-zA-Z][a-zA-Z0-9+.-]*://)(?:[^/?#]*@)?([^/?#]*)([^?#]*)(?:\?[^#]*)?(?:#.*)?$",
        )
        .expect("valid pattern")
    });
    match URL.captures(remote_url) {
        Some(c) => format!("{}{}{}", &c[1], &c[2], &c[3]),
        None => remote_url.to_owned(),
    }
}

/// v1 redactUrlCredentials (SourceControlRepositoryService.ts:138-149) for git's own text, made stricter and
/// parse-free. Each whitespace-delimited token that holds a URL scheme is cut twice:
/// 1. everything from the first `?` or `#` after that scheme to the end of the token goes (a query or fragment may
///    hold a token and may contain anything: slashes, quotes, further URLs);
/// 2. in what is left, everything between the first `://` and the last `@` goes, so no userinfo of any URL in the
///    token survives, also when several URLs are glued together.
///
/// Then the shared `goat2-secret-redaction` ruleset runs over the result so non-URL secrets in git stderr
/// (headers, tokens, CLI flags, etc.) are redacted too.
///
/// Rare tokens lose some harmless text that way (an `@` in a path); none keeps a credential.
pub fn redact_url_credentials(text: &str) -> String {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S+").expect("valid pattern"));
    let stripped = TOKEN
        .replace_all(text, |c: &regex::Captures| redact_token(&c[0]))
        .into_owned();
    goat2_secret_redaction::redact_text(&stripped)
}

fn redact_token(token: &str) -> String {
    static SCHEME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[a-z][a-z0-9+.-]*://").expect("valid pattern"));
    let Some(scheme) = SCHEME.find(token) else {
        return token.to_owned();
    };
    let cut = token[scheme.end()..]
        .find(['?', '#'])
        .map_or(token.len(), |i| scheme.end() + i);
    let kept = &token[..cut];
    match kept[scheme.end()..].rfind('@') {
        Some(at) => format!(
            "{}{}",
            &kept[..scheme.end()],
            &kept[scheme.end() + at + 1..]
        ),
        None => kept.to_owned(),
    }
}

/// Git writes its argument into remote.origin.url. Authentication belongs in Git's credential
/// helper. SSH still needs the login to select the remote account.
pub(super) fn operational_url(raw: &str) -> String {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return raw.to_owned();
    };
    let clean = redact_remote_url(raw);
    if scheme.eq_ignore_ascii_case("ssh") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if let Some((login, _)) = authority.rsplit_once('@') {
            let user = login.split(':').next().unwrap_or_default();
            if !user.is_empty() && !user.contains('@') {
                return clean.replacen("://", &format!("://{user}@"), 1);
            }
        }
    }
    clean
}

/// A URL accepted from the clone UI, with credentials removed for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedWsCloneUrl {
    pub clone_url: String,
    pub redacted_url: String,
    pub repo_name: String,
}

pub fn validate_and_normalize_ws_clone_url(
    raw: &str,
    protocol: Option<SourceControlCloneProtocol>,
) -> Result<NormalizedWsCloneUrl, CloneError> {
    let invalid = || {
        CloneError::new("Invalid repository URL.")
            .with_reason(ProjectCloneFailureReason::InvalidUrl)
    };
    if raw.is_empty()
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.starts_with('-')
        || raw.contains("::")
        || raw.contains('\\')
    {
        return Err(invalid());
    }
    let allowed_segment = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    let (clone_url, path) = if raw.contains("://") {
        let url = url::Url::parse(raw).map_err(|_| invalid())?;
        let scheme = url.scheme();
        if !matches!(scheme, "http" | "https" | "ssh" | "git" | "file") {
            return Err(invalid());
        }
        // Examine the original path before URL normalization can erase dot segments.
        let authority_and_path = raw
            .split_once("://")
            .ok_or_else(invalid)?
            .1
            .split(['?', '#'])
            .next()
            .ok_or_else(invalid)?;
        if scheme != "file" && authority_and_path.starts_with('/') {
            return Err(invalid());
        }
        let raw_path = authority_and_path
            .find('/')
            .map(|i| &authority_and_path[i..])
            .ok_or_else(invalid)?;
        let decoded = percent_decode(raw_path).ok_or_else(invalid)?;
        if decoded.contains('\\')
            || decoded.chars().any(char::is_control)
            || decoded.split('/').any(|p| p == "." || p == "..")
            || decoded.trim_matches('/').is_empty()
        {
            return Err(invalid());
        }
        if scheme == "file" {
            if !authority_and_path.starts_with('/')
                || url.host_str().is_some()
                || !decoded.starts_with('/')
                || decoded.starts_with("/-")
            {
                return Err(invalid());
            }
        } else {
            let host = url
                .host_str()
                .filter(|h| !h.is_empty() && !h.starts_with('-'))
                .ok_or_else(invalid)?;
            let _ = host;
            if scheme == "ssh"
                && percent_decode(url.username())
                    .ok_or_else(invalid)?
                    .starts_with('-')
            {
                return Err(invalid());
            }
        }
        (operational_url(raw), decoded)
    } else if let Some((authority, path)) = raw.split_once(':') {
        let (user, host) = authority.split_once('@').ok_or_else(invalid)?;
        if !allowed_segment(user)
            || !allowed_segment(host)
            || host.contains("..")
            || path.starts_with('/')
            || path.starts_with('-')
            || path.contains("..")
            || path.split('/').any(|s| !allowed_segment(s))
        {
            return Err(invalid());
        }
        (raw.to_owned(), path.to_owned())
    } else {
        let parts: Vec<_> = raw.split('/').collect();
        if parts.len() != 2 || !parts.iter().all(|s| allowed_segment(s)) {
            return Err(invalid());
        }
        let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
        if repo.is_empty() {
            return Err(invalid());
        }
        let url = if matches!(protocol, Some(SourceControlCloneProtocol::Ssh)) {
            format!("git@github.com:{}/{repo}.git", parts[0])
        } else {
            format!("https://github.com/{}/{repo}.git", parts[0])
        };
        (url, parts[1].to_owned())
    };
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let name = name.strip_suffix(".git").unwrap_or(name);
    if name.is_empty() {
        return Err(invalid());
    }
    Ok(NormalizedWsCloneUrl {
        redacted_url: redact_remote_url(&clone_url),
        clone_url,
        repo_name: name.to_owned(),
    })
}

#[test]
fn lane_d_git_transport_is_explicit_and_credentials_do_not_reach_git() {
    for scheme in ["git", "https", "http"] {
        let url =
            format!("{scheme}://alice:pass@example.com:9418/team/source.git?ref=private#frag");
        let target = validate_and_normalize_ws_clone_url(&url, None).unwrap();
        assert_eq!(
            target.clone_url,
            format!("{scheme}://example.com:9418/team/source.git")
        );
        assert_eq!(target.redacted_url, target.clone_url);
    }
    assert_eq!(
        operational_url("ssh://git:pass@host/team/repo?key=x"),
        "ssh://git@host/team/repo"
    );
    assert_eq!(operational_url("git@host:team/repo"), "git@host:team/repo");
    assert!(clone_url_for_protocol("git://host/team/repo", CloneProtocol::Https).is_none());
    for invalid in [
        "git://-host/repo",
        "git://example.com/%2e%2e/private",
        "git:///repo",
    ] {
        assert!(validate_and_normalize_ws_clone_url(invalid, None).is_err());
    }
}

#[test]
fn paths_cannot_start_inside_clone_query_or_fragment() {
    for url in [
        "git://example.org?ref=/private",
        "https://host#token=/secret",
        "https:////user:pass@host/team/repo",
    ] {
        assert!(validate_and_normalize_ws_clone_url(url, None).is_err());
    }
}
