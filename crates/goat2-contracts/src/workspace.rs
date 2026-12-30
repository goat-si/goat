//! Client workspace selection, adapted from v1 orchestrationV2Launch.ts:14-30 @ 916b5ccc1b2.
use crate::{GitRefName, WorktreeSubmodulesKnown};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// Validated, normalized HTTPS-only Git repository URL (no credentials, query, fragment,
/// traversal, `file://`, `ssh://`, `ext::`, local paths, or loopback/private/link-local SSRF).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct HttpsRepoUrl(
    #[schemars(
        length(min = 12, max = 1024),
        regex(
            pattern = r"^https://[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?(?::[0-9]{1,5})?(?:/[A-Za-z0-9._-]+){2,}/?$"
        )
    )]
    String,
);

impl HttpsRepoUrl {
    /// Parse and normalize an HTTPS-only repository URL into canonical `https://<host>/<path>.git`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.len() < 12
            || trimmed.len() > 1024
            || trimmed.starts_with('-')
            || trimmed.contains("::")
            || trimmed.contains('\\')
            || trimmed.contains('?')
            || trimmed.contains('#')
            || trimmed.contains('%')
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let rest = trimmed.strip_prefix("https://")?;
        if rest.starts_with('/') {
            return None;
        }
        let authority_end = rest.find('/')?;
        let authority = &rest[..authority_end];
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let parsed = url::Url::parse(trimmed).ok()?;
        if parsed.scheme() != "https"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return None;
        }
        if let Some(port) = parsed.port()
            && port == 0
        {
            return None;
        }
        let host = match parsed.host()? {
            url::Host::Domain(domain) => {
                let lower = domain.to_ascii_lowercase();
                if lower.is_empty()
                    || lower.starts_with('-')
                    || lower.ends_with('-')
                    || lower.starts_with('.')
                    || lower.ends_with('.')
                    || lower.contains("..")
                    || lower == "localhost"
                    || lower.ends_with(".localhost")
                    || lower.ends_with(".local")
                    || !lower
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                {
                    return None;
                }
                lower
            }
            url::Host::Ipv4(ip) => {
                if !is_public_routable_ip(std::net::IpAddr::V4(ip)) {
                    return None;
                }
                ip.to_string()
            }
            url::Host::Ipv6(_) => return None,
        };
        let raw_path = &rest[authority_end..];
        let trimmed_path = raw_path.strip_suffix('/').unwrap_or(raw_path);
        let path_body = trimmed_path.strip_prefix('/')?;
        if path_body.is_empty() || path_body.ends_with('/') {
            return None;
        }
        let raw_segments: Vec<&str> = path_body.split('/').collect();
        if raw_segments.len() < 2 || raw_segments.len() > 8 {
            return None;
        }
        let mut normalized_segments = Vec::with_capacity(raw_segments.len());
        let last_idx = raw_segments.len() - 1;
        for (idx, seg) in raw_segments.iter().enumerate() {
            if idx == last_idx {
                let stem = strip_git_suffix_ci(seg);
                if !is_safe_repo_segment(stem) || ends_with_git_suffix_ci(stem) {
                    return None;
                }
                normalized_segments.push(format!("{stem}.git"));
            } else {
                if !is_safe_repo_segment(seg) || ends_with_git_suffix_ci(seg) {
                    return None;
                }
                normalized_segments.push((*seg).to_owned());
            }
        }
        let host_part = match parsed.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        };
        let canonical = format!("https://{host_part}/{}", normalized_segments.join("/"));
        if canonical.len() > 1024 {
            return None;
        }
        Some(Self(canonical))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }

    /// Parsed host (lowercase), optional non-default port, parent path segments (e.g. `[owner]`),
    /// and bare repository stem (without `.git`).
    pub fn components(&self) -> Option<(String, Option<u16>, Vec<String>, String)> {
        let parsed = url::Url::parse(&self.0).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        let port = parsed.port();
        let segments: Vec<&str> = parsed.path().trim_start_matches('/').split('/').collect();
        if segments.len() < 2 {
            return None;
        }
        let last = segments.last()?;
        let repo_stem = strip_git_suffix_ci(last);
        if !is_safe_repo_segment(repo_stem) {
            return None;
        }
        let parents = segments[..segments.len() - 1]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        Some((host, port, parents, repo_stem.to_owned()))
    }
}

impl<'de> Deserialize<'de> for HttpsRepoUrl {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        Self::parse(&raw).ok_or_else(|| serde::de::Error::custom("invalid repository URL"))
    }
}

/// Validated, normalized GitHub `owner/repo` shorthand (expanded to
/// `https://github.com/<owner>/<repo>.git`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct GithubRepoSlug(
    #[schemars(
        length(min = 3, max = 205),
        regex(pattern = r"^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$")
    )]
    String,
);

impl GithubRepoSlug {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.len() < 3
            || trimmed.len() > 205
            || trimmed.contains("::")
            || trimmed.contains('\\')
            || trimmed.contains(['?', '#', '@', ':'])
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return None;
        }
        let mut parts = trimmed.split('/');
        let owner = parts.next()?;
        let repo_raw = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let repo = strip_git_suffix_ci(repo_raw);
        if !is_safe_github_owner(owner)
            || !is_safe_repo_segment(repo)
            || ends_with_git_suffix_ci(repo)
        {
            return None;
        }
        Some(Self(format!("{owner}/{repo}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }

    pub fn to_https_repo_url(&self) -> Option<HttpsRepoUrl> {
        HttpsRepoUrl::parse(&format!("https://github.com/{}.git", self.0))
    }
}

impl<'de> Deserialize<'de> for GithubRepoSlug {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        Self::parse(&raw).ok_or_else(|| serde::de::Error::custom("invalid github repository"))
    }
}

/// Returns `true` only for globally routable unicast IP addresses suitable for outbound public
/// HTTPS fetches. Rejects loopback, RFC1918 private, CGNAT (`100.64.0.0/10`), link-local,
/// IPv6 ULA (`fc00::/7`), IPv4-mapped IPv6 wrapping any non-public IPv4, unspecified, multicast,
/// broadcast, benchmarking, documentation, and reserved ranges.
pub fn is_public_routable_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => is_public_routable_ipv4(v4),
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_routable_ipv4(mapped);
            }
            let segs = v6.segments();
            // Reject unspecified (::), loopback (::1), multicast (ff00::/8), ULA (fc00::/7),
            // link-local unicast (fe80::/10), site-local (fec0::/10), documentation (2001:db8::/32),
            // discard (100::/64), NAT64 well-known prefix (64:ff9b::/96 & 64:ff9b:1::/48),
            // Teredo (2001::/32), benchmarking (2001:2::/48), and 6to4 (2002::/16).
            if v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
                || (segs[0] & 0xffc0) == 0xfec0
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0)
                || (segs[0] == 0x0064 && segs[1] == 0xff9b)
                || (segs[0] == 0x2001 && segs[1] == 0x0000)
                || (segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0)
                || segs[0] == 0x2002
            {
                return false;
            }
            // Only standard global unicast (2000::/3).
            (segs[0] & 0xe000) == 0x2000
        }
    }
}

fn is_public_routable_ipv4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();
    !(v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || a == 0 // 0.0.0.0/8 ("this network")
        || (a == 100 && (b & 0xc0) == 64) // 100.64.0.0/10 (RFC 6598 CGNAT / Tailscale)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 (IETF protocol assignments)
        || (a == 192 && b == 0 && c == 2) // 192.0.2.0/24 (TEST-NET-1)
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 (benchmarking)
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 (TEST-NET-2)
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 (TEST-NET-3)
        || a >= 240) // 240.0.0.0/4 (reserved / future use)
}

fn ends_with_git_suffix_ci(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".git")
}

fn strip_git_suffix_ci(seg: &str) -> &str {
    if ends_with_git_suffix_ci(seg) {
        // SAFETY: `.git` is 4 ASCII bytes, so `seg.len() - 4` is guaranteed a UTF-8 char boundary.
        &seg[..seg.len() - 4]
    } else {
        seg
    }
}

fn is_windows_reserved_device_name(seg: &str) -> bool {
    let base = seg.split('.').next().unwrap_or(seg);
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn is_safe_repo_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 100
        && seg != "."
        && seg != ".."
        && !seg.eq_ignore_ascii_case(".git")
        && !seg.starts_with('-')
        && !seg.ends_with('.')
        && !seg.contains("..")
        && !is_windows_reserved_device_name(seg)
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn is_safe_github_owner(seg: &str) -> bool {
    is_safe_repo_segment(seg) && !seg.starts_with('.') && !seg.ends_with('-')
}

/// Existing worktrees map to workspace mode worktree with managed=false; engine.cwd is
/// worktreePath ?? root. Omitted worktree defaults are selected by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorkspaceStrategy {
    Root {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        branch: Option<GitRefName>,
    },
    #[schemars(extend("not" = serde_json::json!({ "required": ["repoUrl", "githubRepo"] })))]
    Worktree {
        /// Absent: start from the repository's current `HEAD`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        base_ref: Option<GitRefName>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        branch: Option<GitRefName>,
        /// Absent: use newWorktreesStartFromOrigin.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        start_from_origin: Option<bool>,
        /// Absent: use goat.json, then recursive.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "WorktreeSubmodulesKnown")]
        submodules: Option<WorktreeSubmodulesKnown>,
        /// Optional HTTPS Git repository URL to bootstrap as a managed bare repository.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "HttpsRepoUrl")]
        repo_url: Option<HttpsRepoUrl>,
        /// Optional GitHub `owner/repo` shorthand normalized to `https://github.com/owner/repo.git`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GithubRepoSlug")]
        github_repo: Option<GithubRepoSlug>,
    },
    ExistingWorktree {
        #[serde(deserialize_with = "absolute_path")]
        #[schemars(regex(pattern = r"^(?:/|[A-Za-z]:[/\\]|\\\\)[^\x00]*$"))]
        worktree_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "GitRefName")]
        branch: Option<GitRefName>,
    },
    /// A new managed worktree with the folder's `HEAD` and uncommitted changes, for threads that
    /// read or verify: what they write in their folder never reaches the source checkout.
    Snapshot {},
}

impl WorkspaceStrategy {
    /// Whether the host makes a new managed worktree for this strategy.
    pub fn makes_worktree(&self) -> bool {
        matches!(self, Self::Worktree { .. } | Self::Snapshot {})
    }

    /// Whether this strategy requests managed bare-repository bootstrap via `repoUrl` or `githubRepo`.
    pub fn has_repo_source(&self) -> bool {
        matches!(
            self,
            Self::Worktree {
                repo_url: Some(_),
                ..
            } | Self::Worktree {
                github_repo: Some(_),
                ..
            }
        )
    }

    /// Resolve the normalized HTTPS repository URL if `repoUrl` or `githubRepo` is set.
    /// Rejects setting both fields simultaneously.
    pub fn repo_source_url(&self) -> Result<Option<HttpsRepoUrl>, &'static str> {
        match self {
            Self::Worktree {
                repo_url: Some(_),
                github_repo: Some(_),
                ..
            } => Err("specify either repoUrl or githubRepo, not both"),
            Self::Worktree {
                repo_url: Some(url),
                github_repo: None,
                ..
            } => Ok(Some(url.clone())),
            Self::Worktree {
                repo_url: None,
                github_repo: Some(slug),
                ..
            } => slug
                .to_https_repo_url()
                .map(Some)
                .ok_or("invalid github repository"),
            _ => Ok(None),
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum WorkspaceStrategyWire {
    Root {
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        branch: Option<GitRefName>,
    },
    Worktree {
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        base_ref: Option<GitRefName>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        branch: Option<GitRefName>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        start_from_origin: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        submodules: Option<WorktreeSubmodulesKnown>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        repo_url: Option<HttpsRepoUrl>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        github_repo: Option<GithubRepoSlug>,
    },
    ExistingWorktree {
        #[serde(deserialize_with = "absolute_path")]
        worktree_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        branch: Option<GitRefName>,
    },
    // Braces, not a unit variant: serde drops extra keys of a unit variant unseen.
    Snapshot {},
}

impl<'de> Deserialize<'de> for WorkspaceStrategy {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let strategy = match WorkspaceStrategyWire::deserialize(d)? {
            WorkspaceStrategyWire::Root { branch } => Self::Root { branch },
            WorkspaceStrategyWire::Worktree {
                base_ref,
                branch,
                start_from_origin,
                submodules,
                repo_url,
                github_repo,
            } => Self::Worktree {
                base_ref,
                branch,
                start_from_origin,
                submodules,
                repo_url,
                github_repo,
            },
            WorkspaceStrategyWire::ExistingWorktree {
                worktree_path,
                branch,
            } => Self::ExistingWorktree {
                worktree_path,
                branch,
            },
            WorkspaceStrategyWire::Snapshot {} => Self::Snapshot {},
        };
        if let Err(msg) = strategy.repo_source_url() {
            return Err(serde::de::Error::custom(msg));
        }
        Ok(strategy)
    }
}

fn absolute_path<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    let value = value.trim();
    let bytes = value.as_bytes();
    let absolute = value.starts_with('/')
        || value.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'));
    if !absolute || value.contains('\0') {
        return Err(serde::de::Error::custom("invalid workspace path"));
    }
    Ok(value.to_owned())
}

/// Absolute, NUL-free worktree path in a guarded client request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct AbsoluteWorktreePath(
    #[schemars(regex(pattern = r"^(?:/|[A-Za-z]:[/\\]|\\\\)[^\x00]*$"))] pub String,
);
impl<'de> Deserialize<'de> for AbsoluteWorktreePath {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        absolute_path(d).map(Self)
    }
}

/// Bounded display note; the runtime limit counts UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct WorkspaceNote(#[schemars(length(max = 2000))] pub String);
impl<'de> Deserialize<'de> for WorkspaceNote {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let text = text.trim().to_owned();
        if text.encode_utf16().count() > 2000 {
            return Err(serde::de::Error::custom("invalid workspace note"));
        }
        Ok(Self(text))
    }
}
