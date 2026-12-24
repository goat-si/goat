//! Integration tests for person-only Dev-to-Nightly/Release settings import using two scratch
//! data directories.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    DevImportSectionStatus, DevImportStatus, GoatBotAlerts, HOST_SETTINGS_FILE_VERSION,
    HostSettings, HostSettingsFile, McpSecretSlot, McpServerConfig, PROJECTS_FILE_VERSION, Project,
    ProjectId, ProjectScript, ProjectText, ProjectsFile,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::providers::ProviderInstance;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::worktree::setup_script::{
    APPROVED_SETUP_SCRIPTS_FILE, ApprovedScriptDigests, ProjectScriptSpec,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "dev-import-test-token";

fn snapshot_tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, cur: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let mut entries: Vec<_> = std::fs::read_dir(cur)
            .unwrap()
            .map(|e| e.unwrap())
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            if meta.is_dir() {
                walk(root, &path, out);
            } else if meta.is_file() {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn populate_dev_source(
    dev_dir: &Path,
    repo_a: &Path,
    repo_b: &Path,
    missing_repo: &Path,
) -> (String, String) {
    // 1. settings.json (with an external MCP server carrying a secret slot that must be cleared)
    let mut settings = HostSettings {
        goat_bot_alerts: GoatBotAlerts::Off,
        new_worktrees_start_from_origin: false,
        thread_title_instructions: "Keep titles under 6 words".into(),
        ..Default::default()
    };
    settings.mcp_servers.insert(
        "github".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "gh-mcp".into(),
            args: vec!["serve".into()],
            env: BTreeMap::from([("GITHUB_TOKEN".into(), McpSecretSlot::default())]),
        },
    );
    let settings_file = HostSettingsFile {
        version: HOST_SETTINGS_FILE_VERSION,
        settings,
    };
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec_pretty(&settings_file).unwrap(),
    )
    .unwrap();

    // 2. provider-instances.json (plus secrets + provider-homes that must NEVER be copied)
    let dev_shadow_home = dev_dir.join("provider-homes").join("codex-work");
    std::fs::create_dir_all(&dev_shadow_home).unwrap();
    std::fs::write(dev_shadow_home.join("auth.json"), r#"{"token":"secret"}"#).unwrap();
    let nonexistent_dev_shadow = dev_dir.join("provider-homes").join("never-created-yet");

    let instances = vec![
        ProviderInstance {
            instance_id: "codex".into(),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: Some("My Codex".into()),
            config: BTreeMap::from([("launchArgs".into(), "--fast".into())]),
            secret_config: vec![],
            environment: vec!["OPENAI_API_KEY".into()],
            sign_in_environment: vec!["OPENAI_API_KEY".into()],
            auto_enabled: None,
            own_data_home: false,
        },
        ProviderInstance {
            instance_id: "codex-work".into(),
            driver: "codex".into(),
            acp_agent_id: None,
            enabled: false,
            display_name: Some("Work Codex".into()),
            config: BTreeMap::from([
                (
                    "shadowHomePath".into(),
                    nonexistent_dev_shadow.to_string_lossy().into_owned(),
                ),
                ("binaryPath".into(), "/usr/local/bin/codex".into()),
            ]),
            secret_config: vec![],
            environment: vec![],
            sign_in_environment: vec![],
            auto_enabled: None,
            own_data_home: false,
        },
        ProviderInstance {
            instance_id: "opencode".into(),
            driver: "opencode".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: BTreeMap::from([
                ("serverUrl".into(), "http://127.0.0.1:4096".into()),
                // Defense-in-depth: even if a secret config key somehow appeared in config, strip it.
                ("serverPassword".into(), "leaked-pw".into()),
            ]),
            secret_config: vec!["serverPassword".into()],
            environment: vec![],
            sign_in_environment: vec![],
            auto_enabled: None,
            own_data_home: false,
        },
    ];
    std::fs::write(
        dev_dir.join("provider-instances.json"),
        serde_json::to_vec_pretty(&instances).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dev_dir.join("provider-secrets.json"),
        r#"{"codex":{"OPENAI_API_KEY":"sk-live-never-copy"}}"#,
    )
    .unwrap();

    // 3. projects.json (2 live external repos, 1 missing folder, 1 Dev-internal folder, 1 soft-deleted)
    let dev_internal_proj = dev_dir.join("projects").join("dev-only");
    std::fs::create_dir_all(&dev_internal_proj).unwrap();

    let setup_script = ProjectScript {
        id: ProjectText::parse("setup").unwrap(),
        name: ProjectText::parse("Setup").unwrap(),
        command: ProjectText::parse("pnpm install").unwrap(),
        icon: goat2_contracts::ProjectScriptIcon::Configure,
        run_on_worktree_create: true,
        run_on_settle: None,
        stop_on_settle: None,
        run_as_check: None,
        check_in_shared_checkout: None,
        run_async: Some(false),
        preview_url: None,
        auto_open_preview: None,
    };

    let old_id_a = "project_dev_old_a".to_owned();
    let old_id_b = "project_dev_old_b".to_owned();
    let projects_file = ProjectsFile {
        version: PROJECTS_FILE_VERSION,
        projects: vec![
            Project {
                id: ProjectId::new(old_id_a.clone()),
                title: ProjectText::parse("Repo Alpha").unwrap(),
                has_custom_title: Some(true),
                workspace_root: ProjectText::parse(repo_a.to_str().unwrap()).unwrap(),
                repository_identity: None,
                favicon_path: Some(
                    ProjectText::parse(dev_dir.join("favicons/a.png").to_str().unwrap()).unwrap(),
                ),
                project_icon: None,
                default_model_selection: None,
                default_thread_env_mode: None,
                auto_pull: Some(true),
                repository_actions_enabled: None,
                scripts: vec![setup_script],
                pinned_at: Some("2026-12-01T00:00:00Z".into()),
                archived_at: None,
                member_roots: Vec::new(),
                secrets: None,
                created_at: "2026-12-01T00:00:00Z".into(),
                updated_at: "2026-12-01T00:00:00Z".into(),
                deleted_at: None,
            },
            Project {
                id: ProjectId::new(old_id_b.clone()),
                title: ProjectText::parse("Repo Beta").unwrap(),
                has_custom_title: None,
                workspace_root: ProjectText::parse(repo_b.to_str().unwrap()).unwrap(),
                repository_identity: None,
                favicon_path: Some(
                    ProjectText::parse(dev_dir.join("favicons/a.png").to_str().unwrap()).unwrap(),
                ),
                project_icon: None,
                default_model_selection: None,
                default_thread_env_mode: None,
                auto_pull: None,
                repository_actions_enabled: None,
                scripts: vec![],
                pinned_at: None,
                archived_at: None,
                member_roots: Vec::new(),
                secrets: None,
                created_at: "2026-12-02T00:00:00Z".into(),
                updated_at: "2026-12-02T00:00:00Z".into(),
                deleted_at: None,
            },
            Project {
                id: ProjectId::new("project_missing"),
                title: ProjectText::parse("Vanished").unwrap(),
                has_custom_title: None,
                workspace_root: ProjectText::parse(missing_repo.to_str().unwrap()).unwrap(),
                repository_identity: None,
                favicon_path: Some(
                    ProjectText::parse(dev_dir.join("favicons/a.png").to_str().unwrap()).unwrap(),
                ),
                project_icon: None,
                default_model_selection: None,
                default_thread_env_mode: None,
                auto_pull: None,
                repository_actions_enabled: None,
                scripts: vec![],
                pinned_at: None,
                archived_at: None,
                member_roots: Vec::new(),
                secrets: None,
                created_at: "2026-12-02T01:00:00Z".into(),
                updated_at: "2026-12-02T01:00:00Z".into(),
                deleted_at: None,
            },
            Project {
                id: ProjectId::new("project_dev_internal"),
                title: ProjectText::parse("Dev Managed").unwrap(),
                has_custom_title: None,
                workspace_root: ProjectText::parse(dev_internal_proj.to_str().unwrap()).unwrap(),
                repository_identity: None,
                favicon_path: Some(
                    ProjectText::parse(dev_dir.join("favicons/a.png").to_str().unwrap()).unwrap(),
                ),
                project_icon: None,
                default_model_selection: None,
                default_thread_env_mode: None,
                auto_pull: None,
                repository_actions_enabled: None,
                scripts: vec![],
                pinned_at: None,
                archived_at: None,
                member_roots: Vec::new(),
                secrets: None,
                created_at: "2026-12-02T02:00:00Z".into(),
                updated_at: "2026-12-02T02:00:00Z".into(),
                deleted_at: None,
            },
            Project {
                id: ProjectId::new("project_deleted"),
                title: ProjectText::parse("Deleted").unwrap(),
                has_custom_title: None,
                workspace_root: ProjectText::parse(repo_b.to_str().unwrap()).unwrap(),
                repository_identity: None,
                favicon_path: Some(
                    ProjectText::parse(dev_dir.join("favicons/a.png").to_str().unwrap()).unwrap(),
                ),
                project_icon: None,
                default_model_selection: None,
                default_thread_env_mode: None,
                auto_pull: None,
                repository_actions_enabled: None,
                scripts: vec![],
                pinned_at: None,
                archived_at: None,
                member_roots: Vec::new(),
                secrets: None,
                created_at: "2026-12-02T03:00:00Z".into(),
                updated_at: "2026-12-02T03:00:00Z".into(),
                deleted_at: Some("2026-12-02T04:00:00Z".into()),
            },
        ],
        receipts: vec![],
    };
    std::fs::write(
        dev_dir.join("projects.json"),
        serde_json::to_vec_pretty(&projects_file).unwrap(),
    )
    .unwrap();

    // 4. approved-setup-scripts.json (1 external project approval + 1 Dev-internal that must be excluded)
    let mut approved = ApprovedScriptDigests::new();
    approved
        .approve_project_script(
            repo_a,
            repo_a,
            &ProjectScriptSpec {
                id: "setup".into(),
                name: "Setup".into(),
                command: "pnpm install".into(),
                run_on_worktree_create: true,
                run_async: Some(false),
            },
        )
        .unwrap();
    approved
        .approve_project_script(
            &dev_internal_proj,
            &dev_internal_proj,
            &ProjectScriptSpec {
                id: "internal".into(),
                name: "Internal".into(),
                command: "echo hi".into(),
                run_on_worktree_create: true,
                run_async: Some(true),
            },
        )
        .unwrap();
    approved.save_to_data_dir(dev_dir).unwrap();

    // 5. Never-copied sensitive/channel-specific state: secrets, Pen, threads, worktrees
    std::fs::create_dir_all(dev_dir.join("secrets")).unwrap();
    std::fs::write(dev_dir.join("secrets/vault.bin"), b"top-secret-vault").unwrap();
    std::fs::create_dir_all(dev_dir.join("pen")).unwrap();
    std::fs::write(dev_dir.join("pen/node.key"), b"pen-private-key").unwrap();
    std::fs::write(dev_dir.join("phones.json"), r#"{"phones":[]}"#).unwrap();
    std::fs::write(dev_dir.join("mesh-cache.json"), r#"{"bindings":{}}"#).unwrap();
    std::fs::create_dir_all(dev_dir.join("threads/t-dev-only")).unwrap();
    std::fs::write(dev_dir.join("threads/t-dev-only/goat.jsonl"), "{}\n").unwrap();
    std::fs::create_dir_all(dev_dir.join("worktrees/repo-a-wt")).unwrap();
    std::fs::write(dev_dir.join("worktrees/repo-a-wt/marker.txt"), "stay-here").unwrap();

    (old_id_a, old_id_b)
}

struct TestWsHost {
    host: Host,
    url: String,
    server: tokio::task::JoinHandle<()>,
}

impl TestWsHost {
    async fn stop(self) {
        self.server.abort();
        let _ = self.server.await;
        self.host.shutdown().await;
    }
}

async fn start_ws_host(target_dir: &Path, dev_dir: Option<&Path>) -> TestWsHost {
    let mut opts = HostOptions::new(target_dir.to_path_buf(), 1, TOKEN.into(), "/tmp".into())
        .with_worktree_runtime(std::sync::Arc::new(
            goat2_host::worktree::WorktreeRuntimeDispatch,
        ));
    opts.dev_data_dir = dev_dir.map(Path::to_path_buf);
    let (store, _) = LaneAStore::open(target_dir).unwrap();
    let stall = StallRecorder::open(target_dir).unwrap();
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .expect("open host");
    let app = goat2_host::ws::router(Arc::new(host.clone()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    TestWsHost {
        host,
        url: format!("ws://{addr}/ws?token={TOKEN}"),
        server,
    }
}

async fn next_json(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    next_json_until(ws, tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .expect("ws frame timeout")
}

/// The next JSON frame, or None once `deadline` passes.
async fn next_json_until(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    deadline: tokio::time::Instant,
) -> Option<Value> {
    let msg = tokio::time::timeout_at(deadline, ws.next())
        .await
        .ok()?
        .expect("ws stream open")
        .expect("ws frame ok");
    let Message::Text(text) = msg else {
        panic!("expected text frame, got {msg:?}");
    };
    Some(serde_json::from_str(&text).unwrap())
}

async fn wait_for_type(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    want: &str,
) -> Value {
    loop {
        let v = next_json(ws).await;
        if v.get("type").and_then(Value::as_str) == Some(want) {
            return v;
        }
    }
}

/// Reads frames until the command's `command_result` has arrived and a `host_status` satisfies
/// `settled`, in either order. The feed sends a `host_status` whenever any part of the status
/// changes, so one computed before the command committed can come first, and the command's reply
/// can overtake the status it caused: keeping the last `host_status` seen before the reply compared
/// a stale snapshot (ci:full 48982395043). The command wakes the feed after it commits, so a settled
/// frame always follows.
async fn wait_for_reply_and_status_where(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    settled: impl Fn(&Value) -> bool,
) -> (Value, Value) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut reply: Option<Value> = None;
    let mut status: Option<Value> = None;
    let mut unsettled: Vec<Value> = Vec::new();
    while reply.is_none() || status.is_none() {
        let Some(v) = next_json_until(ws, deadline).await else {
            panic!(
                "no command_result and settled host_status within 10 s: reply {reply:?}, unsettled devImport {unsettled:?}"
            );
        };
        match v.get("type").and_then(Value::as_str) {
            Some("command_result") => reply = Some(v),
            Some("host_status") if status.is_none() => {
                if settled(&v) {
                    status = Some(v);
                } else {
                    unsettled.push(v["devImport"].clone());
                }
            }
            _ => {}
        }
    }
    (reply.unwrap(), status.unwrap())
}

/// Queues a `host_status` frame computed before the next command commits: the host's first pressure
/// reading changes the status (`loadPerCore`) and wakes the feed, which runs before the server reads
/// the command on this single-threaded test runtime. A running host gets such ticks on its own
/// (pressure, provider routes, folders), in any order with the command's result (ci:full 48982395043).
fn queue_status_tick(host: &Host) {
    host.pressure_reading(&goat2_host::pressure::Sample {
        load_per_core: Some(0.25),
        ..Default::default()
    });
}

#[tokio::test]
async fn fresh_nightly_imports_from_dev_without_touching_source_or_copying_secrets() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let repo_a = root.path().join("repo-a");
    let repo_b = root.path().join("repo-b");
    let missing_repo = root.path().join("does-not-exist");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();

    let (old_id_a, old_id_b) = populate_dev_source(&dev_dir, &repo_a, &repo_b, &missing_repo);
    let dev_before = snapshot_tree(&dev_dir);

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&running.url)
        .await
        .unwrap();

    // 1. Subscribe to host_status: fresh Nightly sees available=true, offerPrompt=true.
    ws.send(Message::Text(
        json!({"type": "subscribe_host_status", "subId": "hs"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let initial_status = wait_for_type(&mut ws, "host_status").await;
    assert_eq!(
        initial_status["devImport"],
        json!({"available": true, "offerPrompt": true})
    );

    // 2. Run person-only import_from_dev command over local WS.
    queue_status_tick(&running.host);
    ws.send(Message::Text(
        json!({"type": "import_from_dev", "reqId": "imp-1", "clientRequestId": "cid-imp-1"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let (reply, updated_status) =
        wait_for_reply_and_status_where(&mut ws, |s| s["devImport"]["offerPrompt"] == false).await;
    assert_eq!(reply["reqId"], "imp-1");
    assert_eq!(reply["ok"], true, "reply: {reply}");
    let report = &reply["value"]["devImport"];
    assert_eq!(report["settings"], "imported");
    assert_eq!(report["providerInstances"], "imported");
    assert_eq!(report["providerInstancesImported"], 3);
    assert_eq!(report["projects"], "imported");
    assert_eq!(report["projectsImported"], 2);
    assert_eq!(report["projectsSkipped"], 2); // missing folder + dev-internal folder
    assert_eq!(report["approvedSetupScripts"], "imported");
    assert_eq!(report["approvedSetupScriptsImported"], 1); // dev-internal approval filtered out

    // 3. Live host_status updates immediately so offerPrompt becomes false.
    assert_eq!(
        updated_status["devImport"],
        json!({"available": true, "offerPrompt": false})
    );

    // 4. Verify imported settings on disk and via subscribe_settings (and cleared MCP secret slots).
    let settings_file: HostSettingsFile =
        serde_json::from_slice(&std::fs::read(nightly_dir.join("settings.json")).unwrap()).unwrap();
    let live_settings = settings_file.settings;
    assert_eq!(live_settings.goat_bot_alerts, GoatBotAlerts::Off);
    assert!(!live_settings.new_worktrees_start_from_origin);
    assert_eq!(
        live_settings.thread_title_instructions,
        "Keep titles under 6 words"
    );
    match live_settings.mcp_servers.get("github").unwrap() {
        McpServerConfig::Stdio { env, command, .. } => {
            assert_eq!(command, "gh-mcp");
            assert!(
                env.is_empty(),
                "MCP secret slot metadata must be cleared when secrets are not copied"
            );
        }
        other => panic!("unexpected mcp server: {other:?}"),
    }
    ws.send(Message::Text(
        json!({"type": "subscribe_settings", "subId": "sub-s"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let settings_frame = wait_for_type(&mut ws, "settings").await;
    assert_eq!(
        settings_frame["settings"]["threadTitleInstructions"],
        "Keep titles under 6 words"
    );

    // 5. Verify imported provider instances (secrets & Dev shadowHomePath stripped).
    let imported_instances: Vec<ProviderInstance> = serde_json::from_slice(
        &std::fs::read(nightly_dir.join("provider-instances.json")).unwrap(),
    )
    .unwrap();
    let codex = imported_instances
        .iter()
        .find(|i| i.instance_id == "codex")
        .unwrap();
    assert_eq!(codex.display_name.as_deref(), Some("My Codex"));
    assert_eq!(
        codex.config.get("launchArgs").map(String::as_str),
        Some("--fast")
    );
    assert!(codex.environment.is_empty());
    assert!(codex.sign_in_environment.is_empty());

    let codex_work = imported_instances
        .iter()
        .find(|i| i.instance_id == "codex-work")
        .unwrap();
    assert!(!codex_work.enabled);
    assert_eq!(
        codex_work.config.get("binaryPath").map(String::as_str),
        Some("/usr/local/bin/codex")
    );
    assert!(
        !codex_work.config.contains_key("shadowHomePath"),
        "Dev-internal shadowHomePath must be stripped"
    );

    let opencode = imported_instances
        .iter()
        .find(|i| i.instance_id == "opencode")
        .unwrap();
    assert_eq!(
        opencode.config.get("serverUrl").map(String::as_str),
        Some("http://127.0.0.1:4096")
    );
    assert!(!opencode.config.contains_key("serverPassword"));
    assert!(opencode.secret_config.is_empty());

    // 6. Verify re-registered projects got fresh IDs and preserved metadata, while worktrees stayed.
    let imported_projects_file: ProjectsFile =
        serde_json::from_slice(&std::fs::read(nightly_dir.join("projects.json")).unwrap()).unwrap();
    let imported_projects = imported_projects_file.projects;
    assert_eq!(imported_projects.len(), 2);
    let alpha = imported_projects
        .iter()
        .find(|p| p.title.as_str() == "Repo Alpha")
        .unwrap();
    let beta = imported_projects
        .iter()
        .find(|p| p.title.as_str() == "Repo Beta")
        .unwrap();
    assert_ne!(alpha.id.as_str(), old_id_a);
    assert_ne!(beta.id.as_str(), old_id_b);
    assert_eq!(alpha.auto_pull, Some(true));
    assert_eq!(alpha.has_custom_title, Some(true));
    assert!(alpha.pinned_at.is_some());
    assert!(
        alpha.favicon_path.is_none(),
        "Dev-internal favicon_path must be stripped"
    );
    assert_eq!(alpha.scripts.len(), 1);
    assert_eq!(alpha.scripts[0].command.as_str(), "pnpm install");
    ws.send(Message::Text(
        json!({"type": "subscribe_projects", "subId": "sub-p"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let projects_frame = wait_for_type(&mut ws, "projects").await;
    assert_eq!(projects_frame["projects"].as_array().unwrap().len(), 2);

    // 7. Verify approved setup scripts imported for repo_a only.
    let target_approved = ApprovedScriptDigests::load_from_data_dir(&nightly_dir).unwrap();
    assert!(
        target_approved
            .expected_project_digest(&repo_a, "Setup")
            .is_some()
    );
    assert_eq!(target_approved.entry_count(), 1);

    // 8. Verify NEVER-COPIED files/dirs are completely absent in target.
    assert!(!nightly_dir.join("provider-secrets.json").exists());
    assert!(!nightly_dir.join("provider-homes").exists());
    assert!(!nightly_dir.join("secrets/vault.bin").exists());
    assert!(!nightly_dir.join("pen").exists());
    assert!(!nightly_dir.join("phones.json").exists());
    assert!(!nightly_dir.join("mesh-cache.json").exists());
    assert!(!nightly_dir.join("threads/t-dev-only").exists());
    assert!(!nightly_dir.join("worktrees/repo-a-wt").exists());
    // Dev worktree stays right where it was!
    assert_eq!(
        std::fs::read_to_string(dev_dir.join("worktrees/repo-a-wt/marker.txt")).unwrap(),
        "stay-here"
    );

    // 9. Source Dev directory is completely untouched byte-for-byte.
    let dev_after = snapshot_tree(&dev_dir);
    assert_eq!(
        dev_before, dev_after,
        "Dev source dir must never be modified"
    );

    // 10. Running a second import later never overwrites any existing file.
    ws.send(Message::Text(
        json!({"type": "import_from_dev", "reqId": "imp-2", "clientRequestId": "cid-imp-2"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let reply2 = wait_for_type(&mut ws, "command_result").await;
    assert_eq!(reply2["ok"], true);
    let report2 = &reply2["value"]["devImport"];
    assert_eq!(report2["settings"], "skipped_existing");
    assert_eq!(report2["providerInstances"], "skipped_existing");
    assert_eq!(report2["projects"], "skipped_existing");
    assert_eq!(report2["approvedSetupScripts"], "skipped_existing");

    drop(ws);
    running.stop().await;

    // 11. Restarting host keeps offerPrompt=false.
    let restarted = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    assert_eq!(
        restarted.host.dev_import_status(),
        Some(DevImportStatus {
            available: true,
            offer_prompt: false,
        })
    );
    restarted.stop().await;
}

#[tokio::test]
async fn partial_existing_files_are_never_overwritten_while_missing_ones_import() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let repo_a = root.path().join("repo-a");
    let repo_b = root.path().join("repo-b");
    let missing = root.path().join("missing");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    populate_dev_source(&dev_dir, &repo_a, &repo_b, &missing);

    // Simulate owner's Nightly where settings.json & provider-instances.json were copied by hand,
    // while projects.json & approved-setup-scripts.json are still absent.
    let existing_settings = r#"{"version":1,"settings":{"goatBotAlerts":"needs_you","threadTitleInstructions":"custom nightly"}}"#;
    let existing_providers =
        r#"[{"instanceId":"codex","driver":"codex","enabled":true,"displayName":"Nightly Codex"}]"#;
    std::fs::write(nightly_dir.join("settings.json"), existing_settings).unwrap();
    std::fs::write(
        nightly_dir.join("provider-instances.json"),
        existing_providers,
    )
    .unwrap();

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    // Target is NOT fresh (already has settings.json + provider-instances.json), so offerPrompt=false,
    // but available=true so Settings > General still offers the import.
    assert_eq!(
        running.host.dev_import_status(),
        Some(DevImportStatus {
            available: true,
            offer_prompt: false,
        })
    );

    let report = running.host.import_from_dev().await.unwrap();
    assert_eq!(report.settings, DevImportSectionStatus::SkippedExisting);
    assert_eq!(
        report.provider_instances,
        DevImportSectionStatus::SkippedExisting
    );
    assert_eq!(report.projects, DevImportSectionStatus::Imported);
    assert_eq!(report.projects_imported, 2);
    assert_eq!(
        report.approved_setup_scripts,
        DevImportSectionStatus::Imported
    );
    assert_eq!(report.approved_setup_scripts_imported, 1);

    // Existing files remain byte-for-byte untouched!
    assert_eq!(
        std::fs::read_to_string(nightly_dir.join("settings.json")).unwrap(),
        existing_settings
    );
    assert_eq!(
        std::fs::read_to_string(nightly_dir.join("provider-instances.json")).unwrap(),
        existing_providers
    );
    assert!(nightly_dir.join("projects.json").exists());
    assert!(nightly_dir.join(APPROVED_SETUP_SCRIPTS_FILE).exists());

    running.stop().await;
}

#[tokio::test]
async fn dismiss_persists_once_only_prompt_while_settings_import_remains_available() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let repo_a = root.path().join("repo-a");
    let repo_b = root.path().join("repo-b");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    populate_dev_source(&dev_dir, &repo_a, &repo_b, &root.path().join("missing"));

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&running.url)
        .await
        .unwrap();
    ws.send(Message::Text(
        json!({"type": "subscribe_host_status", "subId": "hs"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let s1 = wait_for_type(&mut ws, "host_status").await;
    assert_eq!(s1["devImport"]["offerPrompt"], true);

    queue_status_tick(&running.host);
    ws.send(Message::Text(
        json!({"type": "dismiss_dev_import_offer", "reqId": "d1", "clientRequestId": "cid-d1"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let (res, s2) =
        wait_for_reply_and_status_where(&mut ws, |s| s["devImport"]["offerPrompt"] == false).await;
    assert_eq!(res["ok"], true);
    assert_eq!(
        s2["devImport"],
        json!({"available": true, "offerPrompt": false})
    );

    // Dismissing wrote nothing from Dev yet.
    assert!(!nightly_dir.join("settings.json").exists());
    drop(ws);
    running.stop().await;

    // After restart, offerPrompt stays false, and importing later from Settings works.
    let restarted = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    assert_eq!(
        restarted.host.dev_import_status(),
        Some(DevImportStatus {
            available: true,
            offer_prompt: false,
        })
    );
    let report = restarted.host.import_from_dev().await.unwrap();
    assert_eq!(report.settings, DevImportSectionStatus::Imported);
    assert_eq!(report.projects_imported, 2);
    restarted.stop().await;
}

#[tokio::test]
async fn dev_channel_host_and_missing_source_never_offer_import() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec(&HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings: HostSettings::default(),
        })
        .unwrap(),
    )
    .unwrap();

    // 1. A Dev host (`.goat2-dev`) never imports from Dev.
    let dev_host = start_ws_host(&dev_dir, Some(&dev_dir)).await;
    assert_eq!(dev_host.host.dev_import_status(), None);
    assert!(dev_host.host.import_from_dev().await.is_err());
    dev_host.stop().await;

    // 2. Nightly host when Dev dir does not exist never offers import.
    let absent = root.path().join("no-such-dev");
    let nightly_host = start_ws_host(&nightly_dir, Some(&absent)).await;
    assert_eq!(nightly_host.host.dev_import_status(), None);
    assert!(nightly_host.host.import_from_dev().await.is_err());
    nightly_host.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_in_dev_source_is_rejected_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let outside = root.path().join("outside.json");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::write(
        &outside,
        serde_json::to_vec(&HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings: HostSettings::default(),
        })
        .unwrap(),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, dev_dir.join("settings.json")).unwrap();

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    // Symlink does not count as a regular importable file, and attempting import fails closed.
    assert_eq!(running.host.dev_import_status(), None);
    let err = running.host.import_from_dev().await.unwrap_err();
    assert!(
        err.to_string().contains("link") || err.to_string().contains("not a regular file"),
        "unexpected error: {err}"
    );
    assert!(!nightly_dir.join("settings.json").exists());
    running.stop().await;
}

#[test]
fn dev_import_allowed_for_owner_paired_device_and_absent_from_mcp_catalog() {
    // 1. Owner-paired Pen devices receive v1 AuthStandardClientScopes (`settings:write`, plus
    //    `providers:manage` for provider instances), so both Dev import frames are allowed on the
    //    paired-device policy (unlisted/revoked pairings fail closed at Pen delivery/upgrade).
    assert!(goat2_host::ws::phone::phone_frame_allowed(
        &goat2_contracts::ClientFrame::ImportFromDev {
            req_id: "r1".into(),
            client_request_id: "c1".into(),
        }
    ));
    assert!(goat2_host::ws::phone::phone_frame_allowed(
        &goat2_contracts::ClientFrame::DismissDevImportOffer {
            req_id: "r2".into(),
            client_request_id: "c2".into(),
        }
    ));
    // 2. Neither command is exposed in any MCP catalog JSON file (MCP agents remain refused).
    let catalog_dir = Path::new(goat2_host_mcp_catalog::CATALOG_DIR).join("catalog");
    for entry in std::fs::read_dir(&catalog_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("import_from_dev") && !text.contains("dismiss_dev_import_offer"),
                "dev import must remain refused for MCP agents: {}",
                path.display()
            );
        }
    }
}

#[tokio::test]
async fn corrupt_later_source_file_writes_nothing_before_failing() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec(&HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings: HostSettings::default(),
        })
        .unwrap(),
    )
    .unwrap();
    // Corrupt approved-setup-scripts.json must abort import before settings.json is written.
    std::fs::write(
        dev_dir.join(APPROVED_SETUP_SCRIPTS_FILE),
        b"{not valid json",
    )
    .unwrap();

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    assert!(running.host.import_from_dev().await.is_err());
    assert!(
        !nightly_dir.join("settings.json").exists(),
        "upfront validation must prevent partial writes on source parse failure"
    );
    assert!(!nightly_dir.join(APPROVED_SETUP_SCRIPTS_FILE).exists());
    running.stop().await;
}

#[tokio::test]
async fn empty_seeded_approvals_file_still_offers_and_imports_without_overwriting_nonempty() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let repo_a = root.path().join("repo-a");
    let repo_b = root.path().join("repo-b");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    populate_dev_source(&dev_dir, &repo_a, &repo_b, &root.path().join("missing"));

    // Simulate real Host::start startup seeding: an empty approved-setup-scripts.json with 0 entries.
    goat2_host::worktree::setup_script::seed_existing_project_approvals_once(&nightly_dir, &[])
        .unwrap();
    assert!(nightly_dir.join(APPROVED_SETUP_SCRIPTS_FILE).exists());

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    let status = running.host.dev_import_status().unwrap();
    assert!(status.available);
    assert!(
        status.offer_prompt,
        "empty startup-seeded approved-setup-scripts.json must not suppress first-run offer"
    );

    let first = running.host.import_from_dev().await.unwrap();
    assert_eq!(
        first.approved_setup_scripts,
        goat2_contracts::DevImportSectionStatus::Imported
    );
    assert_eq!(first.approved_setup_scripts_imported, 1);

    let after_first = std::fs::read(nightly_dir.join(APPROVED_SETUP_SCRIPTS_FILE)).unwrap();
    let second = running.host.import_from_dev().await.unwrap();
    assert_eq!(
        second.approved_setup_scripts,
        goat2_contracts::DevImportSectionStatus::SkippedExisting
    );
    assert_eq!(
        std::fs::read(nightly_dir.join(APPROVED_SETUP_SCRIPTS_FILE)).unwrap(),
        after_first
    );
    running.stop().await;
}

#[tokio::test]
async fn revoking_last_approved_setup_script_is_not_restored_by_repeat_import() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let repo_a = root.path().join("repo-a");
    let repo_b = root.path().join("repo-b");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    populate_dev_source(&dev_dir, &repo_a, &repo_b, &root.path().join("missing"));

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    let first = running.host.import_from_dev().await.unwrap();
    assert_eq!(
        first.approved_setup_scripts,
        goat2_contracts::DevImportSectionStatus::Imported
    );
    assert_eq!(first.approved_setup_scripts_imported, 1);

    // Revoke the only approved script (leaving 0 entries in approved-setup-scripts.json).
    goat2_host::worktree::setup_script::sync_project_setup_script_approval(
        &nightly_dir,
        &repo_a,
        &[],
    )
    .unwrap();
    let after_revoke = ApprovedScriptDigests::load_from_data_dir(&nightly_dir).unwrap();
    assert_eq!(after_revoke.entry_count(), 0);

    // Repeating import must NOT restore the revoked approval.
    let second = running.host.import_from_dev().await.unwrap();
    assert_eq!(
        second.approved_setup_scripts,
        goat2_contracts::DevImportSectionStatus::SkippedExisting
    );
    assert_eq!(second.approved_setup_scripts_imported, 0);
    let after_second = ApprovedScriptDigests::load_from_data_dir(&nightly_dir).unwrap();
    assert_eq!(after_second.entry_count(), 0);
    running.stop().await;
}

#[tokio::test]
async fn credential_bearing_mcp_configs_and_launch_args_are_omitted_and_empty_dev_offers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();

    // 1. A Dev dir containing only an empty startup-seeded approved-setup-scripts.json must not
    //    advertise an import offer.
    goat2_host::worktree::setup_script::seed_existing_project_approvals_once(&dev_dir, &[])
        .unwrap();
    let empty_host = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    assert_eq!(empty_host.host.dev_import_status(), None);
    empty_host.stop().await;

    // 2. Populate settings.json with safe + credential-bearing MCP servers and provider launchArgs.
    let mut settings = HostSettings::default();
    settings.mcp_servers.insert(
        "safe-stdio".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "gh-mcp".into(),
            args: vec!["serve".into(), "--port".into(), "3000".into()],
            env: BTreeMap::from([("SECRET_TOKEN".into(), McpSecretSlot::default())]),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-flag".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "mcp-cli".into(),
            args: vec!["--api-key=sk-live-do-not-copy".into()],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-token".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "mcp-cli".into(),
            args: vec!["--token".into(), "secret-val".into()],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-attached-header".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "mcp-cli".into(),
            args: vec!["-HAuthorization:Bearer secret".into()],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-attached-user".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "mcp-cli".into(),
            args: vec!["-ualice:supersecret".into()],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-proxy-user".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "mcp-cli".into(),
            args: vec!["--proxy-user".into(), "proxyuser:proxypass".into()],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-proxy-short".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "mcp-cli".into(),
            args: vec!["-Uproxyuser:proxypass".into()],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "leaky-stdio-proxy-bundled".into(),
        McpServerConfig::Stdio {
            enabled: true,
            command: "curl".into(),
            args: vec![
                "-sU".into(),
                "proxyuser:proxypass".into(),
                "https://mcp.example.com".into(),
            ],
            env: BTreeMap::new(),
        },
    );
    settings.mcp_servers.insert(
        "safe-http".into(),
        McpServerConfig::Http {
            enabled: true,
            url: "https://mcp.example.com/sse".into(),
            headers: BTreeMap::from([("Authorization".into(), McpSecretSlot::default())]),
        },
    );
    settings.mcp_servers.insert(
        "leaky-http-query".into(),
        McpServerConfig::Http {
            enabled: true,
            url: "https://mcp.example.com/sse?api_key=sk-live-query".into(),
            headers: BTreeMap::new(),
        },
    );
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec_pretty(&HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings,
        })
        .unwrap(),
    )
    .unwrap();
    let instances = vec![
        ProviderInstance {
            instance_id: "codex".into(),
            driver: "codex".into(),
            enabled: true,
            display_name: Some("Codex".into()),
            config: BTreeMap::from([(
                "launchArgs".into(),
                "--api-key=sk-live-launch-secret --fast".into(),
            )]),
            environment: Vec::new(),
            sign_in_environment: Vec::new(),
            auto_enabled: None,
            own_data_home: false,
            secret_config: Vec::new(),
            acp_agent_id: None,
        },
        ProviderInstance {
            instance_id: "acp-json-args".into(),
            driver: "acp".into(),
            enabled: true,
            display_name: Some("ACP JSON".into()),
            config: BTreeMap::from([(
                "commandArgs".into(),
                r#"["serve","--token","secret-acp-token"]"#.into(),
            )]),
            environment: Vec::new(),
            sign_in_environment: Vec::new(),
            auto_enabled: None,
            own_data_home: false,
            secret_config: Vec::new(),
            acp_agent_id: Some("custom-acp".into()),
        },
        ProviderInstance {
            instance_id: "acp-cli-args".into(),
            driver: "acp".into(),
            enabled: true,
            display_name: Some("ACP CLI".into()),
            config: BTreeMap::from([(
                "commandArgs".into(),
                "-HAuthorization:Bearer secret".into(),
            )]),
            environment: Vec::new(),
            sign_in_environment: Vec::new(),
            auto_enabled: None,
            own_data_home: false,
            secret_config: Vec::new(),
            acp_agent_id: Some("custom-acp-2".into()),
        },
    ];
    std::fs::write(
        dev_dir.join("provider-instances.json"),
        serde_json::to_vec_pretty(&instances).unwrap(),
    )
    .unwrap();

    // 3. On Unix, a hostile symlink at `<nightly>/dev-import-state.json.tmp` must never truncate
    //    Dev's `settings.json` during import/dismiss.
    let dev_settings_before = std::fs::read(dev_dir.join("settings.json")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        dev_dir.join("settings.json"),
        nightly_dir.join("dev-import-state.json.tmp"),
    )
    .unwrap();

    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    running.host.import_from_dev().await.unwrap();
    assert_eq!(
        std::fs::read(dev_dir.join("settings.json")).unwrap(),
        dev_settings_before,
        "Dev settings.json must never be truncated via a tmp symlink"
    );

    let imported_settings: HostSettingsFile =
        serde_json::from_slice(&std::fs::read(nightly_dir.join("settings.json")).unwrap()).unwrap();
    assert!(
        imported_settings
            .settings
            .mcp_servers
            .contains_key("safe-stdio")
    );
    assert!(
        imported_settings
            .settings
            .mcp_servers
            .contains_key("safe-http")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-flag")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-token")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-attached-header")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-attached-user")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-proxy-user")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-proxy-short")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-stdio-proxy-bundled")
    );
    assert!(
        !imported_settings
            .settings
            .mcp_servers
            .contains_key("leaky-http-query")
    );

    let imported_providers: Vec<ProviderInstance> = serde_json::from_slice(
        &std::fs::read(nightly_dir.join("provider-instances.json")).unwrap(),
    )
    .unwrap();
    let imported_ids: std::collections::HashSet<&str> = imported_providers
        .iter()
        .map(|i| i.instance_id.as_str())
        .collect();
    for expected in ["codex", "acp-json-args", "acp-cli-args"] {
        assert!(
            imported_ids.contains(expected),
            "expected sanitized provider instance {expected} to be imported"
        );
    }
    for inst in &imported_providers {
        assert!(
            !inst.config.contains_key("launchArgs"),
            "credential-bearing launchArgs must be stripped on {}",
            inst.instance_id
        );
        assert!(
            !inst.config.contains_key("commandArgs"),
            "credential-bearing commandArgs must be stripped on {}",
            inst.instance_id
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in [
            "settings.json",
            "provider-instances.json",
            "dev-import-state.json",
        ] {
            let mode = std::fs::metadata(nightly_dir.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{name} must be created with mode 0600");
        }
    }
    running.stop().await;
}

#[tokio::test]
async fn restarted_nightly_preserves_dev_fork_snapshot_ref_in_shared_repo() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    let shared_repo = root.path().join("shared-repo");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::create_dir_all(&shared_repo).unwrap();

    // 1. Create a real git repository with a >24h-old Dev fork snapshot ref.
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(&shared_repo)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    git(&["init", "-q"]);
    std::fs::write(shared_repo.join("README.md"), "shared\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-qm", "initial"]);
    let head_oid = git(&["rev-parse", "HEAD"]);
    let dev_snapshot_ref = format!("refs/goat/snapshots/fork-{}", uuid::Uuid::new_v4());
    git(&["update-ref", &dev_snapshot_ref, &head_oid]);

    // 2. Register the shared repo in Dev and record a saved Dev launch referencing that snapshot.
    let projects_file = ProjectsFile {
        version: PROJECTS_FILE_VERSION,
        projects: vec![Project {
            id: ProjectId::new("project_dev_shared"),
            title: ProjectText::parse("Shared Repo").unwrap(),
            has_custom_title: None,
            workspace_root: ProjectText::parse(shared_repo.to_str().unwrap()).unwrap(),
            repository_identity: None,
            favicon_path: None,
            project_icon: None,
            default_model_selection: None,
            default_thread_env_mode: None,
            auto_pull: None,
            repository_actions_enabled: None,
            scripts: Vec::new(),
            pinned_at: None,
            member_roots: Vec::new(),
            secrets: None,
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-01T00:00:00Z".into(),
            archived_at: None,
            deleted_at: None,
        }],
        receipts: Vec::new(),
    };
    std::fs::write(
        dev_dir.join("projects.json"),
        serde_json::to_vec_pretty(&projects_file).unwrap(),
    )
    .unwrap();
    goat2_host::worktree::wiring::save_launch(
        &dev_dir,
        &goat2_contracts::ThreadId::from("thr_dev_fork_1".to_owned()),
        &goat2_host::worktree::wiring::StoredLaunch {
            strategy: goat2_contracts::WorkspaceStrategy::Worktree {
                branch: None,
                base_ref: Some(serde_json::from_str("\"HEAD\"").unwrap()),
                start_from_origin: None,
                submodules: None,
                repo_url: None,
                github_repo: None,
            },
            extras: goat2_host::worktree::prepare::PrepareExtras {
                skip_setup: false,
                carry_snapshot: Some(dev_snapshot_ref.clone()),
                carry_snapshot_oid: Some(head_oid.clone()),
            },
            planned_branch: None,
            created: None,
            fork_admission: None,
        },
    )
    .unwrap();

    // 3. Import the project from Dev into Nightly, then run a repeat (all-skipped) import from
    //    a SECOND Dev source dir to prove the original Dev source is preserved in state, then
    //    restart Nightly without dev_data_dir and run startup orphan fork cleanup.
    let first = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    let report = first.host.import_from_dev().await.unwrap();
    assert_eq!(report.projects_imported, 1);
    first.stop().await;

    let other_dev_dir = root.path().join(".goat2-dev-other");
    std::fs::create_dir_all(&other_dev_dir).unwrap();
    std::fs::write(
        other_dev_dir.join("projects.json"),
        serde_json::to_vec_pretty(&projects_file).unwrap(),
    )
    .unwrap();
    let repeat_from_other = start_ws_host(&nightly_dir, Some(&other_dev_dir)).await;
    let repeat_report = repeat_from_other.host.import_from_dev().await.unwrap();
    assert_eq!(
        repeat_report.projects,
        goat2_contracts::DevImportSectionStatus::SkippedExisting
    );
    repeat_from_other.stop().await;

    let restarted = start_ws_host(&nightly_dir, None).await;
    goat2_host::worktree::wiring::cleanup_orphan_forks(&restarted.host).await;

    // 4. Dev's >24h fork snapshot ref in the shared repository must still exist untouched.
    let still_present = git(&["rev-parse", "--verify", &dev_snapshot_ref]);
    assert_eq!(
        still_present, head_oid,
        "Nightly restart cleanup must not delete Dev's referenced fork snapshot ref"
    );

    // 5. If dev-import-state.json becomes corrupt/unreadable, import and dismiss fail closed
    //    with Internal (not Unavailable) without overwriting the unreadable marker, and cleanup
    //    still preserves Dev's ref.
    let corrupt_marker = b"{corrupt state marker";
    std::fs::write(nightly_dir.join("dev-import-state.json"), corrupt_marker).unwrap();
    restarted.stop().await;

    let with_dev = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    assert!(matches!(
        with_dev.host.dismiss_dev_import_offer(),
        Err(goat2_host::dev_import::DevImportError::Internal(_))
    ));
    assert!(matches!(
        with_dev.host.import_from_dev().await,
        Err(goat2_host::dev_import::DevImportError::Internal(_))
    ));
    assert_eq!(
        std::fs::read(nightly_dir.join("dev-import-state.json")).unwrap(),
        corrupt_marker,
        "unreadable dev-import-state.json must never be overwritten with an empty marker"
    );
    goat2_host::worktree::wiring::cleanup_orphan_forks(&with_dev.host).await;
    assert_eq!(git(&["rev-parse", "--verify", &dev_snapshot_ref]), head_oid);
    with_dev.stop().await;
}

/// P0-01.8 (coordinator P2): an import that turns memory off revokes the frozen session memory
/// durably first (MemoryService::revoke_frozen_memory); when that cannot be recorded the import
/// is refused before it writes anything, and memory stays on.
#[tokio::test]
async fn an_import_that_turns_memory_off_is_refused_when_its_revocation_cannot_be_recorded() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec(&HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings: HostSettings {
                memory_enabled: false,
                ..Default::default()
            },
        })
        .unwrap(),
    )
    .unwrap();
    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    assert!(running.host.memory().is_enabled());
    // The revocation record cannot be replaced: a non-empty directory sits where it goes.
    let record = nightly_dir.join("memory_policy_stamps.json");
    let _ = std::fs::remove_file(&record);
    std::fs::create_dir_all(&record).unwrap();
    std::fs::write(record.join("x"), "x").unwrap();
    assert!(matches!(
        running.host.import_from_dev().await,
        Err(goat2_host::dev_import::DevImportError::Internal(_))
    ));
    assert!(running.host.memory().is_enabled(), "memory stays on");
    assert!(
        !nightly_dir.join("settings.json").exists(),
        "nothing imported"
    );
    running.stop().await;
}

/// P0-01.8 (light check P1): the Dev import runs on a live host, so an import that turns memory
/// off holds the memory send fence like the settings change: while a provider write that
/// carries memory is admitted it waits, and when the write outlasts the bound it is refused with
/// nothing imported and memory still on.
#[tokio::test]
async fn an_import_that_turns_memory_off_waits_for_admitted_memory_writes_or_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let dev_dir = root.path().join(".goat2-dev");
    let nightly_dir = root.path().join(".goat2");
    std::fs::create_dir_all(&dev_dir).unwrap();
    std::fs::create_dir_all(&nightly_dir).unwrap();
    std::fs::write(
        dev_dir.join("settings.json"),
        serde_json::to_vec(&HostSettingsFile {
            version: HOST_SETTINGS_FILE_VERSION,
            settings: HostSettings {
                memory_enabled: false,
                ..Default::default()
            },
        })
        .unwrap(),
    )
    .unwrap();
    let running = start_ws_host(&nightly_dir, Some(&dev_dir)).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&running.url)
        .await
        .unwrap();
    // A provider write that carries memory is admitted and does not finish.
    let admitted = running.host.memory().send_fence_read().await;
    ws.send(Message::Text(
        json!({"type": "import_from_dev", "reqId": "fenced-1", "clientRequestId": "cid-fenced-1"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                continue;
            };
            let v: Value = serde_json::from_str(&text).unwrap();
            if v.get("type").and_then(Value::as_str) == Some("command_result") {
                return v;
            }
        }
    })
    .await
    .expect("the import answered");
    assert_eq!(
        reply["ok"], false,
        "imported under an admitted memory write: {reply}"
    );
    assert!(running.host.memory().is_enabled(), "memory stays on");
    assert!(
        !nightly_dir.join("settings.json").exists(),
        "nothing imported"
    );
    drop(admitted);
    running.stop().await;
}
