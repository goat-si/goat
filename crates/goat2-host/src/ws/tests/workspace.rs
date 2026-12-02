use super::*;

/// Lane P3-F, final review probe on 7f53ed3: an open folder reached through a symbolic link that is
/// pointed elsewhere is watched at its new target.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_retargeted_folder_link() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link"]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["", "link"]));
    std::fs::remove_file(root.join("link")).unwrap();
    std::os::unix::fs::symlink(root.join("b"), root.join("link")).unwrap();
    // A re-resolve can land while the link is missing (a "not watched" frame) before the new one.
    let rearmed = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!(["link"])
    })
    .await;
    assert_eq!(
        rearmed["directories"],
        json!(["link"]),
        "watched again at its new target"
    );
    std::fs::write(root.join("b/new.rs"), "x").unwrap();
    // The root's own (late) event for the new link can share the frame: ["", "link"].
    read_ws_until(&mut ws, |f| names_link(f, "workspace_changed")).await;
}

/// A frame of `kind` naming the open folder "link" (other folders may share it).
#[cfg(target_os = "linux")]
fn names_link(frame: &Value, kind: &str) -> bool {
    frame["type"] == kind
        && frame["directories"]
            .as_array()
            .is_some_and(|dirs| dirs.contains(&json!("link")))
}

/// The workspace tests share the process's files service and count its watches.
pub(super) static WORKSPACE_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Final review on 892d781: a spelling new to the set, for a folder already watched under another
/// one, is still reported as watched, so the client reads it under that name.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_reports_a_new_spelling_of_a_watched_folder() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","src"]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","src","src/"]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["src/"]), "{watching}");
}

/// Final reviews on 1125d60, 01a614c and a13fa2c: a folder asked for as "link/" (and again as a
/// detour out of the workspace and back) is stored as "link"; the retry tick (running here because
/// the folder is a link) must not report the healthy watch as failed, and every frame names the
/// folder as the client asked for it, under each spelling.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_keeps_a_folder_asked_for_under_another_spelling() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("plain")).unwrap();
    std::os::unix::fs::symlink(root.join("plain"), root.join("link")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let detour = format!("../{}/link", root.file_name().unwrap().to_str().unwrap());
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link/",detour]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert!(watching.get("failed").is_none(), "{watching}");
    let mut named: Vec<String> = serde_json::from_value(watching["directories"].clone()).unwrap();
    named.sort();
    let mut expected = vec![String::new(), "link/".to_owned(), detour.clone()];
    expected.sort();
    assert_eq!(named, expected, "watched under the names asked for");
    // Several retry ticks (LOST_RETRY is 200 ms under test).
    let end = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Ok(Some(msg)) = tokio::time::timeout_at(end, ws.next()).await {
        let frame: Value = serde_json::from_str(msg.unwrap().to_text().unwrap()).unwrap();
        assert!(
            frame.get("failed").is_none(),
            "a healthy folder reported failed: {frame}"
        );
    }
    std::fs::write(root.join("plain/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    let dirs = changed["directories"].as_array().unwrap();
    assert!(
        dirs.contains(&json!("link/"))
            && dirs.contains(&json!(detour))
            && !dirs.contains(&json!("link")),
        "{changed}"
    );
}

/// Lane P3-F, final review probe on 7e3b065: an open folder link whose target goes through a second link
/// in an unopened folder; retargeting that second link moves the watch.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_chained_folder_link() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::create_dir_all(root.join("hidden")).unwrap();
    std::os::unix::fs::symlink(root.join("a"), root.join("hidden/inner")).unwrap();
    std::os::unix::fs::symlink(root.join("hidden/inner"), root.join("link")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","link"]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::remove_file(root.join("hidden/inner")).unwrap();
    std::os::unix::fs::symlink(root.join("b"), root.join("hidden/inner")).unwrap();
    let moved = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!(["link"])
    })
    .await;
    assert!(moved.get("failed").is_none(), "{moved}");
    std::fs::write(root.join("b/new.rs"), "x").unwrap();
    read_ws_until(&mut ws, |f| names_link(f, "workspace_changed")).await;
}

/// Lane P3-F, final review probe on 62103b2: the workspace moved away by a rename of an unwatched folder
/// above it and gone for a while: the tab is warned, then the workspace is watched again when it is back.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_warns_while_the_root_is_gone_and_recovers() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let cwd = base.join("top/ws").to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::rename(base.join("top"), base.join("away")).unwrap();
    let warned = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["failed"] == json!([""])
    })
    .await;
    assert_eq!(warned["directories"], json!([]));
    std::fs::create_dir_all(base.join("top/ws")).unwrap();
    let back = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f.get("failed").is_none()
    })
    .await;
    assert!(back["directories"].as_array().is_some(), "{back}");
    std::fs::write(base.join("top/ws/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_changed" && f["directories"] == json!([""])
    })
    .await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F, final review probe on a5123e6: the workspace's link removed for longer than a retry tick
/// and made again pointing elsewhere: the tab is warned meanwhile and the new target is watched.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_root_link_removed_then_made_again() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("a")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    std::os::unix::fs::symlink(base.join("a"), base.join("ws")).unwrap();
    let cwd = base.join("ws").to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::remove_file(base.join("ws")).unwrap();
    let warned = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["failed"] == json!([""])
    })
    .await;
    assert_eq!(warned["directories"], json!([]));
    std::os::unix::fs::symlink(base.join("b"), base.join("ws")).unwrap();
    let back = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!([""])
    })
    .await;
    assert!(
        back.get("failed").is_none(),
        "nothing left unwatched: {back}"
    );
    std::fs::write(base.join("b/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F, final review probe on b4a9754: when one of two missing folders comes back, the host still
/// names the other, so the tab keeps its "Live updates stopped" warning.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_keeps_naming_folders_still_missing() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":["","x","y"]}),
    )
    .await;
    let first = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(first["failed"], json!(["x", "y"]));
    std::fs::create_dir_all(root.join("x")).unwrap();
    let back = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!(["x"])
    })
    .await;
    assert_eq!(back["failed"], json!(["y"]), "y is still not watched");
}

/// Lane P3-F, final review probe on 65311fc: a workspace opened through a symbolic link follows the link
/// when it is pointed elsewhere.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_follows_a_retargeted_root_link() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("a")).unwrap();
    std::fs::create_dir_all(base.join("b")).unwrap();
    std::os::unix::fs::symlink(base.join("a"), base.join("ws")).unwrap();
    let cwd = base.join("ws").to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    std::fs::remove_file(base.join("ws")).unwrap();
    std::os::unix::fs::symlink(base.join("b"), base.join("ws")).unwrap();
    // A retry that lands between the unlink and the new link reports the root missing first
    // (failed [""]); the frame that counts is the one watching the new target (R-L2: 1 in 10
    // under load took the interim frame).
    let rearmed = read_ws_until(&mut ws, |f| {
        f["type"] == "workspace_watching" && f["directories"] == json!([""])
    })
    .await;
    assert!(
        rearmed.get("failed").is_none(),
        "watched at the new target: {rearmed}"
    );
    std::fs::write(base.join("b/new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F, final review probe on 2d18c07: a workspace made after the tab subscribed is watched once
/// it exists (retried every LOST_RETRY while missing).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_watch_starts_when_a_missing_root_appears() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    let root = base.join("later");
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w","cwd":cwd,"directories":[""]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["failed"], json!([""]));
    std::fs::create_dir_all(&root).unwrap();
    let started = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(
        started["directories"],
        json!([""]),
        "watched once it exists"
    );
    std::fs::write(root.join("new.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!([""]));
}

/// Lane P3-F slice 3: a read answers afresh for a reused clientRequestId (never replayed); a host
/// without an asset service refuses asset URLs (saves and minting through the real host:
/// tests/workspace_files.rs).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_file_frames_read_afresh_and_mint_asset_urls() {
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::write(root.join("a.txt"), "one").unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, _host, url) = setup_with(None).await;
    let mut ws = connect(&url).await;
    let result =
        |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;
    write(&mut ws, json!({"type":"workspace_read_file","reqId":"r1","clientRequestId":"k1","cwd":cwd,"relativePath":"a.txt"})).await;
    let first = read_ws_until(&mut ws, result("r1")).await;
    assert_eq!(
        first["value"]["workspaceFile"]["contents"], "one",
        "{first}"
    );
    std::fs::write(root.join("a.txt"), "two").unwrap();
    write(&mut ws, json!({"type":"workspace_read_file","reqId":"r2","clientRequestId":"k1","cwd":cwd,"relativePath":"a.txt"})).await;
    let second = read_ws_until(&mut ws, result("r2")).await;
    assert_eq!(
        second["value"]["workspaceFile"]["contents"], "two",
        "{second}"
    );
    assert!(second["value"].get("deduped").is_none());
    write(&mut ws, json!({"type":"workspace_read_file","reqId":"r3","clientRequestId":"k3","cwd":cwd,"relativePath":"../x"})).await;
    let outside = read_ws_until(&mut ws, result("r3")).await;
    assert_eq!(
        outside["error"]["reason"], "workspace_path_outside_root",
        "{outside}"
    );
    // This test host has no asset service: refused, never replayed (the real host mints one,
    // tests/workspace_files.rs).
    write(&mut ws, json!({"type":"workspace_asset_url","reqId":"u1","clientRequestId":"k5","cwd":cwd,"relativePath":"a.txt"})).await;
    let asset = read_ws_until(&mut ws, result("u1")).await;
    assert_eq!(asset["error"]["reason"], "not_available", "{asset}");
    // The tree's git colours: a read, answered afresh for the same key (here: not a work tree, so
    // no entries, then one after git init). The key's reservation is the real host's
    // (tests/workspace_files.rs).
    write(
        &mut ws,
        json!({"type":"workspace_git_status","reqId":"g1","clientRequestId":"k6","cwd":cwd}),
    )
    .await;
    let plain = read_ws_until(&mut ws, result("g1")).await;
    assert_eq!(
        plain["value"]["workspaceGitStatus"],
        json!({"entries": [], "truncated": false}),
        "{plain}"
    );
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(init.success());
    // Hermetic: the machine's global excludes must not hide a.txt (lane G 2026-11-30).
    std::fs::write(root.join(".git/no-global-excludes"), b"").unwrap();
    let config = std::process::Command::new("git")
        .args(["config", "core.excludesFile"])
        .arg(root.join(".git/no-global-excludes"))
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(config.success());
    write(
        &mut ws,
        json!({"type":"workspace_git_status","reqId":"g2","clientRequestId":"k6","cwd":cwd}),
    )
    .await;
    let repo = read_ws_until(&mut ws, result("g2")).await;
    assert_eq!(
        repo["value"]["workspaceGitStatus"]["entries"],
        json!([{"path": "a.txt", "status": "untracked"}]),
        "{repo}"
    );
}

/// Lane P3-F: list a folder, watch it, hear a change, and drop the watch on unsubscribe.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn workspace_frames_list_watch_change_and_unwatch() {
    let _serial = WORKSPACE_TESTS.lock().await;
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.rs"), "x").unwrap();
    let cwd = root.to_str().unwrap().to_owned();
    let (_dir, host, url) = setup_with(None).await;
    let files = host.files();
    let base = files.hub.watch_count();
    let mut ws = connect(&url).await;
    let result =
        |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

    write(&mut ws, json!({"type":"workspace_list_entries","reqId":"l1","clientRequestId":"k1","cwd":cwd,"directoryPath":"src"})).await;
    let listed = read_ws_until(&mut ws, result("l1")).await;
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(
        listed["value"]["workspaceListing"]["entries"],
        json!([{"path":"src/a.rs","kind":"file"}])
    );
    write(&mut ws, json!({"type":"workspace_list_entries","reqId":"l2","clientRequestId":"k2","cwd":cwd,"directoryPath":"../.."})).await;
    let refused = read_ws_until(&mut ws, result("l2")).await;
    assert_eq!(
        refused["error"]["reason"], "directory_list_failed",
        "{refused}"
    );

    write(&mut ws, json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":["","src","nope"]})).await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["", "src"]));
    assert_eq!(watching["failed"], json!(["nope"]));
    assert_eq!(files.hub.watch_count(), base + 2);
    std::fs::write(root.join("src/b.rs"), "x").unwrap();
    let changed = read_ws_until(&mut ws, |f| f["type"] == "workspace_changed").await;
    assert_eq!(changed["directories"], json!(["src"]), "{changed}");
    // Closing a folder: the same subId with a smaller set.
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":[""]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!([]));
    assert_eq!(files.hub.watch_count(), base + 1);
    write(&mut ws, json!({"type":"unsubscribe","subId":"w1"})).await;
    for _ in 0..50 {
        if files.hub.watch_count() == base {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        files.hub.watch_count(),
        base,
        "unsubscribe drops every watch"
    );
    // A subId reused right after unsubscribe starts a new subscription.
    write(
        &mut ws,
        json!({"type":"subscribe_workspace","subId":"w1","cwd":cwd,"directories":["src"]}),
    )
    .await;
    let watching = read_ws_until(&mut ws, |f| f["type"] == "workspace_watching").await;
    assert_eq!(watching["directories"], json!(["src"]));
    write(&mut ws, json!({"type":"unsubscribe","subId":"w1"})).await;
}
