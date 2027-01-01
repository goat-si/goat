//! Frames of installed apps: storage and the live feed.

use goat2_contracts::goat_app::GoatAppSource;
use goat2_host_store::apps::{AppFile, Remix};
use goat2_host_store::artifacts::ArtifactStoreConfig;

use super::*;

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    apps: Arc<AppStore>,
    pub(super) svc: Arc<ArtifactRenderService>,
}

const PAGE: &str = "<!doctype html><p>canvas</p>";
type Answer = Result<Value, StorageRefusal>;

pub(super) fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::open(ArtifactStoreConfig::new(dir.path(), "host-a"))
        .unwrap()
        .0;
    let apps = Arc::new(AppStore::open(dir.path(), system_clock()).unwrap());
    let manifest = json!({
        "schemaVersion": 1, "id": "canvas", "slug": "canvas", "name": "Canvas", "level": 1,
        "runtime": {"entry": "index.html", "wasm": true},
        "ui": {"slots": ["tab"], "defaultSlot": "tab", "sidebar": {"mode": "micro_frame", "entry": "panel.html", "height": 400}},
        "network": {"allowlist": ["https://api.example.com"]},
        "permissions": {"storage": true, "composerChip": true},
        "mcp": {"namespace": "app.canvas", "tools": [{"name": "read"}]}
    });
    let source = GoatAppSource {
        owner: "goat-si".into(),
        repo: "canvas".into(),
        commit_sha: "a".repeat(40),
    };
    let page = |path: &str, text: &str| AppFile {
        path: path.into(),
        bytes: text.into(),
    };
    let pages = [page("index.html", PAGE), page("panel.html", "<p>panel</p>")];
    apps.install(&manifest.to_string(), &source.into(), &pages)
        .unwrap();
    let svc = Arc::new(ArtifactRenderService::new(store, false));
    svc.set_apps(apps.clone());
    Fixture {
        _dir: dir,
        apps,
        svc,
    }
}

impl Fixture {
    fn open_at(&self, sidebar: bool, thread: Option<&str>) -> AppRender {
        let shell = ArtifactRenderShell {
            kind: ArtifactShellKind::Desktop,
            origin: Some("goat2://app".into()),
        };
        self.svc
            .open_app(
                "canvas",
                &shell,
                sidebar,
                thread.map_or(AppPlace::AppsPage, AppPlace::Thread),
            )
            .unwrap()
    }

    pub(super) fn open_for(&self, thread: Option<&str>) -> AppRender {
        self.open_at(false, thread)
    }

    pub(super) fn open(&self) -> AppRender {
        self.open_for(None)
    }

    fn policy(&self, frame: &AppRender) -> String {
        let mut headers = frame_headers(&FrameAncestor::Origin("goat2://app".into()));
        self.svc.app_policy(token(frame), &mut headers);
        assert!(headers.contains(&("x-dns-prefetch-control", "off".into())));
        let policy = |(name, value)| (name == "content-security-policy").then_some(value);
        headers.into_iter().find_map(policy).unwrap()
    }

    fn call(&self, frame: &AppRender, op: &str, mut body: Value) -> Result<Value, StorageRefusal> {
        body["frameGeneration"] = json!(frame.render.frame_generation);
        self.svc
            .storage(handle(frame), op, body.to_string().as_bytes())
            .map(|answer| answer.value["value"].clone())
    }

    pub(super) async fn events(&self, frame: &AppRender, since: Option<u64>) -> Answer {
        let body = json!({"frameGeneration": frame.render.frame_generation, "since": since});
        self.svc
            .events(handle(frame), body.to_string().as_bytes())
            .await
            .map(|answer| answer.value["value"].clone())
    }
}

fn handle(frame: &AppRender) -> Option<&str> {
    frame.render.bridge_handle.as_deref()
}

fn token(frame: &AppRender) -> &str {
    frame.render.render_url.split('/').nth(4).unwrap()
}

#[test]
fn an_app_frame_keeps_its_own_storage_until_the_app_changes() {
    let f = fixture();
    let (one, two) = (f.open(), f.open());
    assert!(one.composer_chip && one.tools);
    let token = token(&one);
    let (html, _) = f.svc.serve(token, RENDER_SLUG, false).unwrap();
    // The app's page lies whole inside the page that keeps it from going elsewhere.
    let (seal, page) = html.split_once(" srcdoc=\"").unwrap();
    assert!(seal.contains("parent.postMessage(ev.data,\"goat2://app\",ev.ports)"));
    assert!(seal.ends_with("<iframe sandbox=\"allow-scripts allow-forms\""));
    let page = page.strip_suffix("\"></iframe>").unwrap();
    assert!(
        !page.contains('"'),
        "nothing in the page ends its attribute"
    );
    let page = page.replace("&quot;", "\"").replace("&amp;", "&");
    assert!(page.starts_with("<!doctype html>"));
    assert!(page.contains("bridges:[\"storage\",\"composer\",\"tools\",\"input\"]"));
    assert!(page.contains("__goatSandboxEgressLocked"));
    assert!(page.ends_with("<p>canvas</p>"));

    let set = |frame, value: &str, rev: u64, keep: bool| {
        let body = json!({"key": "doc", "value": value, "expectedRev": rev, "keepConflict": keep});
        f.call(frame, "set", body)
    };
    assert_eq!(set(&one, "a", 0, false).unwrap(), json!({"rev": 1}));
    let refused = set(&two, "b", 0, true).unwrap_err();
    assert_eq!((refused.status, refused.code), (409, "conflict"));
    let copy = f.call(&two, "get", json!({"key": refused.conflict_key}));
    assert_eq!(copy.unwrap(), "b", "the page is told where its value is");
    assert_eq!(
        f.call(&two, "getWithRev", json!({"key": "doc"})).unwrap(),
        json!({"value": "a", "rev": 1})
    );
    let copies = f.call(&two, "keys", json!({"prefix": "conflict/doc/"}));
    assert_eq!(copies.unwrap().as_array().unwrap().len(), 1);
    assert_eq!(
        f.svc.store.kv().keys(&one.render.artifact_id).unwrap(),
        [""; 0]
    );

    // Changed code ends the frames of the old code.
    let remix = Remix::from([("index.html".into(), Some(b"<p>mine</p>".to_vec()))]);
    f.apps.remix("canvas", Some(&remix)).unwrap();
    let gone = f.svc.serve(token, RENDER_SLUG, false);
    assert_eq!(gone, Err(RenderError::NotFound));
    f.svc.end_app("canvas");
    assert_eq!(set(&one, "c", 1, false), Err(StorageRefusal::FORBIDDEN));
    assert!(f.svc.state().generations.is_empty());
}

/// The panel shows another page of the app and can do nothing but show it. Its shell reads it as text, without the
/// sealing page, whose child frame the shell's own frame page would remove.
#[test]
fn a_sidebar_panel_has_no_bridge_and_closes_by_its_number() {
    let f = fixture();
    let (page, panel) = (f.open(), f.open_at(true, None));
    assert_eq!(handle(&panel), None);
    assert!(!panel.tools && !panel.composer_chip && !panel.render.capabilities.storage);
    let numbers = [&page, &panel].map(|frame| frame.render.frame_generation);
    assert!(numbers[0] < numbers[1] && numbers[1] < 1 << 53);

    let shell = |origin| f.svc.is_shell_of_app(token(&panel), origin);
    assert!(shell(Some("goat2://app")) && !shell(Some("https://evil.example")) && !shell(None));
    let (text, _) = f.svc.serve(token(&panel), RENDER_SLUG, true).unwrap();
    assert!(text.ends_with("<p>panel</p>") && !text.contains("<iframe"));
    assert!(text.contains("__goatSandboxEgressLocked") && !text.contains("goat.bridge.hello"));
    let (text, _) = f.svc.serve(token(&page), RENDER_SLUG, true).unwrap();
    assert!(text.contains("var shell=\"goat2://app\"") && !text.contains("<iframe"));

    let close = |app: &str, frame: &AppRender| {
        f.svc.close_app_frame(app, frame.render.frame_generation);
        let open = [&page, &panel].map(|f_| f.svc.serve(token(f_), RENDER_SLUG, false).is_ok());
        (open[0], open[1])
    };
    assert_eq!(close("other", &panel), (true, true));
    assert_eq!(close("canvas", &panel), (true, false));
    f.svc.close_app_frame("canvas", u64::MAX);
    assert!(f.call(&page, "keys", json!({})).is_ok());
    assert_eq!(close("canvas", &page), (false, false));
    let refused = f.call(&page, "keys", json!({}));
    assert_eq!(refused, Err(StorageRefusal::FORBIDDEN));
}

/// Only the owner opens a page to the network, only to the named origins, and the page itself goes nowhere.
#[test]
fn an_allowed_origin_widens_connect_src_and_nothing_else() {
    let f = fixture();
    let before = f.open();
    let closed = f.policy(&before);
    assert!(closed.contains("; connect-src blob: data:; "), "{closed}");
    let allow = |app: &mut goat2_host_store::apps::AppRecord| {
        app.permissions.network = true;
        Ok(())
    };
    f.apps.configure("canvas", allow).unwrap();
    let page = |frame| f.svc.serve(token(frame), RENDER_SLUG, true).unwrap().0;
    // Its window was told that it reaches nothing.
    assert_eq!(f.policy(&before), closed);
    assert!(!page(&before).contains("https://api.example.com"));
    let frame = f.open();
    let open = f.policy(&frame);
    let widened = "connect-src https://api.example.com blob: data:";
    assert_eq!(open, closed.replace("connect-src blob: data:", widened));
    assert!(open.contains("; frame-src 'none'; ") && open.contains("; form-action 'none'; "));
    let html = page(&frame);
    let own_fetch = html.find("origins=[\"https://api.example.com\"]").unwrap();
    assert!(own_fetch < html.find("__goatSandboxEgressLocked").unwrap());
}

#[tokio::test]
async fn the_feed_names_who_changed_a_key() {
    let f = fixture();
    let (one, two) = (f.open(), f.open());
    let start = f.events(&one, None).await.unwrap()["seq"].as_u64();
    let waiting = f.events(&one, start);
    let writes = async {
        tokio::task::yield_now().await;
        f.call(&two, "set", json!({"key": "doc", "value": "x"}))
            .unwrap();
    };
    let (news, ()) = tokio::join!(waiting, writes);
    let news = news.unwrap();
    assert_eq!(
        news["events"],
        json!([{"type": "kv_changed", "appId": "canvas", "key": "doc", "rev": 1, "op": "set", "source": "frame"}])
    );
    f.call(&one, "delete", json!({"key": "doc", "expectedRev": 1}))
        .unwrap();
    let news = f.events(&one, news["seq"].as_u64()).await.unwrap();
    assert_eq!(news["events"][0]["op"], "delete");
    assert_eq!(news["events"][0]["source"], "self");
    assert_eq!(f.events(&one, Some(99)).await.unwrap()["reset"], true);
}
