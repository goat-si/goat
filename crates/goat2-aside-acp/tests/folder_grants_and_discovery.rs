//! Red-first tests for Aside folder grants (`settings.listFolderGrants` /
//! `settings.revokeFolderGrant`), read-only CLI discovery (`account list`, `host list`,
//! `host profiles`), strict path/host validation, and zero PII/secret leakage.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use goat2_aside_acp::cli::{list_accounts, list_hosts, list_profiles};
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::ext::{
    METHOD_DIAGNOSTICS_GET, METHOD_FOLDER_GRANTS_LIST, METHOD_FOLDER_GRANTS_REVOKE,
    RevokeFolderGrantRequest, collect_diagnostics, dispatch_ext_method, list_folder_grants,
    revoke_folder_grant,
};
use goat2_aside_acp::remote::{
    RemoteControlClient, validate_folder_grant_path, validate_path_segment,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

fn base_config(dir: &Path, aside_bin: PathBuf) -> AsideAcpConfig {
    AsideAcpConfig {
        aside_bin,
        api_token: None,
        api_url: "https://api.aside.com".to_owned(),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.join("state"),
        models_config_path: dir.join("missing-models.toml"),
        aside_home: None,
    }
}

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), task)
}

#[cfg(unix)]
fn fake_cli(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-aside");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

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

    assert!(validate_folder_grant_path("/Users/alice/workspace").is_ok());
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
                                    }
                                ]
                            }
                        })),
                        "settings.revokeFolderGrant" => Json(json!({
                            "result": { "revoked": true }
                        })),
                        _ => Json(json!({ "error": "unexpected" })),
                    }
                },
            ),
        )
        .with_state(Arc::clone(&calls));
    let (api_url, server) = serve(app).await;
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = AsideAcpConfig {
        api_token: Some("opaque_secret_tok_987654".to_owned()),
        api_url,
        ..base_config(dir.path(), "nonexistent-aside".into())
    };

    let listed = list_folder_grants(&cfg, None).await.expect("list grants");
    assert_eq!(listed.host_id, "host-studio-1");
    assert_eq!(listed.grants.len(), 2);
    assert_eq!(listed.grants[0].path, "/Users/dev/work/goat");
    assert_eq!(listed.grants[0].grant_id.as_deref(), Some("grant-1"));
    assert_eq!(listed.grants[0].scope.as_deref(), Some("read-write"));
    assert_eq!(listed.grants[1].path, "/Users/dev/docs");

    // Traversal must be refused before any network call is sent.
    let bad = revoke_folder_grant(
        &cfg,
        &RevokeFolderGrantRequest {
            path: "/Users/dev/../etc/passwd".to_owned(),
            grant_id: None,
            host_id: None,
        },
    )
    .await;
    assert!(bad.is_err());

    // Traversal in host_id must be refused before any network call is sent.
    let client = RemoteControlClient::from_config(&cfg).expect("client");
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
            host_id: Some("host-studio-1".to_owned()),
        },
    )
    .await
    .expect("revoke grant");
    assert!(revoked.revoked);
    assert_eq!(revoked.path, "/Users/dev/work/goat");

    let recorded = calls.lock().await;
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].1, "settings.listFolderGrants");
    assert_eq!(recorded[1].1, "settings.revokeFolderGrant");
    assert_eq!(recorded[1].2["path"], "/Users/dev/work/goat");
    assert_eq!(recorded[1].2["id"], "grant-1");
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
        ..base_config(dir.path(), "nonexistent-aside".into())
    };
    let err = list_folder_grants(&cfg, None)
        .await
        .expect_err("must fail");
    let rendered = err.to_string();
    assert!(!rendered.contains("xyz_443322"), "token leaked: {rendered}");
    assert!(rendered.contains("[REDACTED]"), "expected redaction: {rendered}");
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
    cat <<'EOF'
{{
  "host": "local",
  "profiles": [
    {{
      "profileId": "prof-default",
      "label": "Default",
      "connected": true,
      "profilePath": "/Users/private/secret-profile-dir",
      "email": "should.never.appear@example.com"
    }}
  ]
}}
EOF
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
        ..base_config(dir.path(), cli)
    };

    let accounts = list_accounts(&cfg).await.expect("accounts");
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].selector, "u0");
    assert_eq!(accounts[0].label, "Work Space");
    assert!(accounts[0].active);
    assert_eq!(accounts[0].subscription_plan.as_deref(), Some("pro"));
    assert_eq!(accounts[0].profile_ids, vec!["prof-default"]);
    let accounts_json = serde_json::to_string(&accounts).expect("json");
    for forbidden in [
        "private.person@example.com",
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

    let profiles = list_profiles(&cfg).await.expect("profiles");
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].profile_id, "prof-default");
    assert_eq!(profiles[0].label, "Default");
    assert!(profiles[0].connected);
    let profiles_json = serde_json::to_string(&profiles).expect("json");
    assert!(!profiles_json.contains("should.never.appear@example.com"));
    assert!(!profiles_json.contains("secret-profile-dir"));

    // Verify unified diagnostics + ext dispatcher return non-secret config + discovery cleanly.
    let report = collect_diagnostics(&cfg).await;
    assert_eq!(report.config.account.as_deref(), Some("u0"));
    assert_eq!(report.config.profile.as_deref(), Some("prof-default"));
    assert_eq!(report.config.host.as_deref(), Some("local"));
    assert!(!report.config.has_api_token);
    assert_eq!(report.accounts.len(), 1);
    assert_eq!(report.hosts.len(), 2);
    assert_eq!(report.profiles.len(), 1);
    assert!(!report.grants_available);

    let ext_diag = dispatch_ext_method(&cfg, METHOD_DIAGNOSTICS_GET, json!({}))
        .await
        .expect("ext diagnostics");
    assert_eq!(ext_diag["config"]["account"], "u0");
    assert!(
        dispatch_ext_method(&cfg, METHOD_FOLDER_GRANTS_LIST, json!({}))
            .await
            .is_err()
    );
    assert!(
        dispatch_ext_method(&cfg, METHOD_FOLDER_GRANTS_REVOKE, json!({ "path": "../x" }))
            .await
            .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cli_discovery_rejects_flag_injection_selectors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cli = fake_cli(dir.path(), "echo '{}'");
    let bad_cfg = AsideAcpConfig {
        account: Some("--evil".to_owned()),
        ..base_config(dir.path(), cli.clone())
    };
    assert!(list_hosts(&bad_cfg).await.is_err());

    let bad_host_cfg = AsideAcpConfig {
        host: Some("-x".to_owned()),
        ..base_config(dir.path(), cli)
    };
    assert!(list_profiles(&bad_host_cfg).await.is_err());
}
