//! Tests for workspace WebSocket subscriptions.
/// Final review on 85722d4: the retry tick resolved "link" (still at its old target), then a link
/// in an unopened folder on its path was replaced; caught in between, the link check said "no link"
/// and the tick stopped, leaving the folder watched at the old target with no warning.
#[test]
fn a_wanted_folder_missing_for_a_moment_keeps_the_retry_tick() {
    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("plain")).unwrap();
    let cwd = root.to_str().unwrap();
    let wanted = |rels: &[&str]| rels.iter().map(|r| (*r).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        super::through_link(cwd, &wanted(&["", "plain"])),
        Some(false)
    );
    assert_eq!(super::through_link(cwd, &wanted(&["", "link"])), Some(true));
    std::os::unix::fs::symlink(root.join("plain"), root.join("link")).unwrap();
    assert_eq!(super::through_link(cwd, &wanted(&["", "link"])), Some(true));
}

/// Reviews on 020b81a and 4535504: the resolve that chose the folders tells by itself whether one
/// came through a link (the workspace's own path included), so a link removed right after it still
/// counts; no second filesystem read can lose that.
#[test]
fn the_resolve_itself_notes_links_even_once_they_are_gone() {
    let work = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(base.join("ws/plain")).unwrap();
    std::os::unix::fs::symlink(base.join("ws/plain"), base.join("ws/link")).unwrap();
    std::os::unix::fs::symlink(base.join("ws"), base.join("rootlink")).unwrap();
    let svc = super::FilesService::new(crate::files::watch::NotifyBackend::factory());
    let rels = |r: &[&str]| r.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let ws = base.join("ws");
    let ws = ws.to_str().unwrap();
    assert!(
        !svc.resolve_watch_noting_links(ws, &rels(&["", "plain"]))
            .linked
    );
    assert!(
        svc.resolve_watch_noting_links(ws, &rels(&["", "link"]))
            .linked
    );
    let via_root = base.join("rootlink");
    let resolved = svc.resolve_watch_noting_links(via_root.to_str().unwrap(), &rels(&[""]));
    assert!(resolved.linked);
    assert_eq!(resolved.folders[""], base.join("ws"));
    // Reviews on 1125d60 and 01a614c: each requested name maps to the name the watch stores, as the
    // resolver itself accepts it (a trailing slash, a detour out of the workspace and back).
    let detour = "../ws/link".to_owned();
    let resolved = svc.resolve_watch_noting_links(ws, &rels(&["link/", &detour, ".", "a/.."]));
    assert_eq!(resolved.names["link/"], "link");
    assert_eq!(resolved.names[&detour], "link");
    assert_eq!(
        resolved.failed,
        rels(&[".", "a/.."]),
        "refused as a listing refuses them"
    );
}

#[tokio::test]
async fn subscribe_workspace_updates_coalesce_in_bounded_slot_without_losing_final_state() {
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::{broadcast, mpsc};

    use crate::api::{
        BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
    };

    struct FilesTestHost {
        files: Arc<super::FilesService>,
    }

    #[async_trait::async_trait]
    impl WsHost for FilesTestHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }

        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }

        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }

        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }

        fn ui_token(&self) -> String {
            "tok".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            unimplemented!("not used in files ws test")
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            broadcast::channel(1).1
        }
        fn watch_thread(
            &self,
            _thread_id: &goat2_contracts::ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            (broadcast::channel(1).1, Vec::new())
        }
        fn live_streams(
            &self,
            _thread_id: &goat2_contracts::ThreadId,
            _streams: &[u64],
        ) -> std::collections::HashSet<u64> {
            std::collections::HashSet::new()
        }
        fn running_items(
            &self,
            _thread_id: &goat2_contracts::ThreadId,
        ) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(
            &self,
            _thread_id: &goat2_contracts::ThreadId,
            _item: &Arc<goat2_contracts::TurnItem>,
        ) -> bool {
            false
        }
        async fn command(&self, _command: Command) -> CommandReply {
            unimplemented!("not used")
        }
        fn serve_card(&self, card: goat2_contracts::ThreadCard) -> goat2_contracts::ThreadCard {
            card
        }
        fn files(&self) -> Arc<super::FilesService> {
            self.files.clone()
        }
    }

    let work = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(work.path()).unwrap();
    std::fs::create_dir_all(root.join("dir-0")).unwrap();
    std::fs::create_dir_all(root.join("dir-199")).unwrap();
    let cwd = root.to_str().unwrap().to_owned();

    let files = super::FilesService::new(crate::files::watch::NotifyBackend::factory());
    let host: Arc<dyn WsHost> = Arc::new(FilesTestHost { files });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut conn = super::Conn::default();
    let mut handles = Vec::new();
    let mut spawn_sub = |_id: String, handle: tokio::task::JoinHandle<()>, _live| {
        handles.push(handle);
    };

    // Rapidly burst 200 SubscribeWorkspace updates on the same sub_id before the task runs.
    for i in 0..200 {
        let dir = if i == 199 {
            "dir-199".to_owned()
        } else {
            "dir-0".to_owned()
        };
        let rest = super::handle(
            goat2_contracts::ClientFrame::SubscribeWorkspace {
                sub_id: "sub-ws-burst".into(),
                cwd: cwd.clone(),
                directories: vec![dir],
                thread_id: None,
                machine: None,
            },
            &host,
            &tx,
            &mut conn,
            &mut spawn_sub,
        );
        assert!(rest.is_none());
    }
    assert_eq!(
        handles.len(),
        1,
        "updates must reuse single subscription task"
    );

    // The bounded watch slot retains only the latest folder set (O(1) memory).
    let (slot_tx, _) = conn.subs.get("sub-ws-burst").expect("active sub");
    assert_eq!(
        *slot_tx.borrow(),
        Some((cwd.clone(), vec!["dir-199".to_owned()]))
    );

    // Consumer must converge to watching the final directory (`dir-199`).
    let mut saw_final = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Some((val, _))) => {
                if val["type"] == "workspace_watching"
                    && val["subId"] == "sub-ws-burst"
                    && val["directories"]
                        .as_array()
                        .is_some_and(|dirs| dirs.iter().any(|d| d == "dir-199"))
                {
                    saw_final = true;
                    break;
                }
            }
            _ => break,
        }
    }
    assert!(
        saw_final,
        "coalesced bounded workspace updates must not lose final watched directory"
    );

    for h in handles {
        h.abort();
    }
}
