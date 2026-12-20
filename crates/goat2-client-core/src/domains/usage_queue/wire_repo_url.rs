//! Exact mirrors of `goat2_contracts::workspace::{HttpsRepoUrl, GithubRepoSlug}` validation rules
//! for `change_thread_workspace` (`PAR-07`).

use std::net::Ipv4Addr;

use super::UsageQueueError;

fn is_public_routable_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();
    !(v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || a == 0
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 0 && c == 2)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 240)
}

fn ends_with_git_suffix_ci(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".git")
}

fn strip_git_suffix_ci(seg: &str) -> &str {
    if ends_with_git_suffix_ci(seg) {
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

/// Validates and normalizes an HTTPS-only Git repository URL identically to `HttpsRepoUrl::parse`.
pub(super) fn validate_https_repo_url(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    parse_https_repo_url(raw).ok_or_else(|| {
        UsageQueueError::invalid_input(field, "must be a valid public https:// repository URL")
    })
}

fn parse_https_repo_url(raw: &str) -> Option<String> {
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
    if parsed.port() == Some(0) {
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
            if !is_public_routable_ipv4(ip) {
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
    Some(canonical)
}

/// Validates and normalizes a GitHub `owner/repo` shorthand identically to `GithubRepoSlug::parse`.
pub(super) fn validate_github_repo_slug(raw: &str, field: &str) -> Result<String, UsageQueueError> {
    parse_github_repo_slug(raw).ok_or_else(|| {
        UsageQueueError::invalid_input(field, "must be a valid GitHub owner/repo slug")
    })
}

fn parse_github_repo_slug(raw: &str) -> Option<String> {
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
    if !is_safe_github_owner(owner) || !is_safe_repo_segment(repo) || ends_with_git_suffix_ci(repo)
    {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}
