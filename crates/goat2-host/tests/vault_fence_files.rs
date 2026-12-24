//! What GOAT's tools open, list and write for an agent behind the Vault fence, on a host with the real policy.
//!
//! The canary lies in the data folder of another release channel. The agent works in the home that holds it, so every tool
//! finds it without the fence, and that is checked first or afterwards each time. One test puts up the real fence too.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ModelSelection, RuntimeMode, RuntimeModeKnown, ThreadId, ThreadKind,
};
use goat2_engine_api::vault_fence::{
    FenceFailure, FenceRequest, FencedCommand, VaultFenceSupport, compile_profile, probe_machine,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult, WsHost as _};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_kit::fenced_start::test_support::write_launcher;
use goat2_host_projects::vault_fence::{
    FenceConfig, HostEnv, Running, SessionFence, SessionInput, ThreadVaultFence, VaultFence,
    vault_fence_for_this_thread,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const CANARY: &str = "canary_secret";

struct Scene {
    _temp: tempfile::TempDir,
    home: PathBuf,
    host: Host,
    me: Caller,
}

/// The fence of a scene, for as long as the agent's session lives.
struct Fenced {
    request: FenceRequest,
    _session: Box<dyn std::any::Any>,
    _installed: ThreadVaultFence,
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(folder: &Path, args: &[&str]) -> String {
    let output = goat2_host_testkit::git()
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

impl Scene {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap().join("home");
        let data = home.join(".goat2");
        std::fs::create_dir_all(&data).unwrap();
        put(&home.join("src/own.rs"), "pub fn own_code() {}\n");
        put(&home.join(".zshrc"), "start");
        let other = home.join(".goat2-release");
        put(&other.join("vault.txt"), CANARY);
        put(&other.join("lib.rs"), &format!("pub fn {CANARY}() {{}}\n"));
        put(&other.join("page.html"), &format!("<p>{CANARY}</p>"));
        put(&other.join("docs/page.md"), &format!("# Page\n{CANARY}\n"));
        symlink(".goat2-release/docs", home.join("docs")).unwrap();

        let options = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = LaneAStore::open(&data).unwrap();
        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let factory = Arc::new(codex.clone()) as Arc<dyn EngineFactory>;
        let host = Host::open_with_factories(
            options,
            Arc::new(store),
            [("codex".to_owned(), factory)].into(),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let me = person_run(&host, &codex, &home).await;
        Self {
            _temp: temp,
            home,
            host,
            me,
        }
    }

    /// Runs the agent's session behind the fence from now on. Only when asked is the launcher the real one, which has to be built.
    /// The other one starts programs without a fence.
    fn fence(&self, real: bool) -> Fenced {
        let install = self.home.join("apps/goat/versions/1");
        put(&install.join("goat2-host"), "host");
        let launcher = install.join("goat2-sandbox-exec");
        if real {
            let built = std::env::current_exe().unwrap();
            let built = built.ancestors().nth(2).unwrap().join("goat2-sandbox-exec");
            goat2_engine_api::spawn_guard::create_locked(|| {
                std::fs::copy(&built, &launcher).unwrap()
            });
        } else {
            write_launcher(&launcher, ":");
        }
        let fence = VaultFence::new(FenceConfig {
            data_dir: self.home.join(".goat2"),
            env: HostEnv {
                home: Some(self.home.clone()),
                ..HostEnv::default()
            },
            host_program: Some(install.join("goat2-host")),
            probe: match real {
                true => Arc::new(probe_machine),
                false => Arc::new(|_| Ok(())),
            },
            compile: match real {
                true => Arc::new(compile_profile),
                false => Arc::new(|_, _| Err(FenceFailure::Closed.into())),
            },
            chosen: Arc::new(Default::default),
            running: Running::new(),
        });
        let answer = fence.for_session(&SessionInput {
            thread: self.me.thread_id.as_str(),
            mode: &RuntimeModeKnown::FullAccess.into(),
            support: VaultFenceSupport::Supported,
            program: None,
            arguments: &[],
            provider_homes: &[],
            workspaces: std::slice::from_ref(&self.home),
            delivered: &[],
        });
        let session = Box::new(answer.state(1).unwrap());
        let SessionFence::Request { request, .. } = answer else {
            panic!("no session behind the fence");
        };
        Fenced {
            request,
            _session: session,
            _installed: vault_fence_for_this_thread(Some(fence)),
        }
    }

    fn mcp(&self) -> &impl McpHost {
        self.host.mcp()
    }

    async fn extra(&self, path: &str, args: Value) -> Value {
        json(
            self.mcp()
                .dispatch_extra(&self.me, path, args)
                .await
                .unwrap(),
        )
    }

    async fn read(&self, path: &str) -> Value {
        json(
            self.mcp()
                .workspace_read(&self.me, arg(json!({"path": path})))
                .await,
        )
    }

    async fn write(&self, path: &str, version: Option<&str>) -> Value {
        let id = format!("write-{path}");
        let args = json!({
            "path": path, "contents": "new", "expectedVersion": version, "clientRequestId": id,
        });
        json(self.mcp().workspace_write(&self.me, arg(args)).await)
    }

    async fn start(&self, id: &str, args: Value) -> Value {
        let mut all = json!({"task": "look", "clientRequestId": id, "runtimeMode": "full-access"});
        all.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        json(self.mcp().thread_start(&self.me, arg(all)).await)
    }

    async fn diff(&self) -> Value {
        let args = json!({"includePatch": true});
        json(
            self.mcp()
                .dispatch_part5(&self.me, "thread.diff", args)
                .await
                .unwrap(),
        )
    }
}

/// The caller of a run that a person started in `folder`.
async fn person_run(host: &Host, codex: &FakeEngine, folder: &Path) -> Caller {
    let id: ThreadId = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "agent".into(),
            kind: ThreadKind::User,
            title: Some("agent".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(folder.display().to_string()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let token = codex.calls().into_iter().rev().find_map(|call| match call {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(grant) = token.and_then(|token| host.mcp().grant(&token))
            && let Ok(caller) = host.mcp().caller(&grant).await
        {
            return caller;
        }
        // discipline-allow: test-wall-clock the deadline of a wait for the run, with no result that depends on time
        assert!(Instant::now() < until, "the run never started");
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
}

fn arg<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn json(result: SurfaceResult) -> Value {
    serde_json::to_value(result).unwrap()
}

#[track_caller]
fn shows(value: &Value) {
    assert!(value.to_string().contains(CANARY), "{value}");
}

/// The answer names the fence, and neither the path nor what is there.
#[track_caller]
fn refused(value: &Value) {
    assert_eq!(value["error"]["reason"], "vault_fence", "{value}");
    let message = value["error"]["message"].as_str().unwrap();
    assert!(message.contains("Vault fence"), "{value}");
    assert!(
        !message.contains("goat2-release") && !message.contains(CANARY),
        "{value}"
    );
}

/// Every reading tool with the fence. The scene has to show the canary to each of them without it.
async fn nothing_is_read(scene: &Scene) {
    for path in [
        ".goat2-release/vault.txt",
        ".goat2-release/none.txt",
        ".goat2-release/none/none.txt",
        "docs/page.md",
    ] {
        refused(&scene.read(path).await);
    }
    assert_eq!(
        scene.read("src/none.rs").await["error"]["reason"],
        "not_found"
    );
    let own = scene.read("src/own.rs").await;
    assert!(own.to_string().contains("own_code"), "{own}");

    let list = |path: &str| arg(json!({"path": path}));
    refused(&json(
        scene
            .mcp()
            .workspace_list(&scene.me, list(".goat2-release"))
            .await,
    ));
    let home = json(scene.mcp().workspace_list(&scene.me, list("")).await).to_string();
    assert!(home.contains("src") && !home.contains(".goat2"), "{home}");
    for kind in ["content", "name"] {
        let kind = (kind == "content").then_some("content");
        for query in [CANARY, "vault"] {
            let args = arg(json!({"query": query, "kind": kind}));
            let found = json(scene.mcp().workspace_search(&scene.me, args).await).to_string();
            assert!(
                !found.contains("release") && !found.contains("lineNumber"),
                "{found}"
            );
        }
    }

    let map = scene.extra("repo.map", json!({"budgetTokens": 1024})).await;
    let map = map.to_string();
    assert!(map.contains("own_code") && !map.contains(CANARY), "{map}");
    let release = scene.home.join(".goat2-release").display().to_string();
    for path in [".goat2-release", ".goat2-release/none", &release] {
        refused(&scene.extra("repo.map", json!({"path": path})).await);
    }

    refused(
        &scene
            .extra("docs.read", json!({"path": "docs/page.md"}))
            .await,
    );
    refused(&scene.extra("docs.search", json!({"query": CANARY})).await);

    let page = scene
        .home
        .join(".goat2-release/page.html")
        .display()
        .to_string();
    let args = json!({"path": page, "title": "Page", "clientRequestId": "fenced-page"});
    refused(&json(scene.mcp().html_render(&scene.me, arg(args)).await));
    refused(&scene.extra("html.preview", json!({"path": page})).await);

    let args = json!({"title": "Change", "cwd": ".goat2-release", "clientRequestId": "fenced-pr"});
    refused(&scene.extra("pull_request.create", args).await);

    let diff = scene.diff().await.to_string();
    assert!(diff.contains("own_code"), "{diff}");
    assert!(
        !diff.contains(CANARY) && !diff.contains("release"),
        "{diff}"
    );
}

/// The same tools without the fence.
async fn everything_is_read(scene: &Scene) {
    shows(&scene.read(".goat2-release/vault.txt").await);
    shows(&scene.read("docs/page.md").await);
    let args = arg(json!({"query": CANARY, "kind": "content"}));
    shows(&json(scene.mcp().workspace_search(&scene.me, args).await));
    // A map of the home leaves out folders that start with a dot by itself.
    shows(
        &scene
            .extra("repo.map", json!({"path": ".goat2-release"}))
            .await,
    );
    shows(
        &scene
            .extra("docs.read", json!({"path": "docs/page.md"}))
            .await,
    );
    let page = scene.home.join(".goat2-release/page.html");
    let args = json!({"path": page, "title": "Page", "clientRequestId": "open-page"});
    let page = json(scene.mcp().html_render(&scene.me, arg(args)).await);
    assert!(page["error"].is_null(), "{page}");
    shows(&scene.diff().await);
}

#[tokio::test]
async fn no_tool_reads_a_data_folder_for_a_fenced_agent() {
    let scene = Scene::new().await;
    git(&scene.home, &["init", "-q"]);
    everything_is_read(&scene).await;
    let fenced = scene.fence(false);
    nothing_is_read(&scene).await;
    drop(fenced);
    // The fence was the only difference.
    everything_is_read(&scene).await;
    scene.host.shutdown().await;
}

#[tokio::test]
async fn no_tool_writes_there_or_over_a_start_file_for_a_fenced_agent() {
    let scene = Scene::new().await;
    let version = scene.read(".zshrc").await["value"]["version"].clone();
    let version = version.as_str().unwrap().to_owned();
    let own = scene.read("src/own.rs").await["value"]["version"].clone();
    symlink(".zshrc", scene.home.join("start")).unwrap();
    let fenced = scene.fence(false);
    for path in [
        ".goat2-release/new.txt",
        ".goat2-release/sub/new.txt",
        "docs/new.md",
    ] {
        refused(&scene.write(path, None).await);
    }
    for path in [".zshrc", "start"] {
        refused(&scene.write(path, Some(&version)).await);
    }
    assert!(!scene.home.join(".goat2-release/sub").exists());
    assert_eq!(
        std::fs::read_to_string(scene.home.join(".zshrc")).unwrap(),
        "start"
    );
    // Its own files are written, and only in the version it read.
    let written = scene.write("src/sub/new.txt", None).await;
    assert_eq!(written["value"]["path"], "src/sub/new.txt", "{written}");
    let again = scene.write("src/sub/new.txt", None).await;
    assert_eq!(again["error"]["reason"], "changed_on_disk", "{again}");
    let changed = scene.write("src/own.rs", Some(&version)).await;
    assert_eq!(changed["error"]["reason"], "changed_on_disk", "{changed}");
    let written = scene.write("src/own.rs", own.as_str()).await;
    let read = scene.read("src/own.rs").await;
    assert_eq!(read["value"]["contents"], "new");
    assert_eq!(read["value"]["version"], written["value"]["version"]);
    drop(fenced);
    for (path, version) in [
        (".goat2-release/new.txt", None),
        (".zshrc", Some(&*version)),
    ] {
        let written = scene.write(path, version).await;
        assert!(written["error"].is_null(), "{written}");
    }
    scene.host.shutdown().await;
}

/// A data folder, one inside it, a link to that, and the home that holds them. In the home, what is hidden stays hidden.
#[tokio::test]
async fn a_fenced_agent_starts_no_work_in_a_data_folder() {
    let scene = Scene::new().await;
    std::fs::create_dir_all(scene.home.join(".goat2/worktrees/p/w")).unwrap();
    symlink(".goat2-release/docs", scene.home.join("link")).unwrap();
    symlink("src", scene.home.join("to-src")).unwrap();
    let at = |path: &str| scene.home.join(path).display().to_string();
    let hidden = [
        ".goat2",
        ".goat2/threads",
        ".goat2-release",
        ".goat2-release/docs",
        "link",
        ".goat2-release/none",
    ];
    // Only bots make projects.
    let bot = Caller {
        kind: ThreadKind::Bot,
        ..scene.me.clone()
    };
    let fenced = scene.fence(false);
    let cards = scene.host.store().cards().len();
    let args = json!({"title": "Own", "workspaceRoot": at("src"), "clientRequestId": "own"});
    let own = json(scene.mcp().project_create(&bot, arg(args)).await)["value"]["id"].clone();
    assert!(own.is_string(), "{own}");
    for (n, path) in hidden.iter().enumerate() {
        let cwd = at(path);
        refused(
            &scene
                .start(&format!("start-{n}"), json!({"cwd": cwd}))
                .await,
        );
        let args = json!({
            "task": "look", "cwd": cwd, "clientRequestId": format!("task-{n}"),
            "runtimeMode": "full-access",
        });
        refused(&json(scene.mcp().task_create(&scene.me, arg(args)).await));
        let args = json!({
            "message": "look", "title": "Look", "cwd": cwd, "clientRequestId": format!("launch-{n}"),
        });
        refused(&json(scene.mcp().thread_launch(&scene.me, arg(args)).await));
        let args = json!({
            "message": "look", "title": "Look", "cwd": at("src"),
            "workspaceStrategy": {"type": "existing_worktree", "worktreePath": cwd},
            "clientRequestId": format!("worktree-{n}"),
        });
        refused(&json(scene.mcp().thread_launch(&scene.me, arg(args)).await));
        let args = json!({
            "projectId": own, "workspaceRoot": cwd, "clientRequestId": format!("move-{n}"),
        });
        refused(&json(scene.mcp().project_update(&bot, arg(args)).await));
        for create in [false, true] {
            let args = json!({
                "title": "Project", "workspaceRoot": cwd, "createWorkspaceRootIfMissing": create,
                "clientRequestId": format!("project-{n}-{create}"),
            });
            refused(&json(scene.mcp().project_create(&bot, arg(args)).await));
        }
    }
    assert_eq!(scene.host.store().cards().len(), cards);
    assert!(!scene.home.join(".goat2-release/none").exists());

    let file = at(".goat2-release/vault.txt");
    let answer = scene
        .start("attached", json!({"attachments": [file]}))
        .await;
    assert_eq!(answer["error"]["reason"], "vault_fence", "{answer}");

    for (n, (path, real)) in [
        ("", ""),
        (".goat2/worktrees/p/w", ".goat2/worktrees/p/w"),
        ("to-src", "src"),
    ]
    .iter()
    .enumerate()
    {
        let started = scene
            .start(&format!("fine-{n}"), json!({"cwd": at(path)}))
            .await;
        let child = started["value"]["started"]["childThreadId"].as_str();
        let child = ThreadId::from(child.unwrap_or_else(|| panic!("{started}")));
        // Without the link, so that it cannot lead elsewhere later.
        let cwd = scene.host.store().card(&child).unwrap().engine.cwd;
        assert_eq!(Path::new(&cwd), scene.home.join(real));
    }
    drop(fenced);
    let started = scene
        .start("open", json!({"cwd": at("link"), "attachments": [file]}))
        .await;
    let child = started["value"]["started"]["childThreadId"].as_str();
    let child = ThreadId::from(child.unwrap_or_else(|| panic!("{started}")));
    assert_eq!(
        scene.host.store().card(&child).unwrap().engine.cwd,
        at("link")
    );
    let args = json!({"title": "Project", "workspaceRoot": at("link"), "clientRequestId": "open"});
    let made = json(scene.mcp().project_create(&bot, arg(args)).await);
    assert!(made["error"].is_null(), "{made}");
    scene.host.shutdown().await;
}

/// The hidden index knows a file with the canary's name. A list of changes copies the index that git names.
#[tokio::test]
async fn an_index_that_leads_to_a_hidden_one_is_not_copied() {
    use goat2_host_checkpoint::capture::review_snapshots;
    let scene = Scene::new().await;
    let work = scene.home.join("work");
    let hidden = scene.home.join(".goat2-release/repo");
    for (folder, file) in [(&work, "own.txt"), (&hidden, CANARY)] {
        put(&folder.join(file), "text");
        git(folder, &["init", "-q"]);
        git(folder, &["add", "."]);
    }
    let names = |commit: &str| git(&work, &["ls-tree", "--name-only", commit]);
    let own = review_snapshots(&work, false).await.unwrap();
    assert_eq!(names(&own.2), "own.txt\n");
    let index = work.join(".git/index");
    let kept = work.join(".git/kept");
    std::fs::rename(&index, &kept).unwrap();
    // Git needs the file itself to write the tree of the copy.
    git(&work, &["hash-object", "-w", "own.txt"]);
    symlink(hidden.join(".git/index"), &index).unwrap();
    let open = review_snapshots(&work, false).await.unwrap();
    assert_eq!(names(&open.2), format!("{CANARY}\n"));

    let fenced = scene.fence(false);
    let error = review_snapshots(&work, false).await.unwrap_err();
    assert!(error.to_string().contains("Vault fence"), "{error}");
    std::fs::rename(&kept, &index).unwrap();
    let own = review_snapshots(&work, false).await.unwrap();
    assert_eq!(names(&own.2), "own.txt\n");
    drop(fenced);
    scene.host.shutdown().await;
}

/// What `cat` reads, behind the fence or not.
fn cat(fenced: Option<&Fenced>, file: &Path) -> Vec<u8> {
    let child = match fenced {
        Some(fenced) => {
            let command = FencedCommand::new(fenced.request.attempt(), "/bin/cat").args([file]);
            command.spawn_std().unwrap().confirm_blocking().unwrap()
        }
        None => {
            let mut plain = std::process::Command::new("/bin/cat");
            plain.arg(file).stdout(std::process::Stdio::piped());
            goat2_engine_api::spawn_guard::spawn_locked(|| plain.spawn()).unwrap()
        }
    };
    child.wait_with_output().unwrap().stdout
}

/// The real launcher and policy. What the agent cannot read itself, no tool reads for it.
#[tokio::test]
#[ignore = "starts real programs: run cargo build -p goat2-sandbox first"]
async fn the_tools_hide_what_the_real_fence_hides() {
    let scene = Scene::new().await;
    git(&scene.home, &["init", "-q"]);
    let secret = scene.home.join(".goat2-release/vault.txt");
    let own = scene.home.join("src/own.rs");
    let fenced = scene.fence(true);
    assert_eq!(cat(None, &secret), CANARY.as_bytes());
    assert_eq!(cat(Some(&fenced), &secret), b"");
    assert_eq!(cat(Some(&fenced), &own), std::fs::read(&own).unwrap());
    nothing_is_read(&scene).await;
    drop(fenced);
    everything_is_read(&scene).await;
    scene.host.shutdown().await;
}
