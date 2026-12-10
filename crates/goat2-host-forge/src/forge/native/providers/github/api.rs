//! GitHub API origins, credential pinning and identity checks shared by every GitHub operation.
//!
//! Ports `bind`/`verifyUrl` (`apps/forge-helper/src/drivers/github.ts`) and `gitHubApiUrls`
//! (`packages/v1/source-control-github/src/server/GitHubRequestPolicy.ts`).

use sha2::{Digest, Sha256};

use crate::forge::ForgeError;
use crate::forge::credentials::CredentialIdentity;
use crate::secrets::SecretValue;

/// Where one GitHub host serves its REST and GraphQL APIs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApiUrls {
    /// `scheme://authority` the HTTP client is bound to.
    pub origin: String,
    /// Path before every REST route: empty for api.github.com and `*.ghe.com`, `/api/v3` for Enterprise Server.
    pub rest_prefix: &'static str,
    /// GraphQL endpoint path: `/graphql` or `/api/graphql`.
    pub graphql_path: &'static str,
}

impl ApiUrls {
    /// github.com -> api.github.com; `<x>.ghe.com` -> api.<x>.ghe.com; any other host is
    /// GitHub Enterprise Server at `https://<host>/api/v3` and `/api/graphql`.
    pub fn for_host(host: &str) -> Self {
        let host = host.trim().to_ascii_lowercase();
        if host == "github.com" {
            return Self {
                origin: "https://api.github.com".into(),
                rest_prefix: "",
                graphql_path: "/graphql",
            };
        }
        if host.ends_with(".ghe.com") {
            return Self {
                origin: format!("https://api.{host}"),
                rest_prefix: "",
                graphql_path: "/graphql",
            };
        }
        Self {
            origin: format!("https://{host}"),
            rest_prefix: "/api/v3",
            graphql_path: "/api/graphql",
        }
    }

    /// The same paths on another origin (tests: the replay server).
    pub fn with_origin(mut self, origin: &str) -> Self {
        origin.trim_end_matches('/').clone_into(&mut self.origin);
        self
    }

    /// Path and query for a REST route given relative to the API root (`repos/a/b/pulls/1?x=y`).
    pub fn rest_path(&self, route: &str) -> String {
        format!("{}/{}", self.rest_prefix, route.trim_start_matches('/'))
    }

    /// The absolute REST URL of a route, as GitHub writes it in `Link` headers.
    pub fn rest_url(&self, route: &str) -> String {
        format!("{}{}", self.origin, self.rest_path(route))
    }
}

/// `normalizeDestination` (`apps/forge-helper/src/host/settings.ts`): a bare lowercase authority
/// (`host` or `host:port`) taken from a host name or an origin URL, or `None`.
pub(crate) fn normalize_destination(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
        return None;
    }
    let url = if trimmed.contains("://") {
        url::Url::parse(trimmed).ok()?
    } else {
        url::Url::parse(&format!("https://{trimmed}")).ok()?
    };
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// A credential pinned to one GitHub host for one call (`bind` in the helper driver).
pub(crate) struct Pinned {
    pub host: String,
    pub token: SecretValue,
    /// Digest of every identity component and the secret: the rate-limit, quota and spend scope.
    pub fingerprint: String,
}

impl std::fmt::Debug for Pinned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pinned")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// Pin `identity`/`value` to `requested_host`: a GitHub credential whose https origin names that
/// host, with a non-blank value. Anything else is `bad_request`, which the host sees as Transport.
pub(crate) fn bind(
    identity: &CredentialIdentity,
    value: &SecretValue,
    requested_host: &str,
) -> Result<Pinned, ForgeError> {
    let host = normalize_destination(requested_host).ok_or(ForgeError::Transport)?;
    let origin = url::Url::parse(identity.origin()).map_err(|_| ForgeError::Transport)?;
    if identity.provider() != "github"
        || origin.scheme() != "https"
        || normalize_destination(identity.origin()).as_deref() != Some(host.as_str())
        || value.expose().trim().is_empty()
    {
        return Err(ForgeError::Transport);
    }
    let configured = identity.configured();
    let components = serde_json::json!([
        identity.provider(),
        origin.origin().ascii_serialization(),
        identity.account(),
        identity.source_fingerprint(),
        configured.map(|(id, _)| id.as_str()),
        configured.map(|(_, generation)| generation),
        value.expose(),
    ]);
    let bytes = serde_json::to_vec(&components).map_err(|_| ForgeError::Transport)?;
    Ok(Pinned {
        host,
        token: value.clone(),
        fingerprint: format!("{:x}", Sha256::digest(bytes)),
    })
}

/// `verifyUrl`: GitHub names a pull request by its canonical https URL. Refuse (Transport) an
/// answer for any other host, repository or number.
pub(crate) fn verify_pr_url(
    host: &str,
    repository: &str,
    number: u64,
    url: &str,
) -> Result<(), ForgeError> {
    let fail = || ForgeError::Transport;
    let parsed = url::Url::parse(url).map_err(|_| fail())?;
    let expected_host = normalize_destination(host).ok_or_else(fail)?;
    let authority = match parsed.port() {
        Some(port) => format!("{}:{port}", parsed.host_str().unwrap_or_default()),
        None => parsed.host_str().unwrap_or_default().to_owned(),
    };
    let parts: Vec<String> = parsed
        .path_segments()
        .map(|segments| {
            segments
                .filter(|s| !s.is_empty())
                .map(|s| percent_decode(s))
                .collect()
        })
        .unwrap_or_default();
    let expected: Vec<&str> = repository.split('/').collect();
    let ok = parsed.scheme() == "https"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && authority.to_ascii_lowercase() == expected_host
        && expected.len() == 2
        && parts.len() == 4
        && parts[0].eq_ignore_ascii_case(expected[0])
        && parts[1].eq_ignore_ascii_case(expected[1])
        && parts[2] == "pull"
        && parts[3] == number.to_string();
    if ok { Ok(()) } else { Err(fail()) }
}

/// `decodeURIComponent` for one path segment; an invalid escape keeps the text unchanged.
pub(crate) fn percent_decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| segment.to_owned())
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `encodeURIComponent` (unreserved: A-Z a-z 0-9 - _ . ! ~ * ' ( )).
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `owner/name` split into exactly two non-empty parts that are not `.` or `..`.
pub(crate) fn split_repository(repository: &str) -> Option<(&str, &str)> {
    let (owner, name) = repository.split_once('/')?;
    let valid = |part: &str| !part.is_empty() && part != "." && part != "..";
    (valid(owner) && valid(name) && !name.contains('/')).then_some((owner, name))
}

/// `repos/<owner>/<name>` with both parts encoded, for REST routes.
pub(crate) fn repo_route(repository: &str) -> Option<String> {
    let (owner, name) = split_repository(repository)?;
    Some(format!(
        "repos/{}/{}",
        encode_component(owner),
        encode_component(name)
    ))
}
