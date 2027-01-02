//! The rig of the tests of apps, and what a person does with the code of one.

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::goat_app::GoatAppCaller::{self, LocalAgent};
use goat2_contracts::goat_app::GoatAppSource;
use goat2_engine_api::goat_turn::{RunningGoatTurn, new_goat_turn};
use goat2_host_assets::app_bundle::archive::{names_and_text, repository_zip};
use goat2_host_kit::settings::SettingsStore;
use goat2_host_secrets::vault::items::{ApiKeyPayload, VaultItem, VaultPayload};
use goat2_host_secrets::{ManagedSecretsVault, system_clock};
use goat2_host_store::apps::storage_id;
use goat2_host_store::artifacts::{ArtifactStore, ArtifactStoreConfig};

use super::super::remote::tests::Servers;
use super::super::sidecar::{Sidecar, SidecarError, SidecarSpec, Unpack, Which};
use super::super::webhooks::tests::Wakes;
use super::super::*;

pub(in crate::apps) const SHA_1: &str = "1111111111111111111111111111111111111111";
pub(in crate::apps) const SHA_2: &str = "2222222222222222222222222222222222222222";
/// What the bridge app is given from the Vault.
pub(in crate::apps) const BEARER: &str = "canary-of-the-bridge";
pub(in crate::apps) const KEY: &str = "canary-key-of-the-webhooks";

/// An agent that was let in by the rule for apps without a secret, before the owner bound one.
pub(in crate::apps) const LATE: AppUser = AppUser {
    caller: GoatAppCaller::LocalAgent,
    with_secrets: false,
};

/// A caller that was judged by the rule for apps with a secret.
pub(in crate::apps) fn user(caller: GoatAppCaller) -> AppUser {
    AppUser {
        caller,
        with_secrets: true,
    }
}

/// GitHub with one repository per commit.
pub(in crate::apps) struct Commits(pub(in crate::apps) HashMap<&'static str, Vec<u8>>);

#[async_trait]
impl AppSource for Commits {
    async fn archive(&self, source: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>> {
        let archive = self.0.get(source.commit_sha.as_str()).cloned();
        archive.ok_or_else(|| refusal(ErrorCode::NotFound, "source_not_found", ""))
    }
}

/// Programs that answer with the code they were started with.
#[derive(Default)]
pub(in crate::apps) struct Programs {
    log: Mutex<Vec<String>>,
    pub(in crate::apps) running: Mutex<Vec<SidecarSpec>>,
}

struct Program(Unpack);

#[async_trait]
impl SidecarRunner for Programs {
    async fn open(
        &self,
        spec: SidecarSpec,
        unpack: Unpack,
    ) -> Result<Arc<dyn Sidecar>, SidecarError> {
        let mut log = format!("open {}", spec.command);
        for (name, value) in &spec.env {
            log.push_str(&format!(" {name}={}", value.as_str()));
        }
        self.log.lock().unwrap().push(log);
        self.running.lock().unwrap().push(spec);
        Ok(Arc::new(Program(unpack)))
    }
    async fn stop(&self, app_id: &str) {
        self.log.lock().unwrap().push(format!("stop {app_id}"));
        let mut running = self.running.lock().unwrap();
        running.retain(|spec| spec.app_id != app_id);
    }
    async fn stop_where(&self, ends: Which) {
        let mut running = self.running.lock().unwrap();
        for ended in running.extract_if(.., |spec| ends(spec)) {
            let ended = format!("fence stops {}", ended.app_id);
            self.log.lock().unwrap().push(ended);
        }
    }
    async fn close(&self) {
        self.log.lock().unwrap().push("close".into());
    }
}

#[async_trait]
impl Sidecar for Program {
    async fn call(&self, tool: &str, _args: Value) -> Result<Value, SidecarError> {
        let code = std::fs::read_to_string((self.0)()?.join("server.js"));
        Ok(json!([tool, code.unwrap()]))
    }
}

pub(in crate::apps) fn web_app() -> Value {
    json!({
        "schemaVersion": 1, "id": "goat-canvas", "slug": "goat_canvas", "name": "GOAT Canvas",
        "description": "Design canvas", "level": 1, "runtime": {"entry": "dist/index.html"},
        "ui": {"slots": ["tab"], "defaultSlot": "tab"},
        "permissions": {"storage": true, "bots": true, "externalAcp": true},
        "mcp": {"namespace": "app.goat_canvas", "tools": [
            {"name": "read_layers", "description": "Read the layers", "inputSchema": {"type": "object", "properties": {"frame": {}}}}
        ]}
    })
}

pub(in crate::apps) fn program_app() -> Value {
    json!({
        "schemaVersion": 1, "id": "sheets", "slug": "sheets", "name": "Sheets", "level": 2,
        "runtime": {"sidecar": {"command": "node", "args": ["server.js"]}},
        "ui": {"slots": ["tab"], "defaultSlot": "tab"},
        "mcp": {"namespace": "app.sheets", "tools": [{"name": "sum"}]}
    })
}

pub(in crate::apps) struct Rig {
    pub(in crate::apps) dir: tempfile::TempDir,
    pub(in crate::apps) hub: Arc<AppsHub>,
    pub(in crate::apps) programs: Arc<Programs>,
    pub(in crate::apps) servers: Arc<Servers>,
    pub(in crate::apps) wakes: Arc<Wakes>,
}

pub(in crate::apps) fn rig(commits: &[(&'static str, Value, &str)]) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let commits = commits.iter().map(|(sha, manifest, code)| {
        let manifest = manifest.to_string();
        let files: [(&str, &[u8]); 3] = [
            ("goat-app.json", manifest.as_bytes()),
            ("dist/index.html", b"<p>page</p>"),
            ("server.js", code.as_bytes()),
        ];
        (*sha, repository_zip(sha, &files))
    });
    let source = Arc::new(Commits(commits.collect()));
    let (programs, servers, wakes) = Default::default();
    let artifacts = ArtifactStore::open(ArtifactStoreConfig::new(dir.path(), "host")).unwrap();
    let render = Some(Arc::new(ArtifactRenderService::new(artifacts.0, false)));
    let hub = hub(dir.path(), render, source, &programs, &servers, &wakes);
    Rig {
        dir,
        hub,
        programs,
        servers,
        wakes,
    }
}

/// A hub on `dir`, as a host has it after each start. Only one at a time can own the pages of a folder.
pub(in crate::apps) fn hub(
    dir: &Path,
    render: Option<Arc<ArtifactRenderService>>,
    source: Arc<dyn AppSource>,
    programs: &Arc<Programs>,
    servers: &Arc<Servers>,
    wakes: &Arc<Wakes>,
) -> Arc<AppsHub> {
    let parts = AppParts {
        render,
        sidecars: programs.clone(),
        servers: servers.clone(),
        source,
        vault: AppVault::with_secrets(dir, Arc::new(SettingsStore::open(dir))),
        waker: wakes.clone(),
    };
    let store = AppStore::open(dir, Arc::new(now_ms)).unwrap();
    AppsHub::new(Arc::new(store), parts)
}

impl Rig {
    pub(in crate::apps) async fn rpc(&self, op: &str, body: Value) -> Result<Value, String> {
        self.hub.rpc(op, body).await.map_err(|e| e.reason)
    }

    /// Saves a key for these sites in the Vault, as a window does it, and answers its id.
    pub(in crate::apps) fn secret(&self, name: &str, sites: &[&str], value: &str) -> String {
        let vault = ManagedSecretsVault::open(self.dir.path().join("secrets"), system_clock());
        let key = ApiKeyPayload {
            value: value.into(),
            allowed_hosts: sites.iter().map(|site| (*site).into()).collect(),
        };
        let item = VaultItem {
            name: name.into(),
            domain: None,
            access: None,
            payload: VaultPayload::ApiKey(key),
        };
        let scope = goat2_contracts::SecretScope::Global;
        vault.unwrap().create_item(scope, None, item).unwrap().id
    }

    pub(in crate::apps) async fn install(&self) -> Value {
        let body = json!({"repoUrl": "https://github.com/goat-si/app", "commitSha": SHA_1});
        self.rpc("install_github", body).await.unwrap()["app"].clone()
    }

    pub(in crate::apps) async fn call(
        &self,
        who: GoatAppCaller,
        path: &str,
    ) -> Result<Value, String> {
        let (thread, args) = (Some("thr_1"), json!({}));
        let ready = self.hub.prepare(who, thread, path, &args).await;
        ready.map_err(|e| e.reason)?;
        let done = self.hub.dispatch(user(who), thread, path, args).await;
        done.map(|(v, _)| v["result"].clone()).map_err(|e| e.reason)
    }

    pub(in crate::apps) async fn seen(&self, who: GoatAppCaller, query: &str) -> Value {
        let args = json!({ "query": query });
        let found = (self.hub).dispatch(user(who), Some("thr_1"), "goat_apps.discover", args);
        found.await.unwrap().0["apps"].clone()
    }

    pub(in crate::apps) fn programs(&self) -> Vec<String> {
        std::mem::take(&mut self.programs.log.lock().unwrap())
    }
}

/// What a person keeps in an app never leaves with its code.
#[tokio::test]
async fn publishing_exports_the_code_and_none_of_the_storage() {
    let r = rig(&[(SHA_1, web_app(), "")]);
    r.install().await;
    let id = storage_id("goat-canvas");
    let private = "a private drawing";
    r.hub.store.kv().set(&id, "doc-of-jun", private).unwrap();
    // As a window sends it.
    let publish = json!({"appId": "goat-canvas", "visibility": "private", "confirmCodeOnly": true});
    let ready = r.rpc("publish_prepare", publish);
    let ready = ready.await.unwrap()["publish"].clone();
    assert_eq!(ready["files"], json!(["goat-app.json", "dist/index.html"]));
    // Whoever imports the published code would not get this one.
    let elsewhere = json!([{"path": "other/more.js", "text": "more()"}]);
    let elsewhere = json!({"appId": "goat-canvas", "files": elsewhere});
    let refused = r.rpc("remix_local", elsewhere).await;
    assert_eq!(refused, Err("invalid_app".into()));
    assert_eq!(ready["excludedUserDataKeys"], 1);
    assert_eq!(ready["visibility"], "private");
    let zip = r.hub.export("goat-canvas".into()).await.unwrap();
    let mut exported = names_and_text(&zip);
    exported.sort();
    assert_eq!(exported.len(), 2);
    assert_eq!(
        exported[0],
        ("dist/index.html".into(), "<p>page</p>".into())
    );
    assert!(
        exported
            .iter()
            .all(|(name, text)| !name.contains("doc-of-jun") && !text.contains(private))
    );
}

pub(in crate::apps) fn bridge_app() -> Value {
    json!({
        "schemaVersion": 1, "id": "bridge", "slug": "bridge", "name": "Bridge", "level": 2,
        "runtime": {"remoteMcp": {"url": "https://a.example.com/mcp", "auth": "bearer_secret"}},
        "ui": {"slots": ["sidebar"], "defaultSlot": "sidebar", "sidebar": {"mode": "declarative"}},
        "secrets": [
            {"slot": "token", "target": "remote_mcp_bearer"}, {"slot": "key", "target": "webhook_hmac"}
        ],
        "webhooks": [{"id": "in", "secretSlot": "key"}, {"id": "also", "secretSlot": "key"}],
        "mcp": {"namespace": "app.bridge", "tools": [{"name": "send"}]}
    })
}

impl Rig {
    pub(in crate::apps) async fn set(&self, op: &str, mut body: Value) -> Result<Value, String> {
        body["appId"] = json!("bridge");
        self.rpc(op, body).await.map(|done| done["app"].clone())
    }

    /// The app with both secrets bound, and its webhooks waking the thread and the bot.
    pub(in crate::apps) async fn bridge(&self) {
        let path = folder(&self.dir.path().join("app"), &bridge_app(), "");
        let install = self.rpc("install_local", json!({"path": path}));
        install.await.unwrap();
        for (slot, name, sites, value) in [
            ("token", "TOKEN", &["a.example.com"][..], BEARER),
            ("key", "KEY", &[], KEY),
        ] {
            self.secret(name, sites, value);
            let bind = json!({"slot": slot, "vaultKeyRef": name});
            self.set("bind_secret", bind).await.unwrap();
        }
        for (hook, target) in [
            ("in", json!({"threadId": "thr_1"})),
            ("also", json!({"botId": "bot_1"})),
        ] {
            let bind = json!({"hookId": hook, "target": target});
            self.set("bind_webhook", bind).await.unwrap();
        }
    }

    pub(in crate::apps) fn fence(&self, on: bool) {
        let settings = &self.hub.parts.vault.settings;
        settings.update(|s| s.vault_fence_enabled = on).unwrap();
    }
}

/// Writes a project folder with this manifest and one program file.
pub(in crate::apps) fn folder(dir: &Path, manifest: &Value, code: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("goat-app.json"), manifest.to_string()).unwrap();
    std::fs::write(dir.join("server.js"), code).unwrap();
    dir.display().to_string()
}

/// A folder is installed only as it was previewed. The same folder again is the app's next version, and what a person
/// allowed for the program before does not count for the new one.
#[tokio::test]
async fn a_folder_installs_what_was_previewed_and_updates_itself() {
    let r = rig(&[]);
    let mut events = r.hub.window_events();
    let at = r.dir.path().join("project");
    let turn = RunningGoatTurn::begin();
    let path = folder(&at, &program_app(), turn.id());
    let held = Err("app_holds_goat_turn".to_owned());
    assert_eq!(r.rpc("preview_local", json!({"path": path})).await, held);
    assert_eq!(r.rpc("install_local", json!({"path": path})).await, held);
    folder(&at, &program_app(), "v1");
    let preview = r.rpc("preview_local", json!({"path": path})).await.unwrap();
    assert_eq!(preview["path"], path);
    assert_eq!(preview["bundleBytes"], 2);
    assert_eq!(preview["manifest"]["mcp"]["namespace"], "app.sheets");
    let install = |bundle: &Value| json!({"path": path, "bundleId": bundle});
    folder(&at, &program_app(), "v2");
    let stale = r.rpc("install_local", install(&preview["bundleId"])).await;
    assert_eq!(stale, Err("bundle_changed".into()));

    let preview = r.rpc("preview_local", json!({"path": path})).await.unwrap();
    let installed = r.rpc("install_local", install(&preview["bundleId"])).await;
    let app = installed.unwrap()["app"].clone();
    assert_eq!(app["bundleId"], preview["bundleId"]);
    assert_eq!(app["source"]["kind"], "local_dir");
    let heard = events.try_recv().unwrap();
    assert_eq!(
        json!(heard),
        json!({"type": "goat_apps.changed", "appId": "sheets"})
    );
    let consent = json!({"appId": "sheets", "sidecarConsent": true, "bundleId": app["bundleId"]});
    r.rpc("set_permissions", consent).await.unwrap();
    let sum = || r.call(LocalAgent, "app.sheets.sum");
    assert_eq!(sum().await, Ok(json!(["sum", "v2"])));

    folder(&at, &program_app(), "v3");
    let next = r.rpc("install_local", json!({"path": path})).await.unwrap();
    assert_ne!(next["app"]["bundleId"], app["bundleId"]);
    assert_eq!(sum().await, Err("sidecar_consent_required".into()));
    let by_commit = json!({"appId": "sheets", "commitSha": SHA_1});
    assert_eq!(
        r.rpc("update_sha", by_commit).await,
        Err("invalid_request".into())
    );
    let same_form = new_goat_turn();
    let elsewhere = folder(&r.dir.path().join("copy"), &program_app(), &same_form);
    let taken = r.rpc("install_local", json!({"path": elsewhere})).await;
    assert_eq!(taken, Err("already_installed".into()));

    let remix = async |body: Value| r.rpc("remix_local", body).await;
    assert!(remix(json!({"appId": "sheets"})).await.is_err());
    let mine = remix(json!({"appId": "sheets", "action": "enable"})).await;
    let mine = mine.unwrap()["app"]["remix"].clone();
    assert_eq!(
        (&mine["active"], &mine["modifiedFiles"]),
        (&json!(true), &json!([]))
    );
    r.rpc("install_local", json!({"path": path})).await.unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(turn.id());
    let files = json!([{"path": "server.js", "contentBase64": data}]);
    let with_id = json!({"appId": "sheets", "files": files});
    assert_eq!(remix(with_id).await, held);
    let files = json!([{"path": "server.js", "text": "mine"}]);
    let own = json!({"appId": "sheets", "files": files});
    let own = remix(own).await.unwrap();
    assert_eq!(own["app"]["remix"]["modifiedFiles"], json!(["server.js"]));
    assert_eq!(own["remix"]["modifiedFiles"], json!(["server.js"]));
    let again = r.rpc("install_local", json!({"path": path})).await;
    assert_eq!(again, Err("remix_active".into()));
    let away = json!({"appId": "sheets", "files": [{"path": format!("{}.js", turn.id())}]});
    assert_ne!(remix(away).await, held);
    let reset = remix(json!({"appId": "sheets", "action": "reset"})).await;
    assert_eq!(reset.unwrap()["app"].get("remix"), None);
}
