// discipline-allow: test-bloat-ratio covers manage.rs and source.rs too, and releases that change after a preview need a source of their own
//! Apps from the files of GitHub releases.

use async_trait::async_trait;
use goat2_contracts::goat_app::GoatAppSource;
use goat2_host_assets::app_bundle::archive::{release_zip, repository_zip};
use goat2_host_forge::host::{GitHubRelease, GitHubReleaseAsset};
use goat2_host_kit::primitives::sha256_hex;
use goat2_host_store::apps::storage_id;

use super::super::manage::tests::{Rig, SHA_1, SHA_2, folder, hub, web_app};
use super::super::source::{AppRelease, AppSource, LatestRelease, NoLatest};
use super::super::*;

const REPO: &str = "https://github.com/goat-si/canvas";
const ZIP: &str = "goat-canvas-v1.1.0.zip";

/// The bytes of each file of a release.
type Files = HashMap<String, Vec<u8>>;

/// GitHub with the releases of one repository, which an author can change at any time.
#[derive(Default)]
pub(in crate::apps) struct Releases {
    /// The newest one is the last.
    pub listed: Mutex<Vec<(GitHubRelease, Files)>>,
    downloads: Mutex<Vec<String>>,
    /// How often somebody asked for the latest one, and since when GitHub answers nobody until which time.
    pub asked: Mutex<usize>,
    pub busy_until_ms: Mutex<Option<u64>>,
}

#[async_trait]
impl AppSource for Releases {
    async fn archive(&self, source: &GoatAppSource) -> Result<Vec<u8>, Box<SurfaceError>> {
        let manifest = app("1.0.0").to_string();
        let files: [(&str, &[u8]); 2] = [
            ("goat-app.json", manifest.as_bytes()),
            ("dist/index.html", b"<p>by commit</p>"),
        ];
        Ok(repository_zip(&source.commit_sha, &files))
    }

    async fn release(
        &self,
        owner: &str,
        repo: &str,
        tag: Option<&str>,
    ) -> Result<AppRelease, Box<SurfaceError>> {
        let listed = self.listed.lock().unwrap();
        let mut newest = listed.iter().rev().map(|(release, _)| release);
        let found = newest.find(|release| match tag {
            Some(tag) => release.tag_name == tag,
            None => !release.prerelease,
        });
        let listed = found.cloned();
        let listed = listed.ok_or_else(|| refusal(ErrorCode::NotFound, "release_not_found", ""))?;
        Ok(AppRelease {
            owner: owner.into(),
            repo: repo.into(),
            listed,
            is_private: false,
        })
    }

    async fn release_asset(
        &self,
        release: &AppRelease,
        asset: &GitHubReleaseAsset,
        max_bytes: usize,
    ) -> Result<Vec<u8>, Box<SurfaceError>> {
        self.downloads.lock().unwrap().push(asset.name.clone());
        let listed = self.listed.lock().unwrap();
        let mut releases = listed.iter();
        let found = releases.find(|(found, _)| found.tag_name == release.listed.tag_name);
        let bytes = found.unwrap().1[&asset.name].clone();
        assert!(bytes.len() <= max_bytes);
        Ok(bytes)
    }

    async fn latest(&self, owner: &str, repo: &str) -> Result<LatestRelease, NoLatest> {
        *self.asked.lock().unwrap() += 1;
        tokio::task::yield_now().await;
        if let Some(until) = *self.busy_until_ms.lock().unwrap() {
            return Err(NoLatest {
                refusal: refusal(ErrorCode::Unavailable, "github_rate_limited", ""),
                retry_at_ms: Some(until),
            });
        }
        let found = self.release(owner, repo, None).await?;
        Ok(LatestRelease {
            tag: found.listed.tag_name,
            assets: found.listed.assets,
            commit_sha: Some(found.listed.target_commitish),
            ..LatestRelease::default()
        })
    }
}

impl Releases {
    /// Publishes a release with these files. With digests: GitHub shows the SHA-256 of each.
    fn publish(&self, tag: &str, files: &[(&str, &[u8])], with_digests: bool) {
        let assets = files.iter().zip(1..).map(|((name, bytes), id)| {
            let digest = with_digests.then(|| format!("sha256:{}", sha256_hex(bytes)));
            let name = (*name).into();
            GitHubReleaseAsset { id, name, digest }
        });
        let release = GitHubRelease {
            tag_name: tag.into(),
            target_commitish: SHA_1.into(),
            draft: false,
            prerelease: tag.contains('-'),
            published_at: None,
            assets: assets.collect(),
        };
        let files = files
            .iter()
            .map(|(name, bytes)| ((*name).into(), bytes.to_vec()));
        let mut listed = self.listed.lock().unwrap();
        listed.retain(|(old, _)| old.tag_name != tag);
        listed.push((release, files.collect()));
    }

    /// A release with one app file, named the default way, and its digest.
    pub fn publish_app(&self, tag: &str, manifest: &Value, page: &str) {
        let name = format!("{}-{tag}.zip", manifest["id"].as_str().unwrap());
        self.publish(tag, &[(&name, &zip(manifest, page))], true);
    }

    fn downloads(&self) -> Vec<String> {
        std::mem::take(&mut self.downloads.lock().unwrap())
    }
}

pub(in crate::apps) fn app(version: &str) -> Value {
    let mut app = web_app();
    app["version"] = json!(version);
    app
}

fn zip(manifest: &Value, page: &str) -> Vec<u8> {
    let manifest = manifest.to_string();
    release_zip(&[
        ("goat-app.json", manifest.as_bytes()),
        ("dist/index.html", page.as_bytes()),
    ])
}

pub(in crate::apps) fn rig() -> (Rig, Arc<Releases>) {
    let dir = tempfile::tempdir().unwrap();
    let source = Arc::new(Releases::default());
    let (programs, servers, wakes) = Default::default();
    let hub = hub(
        dir.path(),
        None,
        source.clone(),
        &programs,
        &servers,
        &wakes,
    );
    let rig = Rig {
        dir,
        hub,
        programs,
        servers,
        wakes,
    };
    (rig, source)
}

impl Rig {
    async fn preview(&self, tag: Option<&str>) -> Value {
        let mut body = json!({"repoUrl": REPO});
        if let Some(tag) = tag {
            body["tag"] = json!(tag);
        }
        self.rpc("preview_release", body).await.unwrap()["preview"].take()
    }

    async fn installed(&self) -> Value {
        let app = self.rpc("get", json!({"appId": "goat-canvas"})).await;
        app.unwrap()["app"].take()
    }
}

/// The arguments that say: exactly what this preview showed.
fn exactly(preview: &Value, mut with: Value) -> Value {
    with["tag"] = preview["releaseTag"].clone();
    for field in ["assetName", "assetSha256", "bundleId"] {
        with[field] = preview[field].clone();
    }
    with
}

fn install_of(preview: &Value) -> Value {
    exactly(preview, json!({"repoUrl": REPO}))
}

fn update_to(preview: &Value) -> Value {
    exactly(preview, json!({"appId": "goat-canvas"}))
}

#[tokio::test]
async fn a_release_installs_only_as_it_was_previewed() {
    let (r, github) = rig();
    github.publish_app("v1.1.0", &app("1.1.0"), "<p>one</p>");
    github.publish_app("v1.2.0-beta.1", &app("1.2.0-beta.1"), "<p>beta</p>");
    let preview = r.preview(None).await;
    assert_eq!(preview["source"]["kind"], "github_release");
    assert_eq!(preview["releaseTag"], "v1.1.0");
    assert_eq!(preview["assetName"], ZIP);
    assert_eq!(preview["commitSha"], SHA_1);
    assert_eq!(preview["files"], json!(["dist/index.html"]));
    assert_eq!(preview.get("updateDiff"), None);
    let beta = r.preview(Some("v1.2.0-beta.1")).await;
    assert_eq!(beta["manifest"]["version"], "1.2.0-beta.1");

    for needed in ["assetSha256", "bundleId", "tag", "assetName"] {
        let mut without = install_of(&preview);
        without.as_object_mut().unwrap().remove(needed);
        let refused = r.rpc("install_release", without).await;
        assert_eq!(refused, Err("invalid_request".into()), "{needed}");
    }
    github.downloads();
    for (field, other, reason) in [
        ("assetSha256", "0".repeat(64), "asset_digest_mismatch"),
        ("bundleId", "0".repeat(64), "bundle_changed"),
    ] {
        let mut install = install_of(&preview);
        install[field] = json!(other);
        let refused = r.rpc("install_release", install).await;
        assert_eq!(refused, Err(reason.into()));
    }
    assert_eq!(
        github.downloads(),
        [ZIP],
        "another digest downloads nothing"
    );

    // The author replaces the file, and then hides it behind the digest of the old one.
    github.publish_app("v1.1.0", &app("1.1.0"), "<p>other</p>");
    let refused = r.rpc("install_release", install_of(&preview)).await;
    assert_eq!(refused, Err("asset_digest_mismatch".into()));
    let digest = format!("sha256:{}", preview["assetSha256"].as_str().unwrap());
    github.listed.lock().unwrap()[1].0.assets[0].digest = Some(digest);
    let refused = r.rpc("install_release", install_of(&preview)).await;
    assert_eq!(refused, Err("asset_digest_mismatch".into()));
    assert_eq!(r.rpc("list", json!({})).await.unwrap()["apps"], json!([]));

    github.publish_app("v1.1.0", &app("1.1.0"), "<p>one</p>");
    let installed = r
        .rpc("install_release", install_of(&preview))
        .await
        .unwrap();
    assert_eq!(installed["app"]["source"], preview["source"]);
    assert_eq!(installed["app"]["bundleId"], preview["bundleId"]);
    let again = r.rpc("install_release", install_of(&preview)).await;
    assert_eq!(again, Err("already_installed".into()));
}

#[tokio::test]
async fn a_release_file_needs_one_undisputed_checksum_before_it_is_read() {
    let (r, github) = rig();
    let app = zip(&app("1.1.0"), "<p>one</p>");
    let good = format!("{}  {ZIP}\n", sha256_hex(&app));
    let bad = format!("{}  {ZIP}\n", "0".repeat(64));
    let preview = async |sums: Option<&str>, with_digests: bool| {
        let mut files = vec![(ZIP, app.as_slice())];
        files.extend(sums.map(|sums| ("SHA256SUMS", sums.as_bytes())));
        github.publish("v1.1.0", &files, with_digests);
        github.downloads();
        let done = r.rpc("preview_release", json!({"repoUrl": REPO})).await;
        let downloads = github.downloads();
        (done.map(drop), downloads.contains(&ZIP.to_owned()))
    };
    for (sums, with_digests) in [
        (Some(good.as_str()), false),
        (None, true),
        (Some(&good), true),
    ] {
        assert_eq!(preview(sums, with_digests).await, (Ok(()), true));
    }
    for (sums, with_digests, reason) in [
        (None, false, "asset_checksum_missing"),
        (Some("0  other.zip\n"), true, "asset_checksum_missing"),
        (Some(bad.as_str()), true, "asset_checksums_disagree"),
    ] {
        let refused = (Err(reason.to_owned()), false);
        assert_eq!(preview(sums, with_digests).await, refused);
    }
    let wrong = (Err("asset_digest_mismatch".into()), true);
    assert_eq!(preview(Some(&bad), false).await, wrong);
}

#[tokio::test]
async fn the_file_of_a_release_is_the_named_one_or_the_only_app_in_it() {
    let (r, github) = rig();
    let app = zip(&app("1.1.0"), "<p>one</p>");
    let preview = async |names: &[&str], asset: Option<&str>, tag: &str| {
        let files: Vec<_> = names.iter().map(|name| (*name, app.as_slice())).collect();
        github.publish("v1.1.0", &files, true);
        let mut body = json!({"repoUrl": REPO, "tag": tag});
        if let Some(asset) = asset {
            body["assetName"] = json!(asset);
        }
        let done = r.rpc("preview_release", body).await?;
        Ok::<_, String>(done["preview"]["assetName"].clone())
    };
    let (two, tag) = ([ZIP, "other-v1.1.0.zip"], "v1.1.0");
    assert_eq!(
        preview(&[ZIP, "notes.zip"], None, tag).await,
        Ok(json!(ZIP))
    );
    assert_eq!(preview(&two, Some(two[1]), tag).await, Ok(json!(two[1])));
    for (names, asset, tag, reason) in [
        (&two[..], None, tag, "invalid_request"),
        (&[], None, tag, "invalid_request"),
        (&two[1..], None, tag, "invalid_request"),
        (&two, Some("none.zip"), tag, "release_not_found"),
        (&two, Some("../x.zip"), tag, "invalid_request"),
        (&two, None, "main", "invalid_request"),
        (&two, None, "v9.9.9", "release_not_found"),
    ] {
        assert_eq!(preview(names, asset, tag).await, Err(reason.into()));
    }
}

/// A commit and a release of one repository follow each other. A refused update leaves the app as it was.
#[tokio::test]
async fn an_update_is_newer_unchanged_here_and_of_the_same_app() {
    let (r, github) = rig();
    let by_commit = json!({"repoUrl": REPO, "commitSha": SHA_1});
    r.rpc("install_github", by_commit).await.unwrap();
    let (kv, stored) = (r.hub.store.kv(), storage_id("goat-canvas"));
    kv.set(&stored, "doc", "a drawing").unwrap();
    let mut wider = app("1.10.0");
    wider["permissions"]["composerChip"] = json!(true);
    wider["mcp"]["tools"][0]["description"] = json!("Read them all");
    let tools = wider["mcp"]["tools"].as_array_mut().unwrap();
    tools.push(json!({"name": "wipe"}));
    github.publish_app("v1.10.0", &wider, "<p>ten</p>");
    let mut preview = r.preview(Some("v1.10.0")).await;
    let before = r.installed().await;
    let diff = preview["updateDiff"].as_object_mut().unwrap();
    let diff_id = diff.remove("id").unwrap();
    assert_eq!(
        preview["updateDiff"],
        json!({
            "fromVersion": "1.0.0", "toVersion": "1.10.0", "fromBundleId": before["bundleId"],
            "fromSource": before["source"],
            "isDowngrade": false, "hasOwnChanges": false,
            "addedFiles": [], "changedFiles": ["dist/index.html"], "removedFiles": [],
            "addedTools": ["wipe"], "changedTools": ["read_layers"], "removedTools": [],
            "addedPermissions": ["composerChip"],
            "addedNetworkOrigins": [], "sidecarChanged": false,
            "revokesOwnerAgents": true, "pausedGrants": ["localAgent", "bots"],
        })
    );

    // Another window chooses another commit with the same files after the preview.
    let pin = async |sha: &str| {
        let body = json!({"appId": "goat-canvas", "commitSha": sha});
        r.rpc("update_sha", body).await.unwrap()
    };
    let pinned = pin(SHA_2).await;
    assert_eq!(pinned["app"]["bundleId"], before["bundleId"]);
    let mut offered = update_to(&preview);
    offered["updateDiffId"] = diff_id.clone();
    let refused = r.rpc("update_release", offered).await;
    assert_eq!(refused, Err("app_changed".into()));
    pin(SHA_1).await;

    // The person allows more after the preview, which did not say that the update takes it away again.
    let allow = json!({"appId": "goat-canvas", "permissions": {"externalAcp": true}});
    r.rpc("set_permissions", allow).await.unwrap();
    let mut stale = update_to(&preview);
    stale["updateDiffId"] = diff_id;
    let refused = r.rpc("update_release", stale.clone()).await;
    assert_eq!(refused, Err("app_changed".into()));
    let now = r.preview(Some("v1.10.0")).await["updateDiff"].take();
    assert_eq!(
        now["pausedGrants"],
        json!(["localAgent", "bots", "externalAcp"])
    );

    let remix = async |change: Value| {
        let mut body = json!({"appId": "goat-canvas"});
        body.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        r.rpc("remix_local", body).await.unwrap();
    };
    remix(json!({"files": [{"path": "dist/index.html", "text": "<p>mine</p>"}]})).await;
    let mine = r.installed().await;
    let refused = r.rpc("update_release", update_to(&preview)).await;
    assert_eq!(refused, Err("remix_active".into()));
    assert_eq!(r.installed().await, mine);
    remix(json!({"action": "reset"})).await;
    stale["updateDiffId"] = now["id"].clone();
    let updated = r.rpc("update_release", stale).await.unwrap();
    assert_eq!(updated["app"]["source"], preview["source"]);
    assert_eq!(updated["app"]["permissions"]["localAgent"], false);
    assert_eq!(kv.get(&stored, "doc").unwrap().unwrap(), "a drawing");
    assert_eq!(
        updated["app"]["notGranted"],
        json!(["composerChip", "localAgent", "bots", "externalAcp"])
    );
    let revision = &updated["app"]["revision"];
    let same = r.rpc("update_release", update_to(&preview)).await.unwrap();
    assert_eq!(
        &same["app"]["revision"], revision,
        "the same release changes nothing"
    );

    let mut renamed = app("2.0.0");
    renamed["slug"] = json!("canvas");
    renamed["mcp"]["namespace"] = json!("app.canvas");
    let mut another = app("2.1.0");
    another["id"] = json!("another");
    for (tag, manifest, reason) in [
        ("v1.9.0", app("1.9.0"), "version_downgrade"),
        ("v1.10.0-rc.1", app("1.10.0-rc.1"), "version_downgrade"),
        ("v1.11.0-01", app("1.11.0-01"), "version_downgrade"),
        ("v2.0.0", renamed, "invalid_request"),
        ("v2.1.0", another, "invalid_request"),
    ] {
        github.publish_app(tag, &manifest, "<p>refused</p>");
        let preview = r.preview(Some(tag)).await;
        let refused = r.rpc("update_release", update_to(&preview)).await;
        assert_eq!(refused, Err(reason.into()), "{tag}");
        assert_eq!(r.installed().await, updated["app"], "{tag}");
    }
    let older = r.preview(Some("v1.9.0")).await;
    assert_eq!(older["updateDiff"]["isDowngrade"], true);
    let mut allowed = update_to(&older);
    allowed["allowDowngrade"] = json!(true);
    let done = r.rpc("update_release", allowed).await.unwrap();
    assert_eq!(done["app"]["manifest"]["version"], "1.9.0");
    let by_commit = json!({"appId": "goat-canvas", "commitSha": SHA_1});
    let back = r.rpc("update_sha", by_commit).await.unwrap();
    assert_eq!(back["app"]["source"]["kind"], "github");

    let path = folder(&r.dir.path().join("sheets"), &program(), "v1");
    r.rpc("install_local", json!({"path": path})).await.unwrap();
    let mut of_folder = update_to(&older);
    of_folder["appId"] = json!("sheets");
    let refused = r.rpc("update_release", of_folder).await;
    assert_eq!(refused, Err("invalid_request".into()));
}

/// A window leads the person to the releases then.
#[tokio::test]
async fn a_commit_without_the_built_page_says_so() {
    let mut unbuilt = app("1.0.0");
    unbuilt["runtime"]["entry"] = json!("build/index.html");
    let r = super::super::manage::tests::rig(&[(SHA_1, unbuilt, "")]);
    let preview = r.rpc(
        "preview_github",
        json!({"repoUrl": REPO, "commitSha": SHA_1}),
    );
    assert_eq!(preview.await, Err("app_page_missing".into()));
}

/// An update that reaches somewhere new, or runs another program, says so, and which grants stop with it.
#[tokio::test]
async fn a_folder_says_what_its_next_version_reaches_and_runs() {
    let (r, _) = rig();
    let at = r.dir.path().join("sheets");
    let path = folder(&at, &program(), "v1");
    let preview = async || r.rpc("preview_local", json!({"path": path})).await.unwrap();
    let first = preview().await;
    assert_eq!(first.get("updateDiff"), None);
    assert_eq!(first["isNew"], true);
    let install = json!({"path": path, "bundleId": first["bundleId"]});
    r.rpc("install_local", install).await.unwrap();
    let consent = json!({"appId": "sheets", "sidecarConsent": true, "bundleId": first["bundleId"]});
    r.rpc("set_permissions", consent).await.unwrap();
    let mut same = preview().await;
    assert_eq!(same.get("isNew"), None);
    let same = same["updateDiff"].take();
    assert_eq!(
        (&same["sidecarChanged"], &same["pausedGrants"]),
        (&json!(false), &json!([]))
    );

    let mut wider = program();
    wider["network"] = json!({"allowlist": ["https://api.example.com"]});
    folder(&at, &wider, "v2");
    let next = preview().await;
    let diff = &next["updateDiff"];
    assert_eq!(
        diff["addedNetworkOrigins"],
        json!(["https://api.example.com"])
    );
    assert_eq!(diff["sidecarChanged"], true);
    assert_eq!(diff["pausedGrants"], json!(["sidecar"]));
    assert_eq!(diff["revokesOwnerAgents"], false);
    let mut install =
        json!({"path": path, "bundleId": next["bundleId"], "updateDiffId": same["id"]});
    let refused = r.rpc("install_local", install.clone()).await;
    assert_eq!(refused, Err("app_changed".into()));
    install["updateDiffId"] = diff["id"].clone();
    let installed = r.rpc("install_local", install.clone()).await.unwrap();
    assert_eq!(installed["app"]["bundleId"], next["bundleId"]);
    // The version whose program was allowed comes back without that.
    folder(&at, &program(), "v1");
    let back = json!({"path": path, "bundleId": first["bundleId"]});
    let back = r.rpc("install_local", back).await.unwrap();
    assert_eq!(back["app"]["sidecarConsentAccepted"], false);
    folder(&at, &wider, "v2");
    let again = json!({"path": path, "bundleId": next["bundleId"]});
    r.rpc("install_local", again).await.unwrap();

    // Another window removes the app, or installs another version of it, after the preview.
    let gone = json!({"appId": "sheets"});
    r.rpc("uninstall", gone).await.unwrap();
    let refused = r.rpc("install_local", install).await;
    assert_eq!(refused, Err("app_changed".into()));
    let new = json!({"path": path, "bundleId": next["bundleId"], "isNew": true});
    r.rpc("install_local", new).await.unwrap();
    folder(&at, &wider, "v3");
    let third = preview().await["bundleId"].take();
    let new = json!({"path": path, "bundleId": third, "isNew": true});
    let refused = r.rpc("install_local", new).await;
    assert_eq!(refused, Err("app_changed".into()));
}

fn program() -> Value {
    super::super::manage::tests::program_app()
}

/// Pages and programs of the app go on while a release is downloaded and checked.
#[tokio::test]
async fn an_update_is_ready_before_it_takes_the_app() {
    let (r, github) = rig();
    github.publish_app("v1.1.0", &app("1.1.0"), "<p>one</p>");
    let first = r.preview(None).await;
    r.rpc("install_release", install_of(&first)).await.unwrap();
    github.publish_app("v1.2.0", &app("1.2.0"), "<p>two</p>");
    let next = r.preview(None).await;
    github.downloads();

    let in_use = r.hub.lock("goat-canvas").read_owned().await;
    let mut other_code = update_to(&next);
    other_code["bundleId"] = first["bundleId"].clone();
    let refused = r.rpc("update_release", other_code);
    let refused = tokio::time::timeout(std::time::Duration::from_secs(20), refused).await;
    assert_eq!(
        refused.expect("no wait for the app"),
        Err("bundle_changed".into())
    );
    assert_eq!(github.downloads(), ["goat-canvas-v1.2.0.zip"]);
    drop(in_use);
    let updated = r.rpc("update_release", update_to(&next)).await.unwrap();
    assert_eq!(updated["app"]["manifest"]["version"], "1.2.0");
}

/// What an agent's owner agrees to names the file, its digest and the code.
#[tokio::test]
async fn the_question_names_exactly_what_comes_in() {
    let (r, github) = rig();
    github.publish_app("v1.1.0", &app("1.1.0"), "<p>one</p>");
    let preview = r.preview(None).await;
    let describe = async |action: &str, args: Value| {
        let (action, client_request_id) = (action.into(), "key".into());
        let mut call = crate::mcp::goat_apps::ManageArgs {
            action,
            args,
            client_request_id,
        };
        r.hub.describe(&mut call).await.map_err(|e| e.reason)
    };
    let look = describe("preview_release", json!({"repoUrl": REPO})).await;
    assert_eq!(look, Ok(None));
    let install = describe("install_release", install_of(&preview)).await;
    r.rpc("install_release", install_of(&preview))
        .await
        .unwrap();
    let update = describe("update_release", update_to(&preview)).await;
    for question in [install, update] {
        let question = question.unwrap().unwrap();
        assert!(question.contains("goat-si/canvas") && !question.contains("older"));
        for field in ["releaseTag", "assetName", "assetSha256", "bundleId"] {
            assert!(
                question.contains(preview[field].as_str().unwrap()),
                "{question}"
            );
        }
    }
    let mut odd = install_of(&preview);
    odd["tag"] = json!("main");
    let refused = describe("install_release", odd).await;
    assert_eq!(refused, Err("invalid_request".into()));
}
