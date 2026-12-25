//! Managed egress proxy environment fencing (uppercase + lowercase proxy variables).
//!
//! Security invariant:
//! Under [`NetworkPolicy::ProxyOnly`], tools such as `curl`, `git`, `python/urllib`, `wget`, and
//! Node/Go HTTP clients often prefer lowercase `http_proxy` / `https_proxy` / `all_proxy` /
//! `no_proxy` over uppercase `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY`.
//! This module enforces synchronized uppercase and lowercase proxy variables across all case
//! spellings and strips/rejects conflicting proxy or wildcard `no_proxy` bypass attempts.

use std::collections::BTreeMap;

use crate::error::SandboxError;
use crate::policy::{EnvPolicy, NetworkPolicy};

/// All proxy-routing environment keys fenced under managed egress (both cases).
pub const MANAGED_EGRESS_PROXY_KEYS: &[&str] = &[
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// All proxy-bypass environment keys stripped/validated under managed egress (both cases).
pub const MANAGED_EGRESS_NO_PROXY_KEYS: &[&str] = &["NO_PROXY", "no_proxy"];

/// Returns `true` when `key` is a proxy routing variable (ASCII case-insensitive).
pub fn is_proxy_env_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("HTTP_PROXY")
        || key.eq_ignore_ascii_case("HTTPS_PROXY")
        || key.eq_ignore_ascii_case("ALL_PROXY")
}

/// Returns `true` when `key` is a `NO_PROXY` / `no_proxy` bypass variable (ASCII case-insensitive).
pub fn is_no_proxy_env_key(key: &str) -> bool {
    key.eq_ignore_ascii_case("NO_PROXY")
}

/// Canonical loopback proxy URL for a managed egress `proxy_port`.
pub fn managed_egress_proxy_url(proxy_port: u16) -> String {
    format!("http://127.0.0.1:{proxy_port}")
}

/// Validate `EnvPolicy` overrides against `network` so callers cannot bypass managed egress via
/// lowercase/mixed-case `http_proxy`/`https_proxy`/`all_proxy` or wildcard/conflicting `no_proxy`.
pub fn validate_managed_egress_env(
    network: &NetworkPolicy,
    env: &EnvPolicy,
) -> Result<(), SandboxError> {
    let proxy_port = match network {
        NetworkPolicy::ProxyOnly { proxy_port, .. } => proxy_port,
        NetworkPolicy::Allowlist { .. } => {
            let own = |key: &&String| is_proxy_env_key(key) || is_no_proxy_env_key(key);
            return env.set.keys().find(own).map_or(Ok(()), |key| {
                Err(SandboxError::InvalidEnvValue {
                    key: key.clone(),
                    reason: "the launcher sets the proxy variables for network mode allowlist",
                })
            });
        }
        NetworkPolicy::Deny | NetworkPolicy::LoopbackOnly { .. } => return Ok(()),
    };

    let expected_url = proxy_port.map(managed_egress_proxy_url);
    let mut seen_by_canonical: BTreeMap<String, String> = BTreeMap::new();

    for (key, value) in &env.set {
        let trimmed = value.trim();
        if is_no_proxy_env_key(key) {
            validate_managed_no_proxy_value(key, trimmed)?;
            if let Some(prev) = seen_by_canonical.get("no_proxy") {
                if prev != trimmed {
                    return Err(SandboxError::InvalidEnvValue {
                        key: key.clone(),
                        reason: "conflicting NO_PROXY/no_proxy case variants under managed egress",
                    });
                }
            } else {
                seen_by_canonical.insert("no_proxy".to_owned(), trimmed.to_owned());
            }
        } else if is_proxy_env_key(key) {
            if let Some(ref expected) = expected_url {
                if trimmed != expected {
                    return Err(SandboxError::InvalidEnvValue {
                        key: key.clone(),
                        reason: "proxy override conflicts with managed egress proxy_port",
                    });
                }
            } else if trimmed.is_empty() {
                return Err(SandboxError::InvalidEnvValue {
                    key: key.clone(),
                    reason: "proxy override must not be empty under managed egress",
                });
            }
            let canonical = key.to_ascii_lowercase();
            if let Some(prev) = seen_by_canonical.get(&canonical) {
                if prev != trimmed {
                    return Err(SandboxError::InvalidEnvValue {
                        key: key.clone(),
                        reason: "conflicting case variants for proxy variable under managed egress",
                    });
                }
            } else {
                seen_by_canonical.insert(canonical, trimmed.to_owned());
            }
        }
    }

    Ok(())
}

/// Apply managed egress proxy fencing onto a scrubbed environment map.
pub fn apply_managed_egress_env_fence(
    network: &NetworkPolicy,
    explicit_set: &BTreeMap<String, String>,
    result: &mut BTreeMap<String, String>,
) -> Result<(), SandboxError> {
    let proxy_port = match network {
        NetworkPolicy::ProxyOnly { proxy_port, .. } => proxy_port,
        NetworkPolicy::Allowlist { .. } => {
            // The launcher adds its own once the proxy runs.
            result.retain(|k, _| !is_proxy_env_key(k) && !is_no_proxy_env_key(k));
            return Ok(());
        }
        NetworkPolicy::Deny | NetworkPolicy::LoopbackOnly { .. } => return Ok(()),
    };

    // Strip every inherited proxy/no_proxy spelling first so inherited attacker/host vars never leak.
    result.retain(|k, _| !is_proxy_env_key(k) && !is_no_proxy_env_key(k));

    // Re-apply explicitly validated NO_PROXY entries from `explicit_set` (if any), mirrored to both cases.
    let mut validated_no_proxy: Option<String> = None;
    for (k, v) in explicit_set {
        if is_no_proxy_env_key(k) {
            let trimmed = v.trim();
            validate_managed_no_proxy_value(k, trimmed)?;
            if let Some(ref prev) = validated_no_proxy
                && prev != trimmed
            {
                return Err(SandboxError::InvalidEnvValue {
                    key: k.clone(),
                    reason: "conflicting NO_PROXY/no_proxy case variants under managed egress",
                });
            }
            validated_no_proxy = Some(trimmed.to_owned());
        }
    }
    if let Some(no_proxy) = validated_no_proxy {
        result.insert("NO_PROXY".to_owned(), no_proxy.clone());
        result.insert("no_proxy".to_owned(), no_proxy);
    }

    if let Some(port) = *proxy_port {
        let url = managed_egress_proxy_url(port);
        for &key in MANAGED_EGRESS_PROXY_KEYS {
            result.insert(key.to_owned(), url.clone());
        }
        return Ok(());
    }

    // UDS-only ProxyOnly: collect any case spelling from `explicit_set` and mirror to both upper & lower.
    for (upper, lower) in [
        ("HTTP_PROXY", "http_proxy"),
        ("HTTPS_PROXY", "https_proxy"),
        ("ALL_PROXY", "all_proxy"),
    ] {
        let mut chosen: Option<String> = None;
        for (k, v) in explicit_set {
            if k.eq_ignore_ascii_case(lower) {
                let trimmed = v.trim();
                if let Some(ref prev) = chosen
                    && prev != trimmed
                {
                    return Err(SandboxError::InvalidEnvValue {
                        key: k.clone(),
                        reason: "conflicting case variants for proxy variable under managed egress",
                    });
                }
                chosen = Some(trimmed.to_owned());
            }
        }
        if let Some(val) = chosen {
            result.insert(upper.to_owned(), val.clone());
            result.insert(lower.to_owned(), val);
        }
    }

    Ok(())
}

/// Reject wildcard or non-loopback `NO_PROXY`/`no_proxy` bypass entries under managed egress.
fn validate_managed_no_proxy_value(key: &str, value: &str) -> Result<(), SandboxError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    for token in trimmed.split(',') {
        let host = token.trim().to_ascii_lowercase();
        if host.is_empty() {
            continue;
        }
        if host == "*" || host.contains('*') {
            return Err(SandboxError::InvalidEnvValue {
                key: key.to_owned(),
                reason: "wildcard NO_PROXY/no_proxy bypass is forbidden under managed egress",
            });
        }
        let is_loopback = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]");
        if !is_loopback {
            return Err(SandboxError::InvalidEnvValue {
                key: key.to_owned(),
                reason: "non-loopback NO_PROXY/no_proxy bypass is forbidden under managed egress",
            });
        }
    }
    Ok(())
}
