//! Sanitization and case-insensitive deduplication for external MCP server env vars and HTTP
//! headers passed in Codex thread configuration.

use std::collections::{BTreeMap, HashSet};

/// Sanitized HTTP MCP header configuration with case-insensitive deduplication.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SanitizedHttpMcpHeaders {
    pub http_headers: BTreeMap<String, String>,
    pub env_http_headers: BTreeMap<String, String>,
    pub bearer_token_env_var: Option<String>,
}

/// Trim stdio MCP environment variable names and skip blank names.
pub(crate) fn sanitize_stdio_env(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut sanitized = BTreeMap::new();
    for (raw_name, value) in env {
        let name = raw_name.trim();
        if name.is_empty() {
            continue;
        }
        sanitized.insert(name.to_owned(), value.clone());
    }
    sanitized
}

/// Trim and skip blank HTTP header / env var names, deduplicate headers case-insensitively, and
/// enforce precedence of explicit `http_headers` over `env_http_headers` and
/// `bearer_token_env_var`.
pub(crate) fn sanitize_http_mcp_headers(
    http_headers: &BTreeMap<String, String>,
    env_http_headers: Option<&BTreeMap<String, String>>,
    bearer_token_env_var: Option<&str>,
) -> SanitizedHttpMcpHeaders {
    let mut seen_lower = HashSet::new();
    let mut out_http = BTreeMap::new();
    for (raw_name, value) in http_headers {
        let name = raw_name.trim();
        if name.is_empty() {
            continue;
        }
        if seen_lower.insert(name.to_ascii_lowercase()) {
            out_http.insert(name.to_owned(), value.clone());
        }
    }

    let mut out_env = BTreeMap::new();
    if let Some(env_headers) = env_http_headers {
        for (raw_name, raw_var) in env_headers {
            let name = raw_name.trim();
            let var = raw_var.trim();
            if name.is_empty() || var.is_empty() {
                continue;
            }
            if seen_lower.insert(name.to_ascii_lowercase()) {
                out_env.insert(name.to_owned(), var.to_owned());
            }
        }
    }

    let effective_bearer = bearer_token_env_var
        .map(str::trim)
        .filter(|var| !var.is_empty() && !seen_lower.contains("authorization"))
        .map(str::to_owned);

    SanitizedHttpMcpHeaders {
        http_headers: out_http,
        env_http_headers: out_env,
        bearer_token_env_var: effective_bearer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_env_trims_names_and_skips_blank_entries() {
        let env: BTreeMap<String, String> = [
            ("".to_owned(), "ignored-empty".to_owned()),
            ("   \t ".to_owned(), "ignored-whitespace".to_owned()),
            ("  API_KEY  ".to_owned(), "secret-123".to_owned()),
            ("DEBUG".to_owned(), "1".to_owned()),
        ]
        .into();

        let sanitized = sanitize_stdio_env(&env);
        assert_eq!(
            sanitized,
            [
                ("API_KEY".to_owned(), "secret-123".to_owned()),
                ("DEBUG".to_owned(), "1".to_owned()),
            ]
            .into()
        );
    }

    #[test]
    fn http_headers_skip_blank_dedupe_case_insensitively_and_prefer_explicit_headers() {
        let explicit: BTreeMap<String, String> = [
            ("".to_owned(), "drop-empty".to_owned()),
            ("   ".to_owned(), "drop-space".to_owned()),
            ("Authorization".to_owned(), "Bearer explicit-1".to_owned()),
            ("authorization".to_owned(), "Bearer duplicate-2".to_owned()),
            ("  X-Api-Key ".to_owned(), "explicit-key".to_owned()),
            ("x-api-key".to_owned(), "dup-key".to_owned()),
        ]
        .into();
        let env_headers: BTreeMap<String, String> = [
            ("".to_owned(), "EMPTY_HEADER".to_owned()),
            ("X-Blank-Var".to_owned(), "   ".to_owned()),
            ("AUTHORIZATION".to_owned(), "ENV_AUTH".to_owned()),
            ("x-api-key".to_owned(), "ENV_API_KEY".to_owned()),
            (" X-Tenant ".to_owned(), " TENANT_ID ".to_owned()),
            ("x-tenant".to_owned(), "TENANT_ID_DUP".to_owned()),
        ]
        .into();

        let sanitized =
            sanitize_http_mcp_headers(&explicit, Some(&env_headers), Some("BEARER_VAR"));
        assert_eq!(
            sanitized.http_headers,
            [
                ("Authorization".to_owned(), "Bearer explicit-1".to_owned()),
                ("X-Api-Key".to_owned(), "explicit-key".to_owned()),
            ]
            .into()
        );
        assert_eq!(
            sanitized.env_http_headers,
            [("X-Tenant".to_owned(), "TENANT_ID".to_owned())].into()
        );
        assert_eq!(sanitized.bearer_token_env_var, None);
    }

    #[test]
    fn bearer_token_env_var_survives_when_authorization_not_set_and_skips_blank() {
        let explicit: BTreeMap<String, String> = [("X-Custom".to_owned(), "val".to_owned())].into();
        let kept = sanitize_http_mcp_headers(&explicit, None, Some("  MY_TOKEN_ENV  "));
        assert_eq!(kept.bearer_token_env_var.as_deref(), Some("MY_TOKEN_ENV"));

        let blank = sanitize_http_mcp_headers(&explicit, None, Some("   "));
        assert_eq!(blank.bearer_token_env_var, None);

        let env_auth: BTreeMap<String, String> =
            [("authorization".to_owned(), "ENV_AUTH_HEADER".to_owned())].into();
        let superseded =
            sanitize_http_mcp_headers(&explicit, Some(&env_auth), Some("MY_TOKEN_ENV"));
        assert_eq!(superseded.bearer_token_env_var, None);
        assert_eq!(
            superseded.env_http_headers,
            [("authorization".to_owned(), "ENV_AUTH_HEADER".to_owned())].into()
        );
    }
}
