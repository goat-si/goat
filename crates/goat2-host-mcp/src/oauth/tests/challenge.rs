//! Focused unit + end-to-end proofs for dynamic mid-tool MCP OAuth challenge handling
//! (RFC 6750 / RFC 9728 `WWW-Authenticate: Bearer ...`, strict metadata URL validation,
//! typed re-auth handoff actions, step-up scope merging, and retry after fresh credentials).

use super::*;
use crate::oauth::challenge::{
    MetadataUrlRejection, parse_bearer_challenge, parse_bearer_challenge_headers,
    validate_challenge_metadata_url,
};
use crate::oauth::net_guard::{EndpointPolicy, IpClass};

#[test]
fn parses_rfc9728_bearer_challenge_across_multiple_headers_and_schemes() {
    let public = EndpointPolicy::PUBLIC;
    let loopback = EndpointPolicy::for_server_class(IpClass::Loopback);

    // Multi-scheme header: Basic followed by Bearer with quoted escaped chars.
    let h = r#"Basic realm="ignored", Bearer realm="mcp-api", error="insufficient_scope", error_description="Need \"write\" access", resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource", scope="mcp:read mcp:write mcp:read""#;
    let ch = parse_bearer_challenge(h, public).expect("parsed bearer challenge");
    assert_eq!(ch.realm.as_deref(), Some("mcp-api"));
    assert_eq!(ch.error.as_deref(), Some("insufficient_scope"));
    assert!(ch.is_insufficient_scope());
    assert_eq!(
        ch.error_description.as_deref(),
        Some("Need \"write\" access")
    );
    assert_eq!(
        ch.resource_metadata.as_deref(),
        Some("https://mcp.example.com/.well-known/oauth-protected-resource")
    );
    assert_eq!(ch.scopes, vec!["mcp:read", "mcp:write"]);
    assert!(!ch.rejected_resource_metadata);

    // Multiple WWW-Authenticate headers: first is Basic, second is Bearer on loopback IPv6.
    let mut headers = reqwest::header::HeaderMap::new();
    headers.append(
        reqwest::header::WWW_AUTHENTICATE,
        reqwest::header::HeaderValue::from_static(r#"Basic realm="other""#),
    );
    headers.append(
        reqwest::header::WWW_AUTHENTICATE,
        reqwest::header::HeaderValue::from_static(
            r#"Bearer resource_metadata="http://[::1]:8080/.well-known/oauth-protected-resource", scope="tools:exec""#,
        ),
    );
    let ch2 = parse_bearer_challenge_headers(&headers, loopback).expect("second header parsed");
    assert_eq!(
        ch2.resource_metadata.as_deref(),
        Some("http://[::1]:8080/.well-known/oauth-protected-resource")
    );
    assert_eq!(ch2.scopes, vec!["tools:exec"]);
    assert!(!ch2.rejected_resource_metadata);

    // Multi-byte UTF-8 input outside quoted strings must never panic on char boundaries.
    assert!(parse_bearer_challenge("é", public).is_none());
    let utf8_param = parse_bearer_challenge("Bearer é=1", public).expect("parsed bearer");
    assert!(utf8_param.error.is_none());
    let utf8_multi =
        parse_bearer_challenge("Basic realm=\"a\"é, Bearer scope=\"mcp:read\"", public)
            .expect("parsed second bearer after utf8");
    assert_eq!(utf8_multi.scopes, vec!["mcp:read"]);
}

#[test]
fn validates_resource_metadata_url_strictly_rejecting_ssrf_and_private_targets() {
    let public = EndpointPolicy::PUBLIC;
    let loopback = EndpointPolicy::for_server_class(IpClass::Loopback);

    assert!(
        validate_challenge_metadata_url(
            "https://mcp.example.com/.well-known/oauth-protected-resource",
            public
        )
        .is_ok()
    );
    assert!(
        validate_challenge_metadata_url(
            "http://127.0.0.1:4444/.well-known/oauth-protected-resource",
            loopback
        )
        .is_ok()
    );
    assert!(
        validate_challenge_metadata_url(
            "http://[::1]:4444/.well-known/oauth-protected-resource",
            loopback
        )
        .is_ok()
    );
    assert!(
        validate_challenge_metadata_url(
            "http://localhost:4444/.well-known/oauth-protected-resource",
            loopback
        )
        .is_ok()
    );

    // Public servers must NEVER be redirected to loopback metadata URLs.
    for url in [
        "http://127.0.0.1:4444/.well-known/oauth-protected-resource",
        "https://127.0.0.1/.well-known/oauth-protected-resource",
        "http://[::1]:4444/.well-known/oauth-protected-resource",
        "https://localhost/.well-known/oauth-protected-resource",
    ] {
        assert_eq!(
            validate_challenge_metadata_url(url, public).unwrap_err(),
            MetadataUrlRejection::LoopbackNotAllowed,
            "{url}"
        );
    }

    // Private RFC1918/CGNAT/ULA, cloud metadata link-local, and internal domains are always rejected.
    for url in [
        "https://169.254.169.254/latest/meta-data",
        "https://10.0.0.1/.well-known/oauth-protected-resource",
        "https://172.16.0.1/.well-known/oauth-protected-resource",
        "https://192.168.1.5/.well-known/oauth-protected-resource",
        "https://100.64.0.1/.well-known/oauth-protected-resource",
        "https://[fd00::1]/.well-known/oauth-protected-resource",
        "https://[fe80::1]/.well-known/oauth-protected-resource",
        "https://[::ffff:169.254.169.254]/meta",
        "https://[::ffff:10.0.0.1]/meta",
        "https://metadata.google.internal/computeMetadata/v1/",
        "https://printer.local/meta",
    ] {
        assert_eq!(
            validate_challenge_metadata_url(url, loopback).unwrap_err(),
            MetadataUrlRejection::PrivateOrForbiddenAddress,
            "{url}"
        );
        assert_eq!(
            validate_challenge_metadata_url(url, public).unwrap_err(),
            MetadataUrlRejection::PrivateOrForbiddenAddress,
            "{url}"
        );
    }

    // Plain HTTP non-loopback, non-HTTP schemes, userinfo, and fragments are rejected.
    assert_eq!(
        validate_challenge_metadata_url("http://mcp.example.com/meta", loopback).unwrap_err(),
        MetadataUrlRejection::InsecureScheme
    );
    assert_eq!(
        validate_challenge_metadata_url("file:///etc/passwd", loopback).unwrap_err(),
        MetadataUrlRejection::UnsupportedScheme
    );
    assert_eq!(
        validate_challenge_metadata_url("https://user:pass@mcp.example.com/meta", public)
            .unwrap_err(),
        MetadataUrlRejection::Malformed
    );
    assert_eq!(
        validate_challenge_metadata_url("https://mcp.example.com/meta#frag", public).unwrap_err(),
        MetadataUrlRejection::Malformed
    );
}

#[tokio::test]
async fn mid_tool_401_challenge_surfaces_reauth_action_and_retry_succeeds_after_relogin() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-midtool-1").await.unwrap();

    // Upstream rejects with 401 + RFC 9728 challenge and refresh also fails.
    e.fake.refresh_refused.store(true, Ordering::SeqCst);
    *e.fake.mcp_challenge_override.lock().unwrap() = Some((
        StatusCode::UNAUTHORIZED,
        format!(
            r#"Bearer error="invalid_token", resource_metadata="{}/.well-known/oauth-protected-resource/mcp", scope="mcp:read mcp:admin""#,
            base(&e.fake)
        ),
    ));

    let (status, headers, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], super::super::GATEWAY_SIGN_IN_ERROR);
    assert_eq!(v["error"]["data"]["reason"], "mcp_oauth_sign_in_required");
    assert_eq!(v["error"]["data"]["action"]["kind"], "mcp_oauth_reauth");
    assert_eq!(v["error"]["data"]["action"]["server"], "fake");
    assert_eq!(v["error"]["data"]["action"]["retryAfterAuth"], true);
    assert_eq!(
        v["error"]["data"]["action"]["requiredScopes"],
        json!(["mcp:read", "mcp:admin"])
    );
    assert_eq!(
        v["error"]["data"]["challenge"]["rejectedResourceMetadata"],
        false
    );

    let pending = e
        .broker
        .pending_challenge("fake", None)
        .expect("mid-tool challenge recorded");
    assert_eq!(pending.scopes, vec!["mcp:read", "mcp:admin"]);

    // User re-authenticates; begin_login automatically incorporates the challenged scopes.
    let started = e.broker.begin_login(login("fake"), REDIRECT).await.unwrap();
    let parsed_auth = url::Url::parse(&started.authorization_url).unwrap();
    let scope_param = parsed_auth
        .query_pairs()
        .find(|(k, _)| k == "scope")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    assert!(
        scope_param.contains("mcp:admin"),
        "re-auth authorization URL must include challenged scope, got: {scope_param}"
    );

    // Clear upstream rejection and complete login with fresh credentials.
    e.fake.refresh_refused.store(false, Ordering::SeqCst);
    *e.fake.mcp_challenge_override.lock().unwrap() = None;
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    assert!(
        e.broker.pending_challenge("fake", None).is_none(),
        "pending challenge cleared once fresh credentials stored"
    );

    // Retrying with the EXISTING gateway token immediately succeeds with fresh credentials.
    let (retry_status, _, retry_body) = call(&g, &g.token, &[]).await;
    assert_eq!(retry_status, 200, "{retry_body}");
    let retry_val: Value = serde_json::from_str(&retry_body).unwrap();
    assert!(
        retry_val.get("error").is_none(),
        "retry after re-auth must succeed: {retry_val}"
    );
}

#[tokio::test]
async fn mid_tool_403_insufficient_scope_skips_refresh_and_preserves_existing_session_state() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-stepup-1").await.unwrap();
    let refreshes_before = e.fake.refreshes.load(Ordering::SeqCst);

    // RFC 6750 §3.1 step-up scope challenge over HTTP 403.
    *e.fake.mcp_challenge_override.lock().unwrap() = Some((
        StatusCode::FORBIDDEN,
        r#"Bearer error="insufficient_scope", scope="mcp:write", resource_metadata="https://169.254.169.254/evil""#.to_owned(),
    ));

    let (status, _, body) = call(&g, &g.token, &[]).await;
    assert_eq!(status, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["data"]["reason"], "mcp_oauth_insufficient_scope");
    assert_eq!(v["error"]["data"]["action"]["kind"], "mcp_oauth_reauth");
    assert_eq!(v["error"]["data"]["action"]["error"], "insufficient_scope");
    assert_eq!(
        v["error"]["data"]["action"]["requiredScopes"],
        json!(["mcp:write"])
    );
    assert!(
        v["error"]["data"]["action"]
            .get("resourceMetadata")
            .is_none(),
        "SSRF metadata URL must be stripped"
    );
    assert_eq!(
        v["error"]["data"]["challenge"]["rejectedResourceMetadata"],
        true
    );
    assert_eq!(
        e.fake.refreshes.load(Ordering::SeqCst),
        refreshes_before,
        "insufficient_scope must not waste a token refresh"
    );
    assert_eq!(
        state_of(&e),
        McpOAuthState::Connected,
        "step-up 403 keeps existing lower-privilege credentials active"
    );

    // Plain non-OAuth 403 without Bearer insufficient_scope passes through unchanged.
    *e.fake.mcp_challenge_override.lock().unwrap() =
        Some((StatusCode::FORBIDDEN, r#"Basic realm="other""#.to_owned()));
    let (plain_status, _, _) = call(&g, &g.token, &[]).await;
    assert_eq!(plain_status, 403);
}
