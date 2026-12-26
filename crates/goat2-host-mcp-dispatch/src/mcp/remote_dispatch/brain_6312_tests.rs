//! #6312: the Pool's main bot dispatches to every machine of a Pen 2 fleet. Two refusals blocked
//! every fenced write there:
//!
//! - a receiver compared the fence's machine (a GOAT device id) with the sender's Pen node id, so a
//!   Raft voter refused with `brain_fence_mismatch`;
//! - a receiver outside the Pool's control record (a non-voter of the fleet) had no lease of the
//!   sender to check and refused with `brain_fenced`.
//!
//! Here every machine's Pen node id differs from its device id, as in production.
use super::*;
use std::collections::BTreeMap;

const SENDER_PEN: &str = "pen-solo";
const RECEIVER_PEN: &str = "pen-b";
const OUTSIDE: &str = "m-outside";
const OUTSIDE_PEN: &str = "pen-outside";
const CONFIRM_CAP: &str = "remote_dispatch.brain_fence_confirm/1";

/// One machine's Pen 2 view: the machines it dials (by device id: the host, its Pen node id and the
/// capabilities its hello advertises), its own Pen node id (what they see as the sender) and the
/// Pen nodes it has bound to device ids.
struct Fleet {
    me_pen: &'static str,
    targets: BTreeMap<&'static str, (Host, &'static str, Vec<String>)>,
    bound: BTreeMap<&'static str, &'static str>,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Fleet {
    fn new(me_pen: &'static str, bound: &[(&'static str, &'static str)]) -> Self {
        Self {
            me_pen,
            targets: BTreeMap::new(),
            bound: bound.iter().copied().collect(),
            seen: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn dials(
        mut self,
        device: &'static str,
        host: &Host,
        pen: &'static str,
        caps: Vec<String>,
    ) -> Self {
        self.targets.insert(device, (host.clone(), pen, caps));
        self
    }
}

#[async_trait]
impl PeerDialer for Fleet {
    async fn open_rpc_stream(&self, wanted: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (device, (target, pen, caps)) = self
            .targets
            .iter()
            .find(|(device, (_, pen, _))| **device == wanted || *pen == wanted)
            .map(|(device, target)| (*device, target.clone()))
            .ok_or_else(|| RemoteDialError::UnknownPeer(wanted.into()))?;
        let (client, server) = tokio::io::duplex(1 << 16);
        let (me_pen, seen) = (self.me_pen, self.seen.clone());
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: caps,
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: device.into(),
                    name: device.into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                seen.lock()
                    .unwrap()
                    .push(serde_json::from_str(&text).unwrap());
                let req: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                let from = Peer {
                    node_id: me_pen.into(),
                    name: me_pen.into(),
                };
                let resp = handle_peer_rpc(&target, &from, req).await;
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await;
            }
        });
        Ok(OpenedPeerStream {
            stream: crate::ws::peer::peer_io(Vec::new(), client),
            peer_node_id: pen.into(),
            peer_name: device.into(),
            expect_device: Some(device.into()),
        })
    }

    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.bound
            .iter()
            .find(|(_, device)| **device == device_id)
            .map(|(pen, _)| (*pen).to_owned())
    }

    fn is_bound_peer(&self, node_id: &str) -> bool {
        self.bound.contains_key(node_id)
    }

    fn bound_peer_identity(&self, node_id: &str) -> Option<(String, String)> {
        self.bound
            .get(node_id)
            .map(|device| ((*device).to_owned(), (*device).to_owned()))
    }
}

fn fenced_caps() -> Vec<String> {
    vec![
        MESH_CAP_REMOTE_DISPATCH.to_owned(),
        MESH_CAP_REMOTE_DISPATCH_INTERACTION.to_owned(),
        MESH_CAP_REMOTE_DISPATCH_LINEAGE.to_owned(),
        goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_SESSION_CAPS.to_owned(),
        goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE.to_owned(),
    ]
}

fn launch_on(host: &str, title: &str) -> crate::api::ThreadLaunchArgs {
    crate::api::ThreadLaunchArgs {
        host: Some(host.into()),
        ..launch(title)
    }
}

fn direct_launch(caller: &ThreadId, n: &str, brain: Option<PeerBrainFence>) -> PeerRpcRequest {
    PeerRpcRequest {
        req_id: format!("rpc-6312-{n}"),
        body: PeerRpcBody::LaunchThread {
            exchange: None,
            caller_thread_id: caller.clone(),
            caller_runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            correlation_id: format!("corr-6312-{n}"),
            work_kind: RemoteWorkKind::Launch,
            title: format!("direct {n}"),
            project_id: None,
            cwd: None,
            scratch: Some(true),
            model_selection: Some(goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            fallback_model_selection: None,
            account_selector: None,
            runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            interaction_mode: None,
            workspace_strategy: None,
            message: None,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::None,
            client_request_id: None,
            caller_thread_title: None,
            launched_by: None,
            bot_work_kind: None,
            personal_origin: false,
            inside_origin: false,
            grant: None,
            attachments: Vec::new(),
        },
        brain_fence: brain,
    }
}

fn refusal(r: &PeerRpcResponse) -> Option<&str> {
    r.error.as_ref().map(|e| e.reason.as_str())
}

/// Bug 1 (a Raft voter refused `brain_fence_mismatch`): the receiver shares the sender's record and
/// knows the sender only by its Pen node. It checks the fence against the device bound to that Pen
/// node, so the main bot's launch runs. A fence naming another device, and a Pen node without a
/// binding claiming the sender's device, are still refused before anything runs.
#[tokio::test]
async fn a_fence_is_checked_against_the_device_bound_to_the_pen_proved_sender() {
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();
    let to_receiver = Fleet::new(SENDER_PEN, &[(RECEIVER_PEN, RECEIVER)]).dials(
        RECEIVER,
        &p.receiver,
        RECEIVER_PEN,
        fenced_caps(),
    );
    let seen = to_receiver.seen.clone();
    p.sender.set_peer_dialer(Arc::new(to_receiver));
    p.receiver
        .set_peer_dialer(Arc::new(Fleet::new(RECEIVER_PEN, &[(SENDER_PEN, SENDER)])));

    let before = p.receiver_cards();
    let ok = p
        .sender
        .mcp()
        .thread_launch(&p.bot, launch("pen identity"))
        .await;
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    assert_eq!(
        p.receiver_cards(),
        before + 1,
        "the launch ran on the receiver"
    );
    let wire = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        wire["brainFence"]["machine"], SENDER,
        "the fence names the device"
    );

    let claim = |machine: &str| PeerBrainFence {
        bot_id: "goat".into(),
        machine: machine.into(),
        fence: fence.fence,
    };
    let from = |node: &str| Peer {
        node_id: node.into(),
        name: node.into(),
    };
    let before = p.receiver_cards();
    let other = handle_peer_rpc(
        &p.receiver,
        &from(SENDER_PEN),
        direct_launch(&p.bot.thread_id, "other", Some(claim("m-other"))),
    )
    .await;
    assert_eq!(refusal(&other), Some("brain_fence_mismatch"), "{other:?}");
    let stranger = handle_peer_rpc(
        &p.receiver,
        &from("pen-stranger"),
        direct_launch(&p.bot.thread_id, "stranger", Some(claim(SENDER))),
    )
    .await;
    assert_eq!(
        refusal(&stranger),
        Some("brain_fence_mismatch"),
        "{stranger:?}"
    );
    assert_eq!(p.receiver_cards(), before, "no refused request ran");
    p.shutdown().await;
}

struct Outside {
    host: Host,
    cp: Arc<crate::control_plane::ControlPlaneHandle>,
    _dir: tempfile::TempDir,
}

impl Outside {
    /// A Pool-on machine with its own control record, which does not list the sender.
    async fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = open_host(dir.path(), OUTSIDE).await;
        let cp = crate::control_plane::ControlPlaneHandle::start(
            crate::control_plane::ControlPlaneConfig::standalone(
                dir.path().to_path_buf(),
                OUTSIDE.into(),
            ),
        )
        .await
        .unwrap();
        cp.wait_for_leader(Duration::from_secs(10))
            .await
            .expect("the outside record elects its leader");
        assert!(host.mesh_state().control_plane().set(cp.clone()).is_ok());
        host.bot_services()
            .pool_on
            .store(true, std::sync::atomic::Ordering::Relaxed);
        Self {
            host,
            cp,
            _dir: dir,
        }
    }

    fn cards(&self) -> usize {
        self.host.store().cards().len()
    }

    async fn shutdown(self) {
        self.host.shutdown().await;
        self.cp.shutdown().await;
    }
}

/// Bug 2 (a non-voter refused `brain_fenced`): a receiver whose own record does not list the sender
/// cannot check the sender's lease itself, so it asks the sender's machine to confirm the fence
/// with its Pool's quorum and runs the launch inside that answer's time. A stale fence is refused
/// there before anything runs, and so is any fence when the sender cannot confirm it (an older
/// build): nothing runs unconfirmed.
#[tokio::test]
async fn a_receiver_outside_the_senders_record_asks_the_sender_to_confirm_its_fence() {
    let p = pair(true).await;
    let outside = Outside::open().await;
    let fence = held(&p.sender).unwrap();
    p.sender.set_peer_dialer(Arc::new(
        Fleet::new(SENDER_PEN, &[(OUTSIDE_PEN, OUTSIDE)]).dials(
            OUTSIDE,
            &outside.host,
            OUTSIDE_PEN,
            fenced_caps(),
        ),
    ));
    let back = |caps: Vec<String>| {
        Arc::new(
            Fleet::new(OUTSIDE_PEN, &[(SENDER_PEN, SENDER)])
                .dials(SENDER, &p.sender, SENDER_PEN, caps),
        )
    };
    let all_caps = || {
        goat2_host_peer::peer::MESH_CAPABILITIES
            .iter()
            .map(|c| (*c).to_owned())
            .collect::<Vec<_>>()
    };
    outside.host.set_peer_dialer(back(all_caps()));

    let before = outside.cards();
    let ok = p
        .sender
        .mcp()
        .thread_launch(&p.bot, launch_on(OUTSIDE, "outside"))
        .await;
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    assert_eq!(
        outside.cards(),
        before + 1,
        "the launch ran outside the record"
    );

    // Stale: the sender still believes a permit under a fence its record no longer has.
    let stale = fence.fence + 1_000;
    set_held(
        &p.sender,
        Some(HeldBrain {
            fence: stale,
            ..fence.clone()
        }),
    );
    set_permit(
        &p.sender,
        &p.bot.thread_id,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: Pair::wall_now() + 60_000,
            fence: stale,
        })),
    );
    let before = outside.cards();
    let refused = p
        .sender
        .mcp()
        .thread_launch(&p.bot, launch_on(OUTSIDE, "stale"))
        .await;
    assert_eq!(reason(&refused), Some("brain_fenced"), "{refused:?}");
    assert_eq!(outside.cards(), before, "nothing ran on a stale fence");

    // A sender that cannot confirm its fence (an older build): refused unconfirmed.
    p.renew().await;
    outside.host.set_peer_dialer(back(
        all_caps()
            .into_iter()
            .filter(|c| c != CONFIRM_CAP)
            .collect(),
    ));
    let current = held(&p.sender).unwrap();
    let from_sender = Peer {
        node_id: SENDER_PEN.into(),
        name: SENDER_PEN.into(),
    };
    let claim = PeerBrainFence {
        bot_id: "goat".into(),
        machine: SENDER.into(),
        fence: current.fence,
    };
    let before = outside.cards();
    let old = handle_peer_rpc(
        &outside.host,
        &from_sender,
        direct_launch(&p.bot.thread_id, "old", Some(claim)),
    )
    .await;
    assert_eq!(refusal(&old), Some("brain_unverified"), "{old:?}");
    assert_eq!(outside.cards(), before, "nothing ran unconfirmed");
    outside.shutdown().await;
    p.shutdown().await;
}

/// Runs `body` on the receiver as the Pen-proved sender inside a fenced call's deadline, holds it
/// at `point` (right after its receipt or right before its effect), runs the deadline out there
/// and lets it go on.
async fn late_at(p: &Pair, point: &str, body: PeerRpcBody) -> PeerRpcResponse {
    use goat2_engine_api::brain_deadline::test_clock;
    let deadline = test_clock::deadline(Duration::from_secs(3600));
    let (reached, release) = p.receiver.mesh_state().remote_dispatch().pause_at(point);
    let receiver = p.receiver.clone();
    let task = tokio::spawn(async move {
        let from = Peer {
            node_id: SENDER.into(),
            name: SENDER.into(),
        };
        goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
            .scope(
                deadline,
                handle_peer_rpc_body(&receiver, &from, "rpc-late".into(), body, None),
            )
            .await
    });
    reached.await.expect("the call reached its pause point");
    test_clock::expire(deadline);
    drop(release);
    task.await.unwrap()
}

/// The same call inside a deadline that holds.
async fn in_time(p: &Pair, body: PeerRpcBody) -> PeerRpcResponse {
    let open = goat2_engine_api::brain_deadline::test_clock::deadline(Duration::from_secs(3600));
    let from = Peer {
        node_id: SENDER.into(),
        name: SENDER.into(),
    };
    goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
        .scope(
            open,
            handle_peer_rpc_body(&p.receiver, &from, "rpc-open".into(), body, None),
        )
        .await
}

/// A thread the sender's main bot launched on the receiver (so the sender may control it there).
async fn launched_on_receiver(p: &Pair, title: &str) -> ThreadId {
    let launched = p.sender.mcp().thread_launch(&p.bot, launch(title)).await;
    let SurfaceResult::Ok { value, .. } = launched else {
        panic!("launch failed: {launched:?}");
    };
    ThreadId::new(value["threadId"].as_str().unwrap())
}

/// Review P1 (#6312): a keyed launch whose fence ran out while its receipt was written creates
/// nothing, and a retry of the same key inside a live fence creates the thread once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_whose_fence_ran_out_after_its_receipt_creates_nothing() {
    let p = pair(true).await;
    let mut req = direct_launch(&p.bot.thread_id, "reserved", None);
    if let PeerRpcBody::LaunchThread {
        client_request_id, ..
    } = &mut req.body
    {
        *client_request_id = Some("late-reserved".into());
    }
    let before = p.receiver_cards();
    let late = late_at(&p, "remote_launch_reserved", req.body.clone()).await;
    assert_eq!(refusal(&late), Some("brain_fenced"), "{late:?}");
    assert_eq!(
        p.receiver_cards(),
        before,
        "no thread after the fence ran out"
    );
    let retry = in_time(&p, req.body).await;
    assert!(retry.ok, "{retry:?}");
    assert_eq!(p.receiver_cards(), before + 1, "the retry made it once");
    p.shutdown().await;
}

/// Review P1 (#6312): a direct organize (pin) whose fence ran out while its receipt was written
/// changes nothing, and the key stays free for a retry inside a live fence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_organize_whose_fence_ran_out_after_its_receipt_changes_nothing() {
    let p = pair(true).await;
    let thread = launched_on_receiver(&p, "to pin").await;
    let pin = || PeerRpcBody::OrganizeThread {
        caller_thread_id: p.bot.thread_id.clone(),
        caller_runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
        input: serde_json::from_value(json!({
            "action": "pin",
            "threadId": thread,
            "clientRequestId": "pin-late",
        }))
        .unwrap(),
    };
    let late = late_at(&p, "remote_organize_reserved", pin()).await;
    assert_eq!(refusal(&late), Some("brain_fenced"), "{late:?}");
    let card = || p.receiver.store().card(&thread).unwrap();
    assert!(
        card().pinned_at.is_none(),
        "not pinned after the fence ran out"
    );
    let retry = in_time(&p, pin()).await;
    assert!(retry.ok, "{retry:?}");
    assert!(card().pinned_at.is_some(), "the retry pinned it");
    p.shutdown().await;
}

/// Waits deterministically (via thread live-event subscription, zero fixed sleeps) until `thread`
/// has an active run recorded on its store card.
async fn wait_active_run(host: &Host, thread: &ThreadId) -> goat2_contracts::RunId {
    let (mut live, _) = host.watch(thread);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(run_id) = host.store().card(thread).and_then(|c| c.active_run_id) {
                return run_id;
            }
            match live.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    tokio::task::yield_now().await;
                }
            }
        }
    })
    .await
    .expect("launched thread did not record an active run within 10s")
}

/// Review P1 (#6312): a remote force stop whose fence runs out before the thread takes it stops
/// nothing (the thread's actor drops it), and the receiver answers it as fenced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_force_stop_taken_after_the_fence_ran_out_stops_nothing() {
    let p = pair(true).await;
    let thread = launched_on_receiver(&p, "to force stop").await;
    let force = || PeerRpcBody::ForceStopThread {
        caller_thread_id: p.bot.thread_id.clone(),
        thread_id: thread.clone(),
        run_id: None,
        reason: Some("late".into()),
        caller_runtime_mode: None,
    };
    let run = || p.receiver.store().card(&thread).unwrap().active_run_id;
    let before = wait_active_run(&p.receiver, &thread).await;
    let late = late_at(&p, "remote_force_stop", force()).await;
    assert_eq!(refusal(&late), Some("brain_fenced"), "{late:?}");
    assert_eq!(run(), Some(before), "the run was not stopped");
    let stopped = in_time(&p, force()).await;
    assert!(stopped.ok, "{stopped:?}");
    p.shutdown().await;
}

/// Review round 2 (#6312): the commit points themselves check a fenced call's deadline, after any
/// wait before them (workspace staging, the thread's write lock): a thread is never created and a
/// direct organize never lands once the deadline has run out.
#[tokio::test]
async fn a_thread_is_never_created_after_the_call_deadline() {
    use goat2_engine_api::brain_deadline::test_clock;
    use goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE;
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), SENDER).await;
    let expired = test_clock::deadline(Duration::from_secs(3600));
    test_clock::expire(expired);
    let new = |title: &str| crate::core::commands::NewThread {
        kind: ThreadKind::User,
        title: title.into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: crate::core::commands::engine_config(
            &goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            goat2_contracts::RuntimeMode::FullAccess,
            dir.path().display().to_string(),
        ),
        project_id: None,
    };
    let before = host.store().cards().len();
    let late = CALL_BRAIN_DEADLINE.sync_scope(expired, || {
        crate::core::commands::create_thread(&host, None, new("late"))
    });
    assert!(late.is_err(), "{late:?}");
    assert_eq!(
        host.store().cards().len(),
        before,
        "no thread after the deadline"
    );

    host.shutdown().await;
}

/// Review round 2 (#6312): a direct organize is decided under the thread's write lock and
/// changes nothing once the fenced call's deadline has run out.
#[tokio::test]
async fn a_direct_organize_never_lands_after_the_call_deadline() {
    use goat2_engine_api::brain_deadline::test_clock;
    use goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE;
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), SENDER).await;
    let expired = test_clock::deadline(Duration::from_secs(3600));
    test_clock::expire(expired);
    let new = |title: &str| crate::core::commands::NewThread {
        kind: ThreadKind::User,
        title: title.into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: crate::core::commands::engine_config(
            &goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            goat2_contracts::RuntimeMode::FullAccess,
            dir.path().display().to_string(),
        ),
        project_id: None,
    };
    let thread = crate::core::commands::create_thread(&host, None, new("to pin"))
        .unwrap()
        .id;
    let pin = || {
        serde_json::from_value(json!({
            "action": "pin",
            "threadId": thread,
            "clientRequestId": "pin-commit",
        }))
        .unwrap()
    };
    let full = goat2_contracts::RuntimeMode::FullAccess;
    let late = CALL_BRAIN_DEADLINE.sync_scope(expired, || {
        host.apply_outside_client_organize(&thread, pin(), &full)
    });
    assert_eq!(reason(&late), Some("brain_fenced"), "{late:?}");
    assert!(host.store().card(&thread).unwrap().pinned_at.is_none());
    let open = test_clock::deadline(Duration::from_secs(3600));
    let pinned = CALL_BRAIN_DEADLINE.sync_scope(open, || {
        host.apply_outside_client_organize(&thread, pin(), &full)
    });
    assert!(matches!(pinned, SurfaceResult::Ok { .. }), "{pinned:?}");
    assert!(host.store().card(&thread).unwrap().pinned_at.is_some());
    host.shutdown().await;
}

/// The thread's launcher on another machine, as this machine's Pen bindings know it.
struct Launcher;

#[async_trait]
impl PeerDialer for Launcher {
    async fn open_rpc_stream(&self, wanted: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::UnknownPeer(wanted.into()))
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == SENDER_PEN
    }
}

/// Review round 2 (#6312): a remote force stop of a busy thread tears its engine down from outside
/// the actor only by the local rule (the named run still runs) and only inside the sender's brain
/// fence. Neither a stop naming a run that already ended nor one whose fence ran out touches the
/// current run's engine.
#[tokio::test(start_paused = true)]
async fn a_remote_force_stop_tears_down_only_the_named_live_run_inside_its_fence() {
    use crate::core::mcp_ops::task_cancel_pending_start_tests::{fixture, send_input};
    use crate::engine::fake::FakeCall;
    use goat2_engine_api::brain_deadline::test_clock;
    let fx = fixture(|_| {}).await;
    send_input(&fx.host, &fx.child).await;
    let run = loop {
        if let Some(run) = fx
            .host
            .store()
            .card(&fx.child)
            .and_then(|c| c.active_run_id)
        {
            break run;
        }
        tokio::task::yield_now().await;
    };
    let origin = ThreadId::new("thr_origin_6312");
    fx.host.set_peer_dialer(Arc::new(Launcher));
    {
        let svc = fx.host.mesh_state().remote_dispatch();
        let mut state = svc.state.lock().unwrap();
        state.persisted.origin_bindings.insert(
            fx.child.as_str().to_owned(),
            RemoteOriginBinding {
                thread_id: fx.child.clone(),
                origin_peer_node_id: SENDER_PEN.into(),
                origin_peer_name: SENDER.into(),
                origin_thread_id: origin.clone(),
                origin_thread_title: None,
                correlation_id: "corr-6312-force".into(),
                notify_on_completion: false,
                report_delivery: ReportDeliveryMode::None,
                work_kind: RemoteWorkKind::Launch,
                runtime_mode_ceiling: goat2_contracts::RuntimeMode::FullAccess,
                next_report_seq: 0,
                report_receipts: Default::default(),
                created_at: crate::util::now_rfc3339(),
                completion_seq: None,
                personal_origin: false,
                inside_origin: false,
            },
        );
    }
    // The actor waits on an engine that never answers a steer: it cannot take a stop meanwhile.
    let steer_hold = fx.fake.hold_steers();
    let host = fx.host.clone();
    let child = fx.child.clone();
    let steer = tokio::spawn(async move {
        crate::api::WsHost::command(
            &host,
            goat2_contracts::ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r-steer-6312".into(),
                client_request_id: "steer-6312".into(),
                thread_id: child,
                text: "also check the tests".into(),
                mode: goat2_contracts::InputMode::Steer,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            },
        )
        .await
    });
    while !fx
        .fake
        .calls()
        .iter()
        .any(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == &fx.child))
    {
        tokio::task::yield_now().await;
    }
    let teardowns = || {
        fx.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::ForceShutdown { thread_id, .. } if thread_id == &fx.child))
            .count()
    };
    let force = |run_id: goat2_contracts::RunId| PeerRpcBody::ForceStopThread {
        caller_thread_id: origin.clone(),
        thread_id: fx.child.clone(),
        run_id: Some(run_id),
        reason: Some("6312".into()),
        caller_runtime_mode: None,
    };
    let from = Peer {
        node_id: SENDER_PEN.into(),
        name: SENDER.into(),
    };

    // A run that already ended: the current run's engine stays.
    let ended = handle_peer_rpc_body(
        &fx.host,
        &from,
        "rpc-ended".into(),
        force(goat2_contracts::RunId::new("run-ended")),
        None,
    )
    .await;
    assert!(ended.ok, "{ended:?}");
    assert_eq!(ended.value.as_ref().unwrap()["status"], "pending");
    assert_eq!(
        teardowns(),
        0,
        "a stop for an ended run tore the current run down"
    );

    // The current run, but the sender's fence runs out before the fallback.
    let deadline = test_clock::deadline(Duration::from_secs(3600));
    let (reached, release) = fx
        .host
        .mesh_state()
        .remote_dispatch()
        .pause_at("remote_force_stop");
    let host = fx.host.clone();
    let body = force(run.clone());
    let late = tokio::spawn(async move {
        goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
            .scope(
                deadline,
                handle_peer_rpc_body(&host, &from, "rpc-late".into(), body, None),
            )
            .await
    });
    reached.await.unwrap();
    test_clock::expire(deadline);
    drop(release);
    let late = late.await.unwrap();
    assert!(late.ok, "{late:?}");
    assert_eq!(late.value.as_ref().unwrap()["status"], "pending");
    assert_eq!(teardowns(), 0, "a fenced-out stop tore the engine down");
    assert_eq!(
        fx.host.store().card(&fx.child).unwrap().active_run_id,
        Some(run),
        "the run still runs"
    );
    steer_hold.release();
    let _ = steer.await;
    fx.host.shutdown().await;
}

/// Review round 3 (#6312): a remote reparent (a display move) is decided under the thread's write
/// locks and moves nothing once the fenced call's deadline has run out.
#[tokio::test]
async fn a_display_move_never_lands_after_the_call_deadline() {
    use goat2_engine_api::brain_deadline::test_clock;
    use goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE;
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), SENDER).await;
    let new = |title: &str| crate::core::commands::NewThread {
        kind: ThreadKind::User,
        title: title.into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: crate::core::commands::engine_config(
            &goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            goat2_contracts::RuntimeMode::FullAccess,
            dir.path().display().to_string(),
        ),
        project_id: None,
    };
    let parent = crate::core::commands::create_thread(&host, None, new("parent"))
        .unwrap()
        .id;
    let child = crate::core::commands::create_thread(&host, None, new("child"))
        .unwrap()
        .id;
    let full = goat2_contracts::RuntimeMode::FullAccess;
    let expired = test_clock::deadline(Duration::from_secs(3600));
    test_clock::expire(expired);
    let late = CALL_BRAIN_DEADLINE.sync_scope(expired, || {
        host.set_thread_parent(&child, Some(&parent), Some(&full), Some(&full))
    });
    assert_eq!(reason(&late), Some("brain_fenced"), "{late:?}");
    let organized = || {
        host.store()
            .card(&child)
            .unwrap()
            .organized_parent_thread_id
    };
    assert_eq!(organized(), None, "not moved after the deadline");
    let open = test_clock::deadline(Duration::from_secs(3600));
    let moved = CALL_BRAIN_DEADLINE.sync_scope(open, || {
        host.set_thread_parent(&child, Some(&parent), Some(&full), Some(&full))
    });
    assert!(matches!(moved, SurfaceResult::Ok { .. }), "{moved:?}");
    assert_eq!(organized(), Some(Some(parent)));
    host.shutdown().await;
}
