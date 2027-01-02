//! Tests for Aside folder grants (`settings.listFolderGrants` / `settings.revokeFolderGrant`),
//! read-only CLI discovery (`account list`, `host list`, `host profiles`), strict path/host
//! validation, ambient env isolation, and zero PII/secret leakage.

#[allow(dead_code)]
mod support;

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
#[cfg(unix)]
use goat2_aside_acp::cli::{list_accounts, list_hosts, list_profiles};
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::ext::{RevokeFolderGrantRequest, collect_diagnostics, revoke_folder_grant};
use goat2_aside_acp::remote::{
    RemoteControlClient, validate_folder_grant_path, validate_path_segment,
};
use serde_json::{Value, json};
#[cfg(unix)]
use support::fake_cli;
use support::{cli_config, serve, serve_remote};
use tokio::sync::Mutex;

#[test]
fn validates_path_segments_and_folder_grant_paths_strictly() {
    assert!(validate_path_segment("host_id", "host_01-abc.def").is_ok());
    for bad_host in [
        "",
        "   ",
        "../admin",
        "host/other",
        "host\\other",
        "host?token=x",
        "host#frag",
        "host%2f..%2fadmin",
        "host\nline",
        "host with space",
        &"a".repeat(129),
    ] {
        assert!(
            validate_path_segment("host_id", bad_host).is_err(),
            "host_id {bad_host:?} must be rejected"
        );
    }

    assert_eq!(
        validate_folder_grant_path("/Users/alice/workspace").expect("unix"),
        "/Users/alice/workspace"
    );
    // Preserves a meaningful trailing space in a directory name without mutating it.
    assert_eq!(
        validate_folder_grant_path("/Users/alice/dir ").expect("trailing space"),
        "/Users/alice/dir "
    );
    assert!(validate_folder_grant_path("~/projects/app").is_ok());
    assert!(validate_folder_grant_path("C:\\Users\\alice\\repo").is_ok());
    for bad_path in [
        "",
        "   ",
        "relative/path",
        "./relative",
        "/Users/alice/../etc/passwd",
        "~/../secret",
        "/Users/alice/foo\0bar",
        "/Users/alice/foo\nbar",
        "/Users/alice/foo\rbar",
        &format!("/{}", "a".repeat(4100)),
    ] {
        assert!(
            validate_folder_grant_path(bad_path).is_err(),
            "folder path {bad_path:?} must be rejected"
        );
    }
}

#[tokio::test]
async fn folder_grants_list_and_revoke_over_allowlisted_trpc_and_reject_traversal() {
    const AGENT_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
    type Calls = Arc<Mutex<Vec<(String, String, Value)>>>;
    let calls = Calls::default();
    let app = Router::new()
        .route(
            "/remote/hosts",
            get(|| async {
                Json(json!({
                    "hosts": [{
                        "id": "host-studio-1",
                        "deviceName": "Mac Studio",
                        "online": true,
                        "remoteControlEnabled": true
                    }]
                }))
            }),
        )
        .route(
            "/remote/hosts/{host_id}/trpc/{procedure}",
            post(
                |State(calls): State<Calls>,
                 AxumPath((host_id, procedure)): AxumPath<(String, String)>,
                 Json(payload): Json<Value>| async move {
                    calls
                        .lock()
                        .await
                        .push((host_id, procedure.clone(), payload));
                    match procedure.as_str() {
                        "agents.list" => {
                            Json(json!({ "result": [{ "id": AGENT_UUID, "isActive": true }] }))
                        }
                        "settings.listFolderGrants" => Json(json!({
                            "result": {
                                "grants": [
                                    {
                                        "id": "grant-1",
                                        "path": "/Users/dev/work/goat",
                                        "label": "goat",
                                        "scope": "read-write",
                                        "grantedAt": "2026-12-28T10:00:00Z"
                                    },
                                    {
                                        "folderPath": "/Users/dev/docs"
                                    },
                                    {
                                        "path": "relative/unparseable"
                                    }
                                ]
                            }
                        })),
                        "settings.revokeFolderGrant" => Json(json!({
                            "result": { "removed": true }
                        })),
                        _ => Json(json!({ "error": "unexpected" })),
                    }
                },
            ),
        )
        .with_state(Arc::clone(&calls));
    let dir = tempfile::tempdir().expect("tempdir");
    let (cfg, server) = serve_remote(dir.path(), app).await;

    let client = RemoteControlClient::from_config(&cfg).expect("client");
    let (grants, omitted) = client
        .list_folder_grants("host-studio-1")
        .await
        .expect("list grants");
    assert_eq!(grants.len(), 2);
    assert_eq!(
        omitted, 1,
        "unparseable entry must be counted, not silently dropped"
    );
    assert_eq!(grants[0].path, "/Users/dev/work/goat");
    assert_eq!(grants[0].grant_id.as_deref(), Some("grant-1"));
    assert_eq!(grants[0].scope.as_deref(), Some("read-write"));
    assert_eq!(grants[1].path, "/Users/dev/docs");

    // Traversal must be refused before any network call is sent.
    assert!(
        revoke_folder_grant(
            &cfg,
            &RevokeFolderGrantRequest {
                path: "/Users/dev/../etc/passwd".to_owned(),
                grant_id: None,
                agent_id: None,
                host_id: None,
            },
        )
        .await
        .is_err()
    );

    // Traversal in host_id must be refused before any network call is sent.
    assert!(
        client
            .trpc_call("host-1/../evil", "settings.listFolderGrants", json!({}))
            .await
            .is_err()
    );

    let revoked = revoke_folder_grant(
        &cfg,
        &RevokeFolderGrantRequest {
            path: "/Users/dev/work/goat".to_owned(),
            grant_id: Some("grant-1".to_owned()),
            agent_id: None,
            host_id: Some("host-studio-1".to_owned()),
        },
    )
    .await
    .expect("revoke grant");
    assert!(revoked.removed && revoked.revoked);
    assert_eq!(revoked.path, "/Users/dev/work/goat");

    let recorded = calls.lock().await;
    assert!(recorded.iter().any(
        |(_, p, b)| p == "settings.listFolderGrants" && *b == json!({ "agentId": AGENT_UUID })
    ));
    assert!(recorded.iter().any(|(_, p, b)| {
        p == "settings.revokeFolderGrant"
            && *b == json!({ "agentId": AGENT_UUID, "grantId": "grant-1" })
    }));
    server.abort();
}

#[tokio::test]
async fn folder_grants_fails_closed_on_unknown_shape_and_false_revoke_reply() {
    let app = Router::new().route(
        "/remote/hosts/{host_id}/trpc/{procedure}",
        post(
            |AxumPath((_host_id, procedure)): AxumPath<(String, String)>| async move {
                match procedure.as_str() {
                    "agents.list" => Json(
                        json!({ "result": [{ "id": "550e8400-e29b-41d4-a716-446655440000", "active": true }] }),
                    ),
                    "settings.listFolderGrants" | "settings.listAppGrants" => {
                        Json(json!({ "result": { "unexpected": 123 } }))
                    }
                    "settings.revokeFolderGrant" | "settings.revokeAppGrant" => {
                        Json(json!({ "result": { "removed": false } }))
                    }
                    _ => Json(json!({})),
                }
            },
        ),
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let (cfg, server) = serve_remote(dir.path(), app).await;
    let client = RemoteControlClient::from_config(&cfg).expect("client");
    assert!(client.list_folder_grants("host-1").await.is_err());
    assert!(client.list_app_grants("host-1").await.is_err());
    assert!(client.revoke_folder_grant("host-1", "g1").await.is_err());
    assert!(client.revoke_app_grant("host-1", "ag1").await.is_err());
    server.abort();
}

#[tokio::test]
async fn remote_errors_never_leak_opaque_api_token() {
    let token = "opaque_rc_token_xyz_443322";
    let app = Router::new().route(
        "/remote/hosts",
        get(move || async move {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "code": "UNAUTHORIZED",
                    "error": format!("Rejected token: {token}")
                })),
            )
        }),
    );
    let (api_url, server) = serve(app).await;
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = AsideAcpConfig {
        api_token: Some(token.to_owned()),
        api_url,
        ..cli_config(dir.path(), "nonexistent-aside".into())
    };
    let report = collect_diagnostics(&cfg).await;
    let rendered = report.grants_error.expect("grants error");
    assert!(!rendered.contains("xyz_443322"), "token leaked: {rendered}");
    assert!(
        rendered.contains("[REDACTED]"),
        "expected redaction: {rendered}"
    );
    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn cli_discovery_returns_strictly_non_secret_labels_and_strips_emails_and_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let argv_log = dir.path().join("argv.log");
    let cli = fake_cli(
        dir.path(),
        &format!(
            r#"echo "$*" >> "{}"
case "$1 $2" in
  "account list")
    cat <<'EOF'
{{
  "currentAccountId": 0,
  "accounts": [
    {{
      "id": 0,
      "name": "Work Space",
      "provider": "google",
      "authStatus": "authenticated",
      "userId": "usr_secret_12345",
      "analyticsId": "ana_secret_999",
      "email": "private.person@example.com",
      "subscriptionPlan": "pro",
      "hasSession": true,
      "profileBindings": [
        {{
          "profileId": "prof-default",
          "profileIndex": 0,
          "profilePath": "/Users/private/.aside/profiles/prof-default",
          "updatedAt": 1700000000
        }}
      ]
    }},
    {{
      "id": 1,
      "name": "Display Name <email.as.name@example.com>",
      "subscriptionPlan": "free",
      "hasSession": false
    }}
  ]
}}
EOF
    ;;
  "host list")
    cat <<'EOF'
{{
  "defaultHost": "local",
  "hosts": [
    {{
      "id": "local",
      "deviceName": "This Mac",
      "online": true,
      "remoteControlEnabled": true,
      "isLocal": true
    }},
    {{
      "id": "host-remote-9",
      "deviceName": "Lab Mini",
      "online": false,
      "remoteControlEnabled": true
    }}
  ]
}}
EOF
    ;;
  "host profiles")
    echo "Error: Not signed in for leak.stderr@example.com at /Users/private/secret" >&2
    exit 1
    ;;
  *)
    echo '{{"error":"unknown"}}' >&2
    exit 1
    ;;
esac"#,
            argv_log.display()
        ),
    );

    let cfg = AsideAcpConfig {
        account: Some("u0".to_owned()),
        host: Some("local".to_owned()),
        profile: Some("prof-default".to_owned()),
        ..cli_config(dir.path(), cli)
    };

    let accounts = list_accounts(&cfg).await.expect("accounts");
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].selector, "u0");
    assert_eq!(accounts[0].label, "Work Space");
    assert!(accounts[0].active);
    assert_eq!(accounts[0].subscription_plan.as_deref(), Some("pro"));
    assert_eq!(accounts[0].profile_ids, vec!["prof-default"]);
    // Email-like account name falls back to numeric selector.
    assert_eq!(accounts[1].selector, "u1");
    assert_eq!(accounts[1].label, "u1");

    let accounts_json = serde_json::to_string(&accounts).expect("json");
    for forbidden in [
        "private.person@example.com",
        "email.as.name@example.com",
        "usr_secret_12345",
        "ana_secret_999",
        "/Users/private",
    ] {
        assert!(
            !accounts_json.contains(forbidden),
            "forbidden field {forbidden} leaked into accounts: {accounts_json}"
        );
    }

    let hosts = list_hosts(&cfg).await.expect("hosts");
    assert_eq!(hosts.len(), 2);
    assert_eq!(hosts[0].id, "local");
    assert_eq!(hosts[0].label, "This Mac");
    assert!(hosts[0].is_default);
    assert_eq!(hosts[1].id, "host-remote-9");
    assert!(!hosts[1].online);

    // Unified diagnostics scrubs stderr PII by emitting fixed messages per error kind.
    let report = collect_diagnostics(&cfg).await;
    assert_eq!(report.config.account.as_deref(), Some("u0"));
    assert_eq!(report.config.profile.as_deref(), Some("prof-default"));
    assert_eq!(report.config.host.as_deref(), Some("local"));
    assert!(!report.config.has_api_token);
    assert_eq!(report.accounts.len(), 2);
    assert_eq!(report.hosts.len(), 2);
    assert!(report.profiles.is_empty());
    assert!(!report.grants_available);
    assert_eq!(report.discovery_errors.len(), 1);
    assert_eq!(report.discovery_errors[0].scope, "profiles");
    assert_eq!(report.discovery_errors[0].kind, "signed_out");
    let report_json = serde_json::to_string(&report).expect("json");
    assert!(!report_json.contains("leak.stderr@example.com"));
    assert!(!report_json.contains("/Users/private/secret"));
}

#[cfg(unix)]
#[tokio::test]
async fn cli_discovery_scrubs_ambient_aside_env_vars() {
    let dir = tempfile::tempdir().expect("tempdir");
    let env_log = dir.path().join("env.log");
    let cli = fake_cli(
        dir.path(),
        &format!(
            r#"printf 'tok=%s|url=%s|acct=%s|prof=%s|host=%s\n' "${{ASIDE_API_TOKEN:-}}" "${{ASIDE_API_URL:-}}" "${{ASIDE_ACCOUNT:-}}" "${{ASIDE_PROFILE:-}}" "${{ASIDE_HOST:-}}" > "{}"
echo '{{"accounts":[]}}'"#,
            env_log.display()
        ),
    );
    // Run a child helper using `list_accounts` without mutating process-global env in parallel tests:
    // verify `ASIDE_API_URL` is always explicitly pinned to `cfg.api_url` and `ASIDE_API_TOKEN` is absent.
    let cfg = AsideAcpConfig {
        api_token: None,
        api_url: "https://api.aside.com".to_owned(),
        ..cli_config(dir.path(), cli)
    };
    let accounts = list_accounts(&cfg).await.expect("accounts");
    assert!(accounts.is_empty());
    let logged = std::fs::read_to_string(&env_log).expect("env log");
    assert_eq!(
        logged.trim(),
        "tok=|url=https://api.aside.com|acct=|prof=|host="
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cli_discovery_rejects_flag_injection_selectors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cli = fake_cli(dir.path(), "echo '{}'");
    let bad_cfg = AsideAcpConfig {
        account: Some("--evil".to_owned()),
        ..cli_config(dir.path(), cli.clone())
    };
    assert!(list_hosts(&bad_cfg).await.is_err());

    let bad_host_cfg = AsideAcpConfig {
        host: Some("-x".to_owned()),
        ..cli_config(dir.path(), cli)
    };
    assert!(list_profiles(&bad_host_cfg).await.is_err());
}
