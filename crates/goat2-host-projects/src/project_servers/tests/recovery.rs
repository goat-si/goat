//! What happens when a caller, a host or herdr-core goes away in the middle.

use super::*;

#[tokio::test]
async fn a_start_goes_on_when_its_caller_goes_away() {
    let mut fixture = Fixture::new().await;
    // The regular looks come too late to help.
    fixture.tuning.look = Duration::from_secs(600);
    let servers = fixture.host();
    let request = fixture.request("prj_1", "everywhere");
    let cwd = request.workspace.canonicalize().unwrap();
    let busy = servers
        .lock(&policy::dedup_key(&cwd, &request.command))
        .await;
    {
        let mut start = std::pin::pin!(servers.start(request));
        assert!(is_waiting(&mut start).await);
    }
    drop(busy);
    let id = until("the row", || {
        let rows = servers.store.list(None).unwrap();
        rows.first().map(|row| row.server_id.clone())
    })
    .await;
    let row = status(&servers, &id, Status::Crashed).await;
    assert_eq!(row.exit_reason.as_deref(), Some("loopback_violation"));
    assert_eq!(fixture.core.run_envs().len(), 1);
    assert_eq!(fixture.live_pids(), [] as [u32; 0]);
}

#[tokio::test]
async fn a_start_whose_answer_was_lost_leaves_no_program() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    fixture.core.lose_runs(true);
    servers.start(request.clone()).await.unwrap_err();
    assert_eq!(fixture.core.run_envs().len(), 1, "it was started");
    assert!(fixture.core.records().is_empty());
    assert!(servers.list(None).unwrap().is_empty());

    fixture.core.lose_runs(false);
    let id = (servers.start(request).await.unwrap().server.server).server_id;
    fixture.core.lose_runs(true);
    servers.restart(&id, None).await.unwrap_err();
    assert!(fixture.core.records().is_empty());
    let row = servers.store.get(&id).unwrap().unwrap();
    assert_eq!(
        (row.status, row.exit_reason.as_deref()),
        (Status::Crashed, Some("start_failed"))
    );
    fixture.core.lose_runs(false);
    let server = servers.restart(&id, None).await.unwrap();
    assert_eq!(server.server.status, Status::Running);
}

/// A host ended in the middle of a stop or a failed start. The row says stopped or is gone, and the program goes on.
#[tokio::test]
async fn a_new_host_ends_a_program_that_no_row_counts_as_running() {
    let fixture = Fixture::new().await;
    for has_row in [true, false] {
        let servers = fixture.host();
        let request = fixture.request("prj_1", "loopback");
        let server = servers.start(request).await.unwrap().server;
        let id = server.server.server_id;
        drop(servers);
        let store = ProjectServerStore::new(fixture.dir.path());
        if has_row {
            store
                .update(&id, |row| row.status = Status::Stopped)
                .unwrap();
        } else {
            store.remove(&id).unwrap();
        }
        // The first try fails.
        fixture.core.list_result(Some(serde_json::json!({})));
        let servers = fixture.host();
        servers.sweep().await.unwrap_err();
        assert!(port_answers(server.port));
        fixture.core.list_result(None);
        until("the program ends", || {
            (fixture.core.records().is_empty() && !port_answers(server.port)).then_some(())
        })
        .await;
        until("the looks rest again", || {
            (!servers.has_work()).then_some(())
        })
        .await;
        assert_eq!(servers.list(None).unwrap().len(), usize::from(has_row));
    }
}

/// herdr-core is away when the host starts, and its programs go on without it.
#[tokio::test]
async fn forgotten_programs_wait_for_herdr_core_without_a_timer() {
    let mut fixture = Fixture::new().await;
    fixture.tuning.away_looks_for = Duration::from_millis(300);
    let servers = fixture.host();
    let (one, two) = ("loopback", "loopback#2");
    let one = (servers.start(fixture.request("prj_1", one)).await.unwrap()).server;
    let two = (servers.start(fixture.request("prj_1", two)).await.unwrap()).server;
    drop(servers);
    let store = ProjectServerStore::new(fixture.dir.path());
    store
        .update(&one.server.server_id, |row| row.status = Status::Stopped)
        .unwrap();
    store.remove(&two.server.server_id).unwrap();
    let away = fixture.dir.path().join("away");
    std::fs::rename(&fixture.core.socket, &away).unwrap();

    let servers = fixture.host();
    until("the one with a row ends", || {
        (!port_answers(one.port)).then_some(())
    })
    .await;
    until("the looks rest", || (!servers.has_work()).then_some(())).await;
    assert!(port_answers(two.port), "nothing tells yet whose it is");
    std::fs::rename(&away, &fixture.core.socket).unwrap();
    // Somebody opens a terminal.
    servers.terminals.server_terminals().await.unwrap().unwrap();
    until("the other one ends", || {
        (!port_answers(two.port)).then_some(())
    })
    .await;
    until("the sweep is over", || {
        locked(&servers.sweep_until).is_none().then_some(())
    })
    .await;
}

/// herdr-core restarts, or an update replaces it. What it started goes on.
#[tokio::test]
async fn a_server_outlives_a_pause_of_herdr_core() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    let server = servers.start(request.clone()).await.unwrap().server;
    let id = server.server.server_id;
    let pids = fixture.live_pids();
    let away = fixture.dir.path().join("away");
    std::fs::rename(&fixture.core.socket, &away).unwrap();
    fixture.core.drop_clients();
    until("herdr-core is away", || {
        (std::os::unix::net::UnixStream::connect(&fixture.core.socket).is_err()).then_some(())
    })
    .await;
    let row = servers.store.get(&id).unwrap().unwrap();
    while !matches!(servers.terminals.server_terminals().await, Ok(None)) {
        tokio::task::yield_now().await;
    }
    (servers
        .look_at(std::slice::from_ref(&row), true, false)
        .await)
        .unwrap();
    assert!(servers.start(request).await.unwrap().deduplicated);
    assert!(port_answers(server.port));

    std::fs::rename(&away, &fixture.core.socket).unwrap();
    (servers
        .look_at(std::slice::from_ref(&row), true, false)
        .await)
        .unwrap();
    let row = status(&servers, &id, Status::Running).await;
    assert_eq!(row.exit_reason, None);
    assert_eq!(fixture.live_pids(), pids);

    // One that ends meanwhile is not taken for running.
    std::fs::rename(&fixture.core.socket, &away).unwrap();
    fixture.core.drop_clients();
    // SAFETY: a program this test started.
    unsafe { libc::kill(libc::pid_t::try_from(pids[0]).unwrap(), libc::SIGKILL) };
    let row = status(&servers, &id, Status::Crashed).await;
    assert!(row.exit_reason.is_some());
    std::fs::rename(&away, &fixture.core.socket).unwrap();
}

/// herdr-core did not answer in time and starts the program after its row is gone.
#[tokio::test]
async fn a_program_that_comes_after_its_start_failed_is_ended() {
    let mut fixture = Fixture::new().await;
    fixture.tuning.first_looks_for = Duration::from_secs(2);
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    fixture.core.lose_runs(true);
    servers.start(request.clone()).await.unwrap_err();
    fixture.core.lose_runs(false);
    assert!(servers.list(None).unwrap().is_empty());
    let late = goat2_host_terminal::service::ServerLaunch {
        server_id: "srv_late",
        project_id: "prj_1",
        creator_thread: None,
        cwd: request.workspace.to_str().unwrap(),
        argv: vec!["/bin/sleep".into(), "600".into()],
        env: Default::default(),
    };
    servers.terminals.server_open(late).await.unwrap();
    until("the late program ends", || {
        fixture.core.records().is_empty().then_some(())
    })
    .await;
    until("the looks rest again", || {
        (!servers.has_work()).then_some(())
    })
    .await;
}

/// A person decides to keep a server while somebody else is about to end it, or already does.
#[tokio::test]
async fn keep_running_and_a_stop_take_turns() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    let id = (servers.start(request).await.unwrap().server.server).server_id;
    let key = servers.store.get(&id).unwrap().unwrap().dedup_key;

    let busy = servers.lock(&key).await;
    let project = ProjectId::from("prj_1");
    let mut all = std::pin::pin!(servers.stop_all(Some(&project), false));
    assert!(is_waiting(&mut all).await, "it waits for the server");
    (servers.store)
        .update(&id, |row| row.keep_running = true)
        .unwrap();
    drop(busy);
    let all = all.await.unwrap();
    assert_eq!(all.skipped_keep_running, std::slice::from_ref(&id));
    assert!(all.stopped.is_empty() && servers.store.get(&id).unwrap().unwrap().is_active());

    let (held, release) = fixture.core.hold_next_kill();
    let stop = tokio::spawn({
        let (servers, id) = (servers.clone(), id.clone());
        async move { servers.stop(&id, None).await }
    });
    held.await.unwrap();
    let mut keep = std::pin::pin!(servers.set_keep_running(&id, false));
    assert!(is_waiting(&mut keep).await, "it waits for the stop");
    release.send(()).unwrap();
    stop.await.unwrap().unwrap();
    assert_eq!(keep.await.unwrap().server.status, Status::Stopped);
}

/// True when it cannot finish yet.
async fn is_waiting<F: Future>(work: &mut std::pin::Pin<&mut F>) -> bool {
    std::future::poll_fn(|context| std::task::Poll::Ready(work.as_mut().poll(context).is_pending()))
        .await
}

/// herdr-core restarts on its own, and nobody opens a terminal.
#[tokio::test]
async fn forgotten_programs_are_found_when_herdr_core_comes_back_soon() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    let server = servers.start(request).await.unwrap().server;
    drop(servers);
    let store = ProjectServerStore::new(fixture.dir.path());
    store.remove(&server.server.server_id).unwrap();
    let away = fixture.dir.path().join("away");
    std::fs::rename(&fixture.core.socket, &away).unwrap();
    let servers = fixture.host();
    until("it is found away", || *locked(&servers.core_away)).await;
    assert!(port_answers(server.port) && servers.has_work());
    std::fs::rename(&away, &fixture.core.socket).unwrap();
    until("it ends", || (!port_answers(server.port)).then_some(())).await;
}

/// As on macOS, which hides the environment of its own programs. Here the program drops the marker itself.
#[tokio::test]
async fn a_server_without_a_visible_marker_outlives_a_pause_of_herdr_core() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let mut request = fixture.request("prj_1", "loopback");
    request.command = format!("unset GOAT_SERVER_ID; {}", request.command);
    let server = servers.start(request).await.unwrap().server;
    let id = server.server.server_id;
    let row = servers.store.get(&id).unwrap().unwrap();
    assert!(
        !servers.terminals.server_has_process(&id).await,
        "it is hidden"
    );
    drop(servers);
    // A new host has not seen its processes either.
    let away = fixture.dir.path().join("away");
    std::fs::rename(&fixture.core.socket, &away).unwrap();
    let servers = fixture.host();
    (servers
        .look_at(std::slice::from_ref(&row), true, false)
        .await)
        .unwrap();
    assert!(servers.store.get(&id).unwrap().unwrap().is_active());
    assert!(port_answers(server.port));
    std::fs::rename(&away, &fixture.core.socket).unwrap();
    servers.stop(&id, None).await.unwrap();
    assert!(!port_answers(server.port));
}

#[tokio::test]
async fn one_that_cannot_be_ended_keeps_no_other_from_being_ended() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    let server = servers.start(request).await.unwrap().server;
    drop(servers);
    let store = ProjectServerStore::new(fixture.dir.path());
    store.remove(&server.server.server_id).unwrap();
    // The first one is in the list, but herdr-core refuses to end it.
    let real = fixture.core.records().remove(0);
    let mut stuck = real.clone();
    stuck["address"] = serde_json::json!("not an address");
    stuck["labels"]["goat2.server_id"] = serde_json::json!("srv_stuck");
    let list = serde_json::json!({"terminals": [stuck, real]});
    fixture.core.list_result(Some(list));
    let servers = fixture.host();
    servers.sweep().await.unwrap_err();
    until("the other one ends", || {
        (!port_answers(server.port)).then_some(())
    })
    .await;
    assert!(locked(&servers.sweep_until).is_some(), "it is tried again");
}

/// As on macOS, where the sockets of a program are closed a moment after it is no longer listed.
#[tokio::test]
async fn a_restart_waits_until_the_old_port_is_closed() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "loopback");
    let server = servers.start(request).await.unwrap().server;
    let id = server.server.server_id;
    servers.stop(&id, None).await.unwrap();
    let closing = port::listen(([127, 0, 0, 1], server.port).into()).unwrap();
    let mut restart = std::pin::pin!(servers.restart(&id, None));
    let early = tokio::time::timeout(Duration::from_millis(300), &mut restart).await;
    assert!(early.is_err(), "it waits");
    drop(closing);
    let again = restart.await.unwrap();
    assert_eq!(
        (again.port, again.server.status),
        (server.port, Status::Running)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_server_runs_until_its_last_thread_has_ended() {
    let fixture = Fixture::new().await;
    let servers = fixture.host();
    let request = fixture.request("prj_1", "first-thread-ends");
    let server = servers.start(request).await.unwrap().server;
    assert_eq!(server.server.status, Status::Running);
    let id = server.server.server_id;
    let (_, logs) = servers.logs(&id, None).await.unwrap();
    let child = logs.lines().find_map(|line| line.strip_prefix("child="));
    let child: u32 = child.unwrap().parse().unwrap();
    until("the first thread ends", || {
        let stat = std::fs::read_to_string(format!("/proc/{child}/stat")).unwrap();
        stat.contains(") Z ").then_some(())
    })
    .await;
    assert!(port_answers(server.port));
    let child = SeenProcess::now(child).unwrap();
    assert!(child.is_running());
    let row = servers.store.get(&id).unwrap().unwrap();
    for _ in 0..4 {
        (servers
            .look_at(std::slice::from_ref(&row), true, true)
            .await)
            .unwrap();
    }
    let row = servers.store.get(&id).unwrap().unwrap();
    assert_eq!((row.status, row.exit_reason), (Status::Running, None));
    servers.stop(&id, None).await.unwrap();
    assert!(!child.is_running() && !port_answers(server.port));
}
