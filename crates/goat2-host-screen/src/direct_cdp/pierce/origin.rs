//! Sensitive-origin host fencing shared with the desktop's `sensitiveOriginHosts.ts`.

use goat2_secret_redaction::sensitive_surfaces;

pub(crate) fn is_sensitive_origin(url_str: &str, blocked_hosts: &[String]) -> bool {
    let Ok(parsed) = url::Url::parse(url_str) else {
        return true;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return true;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return true;
    }
    let Some(raw_host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return true;
    };
    let host = raw_host.trim_end_matches('.');
    if host.is_empty() {
        return true;
    }
    if goat2_contracts::blocked_browser_hosts::url_is_blocked(url_str, blocked_hosts) {
        return true;
    }
    if goat2_host_secrets::blocked_hosts::is_blocked_host(host).is_some() {
        return true;
    }
    if super::super::redact::has_sensitive_host_label(host) {
        return true;
    }
    sensitive_surfaces()
        .host_suffixes
        .iter()
        .any(|suffix| host == suffix || host.ends_with(&format!(".{suffix}")))
}
