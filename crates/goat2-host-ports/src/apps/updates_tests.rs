//! What GOAT says about newer releases, and how often it asks GitHub.

use std::time::Duration;

use super::super::manage::tests::{Rig, SHA_1, folder, program_app};
use super::super::release::tests::{Releases, app, rig};
use super::*;

const OFFICIAL_REPO: &str = "https://github.com/goat-si/goat-canvas";

impl Rig {
    async fn check(&self, body: Value) -> Value {
        self.rpc("check_updates", body).await.unwrap()["updates"].take()
    }

    async fn state(&self) -> String {
        let updates = self.check(json!({"force": true})).await;
        tokio::time::advance(COOLDOWN).await;
        updates[0]["state"].as_str().unwrap().to_owned()
    }

    async fn install_release(&self, repo: &str, tag: &str) {
        let of = json!({"repoUrl": repo, "tag": tag});
        let preview = self.rpc("preview_release", of.clone()).await.unwrap();
        let mut install = of;
        for field in ["assetName", "assetSha256", "bundleId"] {
            install[field] = preview["preview"][field].clone();
        }
        self.rpc("install_release", install).await.unwrap();
    }

    async fn uninstall(&self) {
        let body = json!({"appId": "goat-canvas"});
        self.rpc("uninstall", body).await.unwrap();
    }
}

fn asked(github: &Releases) -> usize {
    std::mem::take(&mut github.asked.lock().unwrap())
}

#[tokio::test(start_paused = true)]
async fn only_a_strictly_higher_stable_version_is_offered_and_a_replaced_file_is_a_warning() {
    let (r, github) = rig();
    github.publish_app("v1.9.0", &app("1.9.0"), "<p>nine</p>");
    r.install_release(OFFICIAL_REPO, "v1.9.0").await;
    assert_eq!(r.state().await, "current");

    github.publish_app("v1.9.0", &app("1.9.0"), "<p>other</p>");
    let replaced = r.check(json!({"force": true})).await;
    assert_eq!(replaced[0]["state"], "digest_changed_warning");
    let file = github.listed.lock().unwrap()[0].0.assets[0].digest.clone();
    let shown = replaced[0]["release"]["assetSha256"].as_str().unwrap();
    assert_eq!(file.unwrap(), format!("sha256:{shown}"));
    tokio::time::advance(COOLDOWN).await;

    // GitHub calls each of them the latest stable release, whatever its tag says.
    for (tag, state) in [
        ("v1.8.9", "current"),
        ("v1.10.0-rc.1", "current"),
        // No preview takes such a tag.
        ("v1.10.0+build.5", "unknown"),
        ("v1.10.0", "available"),
    ] {
        github.publish_app(tag, &app(&tag[1..]), "<p>next</p>");
        github
            .listed
            .lock()
            .unwrap()
            .last_mut()
            .unwrap()
            .0
            .prerelease = false;
        assert_eq!(r.state().await, state, "{tag}");
    }
    let offered = r.check(json!({"appIds": ["goat-canvas", "gone"]})).await;
    let release = &offered[0]["release"];
    assert_eq!(release["tag"], "v1.10.0");
    assert_eq!(release["assetName"], "goat-canvas-v1.10.0.zip");
    assert_eq!(release["commitSha"], SHA_1);
    let gone = json!({"appId": "gone", "state": "unknown", "error": "app_not_found"});
    assert_eq!(offered[1], gone);

    r.uninstall().await;
    r.install_release(OFFICIAL_REPO, "v1.10.0-rc.1").await;
    github.publish_app("v1.11.0-rc.2", &app("1.11.0-rc.2"), "<p>rc</p>");
    github
        .listed
        .lock()
        .unwrap()
        .last_mut()
        .unwrap()
        .0
        .prerelease = false;
    assert_eq!(r.state().await, "available");

    github.publish_app("v1.12.0", &app("1.12.0"), "<p>twelve</p>");
    github.listed.lock().unwrap().last_mut().unwrap().0.assets[0].digest = None;
    let unnamed = r.check(json!({"force": true})).await;
    let why = (&unnamed[0]["state"], &unnamed[0]["error"]);
    assert_eq!(why, (&json!("unknown"), &json!("asset_checksum_missing")));
}

#[tokio::test(start_paused = true)]
async fn what_a_person_chose_or_changed_is_never_offered_an_update() {
    let (r, github) = rig();
    github.publish_app("v2.0.0", &app("2.0.0"), "<p>two</p>");
    let path = folder(&r.dir.path().join("sheets"), &program_app(), "v1");
    r.rpc("install_local", json!({"path": path})).await.unwrap();
    let by_commit = async |repo: &str, sha: &str| {
        let of = json!({"repoUrl": repo, "commitSha": sha});
        r.rpc("install_github", of).await.unwrap();
        r.state().await
    };
    assert_eq!(by_commit(OFFICIAL_REPO, SHA_1).await, CUSTOM);
    r.uninstall().await;
    let former = "9559ecbf28202a21d410ec4f3f15d07d703df015";
    let fork = "https://github.com/somebody/goat-canvas";
    assert_eq!(by_commit(fork, former).await, CUSTOM);
    r.uninstall().await;
    r.install_release(fork, "v2.0.0").await;
    github.publish_app("v3.0.0", &app("3.0.0"), "<p>three</p>");
    assert_eq!(r.state().await, CUSTOM);
    assert_eq!(asked(&github), 0, "nobody asks about them either");

    r.uninstall().await;
    assert_eq!(by_commit(OFFICIAL_REPO, former).await, "available");
    let change = json!({"path": "dist/index.html", "text": "<p>mine</p>"});
    let remix = json!({"appId": "goat-canvas", "files": [change]});
    r.rpc("remix_local", remix).await.unwrap();
    let all = r.check(json!({})).await;
    let state = |at: usize| (all[at]["appId"].clone(), all[at]["state"].clone());
    assert_eq!(state(0), (json!("goat-canvas"), json!("skipped_remix")));
    assert_eq!(state(1), (json!("sheets"), json!(CUSTOM)));
}

#[tokio::test(start_paused = true)]
async fn github_is_asked_once_for_everybody_and_not_before_it_wants_to_be() {
    let (r, github) = rig();
    github.publish_app("v1.0.0", &app("1.0.0"), "<p>one</p>");
    r.install_release(OFFICIAL_REPO, "v1.0.0").await;
    let (quiet, forced) = (json!({}), json!({"force": true}));
    for (after, body, requests) in [
        (Duration::ZERO, &quiet, 1),
        (Duration::ZERO, &forced, 0),
        (COOLDOWN, &quiet, 0),
        (Duration::ZERO, &forced, 1),
        (KEPT_FOR - Duration::from_secs(1), &quiet, 0),
        (Duration::from_secs(1), &quiet, 1),
    ] {
        tokio::time::advance(after).await;
        r.check(body.clone()).await;
        assert_eq!(asked(&github), requests, "{after:?} {body}");
    }
    tokio::time::advance(COOLDOWN).await;
    let both = tokio::join!(r.check(forced.clone()), r.check(forced.clone()));
    assert_eq!(both.0, both.1);
    assert_eq!(asked(&github), 1, "who comes second takes the same answer");

    for pause in [600, 8 * 60 * 60] {
        *github.busy_until_ms.lock().unwrap() = Some(now_ms() + pause * 1_000);
        for (after, state, requests) in [
            (COOLDOWN, "unknown", 1),
            (Duration::from_secs(pause - 5), "unknown", 0),
            (Duration::from_secs(6), "current", 1),
        ] {
            tokio::time::advance(after).await;
            assert_eq!(r.check(forced.clone()).await[0]["state"], state);
            assert_eq!(asked(&github), requests, "{pause} {after:?}");
            if requests == 0 {
                *github.busy_until_ms.lock().unwrap() = None;
            }
        }
    }
    *github.busy_until_ms.lock().unwrap() = Some(now_ms());
    tokio::time::advance(KEPT_FOR).await;
    assert_eq!(
        r.check(quiet.clone()).await[0]["error"],
        "github_rate_limited"
    );
    *github.busy_until_ms.lock().unwrap() = None;
    tokio::time::advance(COOLDOWN).await;
    let back = r.check(quiet).await;
    assert_eq!(
        back[0]["state"], "current",
        "an error is not kept for hours"
    );
}
