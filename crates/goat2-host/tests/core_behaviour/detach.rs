//! #7242: `detach` cuts a thread off its parent or launcher for good (card, launch binding, completion
//! wakes), so the old coordinator can be deleted, and `thread.launch { linked: false }` never links.

use super::*;

fn value(result: &SurfaceResult) -> &serde_json::Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("not ok: {other:?}"),
    }
}

fn reason(result: &SurfaceResult) -> &str {
    match result {
        SurfaceResult::Error { error } => error.reason.as_str(),
        other => panic!("not refused: {other:?}"),
    }
}

async fn launch(t: &T, launcher: &ThreadId, extra: serde_json::Value) -> SurfaceResult {
    let me = caller(t, launcher).await;
    let mut args = serde_json::json!({
        "title": "lane", "cwd": "/tmp", "scratch": true, "message": "work",
    });
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let args = serde_json::from_value(args).expect("thread.launch takes these arguments");
    t.host.mcp().thread_launch(&me, args).await
}

async fn detach(t: &T, me: &Caller, id: &ThreadId, key: &str) -> SurfaceResult {
    let args = serde_json::from_value(serde_json::json!({
        "action": "detach", "threadId": id, "clientRequestId": key,
    }))
    .expect("thread.organize takes detach");
    t.host.mcp().thread_organize(me, args).await
}

async fn person_detach(t: &T, id: &ThreadId, key: &str) -> Result<(), String> {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "set_thread_parent", "reqId": format!("r-{key}"), "clientRequestId": key,
        "threadId": id, "parentThreadId": null, "detach": true,
    }))
    .expect("set_thread_parent takes detach");
    t.host
        .command(frame)
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

async fn delete(t: &T, id: &ThreadId, key: &str) -> Result<(), String> {
    t.host
        .command(ClientFrame::DeleteThread {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
        })
        .await
        .map(|_| ())
        .map_err(|e| e.message)
}

async fn finish(t: &T, id: &ThreadId) {
    eventually("turn active", || t.fake.active_turn(id).is_some()).await;
    let ended = count(t, id, "run.finished");
    assert!(t.fake.finish_turn(id, "done"));
    eventually("turn ended", || {
        count(t, id, "run.finished") > ended && !running(t, id)
    })
    .await;
}

async fn start_worker(t: &T, parent: &ThreadId) -> ThreadId {
    let me = caller(t, parent).await;
    let input = ThreadStartMcpInput {
        capabilities: None,
        task: "child task".into(),
        mode: Some(StartMode::Async),
        ..thread_start_input("")
    };
    let started = t.host.mcp().thread_start(&me, input).await;
    ThreadId::new(
        value(&started)["started"]["childThreadId"]
            .as_str()
            .unwrap(),
    )
}

#[tokio::test]
async fn detaching_a_running_launch_ends_its_wakes_and_lets_the_launcher_be_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 1).await;
    let old = start_user_thread(&t, "dt-old", Some("go")).await;
    eventually("launcher running", || running(&t, &old)).await;
    let launched = launch(
        &t,
        &old,
        serde_json::json!({"notifyOnCompletion": true, "clientRequestId": "dt-lane"}),
    )
    .await;
    let lane = ThreadId::new(value(&launched)["threadId"].as_str().unwrap());
    eventually("lane running", || running(&t, &lane)).await;
    assert!(t.host.store().card(&lane).unwrap().launched_by.is_some());
    let me = caller(&t, &old).await;
    let done = detach(&t, &me, &lane, "dt-1").await;
    assert!(matches!(done, SurfaceResult::Ok { .. }), "{done:?}");
    let card = t.host.store().card(&lane).unwrap();
    assert!(
        card.parent.is_none() && card.launched_by.is_none(),
        "{card:?}"
    );
    assert!(running(&t, &lane), "the lane keeps working");
    finish(&t, &old).await;
    finish(&t, &lane).await;
    delete(&t, &old, "dt-del")
        .await
        .expect("nothing is linked any more");
    t.host.shutdown().await;
    drop(t);

    // The launch binding is gone too, so a restart does not link the lane again.
    let t = open_at(dir.path(), None, FakeEngine::new(manual()), 2).await;
    assert!(t.host.store().card(&lane).unwrap().launched_by.is_none());
    t.host.shutdown().await;
}

#[tokio::test]
async fn a_detached_launch_never_wakes_its_old_launcher() {
    let t = setup(manual()).await;
    let old = start_user_thread(&t, "dw-old", Some("go")).await;
    eventually("launcher running", || running(&t, &old)).await;
    let mut lanes = Vec::new();
    for key in ["dw-cut", "dw-linked"] {
        let launched = launch(
            &t,
            &old,
            serde_json::json!({"notifyOnCompletion": true, "clientRequestId": key}),
        )
        .await;
        let lane = ThreadId::new(value(&launched)["threadId"].as_str().unwrap());
        eventually("lane running", || running(&t, &lane)).await;
        lanes.push(lane);
    }
    finish(&t, &old).await;
    person_detach(&t, &lanes[0], "dw-1").await.unwrap();
    // The lane still linked reports after the detached one ended: its wake is the only one.
    finish(&t, &lanes[0]).await;
    finish(&t, &lanes[1]).await;
    eventually("the linked lane wakes", || turns(&t, &old).len() == 2).await;
    let wakes: Vec<_> = events(&t, &old)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(a) if a.from != InputSource::User => Some(a.from),
            _ => None,
        })
        .collect();
    assert_eq!(
        wakes,
        vec![InputSource::Child {
            thread_id: lanes[1].clone()
        }]
    );
    // It is a thread of its own now: a second detach has nothing to cut.
    let again = person_detach(&t, &lanes[0], "dw-2").await.unwrap_err();
    assert!(again.contains("top-level"), "{again}");
}

#[tokio::test]
async fn detaching_a_finished_worker_makes_it_a_top_level_thread_even_when_archived() {
    let t = setup(manual()).await;
    let old = start_user_thread(&t, "dk-old", Some("go")).await;
    eventually("parent running", || running(&t, &old)).await;
    let worker = start_worker(&t, &old).await;
    eventually("worker running", || running(&t, &worker)).await;
    let busy = person_detach(&t, &worker, "dk-busy").await.unwrap_err();
    assert!(busy.contains("still running"), "{busy}");
    // Its report steers into the parent's running turn, so the parent ends idle.
    finish(&t, &worker).await;
    eventually("report", || count(&t, &old, "child.reported") == 1).await;
    finish(&t, &old).await;
    t.host
        .command(ClientFrame::ArchiveThread {
            req_id: "r-dk-arch".into(),
            client_request_id: "dk-arch".into(),
            thread_id: worker.clone(),
            archived: true,
            machine: None,
        })
        .await
        .unwrap();
    let refused = delete(&t, &old, "dk-del-1").await.unwrap_err();
    assert!(refused.contains("detach its linked children"), "{refused}");
    person_detach(&t, &worker, "dk-1").await.unwrap();
    let card = t.host.store().card(&worker).unwrap();
    assert!(card.parent.is_none() && card.launched_by.is_none());
    assert_eq!(card.kind, ThreadKind::User);
    assert!(card.archived_at.is_some(), "detaching does not unarchive");
    delete(&t, &old, "dk-del-2").await.unwrap();
    assert!(t.host.store().card(&worker).is_some());
}

/// The launch link carries a bot's limits (tools, memory, history): cutting it would lift them.
#[tokio::test]
async fn a_bots_launch_cannot_be_detached_or_made_unlinked() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "db-go", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let launched = launch(&t, &bot, serde_json::json!({"clientRequestId": "db-lane"})).await;
    let lane = ThreadId::new(value(&launched)["threadId"].as_str().unwrap());
    let me = caller(&t, &bot).await;
    assert_eq!(reason(&detach(&t, &me, &lane, "db-1").await), "not_allowed");
    assert!(person_detach(&t, &lane, "db-2").await.is_err());
    assert!(t.host.store().card(&lane).unwrap().launched_by.is_some());
    let free = launch(&t, &bot, serde_json::json!({"linked": false})).await;
    assert_eq!(reason(&free), "not_allowed");
}

#[tokio::test]
async fn an_unlinked_launch_is_an_independent_thread() {
    let t = setup(manual()).await;
    let old = start_user_thread(&t, "ul-old", Some("go")).await;
    eventually("launcher running", || running(&t, &old)).await;
    let contradicting = launch(
        &t,
        &old,
        serde_json::json!({"linked": false, "notifyOnCompletion": true}),
    )
    .await;
    assert_eq!(reason(&contradicting), "invalid_params");
    let launched = launch(
        &t,
        &old,
        serde_json::json!({"linked": false, "clientRequestId": "ul-lane"}),
    )
    .await;
    let answer = value(&launched);
    assert_eq!(answer["watching"], false);
    assert_eq!(answer["linked"], false);
    let lane = ThreadId::new(answer["threadId"].as_str().unwrap());
    let card = t.host.store().card(&lane).unwrap();
    assert!(
        card.parent.is_none() && card.launched_by.is_none(),
        "{card:?}"
    );
    assert_eq!(card.kind, ThreadKind::User);
    eventually("lane running", || running(&t, &lane)).await;
    finish(&t, &old).await;
    // Nothing holds the launcher back while the lane still runs.
    delete(&t, &old, "ul-del").await.unwrap();
    finish(&t, &lane).await;
}

fn soon<F: std::future::Future>(what: F) -> tokio::time::Timeout<F> {
    tokio::time::timeout(Duration::from_secs(10), what)
}

/// The refusal needs no lock: a call of the thread's own run may hold its fence meanwhile.
#[tokio::test]
async fn detaching_a_top_level_thread_is_refused_without_waiting_for_its_fence() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "df-top", None).await;
    let _call = t.host.fence_lock(&id).lock_owned().await;
    let refused = soon(person_detach(&t, &id, "df-1")).await;
    let refused = refused.expect("the detach waited for the fence");
    assert!(refused.unwrap_err().contains("top-level"));
}

/// A detach waiting for a stopping lane never keeps the launcher's own fence.
#[tokio::test]
async fn a_detach_waiting_for_its_thread_leaves_the_launchers_fence_free() {
    let t = setup(manual()).await;
    let old = start_user_thread(&t, "dl-old", Some("go")).await;
    eventually("launcher running", || running(&t, &old)).await;
    let launched = launch(&t, &old, serde_json::json!({"clientRequestId": "dl-lane"})).await;
    let lane = ThreadId::new(value(&launched)["threadId"].as_str().unwrap());
    eventually("lane running", || running(&t, &lane)).await;
    // A call of the lane's run holds its fence, so the lane's Stop waits in its actor.
    let call = t.host.fence_lock(&lane).lock_owned().await;
    assert!(t.host.send(
        &lane,
        goat2_host::core::actor::Msg::Stop {
            hold: false,
            fence: None,
            reply: None
        }
    ));
    let admission = t.host.mesh_state().remote_dispatch().wake_admission(&old);
    let host = t.host.clone();
    let id = lane.clone();
    let detached = tokio::spawn(async move { host.detach_thread(&id, None).await });
    eventually("the detach began", || admission.try_lock().is_err()).await;
    let fence = t.host.fence_lock(&old);
    let free = soon(fence.lock()).await;
    drop(free.expect("the detach kept the launcher's fence"));
    drop(call);
    let card = soon(detached).await.expect("detached").unwrap().unwrap();
    assert!(card.launched_by.is_none());
}

/// Private connector content is followed over links, so a thread without one carries the mark itself.
#[tokio::test]
async fn an_unlinked_or_detached_thread_keeps_its_launchers_private_mark() {
    let t = setup(manual()).await;
    let old = start_user_thread(&t, "dp-old", Some("go")).await;
    eventually("launcher running", || running(&t, &old)).await;
    let linked = launch(&t, &old, serde_json::json!({"clientRequestId": "dp-lane"})).await;
    let marks = goat2_host_ports::google_disconnect::PurgeHost::connectors(&t.host).unwrap();
    marks.mark_private_output([old.as_str()]);
    let free = launch(&t, &old, serde_json::json!({"linked": false})).await;
    let lane = ThreadId::new(value(&linked)["threadId"].as_str().unwrap());
    person_detach(&t, &lane, "dp-1").await.unwrap();
    for id in [value(&free)["threadId"].as_str().unwrap(), lane.as_str()] {
        let own = marks.linked_private_output_status(id, Vec::new);
        assert!(own.blocks_memory(), "{id} lost the mark");
    }
}

/// Repeating the launch call after the detach finds the same thread and leaves it independent.
#[tokio::test]
async fn a_repeated_launch_call_does_not_link_a_detached_thread_again() {
    let t = setup(manual()).await;
    let old = start_user_thread(&t, "dr-old", Some("go")).await;
    eventually("launcher running", || running(&t, &old)).await;
    let me = caller(&t, &old).await;
    let again = || {
        let args = serde_json::json!({
            "title": "lane", "cwd": "/tmp", "scratch": true, "clientRequestId": "dr-lane",
        });
        t.host
            .mcp()
            .thread_launch(&me, serde_json::from_value(args).unwrap())
    };
    let first = again().await;
    let lane = ThreadId::new(value(&first)["threadId"].as_str().unwrap());
    person_detach(&t, &lane, "dr-1").await.unwrap();
    // As when the first call died before it saved its answer: the retry runs the launch again.
    let service = t.host.mesh_state().remote_dispatch();
    (service.state.lock().unwrap().persisted.launch_receipts).clear();
    let second = again().await;
    assert_eq!(value(&second)["threadId"], lane.as_str());
    assert!(service.local_launch(&lane).is_none(), "linked again");
}
