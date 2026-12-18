//! Managed egress proxy environment fencing (uppercase + lowercase proxy variables).
//!
//! Security invariant:
//! Under [`NetworkPolicy::ProxyOnly`], tools such as `curl`, `git`, `python/urllib`, `wget`, and
//! Node/Go HTTP clients often prefer lowercase `http_proxy` / `https_proxy` / `all_proxy` /
//! `no_proxy` over uppercase `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` / `NO_PROXY`.
//! This module enforces synchronized uppercase and lowercase proxy variables and strips/rejects
//! conflicting proxy or wildcard `no_proxy` bypass attempts fail-closed.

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
/// lowercase `http_proxy`/`https_proxy`/`all_proxy` or wildcard `no_proxy` entries.
pub fn validate_managed_egress_env(
    network: &NetworkPolicy,
    env: &EnvPolicy,
) -> Result<(), SandboxError> {
    let NetworkPolicy::ProxyOnly { proxy_port, .. } = network else {
        return Ok(());
    };

    let expected_url = proxy_port.map(managed_egress_proxy_url);

    for (key, value) in &env.set {
        if is_no_proxy_env_key(key) {
            validate_managed_no_proxy_value(key, value)?;
        }
        if is_proxy_env_key(key) {
            if let Some(ref expected) = expected_url {
                if value.trim() != expected {
                    return Err(SandboxError::InvalidEnvValue {
                        key: key.clone(),
                        reason: "proxy override conflicts with managed egress proxy_port",
                    });
                }
            } else if value.trim().is_empty() {
                return Err(SandboxError::InvalidEnvValue {
                    key: key.clone(),
                    reason: "proxy override must not be empty under managed egress",
                });
            }
        }
    }

    // If UDS-only proxy mode specifies explicit proxy overrides, require upper/lower parity so
    // tools reading lowercase vars cannot diverge from uppercase vars.
    if expected_url.is_none() {
        for (upper, lower) in [
            ("HTTP_PROXY", "http_proxy"),
            ("HTTPS_PROXY", "https_proxy"),
            ("ALL_PROXY", "all_proxy"),
        ] {
            match (env.set.get(upper), env.set.get(lower)) {
                (Some(u), Some(l)) if u.trim() != l.trim() => {
                    return Err(SandboxError::InvalidEnvValue {
                        key: lower.to_owned(),
                        reason: "lowercase proxy variable disagrees with uppercase proxy variable under managed egress",
                    });
                }
                _ => {}
            }
        }
    }

    Ok(())
}

/// Apply managed egress proxy fencing onto a scrubbed environment map.
///
/// Under [`NetworkPolicy::ProxyOnly`]:
/// - Removes any inherited mixed/lower/upper proxy or `no_proxy` keys not explicitly validated.
/// - When `proxy_port` is configured, forcefully sets all 6 uppercase + lowercase proxy keys
///   (`HTTP_PROXY`, `http_proxy`, `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy`) to
///   `http://127.0.0.1:<proxy_port>`.
/// - When only `proxy_socket` is configured and an explicit uppercase proxy var is present in
///   `env.set`, mirrors it to its lowercase counterpart (and vice versa).
pub fn apply_managed_egress_env_fence(
    network: &NetworkPolicy,
    explicit_set: &BTreeMap<String, String>,
    result: &mut BTreeMap<String, String>,
) -> Result<(), SandboxError> {
    let NetworkPolicy::ProxyOnly { proxy_port, .. } = network else {
        return Ok(());
    };

    // Strip every inherited proxy/no_proxy spelling first so inherited attacker/host vars never leak.
    result.retain(|k, _| !is_proxy_env_key(k) && !is_no_proxy_env_key(k));

    // Re-apply explicitly validated NO_PROXY entries from `explicit_set` (if any), mirrored to both cases.
    let mut validated_no_proxy: Option<String> = None;
    for (k, v) in explicit_set {
        if is_no_proxy_env_key(k) {
            validate_managed_no_proxy_value(k, v)?;
            validated_no_proxy = Some(v.trim().to_owned());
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

    // UDS-only ProxyOnly: mirror any explicit proxy key to both uppercase and lowercase.
    for (upper, lower) in [
        ("HTTP_PROXY", "http_proxy"),
        ("HTTPS_PROXY", "https_proxy"),
        ("ALL_PROXY", "all_proxy"),
    ] {
        let chosen = explicit_set
            .get(upper)
            .or_else(|| explicit_set.get(lower))
            .map(|s| s.trim().to_owned());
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
