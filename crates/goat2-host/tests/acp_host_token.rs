//! The host's UI bearer token (`GOAT2_HOST_TOKEN`) and GOAT's own identity never reach an ACP agent
//! started by a factory from `engine::acp` (Grok, fx, Antigravity, Aside and a registry agent), from
//! a session or a probe. Its own test binary: it sets the variables in this process's environment,
//! which the agents would otherwise inherit.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::{Path, PathBuf};

use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
use goat2_engine_api::{EngineFactory, McpEndpoint, SessionSpec};
use goat2_host::engine::acp::acp_factories;

/// A stand-in agent: records whether either variable reached it, then exits (the session start
/// fails at `initialize`, after the launch the test is about).
fn stand_in(dir: &Path, name: &str, log: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nif [ -z \"$GOAT2_HOST_TOKEN$GOAT_THREAD_ID\" ]; then echo absent; \
             else echo present; fi >> '{}'\nexit 1\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn spec(cwd: &Path) -> SessionSpec {
    SessionSpec::new(
        "t1".into(),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "p".into(),
            model_selection: ModelSelection {
                instance_id: "p".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
    )
}

#[tokio::test]
async fn the_host_token_never_reaches_an_acp_agent() {
    // SAFETY: the only test in this binary, before any thread reads the environment.
    unsafe {
        std::env::set_var("GOAT2_HOST_TOKEN", "ui-secret");
        std::env::set_var("GOAT_THREAD_ID", "t1");
    }
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let logs = |driver: &str| dir.path().join(format!("{driver}.log"));
    let grok = stand_in(&bin, "grok", &logs("grok"));
    let fx = stand_in(&bin, "fx", &logs("fx"));
    let agy = stand_in(&bin, "agy", &logs("antigravity"));
    let aside = stand_in(&bin, "aside-acp", &logs("aside"));
    // `acp_factories` takes no path for Aside. Its probe starts the bridge only with a token or the `aside` CLI.
    // SAFETY: as above.
    unsafe {
        std::env::set_var("GOAT2_ASIDE_ACP_BIN", &aside);
        std::env::set_var("ASIDE_API_TOKEN", "test-token");
    }
    let data = dir.path().join("data");
    let factories = acp_factories(&data, Some(&grok), Some(&fx), Some(&agy));
    let mut drivers: Vec<&str> = factories
        .iter()
        .map(|(driver, _)| driver.as_str())
        .collect();
    drivers.sort_unstable();
    // A new built-in agent needs its own stand-in here.
    assert_eq!(drivers, ["antigravity", "aside", "fx", "grok"]);
    for (driver, factory) in factories {
        let started = factory.start(spec(dir.path())).await;
        assert!(started.is_err(), "{driver}: the stand-in never answers");
        // Grok, fx and Aside probes run their CLIs; Antigravity's resolves the runtime without it.
        let _ = factory.probe().await.unwrap();
        let log = std::fs::read_to_string(logs(&driver)).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert!(!lines.is_empty(), "{driver} was started");
        assert!(lines.iter().all(|l| *l == "absent"), "{driver}: {lines:?}");
        if driver != "antigravity" {
            assert!(lines.len() > 1, "{driver}: the probe ran the CLI too");
        }
    }
    registry_agent_never_sees_them(dir.path()).await;
}

/// The registry index for one npm agent, answered from memory.
struct Index;
#[async_trait::async_trait]
impl goat2_engine_acp::registry::index::cache::RegistryFetch for Index {
    async fn fetch(&self, _url: &str) -> Result<Vec<u8>, String> {
        Ok(serde_json::json!({"version": "1.0.0", "agents": [{
            "id": "example-agent", "name": "Example Agent", "version": "1.2.3",
            "description": "ACP Registry test agent",
            "distribution": {"npx": {"package": "@example/acp@1.2.3"}}}]})
        .to_string()
        .into_bytes())
    }
}
struct NoDownloads;
#[async_trait::async_trait]
impl goat2_engine_acp::registry::ArchiveDownload for NoDownloads {
    async fn open(
        &self,
        _url: &str,
    ) -> Result<goat2_engine_acp::registry::install::ByteStream, String> {
        Err("offline".into())
    }
}

/// A registry agent installed by v1's fake npm as the stand-in, with the host's real environment
/// (both variables set), started and probed through the registry source.
async fn registry_agent_never_sees_them(dir: &Path) {
    use goat2_engine_acp::registry::{CatalogOptions, HostContext};
    use goat2_engine_api::ProviderTarget;
    use goat2_host::engine::acp::RegistrySource;
    let log = dir.join("registry.log");
    let agent = stand_in(dir, "registry-agent", &log);
    let npm = include_str!("../../goat2-engine-acp/src/registry/testing/npm.fixture.sh").replace(
        r#"printf '#!/bin/sh\n' > "$executable""#,
        r#"cp "$FAKE_NPM_AGENT" "$executable""#,
    );
    let toolchain = dir.join("fake-node/bin");
    std::fs::create_dir_all(&toolchain).unwrap();
    // npm records whether either variable reached it (its lifecycle scripts would see them),
    // then runs v1's fake npm.
    let npm_identity = dir.join("npm-identity.log");
    std::fs::write(toolchain.join("npm-fixture"), npm).unwrap();
    std::fs::write(
        toolchain.join("npm"),
        format!(
            "#!/bin/sh\nif [ -z \"$GOAT2_HOST_TOKEN$GOAT_THREAD_ID\" ]; then echo absent; \
             else echo present; fi >> '{}'\nexec '{}' \"$@\"\n",
            npm_identity.display(),
            toolchain.join("npm-fixture").display()
        ),
    )
    .unwrap();
    for name in ["npm", "npm-fixture"] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(toolchain.join(name), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let mut host = HostContext::current();
    assert_eq!(host.environment["GOAT2_HOST_TOKEN"], "ui-secret");
    let path = host.environment.get("PATH").cloned().unwrap_or_default();
    let show = |p: &Path| p.display().to_string();
    for (name, value) in [
        ("PATH", format!("{}:{path}", show(&toolchain))),
        ("FAKE_NPM_LOG", show(&dir.join("npm.log"))),
        ("FAKE_NPM_PREFIX", show(&dir.join("npm-global"))),
        ("FAKE_NPM_AGENT", show(&agent)),
        (
            "FAKE_NPM_MANIFEST",
            r#"{"name":"@example/acp","version":"1.2.3","bin":{"example-agent":"cli.js"}}"#.into(),
        ),
    ] {
        host.environment.insert(name.into(), value);
    }
    let data = dir.join("registry-data");
    let registry = RegistrySource::with_transports(
        &data,
        CatalogOptions {
            registry_url: Some("https://registry.test/registry.json".into()),
            ..CatalogOptions::under(&data)
        },
        std::sync::Arc::new(Index),
        std::sync::Arc::new(NoDownloads),
        host,
    );
    registry.prepare("example-agent".into()).await.unwrap();
    let npm_runs = std::fs::read_to_string(&npm_identity).unwrap();
    let npm_runs: Vec<&str> = npm_runs.lines().collect();
    assert!(!npm_runs.is_empty(), "the install ran npm");
    assert!(
        npm_runs.iter().all(|l| *l == "absent"),
        "npm (and its lifecycle scripts) got the host identity: {npm_runs:?}"
    );
    let factory = registry.factory("example-agent");
    assert!(
        factory.start(spec(dir)).await.is_err(),
        "the stand-in never answers"
    );
    let target = ProviderTarget {
        instance_id: "acp-example-agent".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let _ = factory.probe_instance(&target).await.unwrap();
    let log = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "the session and the probe ran it: {lines:?}"
    );
    assert!(
        lines.iter().all(|l| *l == "absent"),
        "registry agent: {lines:?}"
    );
}
