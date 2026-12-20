//! Backlog P2 "Let thread.status and thread.wait reach remote threads like thread.read": a remote
//! `thread.wait` without reply arguments (a run's end, `runId`, `untilDelegatedWorkSettled`) runs
//! on the machine that holds the thread (`remote_dispatch.wait_run/1`), under the authorization of a
//! remote `thread.read` and `thread.status`: the launcher, or any thread of a full peer
//! (`RemoteThreads`). GOAT 1 forwards every remote wait to the remote host's `goat_thread_wait`
//! with a 60 s answer margin (apps/server/src/mcp/HostThreadsMcpService.ts:729-760 @0356c495278).

use super::delegation_delivery::connect;
use super::*;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, MeshHello};
use goat2_host::api::ThreadWaitArgs;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;

fn remote_run_wait(id: &ThreadId, host: &str, run: Option<RunId>, ms: u64) -> ThreadWaitArgs {
    ThreadWaitArgs {
        thread_id: id.clone(),
        timeout_ms: Some(ms),
        host: Some(host.into()),
        run_id: run,
        until_delegated_work_settled: None,
        after_seq: None,
        input_id: None,
        return_reply: None,
    }
}

/// A thread on machine A that never launched or touched a thread on machine B checks it and waits
/// for its run to end there, as a full peer; a worker member is refused both.
#[tokio::test]
async fn a_remote_wait_follows_a_run_to_its_end_on_the_other_machine() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&peer_a, &peer_b);
    let (_, watcher) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "rrw-watcher",
        "Watcher on A",
        RuntimeMode::Auto,
    )
    .await;
    let (target, _) = create_active_thread(
        &peer_b.host,
        &peer_b.fake,
        "rrw-target",
        "Target on B",
        RuntimeMode::Auto,
    )
    .await;

    // Status: no origin binding, only the full peer's RemoteThreads grant.
    let status = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_status(
                &watcher,
                ThreadStatusArgs {
                    thread_id: target.clone(),
                    host: Some("peer-b".into()),
                },
            )
            .await,
    );
    assert_eq!(status["host"], "peer-b", "{status}");
    assert_eq!(status["busy"], true, "{status}");
    let run = RunId::new(
        status["activeRunId"]
            .as_str()
            .expect("the target's active run")
            .to_owned(),
    );

    // The run is still going: the peer's own deadline answers, well inside the answer margin.
    let timed_out = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_wait(&watcher, remote_run_wait(&target, "peer-b", None, 50))
            .await,
    );
    assert_eq!(timed_out["released"], "timeout", "{timed_out}");
    assert_eq!(timed_out["waitTimedOut"], true, "{timed_out}");
    assert_eq!(timed_out["host"], "peer-b", "{timed_out}");

    // Waiting on that run: it ends on B, and the wait answers with its outcome. Named by runId, the
    // answer is the same whether the run ends before or after the peer starts to watch.
    let host = peer_a.host.clone();
    let (me, args) = (
        watcher.clone(),
        remote_run_wait(&target, "peer-b", Some(run.clone()), 30_000),
    );
    let waiter = tokio::spawn(async move { host.mcp().thread_wait(&me, args).await });
    assert!(peer_b.fake.finish_turn(&target, "done on B"));
    let ended = unwrap_ok(waiter.await.unwrap());
    assert_eq!(ended["released"], "completed", "{ended}");
    assert_eq!(ended["runId"], run.as_str(), "{ended}");
    assert_eq!(ended["outcome"], "completed", "{ended}");
    assert_eq!(ended["host"], "peer-b", "{ended}");
    assert_eq!(ended["card"]["threadId"], target.as_str(), "{ended}");
    // The run has ended: a wait on it now finds its end in the log at once.
    let again = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_wait(
                &watcher,
                remote_run_wait(&target, "peer-b", Some(run.clone()), 30_000),
            )
            .await,
    );
    assert_eq!(again["released"], "completed", "{again}");
    assert_eq!(again["runId"], run.as_str(), "{again}");

    // A run that never existed there is a clear not-found from the owning machine.
    let missing = surface_error(
        peer_a
            .host
            .mcp()
            .thread_wait(
                &watcher,
                remote_run_wait(&target, "peer-b", Some(RunId::new("run_nope")), 1_000),
            )
            .await,
    );
    assert_eq!(missing.reason, "run_not_found", "{missing:?}");

    // A worker member keeps its limits: neither a status nor a wait for a thread it did not launch.
    peer_b.access.set_member_role("peer-a", PeerRole::Worker);
    let status_refused = surface_error(
        peer_a
            .host
            .mcp()
            .thread_status(
                &watcher,
                ThreadStatusArgs {
                    thread_id: target.clone(),
                    host: Some("peer-b".into()),
                },
            )
            .await,
    );
    assert_eq!(
        status_refused.reason, "not_authorized",
        "{status_refused:?}"
    );
    let wait_refused = surface_error(
        peer_a
            .host
            .mcp()
            .thread_wait(&watcher, remote_run_wait(&target, "peer-b", None, 1_000))
            .await,
    );
    assert_eq!(wait_refused.reason, "not_authorized", "{wait_refused:?}");

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}

/// What the scripted peer saw of one wait, and the handles the test uses to end it.
struct SeenWait {
    frame: PeerRpcRequest,
    drop_stream: oneshot::Sender<()>,
    stream_closed: oneshot::Receiver<()>,
}

/// The next wait the scripted peer took, bounded so a wait that never reaches it fails the test.
async fn next_seen(seen: &mut mpsc::UnboundedReceiver<SeenWait>) -> SeenWait {
    tokio::time::timeout(Duration::from_secs(10), seen.recv())
        .await
        .expect("the wait reached the peer within 10 s")
        .expect("the peer's channel is open")
}

/// A peer that advertises remote run waits, takes one wait frame per stream and never answers it:
/// the test either drops the stream (peer gone) or watches the caller close it (wait cancelled).
struct SilentWaitPeerDialer {
    capabilities: Vec<String>,
    seen: mpsc::UnboundedSender<SeenWait>,
}

#[async_trait]
impl PeerDialer for SilentWaitPeerDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let capabilities = self.capabilities.clone();
        let seen = self.seen.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let machine: MachineRef = serde_json::from_value(
                serde_json::json!({"nodeId": "peer-silent", "name": "Silent Mac"}),
            )
            .unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "0.0.0-silent".into(),
                },
                machine,
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(raw))) = ws.next().await else {
                return;
            };
            let frame: PeerRpcRequest = serde_json::from_str(&raw).unwrap();
            let (drop_tx, drop_rx) = oneshot::channel();
            let (closed_tx, closed_rx) = oneshot::channel();
            let _ = seen.send(SeenWait {
                frame,
                drop_stream: drop_tx,
                stream_closed: closed_rx,
            });
            tokio::select! {
                _ = drop_rx => drop(ws),
                _ = async {
                    while let Some(Ok(msg)) = ws.next().await {
                        if matches!(msg, Message::Close(_)) {
                            break;
                        }
                    }
                } => {
                    let _ = closed_tx.send(());
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "peer-silent".into(),
            peer_name: host.to_owned(),
            expect_device: None,
        })
    }
}

/// A remote run wait is bounded and fails closed: the frame carries the caller's bounded timeout
/// and no host; a peer that goes away mid-wait is a retryable `host_unavailable`, never a hang;
/// a caller that gives up closes the stream, so the peer stops watching.
#[tokio::test]
async fn a_remote_run_wait_fails_closed_when_the_peer_goes_away_and_stops_when_cancelled() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-silent"], manual_script()).await;
    let (seen_tx, mut seen) = mpsc::unbounded_channel();
    peer_a.host.set_peer_dialer(Arc::new(SilentWaitPeerDialer {
        capabilities: vec![
            "cards".into(),
            "host_status".into(),
            goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH.into(),
            "remote_dispatch.wait_reply/1".into(),
            "remote_dispatch.wait_run/1".into(),
        ],
        seen: seen_tx,
    }));
    let (_, watcher) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "rrw-silent",
        "Watcher",
        RuntimeMode::Auto,
    )
    .await;
    let target = ThreadId::new("thr_on_silent");

    // The peer goes away while it holds the wait.
    let host = peer_a.host.clone();
    let (me, args) = (
        watcher.clone(),
        ThreadWaitArgs {
            until_delegated_work_settled: Some(true),
            ..remote_run_wait(&target, "peer-silent", None, 30_000)
        },
    );
    let waiter = tokio::spawn(async move { host.mcp().thread_wait(&me, args).await });
    let held = next_seen(&mut seen).await;
    let PeerRpcBody::WaitThread {
        caller_thread_id,
        args,
    } = &held.frame.body
    else {
        panic!("a wait_thread frame: {:?}", held.frame.body);
    };
    assert_eq!(caller_thread_id, &watcher.thread_id);
    assert_eq!(args.thread_id, target);
    assert_eq!(args.host, None);
    assert_eq!(args.timeout_ms, Some(30_000));
    assert_eq!(args.until_delegated_work_settled, Some(true));
    assert!(!args.reply_mode());
    held.drop_stream.send(()).unwrap();
    let gone = surface_error(waiter.await.unwrap());
    assert_eq!(gone.reason, "host_unavailable", "{gone:?}");
    assert!(gone.retryable, "{gone:?}");

    // The caller gives up (its MCP call is dropped): the stream closes, so the peer stops too.
    let host = peer_a.host.clone();
    let (me, args) = (
        watcher.clone(),
        remote_run_wait(&target, "peer-silent", None, 30_000),
    );
    let waiter = tokio::spawn(async move { host.mcp().thread_wait(&me, args).await });
    let held = next_seen(&mut seen).await;
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(10), held.stream_closed)
        .await
        .expect("the peer saw the cancelled wait's stream close within 10 s")
        .expect("the peer reported the close");

    peer_a.host.shutdown().await;
}

/// Review P1: a caller bound only to the thread it launched (a worker member) may wait for that
/// thread's delegated work, but the wait never follows or names a child it may not read; it ends
/// with `delegatedWorkSettled: false` instead. The launcher itself may check and wait.
#[tokio::test]
async fn a_bound_launchers_settle_wait_never_follows_a_child_it_cannot_read() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let peer_b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&peer_a, &peer_b);
    let (_, coord) = create_active_thread(
        &peer_a.host,
        &peer_a.fake,
        "rrw-settle-coord",
        "Coordinator",
        RuntimeMode::FullAccess,
    )
    .await;
    let (launched, run) =
        super::remote_launch_running(&peer_a, &peer_b, &coord, "rrw-settle").await;
    // From here peer-a reaches B only through its origin binding to the launched thread.
    peer_b.access.set_member_role("peer-a", PeerRole::Worker);
    // The launched thread delegates work of its own on B: a local child, busy.
    let launched_caller = wait_for_active_caller(&peer_b.host, &peer_b.fake, &launched).await;
    let started = unwrap_ok(
        peer_b
            .host
            .mcp()
            .task_create(
                &launched_caller,
                TaskCreateArgs {
                    capabilities: None,
                    interaction_mode: None,
                    task: "child work".into(),
                    title: Some("Private child".into()),
                    cwd: Some("/tmp".into()),
                    host: None,
                    model: None,
                    target: None,
                    runtime_mode: None,
                    role: None,
                    continue_from: None,
                    isolation: None,

                    workspace_strategy: None,
                    mode: None,
                    timeout_ms: None,
                    client_request_id: Some("rrw-settle-child".into()),
                    machine: None,
                    bot_work_kind: None,
                    attachments: None,
                },
            )
            .await,
    );
    let child = ThreadId::new(started["childThreadId"].as_str().unwrap().to_owned());
    wait_for_active_caller(&peer_b.host, &peer_b.fake, &child).await;

    // The child is not the launcher's to read or check.
    let status = |thread_id: &ThreadId| ThreadStatusArgs {
        thread_id: thread_id.clone(),
        host: Some("peer-b".into()),
    };
    let refused = surface_error(
        peer_a
            .host
            .mcp()
            .thread_status(&coord, status(&child))
            .await,
    );
    assert_eq!(refused.reason, "not_authorized", "{refused:?}");
    let own = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_status(&coord, status(&launched))
            .await,
    );
    assert_eq!(own["activeRunId"], run.as_str(), "{own}");

    // Its own run ends; the busy child is not followed, so the wait answers at once.
    assert!(peer_b.fake.finish_turn(&launched, "launched work done"));
    let settled = unwrap_ok(
        peer_a
            .host
            .mcp()
            .thread_wait(
                &coord,
                ThreadWaitArgs {
                    until_delegated_work_settled: Some(true),
                    ..remote_run_wait(&launched, "peer-b", Some(run.clone()), 30_000)
                },
            )
            .await,
    );
    assert_eq!(settled["released"], "completed", "{settled}");
    assert_eq!(settled["runId"], run.as_str(), "{settled}");
    assert_eq!(settled["delegatedWorkSettled"], false, "{settled}");
    assert!(
        !settled.to_string().contains(child.as_str()),
        "the answer names a thread the caller may not read: {settled}"
    );

    peer_a.host.shutdown().await;
    peer_b.host.shutdown().await;
}
