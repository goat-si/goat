//! Project clone requests through the real WebSocket transport.
use futures_util::{SinkExt, StreamExt};
use goat2_host::{
    api::WsHost,
    core::{Host, HostOptions},
    engine::fake::{FakeEngine, FakeScript},
    stall::StallRecorder,
    store::LaneAStore,
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};
type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Harness {
    host: Host,
    server: tokio::task::JoinHandle<()>,
    socket: Socket,
    addr: std::net::SocketAddr,
}
impl Harness {
    async fn new(data: &Path, root: &Path, git: Option<std::path::PathBuf>) -> Self {
        let (store, _) = LaneAStore::open(data).unwrap();
        let mut opts = HostOptions::new(
            data.to_owned(),
            1,
            "ui-token".into(),
            data.display().to_string(),
        );
        opts.clone_allowed_roots = Some(vec![root.to_owned()]);
        opts.clone_git_bin = git;
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let router = goat2_host::ws::router(Arc::new(host.clone()) as Arc<dyn WsHost>);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let (socket, _) =
            tokio_tungstenite::connect_async(format!("ws://{addr}/ws?token=ui-token"))
                .await
                .unwrap();
        Self {
            host,
            server,
            socket,
            addr,
        }
    }
    async fn send(&mut self, value: Value) {
        self.socket
            .send(Message::text(value.to_string()))
            .await
            .unwrap();
    }
    async fn until(&mut self, pred: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let msg = self.socket.next().await.unwrap().unwrap();
                if let Message::Text(text) = msg {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if pred(&value) {
                        return value;
                    }
                }
            }
        })
        .await
        .expect("frame in time")
    }
    async fn end(self) {
        self.server.abort();
        self.host.shutdown().await;
    }
}
fn scratch() -> tempfile::TempDir {
    let root =
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/goat2/scratch/cl");
    std::fs::create_dir_all(&root).unwrap();
    tempfile::tempdir_in(root).unwrap()
}
fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
#[tokio::test]
async fn clone_registers_only_after_success_and_replays() {
    let tmp = scratch();
    let source = tmp.path().join("source");
    let bare = tmp.path().join("bare.git");
    let root = tmp.path().join("clones");
    let data = tmp.path().join("data");
    for d in [&source, &bare, &root, &data] {
        std::fs::create_dir_all(d).unwrap();
    }
    git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(source.join("README.md"), "hello\n").unwrap();
    git(&source, &["add", "README.md"]);
    git(&source, &["commit", "-qm", "init"]);
    git(&bare, &["init", "--bare", "-q", "-b", "main"]);
    git(&source, &["push", "-q", bare.to_str().unwrap(), "main"]);
    let mut h = Harness::new(&data, &root, None).await;
    let request = json!({"type":"clone_project","reqId":"r1","clientRequestId":"key","remoteUrl":format!("file://{}",bare.display()),"destinationPath":root.join("clone").display().to_string()});
    h.send(request.clone()).await;
    let reply = h.until(|f| f["reqId"] == "r1").await;
    assert_eq!(reply["ok"], true, "{reply}");
    let started = &reply["value"]["projectCloneStarted"];
    assert_eq!(started["snapshot"]["phase"], "running");
    assert!(started["snapshot"]["projectId"].is_null());
    let id = started["cloneId"].as_str().unwrap().to_owned();
    h.send(json!({"type":"subscribe_project_clones","subId":"c"}))
        .await;
    let done = h
        .until(|f| {
            f["type"] == "project_clones"
                && f["clones"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x["phase"] == "done"))
        })
        .await;
    let clone = &done["clones"][0];
    assert_eq!(clone["percent"], 100);
    let pid = clone["projectId"].as_str().unwrap().to_owned();
    assert_eq!(
        std::fs::read_to_string(root.join("clone/README.md")).unwrap(),
        "hello\n"
    );
    h.send(json!({"type":"subscribe_projects","subId":"p"}))
        .await;
    let projects = h
        .until(|f| f["type"] == "projects" && f["subId"] == "p")
        .await;
    assert!(projects["projects"].as_array().unwrap().iter().any(|p| {
        p["id"] == pid
            && p["workspaceRoot"]
                == root
                    .join("clone")
                    .canonicalize()
                    .unwrap()
                    .display()
                    .to_string()
    }));
    let mut replay = request.clone();
    replay["reqId"] = "r2".into();
    h.send(replay).await;
    let again = h.until(|f| f["reqId"] == "r2").await;
    assert_eq!(again["value"]["projectCloneStarted"]["cloneId"], id);
    let mut conflict = request;
    conflict["reqId"] = "r3".into();
    conflict["destinationPath"] = root.join("other").display().to_string().into();
    h.send(conflict).await;
    let refusal = h.until(|f| f["reqId"] == "r3").await;
    assert_eq!(refusal["error"]["reason"], "idempotency_conflict");
    h.send(json!({"type":"clone_project","reqId":"owned","clientRequestId":"owned","remoteUrl":"owner/repo","destinationPath":root.join("clone").display().to_string()})).await;
    let owned = h.until(|f| f["reqId"] == "owned").await;
    assert_eq!(owned["error"]["reason"], "project_conflict", "{owned}");
    h.send(
        json!({"type":"cancel_project_clone","reqId":"r4","clientRequestId":"cancel","cloneId":id}),
    )
    .await;
    let cancel = h.until(|f| f["reqId"] == "r4").await;
    assert_eq!(cancel["value"]["projectCloneAction"]["applied"], false);
    assert!(root.join("clone/README.md").exists());
    h.end().await;
}

#[cfg(unix)]
#[tokio::test]
async fn disconnected_client_can_observe_late_clone_registration() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = scratch();
    let source = tmp.path().join("source");
    let root = tmp.path().join("root");
    let data = tmp.path().join("data");
    for dir in [&source, &root, &data] {
        std::fs::create_dir_all(dir).unwrap();
    }
    git(&source, &["init", "-q", "-b", "main"]);
    std::fs::write(source.join("README.md"), "late clone\n").unwrap();
    git(&source, &["add", "README.md"]);
    git(&source, &["commit", "-qm", "init"]);
    let ready = tmp.path().join("ready");
    let release = tmp.path().join("release");
    let wrapper = tmp.path().join("git-wrapper");
    std::fs::write(&wrapper, format!(
        "#!/bin/sh\ntouch '{}'\ni=0\nwhile [ ! -f '{}' ]; do i=$((i+1)); [ $i -lt 200 ] || exit 1; sleep 0.05; done\nexec git \"$@\"\n",
        ready.display(), release.display()
    )).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut h = Harness::new(&data, &root, Some(wrapper)).await;
    let destination = root.join("existing-empty");
    std::fs::create_dir(&destination).unwrap();
    h.send(json!({"type":"clone_project","reqId":"start","clientRequestId":"late-clone","remoteUrl":format!("file://{}", source.display()),"destinationPath":destination.display().to_string()})).await;
    let started = h.until(|f| f["reqId"] == "start").await;
    assert_eq!(started["ok"], true);
    let clone_id = started["value"]["projectCloneStarted"]["cloneId"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ready.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("git wrapper started");
    h.socket.close(None).await.unwrap();
    std::fs::write(&release, "go").unwrap();
    (h.socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws?token=ui-token", h.addr))
        .await
        .unwrap();
    h.send(json!({"type":"subscribe_project_clones","subId":"clones"}))
        .await;
    let done = h
        .until(|f| {
            f["type"] == "project_clones"
                && f["clones"].as_array().is_some_and(|clones| {
                    clones
                        .iter()
                        .any(|c| c["cloneId"] == clone_id && c["phase"] == "done")
                })
        })
        .await;
    let clone = done["clones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["cloneId"] == clone_id)
        .unwrap();
    let project_id = clone["projectId"].as_str().unwrap();
    h.send(json!({"type":"subscribe_projects","subId":"projects"}))
        .await;
    let projects = h
        .until(|f| f["type"] == "projects" && f["subId"] == "projects")
        .await;
    assert!(
        projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == project_id
                && p["workspaceRoot"] == destination.canonicalize().unwrap().display().to_string())
    );
    assert_eq!(
        std::fs::read_to_string(destination.join("README.md")).unwrap(),
        "late clone\n"
    );
    h.end().await;
}

#[tokio::test]
async fn invalid_urls_and_destinations_are_refused_before_writes() {
    let tmp = scratch();
    let root = tmp.path().join("root");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let mut h = Harness::new(&data, &root, None).await;
    for (i, url) in [
        "ext::sh -c touch /tmp/pwn",
        "fd::3/repo",
        "remote-helper::foo",
        "-u",
        "--upload-pack=sh",
        "ssh://-oProxyCommand=evil/repo",
        "ftp://example.com/repo.git",
        "git://example.com/repo.git",
    ]
    .iter()
    .enumerate()
    {
        let id = format!("bad-{i}");
        let dest = root.join(&id);
        h.send(json!({"type":"clone_project","reqId":id,"clientRequestId":id,"remoteUrl":url,"destinationPath":dest.display().to_string()})).await;
        let reply = h.until(|f| f["reqId"] == id).await;
        assert_eq!(reply["error"]["reason"], "invalid_url", "{reply}");
        assert!(!dest.exists());
    }
    let outside = tmp.path().join("outside");
    h.send(json!({"type":"clone_project","reqId":"outside","clientRequestId":"outside","remoteUrl":"owner/repo","destinationPath":outside.display().to_string()})).await;
    let refusal = h.until(|f| f["reqId"] == "outside").await;
    assert_eq!(
        refusal["error"]["reason"],
        "destination_outside_allowed_roots"
    );
    assert!(!outside.exists());
    let occupied = root.join("occupied");
    std::fs::create_dir(&occupied).unwrap();
    std::fs::write(occupied.join("keep"), "untouched").unwrap();
    let file = root.join("file");
    std::fs::write(&file, "untouched").unwrap();
    for (key, path, reason) in [
        ("root", root.clone(), "destination_outside_allowed_roots"),
        (
            "traversal",
            root.join("../escape"),
            "destination_outside_allowed_roots",
        ),
        ("occupied", occupied.clone(), "destination_not_empty"),
        ("file", file.clone(), "destination_not_directory"),
    ] {
        h.send(json!({"type":"clone_project","reqId":key,"clientRequestId":key,"remoteUrl":"owner/repo","destinationPath":path.display().to_string()})).await;
        let refusal = h.until(|f| f["reqId"] == key).await;
        assert_eq!(refusal["error"]["reason"], reason, "{refusal}");
    }
    assert_eq!(
        std::fs::read_to_string(occupied.join("keep")).unwrap(),
        "untouched"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), "untouched");
    h.send(json!({"type":"subscribe_projects","subId":"projects"}))
        .await;
    let frame = h
        .until(|f| f["type"] == "projects" && f["subId"] == "projects")
        .await;
    assert!(frame["projects"].as_array().unwrap().is_empty());
    h.end().await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_waits_for_git_and_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = scratch();
    let root = tmp.path().join("root");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let ready = tmp.path().join("ready");
    let fake = tmp.path().join("fake-git");
    let script = format!(
        "#!/bin/sh\nmkdir .git\necho $$ > '{}/pid'\nsleep 1000 &\necho $! > '{}/helper'\nprintf '%s' \"$8\" > '{}/url'\nprintf 'Receiving objects:  25%% (1/4)\\r' >&2\ntouch '{}'\nwait\n",
        tmp.path().display(),
        tmp.path().display(),
        tmp.path().display(),
        ready.display()
    );
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut h = Harness::new(&data, &root, Some(fake)).await;
    h.send(json!({"type":"clone_project","reqId":"start","clientRequestId":"start","remoteUrl":"owner/repo","destinationPath":root.join("partial").display().to_string()})).await;
    let started = h.until(|f| f["reqId"] == "start").await;
    let id = started["value"]["projectCloneStarted"]["cloneId"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ready.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fake git ready");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("url")).unwrap(),
        "https://github.com/owner/repo.git"
    );
    h.send(json!({"type":"clone_project","reqId":"concurrent","clientRequestId":"concurrent","remoteUrl":"owner/repo","destinationPath":root.join("partial").display().to_string()})).await;
    let concurrent = h.until(|f| f["reqId"] == "concurrent").await;
    assert_eq!(
        concurrent["error"]["reason"], "clone_in_progress",
        "{concurrent}"
    );
    let pids: Vec<i32> = ["pid", "helper"]
        .iter()
        .map(|name| {
            std::fs::read_to_string(tmp.path().join(name))
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        })
        .collect();
    h.send(json!({"type":"cancel_project_clone","reqId":"cancel","clientRequestId":"cancel","cloneId":id})).await;
    let cancel = h.until(|f| f["reqId"] == "cancel").await;
    assert_eq!(
        cancel["value"]["projectCloneAction"]["applied"], true,
        "{cancel}"
    );
    h.send(json!({"type":"subscribe_project_clones","subId":"c"}))
        .await;
    let frame = h
        .until(|f| f["type"] == "project_clones" && f["subId"] == "c")
        .await;
    assert_eq!(frame["clones"][0]["phase"], "cancelled");
    assert_eq!(frame["clones"][0]["errorReason"], "cancelled");
    assert!(frame["clones"][0]["projectId"].is_null());
    assert!(!root.join("partial").exists());
    for pid in pids {
        let result = unsafe { libc::kill(pid, 0) };
        assert_eq!(result, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
    h.send(json!({"type":"subscribe_projects","subId":"p"}))
        .await;
    let projects = h
        .until(|f| f["type"] == "projects" && f["subId"] == "p")
        .await;
    assert!(projects["projects"].as_array().unwrap().is_empty());
    h.end().await;
}

#[cfg(unix)]
#[tokio::test]
async fn failed_clone_redacts_credentials_and_does_not_register_project() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = scratch();
    let root = tmp.path().join("root");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let fake = tmp.path().join("fake-git");
    std::fs::write(&fake,"#!/bin/sh\nprintf '%s\\n' \"fatal: Authentication failed for 'https://alice:supersecret@example.com/o/r.git?token=topsecret'\" >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut h = Harness::new(&data, &root, Some(fake)).await;
    h.send(json!({"type":"clone_project","reqId":"start","clientRequestId":"start","remoteUrl":"https://alice:supersecret@example.com/o/r.git?token=topsecret","destinationPath":root.join("failed").display().to_string()})).await;
    let started = h.until(|f| f["reqId"] == "start").await;
    assert!(!started.to_string().contains("supersecret"));
    assert!(!started.to_string().contains("topsecret"));
    h.send(json!({"type":"subscribe_project_clones","subId":"c"}))
        .await;
    let frame = h
        .until(|f| {
            f["type"] == "project_clones"
                && f["clones"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|x| x["phase"] == "failed"))
        })
        .await;
    assert_eq!(frame["clones"][0]["errorReason"], "authentication_failed");
    assert!(frame["clones"][0]["projectId"].is_null());
    assert!(!frame.to_string().contains("supersecret"));
    assert!(!frame.to_string().contains("topsecret"));
    h.send(json!({"type":"subscribe_projects","subId":"p"}))
        .await;
    let projects = h
        .until(|f| f["type"] == "projects" && f["subId"] == "p")
        .await;
    assert!(projects["projects"].as_array().unwrap().is_empty());
    h.end().await;
}

#[test]
fn phone_rejects_clone_frames() {
    for frame in [
        json!({"type":"subscribe_project_clones","subId":"s"}),
        json!({"type":"clone_project","reqId":"r","clientRequestId":"k","remoteUrl":"owner/repo","destinationPath":"/tmp/repo"}),
        json!({"type":"cancel_project_clone","reqId":"r","clientRequestId":"k","cloneId":"clone"}),
    ] {
        let frame = serde_json::from_value(frame).unwrap();
        assert!(!goat2_host::ws::phone::phone_frame_allowed(&frame));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn destination_cannot_escape_through_symlinks_or_enter_host_data() {
    use std::os::unix::fs::symlink;
    let tmp = scratch();
    let root = tmp.path().join("root");
    let data = root.join("data");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    symlink(&outside, root.join("link")).unwrap();
    let mut h = Harness::new(&data, &root, None).await;
    for (id, path) in [
        ("symlink", root.join("link/escape")),
        ("threads", data.join("threads/evil")),
    ] {
        h.send(json!({"type":"clone_project","reqId":id,"clientRequestId":id,"remoteUrl":"owner/repo","destinationPath":path.display().to_string()})).await;
        let reply = h.until(|f| f["reqId"] == id).await;
        assert_eq!(
            reply["error"]["reason"], "destination_outside_allowed_roots",
            "{reply}"
        );
        assert!(!path.exists());
    }
    assert!(!outside.join("escape").exists());
    h.end().await;
}

#[tokio::test]
async fn hidden_home_destinations_are_refused_over_websocket() {
    let tmp = scratch();
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let data = tmp.path().join("host-data");
    let mut h = Harness::new(&data, &home, None).await;
    for (id, path) in [
        ("ssh", home.join(".ssh/goat-clone-test")),
        ("config", home.join(".config/goat-clone-test")),
        ("codex", home.join(".codex/worktrees/goat-clone-test")),
        ("library", home.join("Library/goat-clone-test")),
    ] {
        h.send(json!({"type":"clone_project","reqId":id,"clientRequestId":id,"remoteUrl":"owner/repo","destinationPath":path.display().to_string()})).await;
        let reply = h.until(|f| f["reqId"] == id).await;
        assert_eq!(
            reply["error"]["reason"], "destination_outside_allowed_roots",
            "{reply}"
        );
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(message.contains(&home.display().to_string()), "{reply}");
        assert!(message.contains("hidden home"), "{reply}");
    }
    h.end().await;
}

#[cfg(unix)]
#[tokio::test]
async fn classifies_host_key_and_missing_repository_without_leaking_credentials() {
    use std::os::unix::fs::PermissionsExt;
    for (line, reason) in [
        ("Host key verification failed.", "host_key_unverified"),
        (
            "fatal: repository 'https://user:pw@example.com/o/missing.git' not found",
            "remote_unreachable",
        ),
    ] {
        let tmp = scratch();
        let root = tmp.path().join("root");
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let fake = tmp.path().join("fake-git");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\ncat >&2 <<'END'\n{line}\nEND\nexit 1\n"),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut h = Harness::new(&data, &root, Some(fake)).await;
        h.send(json!({"type":"clone_project","reqId":"start","clientRequestId":"start","remoteUrl":"https://example.com/o/missing.git","destinationPath":root.join("failed").display().to_string()})).await;
        let started = h.until(|f| f["reqId"] == "start").await;
        assert_eq!(started["ok"], true, "{started}");
        h.send(json!({"type":"subscribe_project_clones","subId":"c"}))
            .await;
        let frame = h
            .until(|f| {
                f["type"] == "project_clones"
                    && f["clones"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|x| x["phase"] == "failed"))
            })
            .await;
        assert_eq!(frame["clones"][0]["errorReason"], reason, "{frame}");
        for field in ["remoteUrl", "detail", "error"] {
            assert!(
                !frame["clones"][0][field]
                    .as_str()
                    .unwrap_or("")
                    .contains("pw")
            );
        }
        assert!(frame["clones"][0]["projectId"].is_null());
        h.end().await;
    }
}
