// discipline-allow: test-no-duplicate-sibling-file these apps come from a source of releases, which the rig of goat_apps.rs does not have
// discipline-allow: test-bloat-ratio only this crate has the HTTP route and the MCP router, whose production code lies in other crates
//! GOAT apps from GitHub releases on the live host: the person's HTTP route and an agent's call through the MCP router.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::RuntimeMode;
use goat2_contracts::goat_app::GoatAppSource;
use goat2_host::api::{ErrorCode, McpHost as _, SurfaceError, SurfaceResult};
use goat2_host::engine::fake::FakeCall;
use goat2_host::http_guard::HttpGuard;
use goat2_host::mcp::Service;
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host_assets::app_bundle::archive::release_zip;
use goat2_host_forge::host::{GitHubRelease, GitHubReleaseAsset};
use goat2_host_kit::primitives::{now_ms, sha256_hex};
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::{
    make_host_with_artifacts, start_thread_with_options,
};
use goat2_host_ports::apps::source::{AppRelease, AppSource, LatestRelease, NoLatest};
use goat2_host_ports::apps::{AppParts, AppsHub};
use goat2_host_store::apps::AppStore;
use reqwest::StatusCode;
use serde_json::{Value, json};

const TOKEN: &str = "ui-apps-token";
const REPO: &str = "https://github.com/goat-si/canvas";

/// The zip of each release, by its tag.
#[derive(Default)]
struct Releases(Mutex<HashMap<String, Vec<u8>>>);

fn not_found() -> Box<SurfaceError> {
    Box::new(SurfaceError::new(
        ErrorCode::NotFound,
        "release_not_found",
        "",
        false,
    ))
}

#[async_trait]
impl AppSource for Releases {
    async fn archive(&self, _: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>> {
        Err(not_found())
    }

    async fn release(
        &self,
        owner: &str,
        repo: &str,
        tag: Option<&str>,
    ) -> Result<AppRelease, Box<SurfaceError>> {
        let tag = tag.ok_or_else(not_found)?;
        let zips = self.0.lock().unwrap();
        let digest = sha256_hex(zips.get(tag).ok_or_else(not_found)?);
        Ok(AppRelease {
            owner: owner.into(),
            repo: repo.into(),
            listed: GitHubRelease {
                tag_name: tag.into(),
                target_commitish: "main".into(),
                draft: false,
                prerelease: false,
                published_at: None,
                assets: vec![GitHubReleaseAsset {
                    id: 1,
                    name: format!("canvas-{tag}.zip"),
                    digest: Some(format!("sha256:{digest}")),
                }],
            },
            is_private: false,
        })
    }

    async fn release_asset(
        &self,
        release: &AppRelease,
        _: &GitHubReleaseAsset,
        _: usize,
    ) -> Result<Vec<u8>, Box<SurfaceError>> {
        let zips = self.0.lock().unwrap();
        zips.get(&release.listed.tag_name)
            .cloned()
            .ok_or_else(not_found)
    }

    async fn latest(&self, owner: &str, repo: &str) -> Result<LatestRelease, NoLatest> {
        let newest = self.0.lock().unwrap().keys().max().cloned();
        let found = self.release(owner, repo, newest.as_deref()).await?;
        Ok(LatestRelease {
            tag: found.listed.tag_name,
            assets: found.listed.assets,
            ..LatestRelease::default()
        })
    }
}

impl Releases {
    fn publish(&self, version: &str, page: &str) {
        let manifest = json!({
            "schemaVersion": 1, "id": "canvas", "slug": "canvas", "name": "Canvas", "level": 1,
            "version": version, "runtime": {"entry": "dist/index.html"},
            "ui": {"slots": ["tab"], "defaultSlot": "tab"}
        });
        let zip = release_zip(&[
            ("canvas/goat-app.json", manifest.to_string().as_bytes()),
            ("canvas/dist/index.html", page.as_bytes()),
        ]);
        self.0.lock().unwrap().insert(format!("v{version}"), zip);
    }
}

fn exactly(preview: &Value, mut with: Value) -> Value {
    with["tag"] = preview["releaseTag"].clone();
    for field in ["assetName", "assetSha256", "bundleId"] {
        with[field] = preview[field].clone();
    }
    with
}

/// A release that changed after its preview installs nothing, and a refused update leaves the installed app as it was.
#[tokio::test]
async fn a_person_and_an_agent_install_a_release_exactly_as_previewed() {
    let (host, fake_engine, _data) = make_host_with_artifacts().await;
    let data_dir = host.options().data_dir.clone();
    let github = Arc::new(Releases::default());
    let parts = AppParts {
        source: github.clone(),
        ..goat2_host_mcp_dispatch::goat_apps::parts(&host)
    };
    let store = AppStore::open(&data_dir, Arc::new(now_ms)).unwrap();
    let apps = AppsHub::new(Arc::new(store), parts);
    apps.serve(&data_dir);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let guard = HttpGuard::for_server(port);
    let routes = goat2_host_ws::goat_apps_http::router(Some(apps.clone()), TOKEN.into(), guard);
    tokio::spawn(async move { axum::serve(listener, routes).await });
    let http = reqwest::Client::new();
    let rpc = async |op: &str, body: Value| {
        let sent = http.post(format!("http://127.0.0.1:{port}/api/apps/rpc/{op}"));
        let answer = sent
            .bearer_auth(TOKEN)
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        (answer.status(), answer.json::<Value>().await.unwrap())
    };
    let preview = async |version: &str| {
        let body = json!({"repoUrl": REPO, "tag": format!("v{version}")});
        let (status, mut answer) = rpc("preview_release", body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["preview"].take()
    };

    github.publish("1.0.0", "<p>one</p>");
    let shown = preview("1.0.0").await;
    let install = exactly(&shown, json!({"repoUrl": REPO}));
    let mut other_code = install.clone();
    other_code["bundleId"] = json!("0".repeat(64));
    github.publish("1.0.0", "<p>replaced</p>");
    let (status, answer) = rpc("install_release", install.clone()).await;
    let refused = (StatusCode::CONFLICT, &json!("asset_digest_mismatch"));
    assert_eq!((status, &answer["code"]), refused);
    github.publish("1.0.0", "<p>one</p>");
    let (status, answer) = rpc("install_release", other_code).await;
    let refused = (StatusCode::CONFLICT, &json!("bundle_changed"));
    assert_eq!((status, &answer["code"]), refused);
    let (_, none) = rpc("list", json!({})).await;
    assert_eq!(none["apps"], json!([]));
    let (status, installed) = rpc("install_release", install).await;
    assert_eq!(status, StatusCode::OK, "{installed}");
    assert_eq!(installed["app"]["source"]["kind"], "github_release");
    assert_eq!(installed["app"]["source"]["target"], "main");

    github.publish("0.9.0", "<p>old</p>");
    let older = exactly(&preview("0.9.0").await, json!({"appId": "canvas"}));
    let (status, answer) = rpc("update_release", older).await;
    let refused = (StatusCode::CONFLICT, &json!("version_downgrade"));
    assert_eq!((status, &answer["code"]), refused);
    let (_, still) = rpc("get", json!({"appId": "canvas"})).await;
    assert_eq!(still["app"], installed["app"]);

    let workspace = tempfile::tempdir().unwrap();
    let cwd = workspace.path().display().to_string();
    let mode = RuntimeMode::FullAccess;
    start_thread_with_options(&host, &fake_engine, "apps", &cwd, mode, None, None).await;
    let token = fake_engine
        .calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            FakeCall::Start { mcp_token, .. } => Some(mcp_token),
            _ => None,
        });
    let grant = host.mcp().grant(&token.unwrap()).unwrap();
    let surface = goat2_host_mcp_dispatch::McpSurface(host.clone());
    let service = Service::for_test(Arc::new(surface));
    let breaker = McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
    let agent = async |path: &str, args: Value| {
        let args = json!({"path": path, "args": args});
        let called = service.call(&breaker, grant.clone(), "surface.call", args);
        match Box::pin(called).await {
            SurfaceResult::Ok { value, .. } => Ok(value),
            SurfaceResult::Error { error } => Err(error.reason),
            SurfaceResult::NeedsHuman { .. } => Err("needs_human".into()),
        }
    };
    github.publish("1.1.0", "<p>two</p>");
    let next = preview("1.1.0").await;
    let (status, checked) = rpc("check_updates", json!({"appIds": ["canvas"]})).await;
    assert_eq!(status, StatusCode::OK, "{checked}");
    assert!(checked["checkedAtMs"].as_u64() > Some(0));
    let offered = &checked["updates"][0];
    assert_eq!(offered["state"], "available");
    assert_eq!(offered["release"]["assetSha256"], next["assetSha256"]);
    let (status, _) = rpc("check_updates", json!({"appId": "canvas"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let for_windows = agent(
        "goat_apps.check_updates",
        json!({"clientRequestId": "check"}),
    )
    .await;
    assert!(for_windows.is_err());
    assert_eq!(
        next["updateDiff"]["changedFiles"],
        json!(["dist/index.html"])
    );
    let mut update = exactly(
        &next,
        json!({"appId": "canvas", "clientRequestId": "update-1"}),
    );
    let digest = std::mem::replace(&mut update["assetSha256"], json!("0".repeat(64)));
    let refused = agent("goat_apps.update_release", update.clone()).await;
    assert_eq!(refused, Err("asset_digest_mismatch".into()));
    update["assetSha256"] = digest;
    update["clientRequestId"] = json!("update-2");
    let updated = agent("goat_apps.update_release", update).await.unwrap();
    assert_eq!(updated["app"]["source"]["releaseTag"], "v1.1.0");
    assert_eq!(updated["app"]["bundleId"], next["bundleId"]);
    let (_, now) = rpc("get", json!({"appId": "canvas"})).await;
    assert_eq!(now["app"]["manifest"]["version"], "1.1.0");
}
