use super::*;
use futures_util::poll;

#[tokio::test]
async fn partial_rerun_error_preserves_only_a_bounded_count() {
    for count in [0, 2, 50] {
        let (generation, _) = generation();
        let id = test_wire_id();
        let (answer, result) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let frame = serde_json::to_vec(&json!({"id":id,"error":{"code":"result_unknown","message":"ignored","acceptedRuns":count}})).unwrap();
        assert!(receive_frame(&generation, &frame));
        assert_eq!(
            result.await.unwrap(),
            Err(ForgeError::PartialRerunUnknown {
                accepted_runs: count as u8
            })
        );
    }
    for count in [json!(51), json!(-1), json!("2")] {
        let (generation, _) = generation();
        let id = test_wire_id();
        let (answer, _result) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let frame = serde_json::to_vec(&json!({"id":id,"error":{"code":"result_unknown","message":"ignored","acceptedRuns":count}})).unwrap();
        assert!(!receive_frame(&generation, &frame));
    }
}

#[test]
fn summary_labels_are_bounded_and_validated() {
    let request = PullRequestRef {
        cwd: "/repo".into(),
        host: "github.com".into(),
        repository: "acme/repo".into(),
        number: std::num::NonZeroU32::new(7).unwrap(),
    };
    let mut value = json!({"host":"github.com","repository":"acme/repo","number":7,"url":"https://github.com/acme/repo/pull/7","state":"open","title":"PR","headBranch":"topic","baseBranch":"main","isDraft":false,"updatedAt":null,"syncedAt":"2026-01-01T00:00:00Z","labels":[{"name":"bug","color":"ff0000"}]});
    assert_eq!(
        validate_summary(value.clone(), &request)
            .unwrap()
            .labels
            .unwrap()[0]
            .name,
        "bug"
    );
    value["labels"] = json!([{ "name": "release", "color": null }]);
    assert!(validate_summary(value.clone(), &request).is_ok());
    value["labels"] = json!([{ "name": "bug", "color": "bad" }]);
    assert!(validate_summary(value.clone(), &request).is_err());
    value["labels"] = json!(vec![json!({"name":"bug","color":"ff0000"}); 21]);
    assert!(validate_summary(value, &request).is_err());
}

fn generation() -> (Arc<Generation>, mpsc::Receiver<Frame>) {
    let (writer, receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
    let (status, _) = watch::channel(Status::Starting);
    let (stop, _) = watch::channel(false);
    (
        Arc::new(Generation {
            owner: Weak::new(),
            pending: Mutex::new(PendingState {
                calls: HashMap::new(),
                late: HashMap::new(),
            }),
            writer,
            frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            shutdown_slot: Arc::new(Semaphore::new(1)),
            shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
            status,
            stop,
            reader_done: watch::channel(false).0,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            timeout: Duration::from_secs(5),
            restored: Mutex::new(HashSet::new()),
            refusal_sequences: Mutex::new(HashMap::new()),
            snapshot_revisions: Mutex::new(HashMap::new()),
        }),
        receiver,
    )
}

#[test]
fn obsolete_process_group_frames_are_rejected() {
    let (generation, _) = generation();
    assert!(!receive_frame(
        &generation,
        br#"{"processGroup":{"state":"start","pgid":42}}"#
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn helper_group_is_signalled_while_exited_leader_is_unreaped() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "printf ready; read line"])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut ready = [0; 5];
    tokio::time::timeout(Duration::from_secs(10), stdout.read_exact(&mut ready))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&ready, b"ready");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"exit\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !child_exited_unreaped(pid).unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let mut signalled = false;
    signal_then_reap(&mut child, pid, |id| {
        assert_eq!(id, pid);
        assert!(
            child_exited_unreaped(id).unwrap(),
            "leader must remain unreaped at signal"
        );
        signalled = true;
    })
    .await;
    assert!(signalled);
    assert_eq!(
        child_exited_unreaped(pid).unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[tokio::test]
async fn helper_pending_limit_and_pre_dispatch_drop_are_bounded() {
    let (generation, mut receiver) = generation();
    let mut calls: Vec<_> = (0..MAX_PENDING)
        .map(|_| {
            Box::pin(generation.call(
                "pr.get",
                json!({}),
                tokio::time::Instant::now() + generation.timeout,
            ))
        })
        .collect();
    for call in &mut calls {
        assert!(poll!(call.as_mut()).is_pending());
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        while receiver.len() < MAX_PENDING {
            for call in &mut calls {
                assert!(poll!(call.as_mut()).is_pending());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        generation
            .call(
                "pr.get",
                json!({}),
                tokio::time::Instant::now() + generation.timeout
            )
            .await,
        Err(ForgeError::Busy)
    );
    assert_eq!(generation.pending.lock().unwrap().calls.len(), MAX_PENDING);
    drop(calls);
    assert!(generation.pending.lock().unwrap().calls.is_empty());
    assert!(generation.pending.lock().unwrap().late.is_empty());
    let mut queued = 0;
    while receiver.try_recv().is_ok() {
        queued += 1;
    }
    assert_eq!(queued, MAX_PENDING);
}

#[tokio::test]
async fn shutdown_has_reserved_pending_frame_and_byte_capacity() {
    let (generation, mut receiver) = generation();
    let deadline = tokio::time::Instant::now() + generation.timeout;
    let mut reads: Vec<_> = (0..MAX_PENDING)
        .map(|_| Box::pin(generation.call("pr.get", json!({}), deadline)))
        .collect();
    for read in &mut reads {
        assert!(poll!(read.as_mut()).is_pending());
    }
    tokio::time::timeout(Duration::from_secs(1), async {
        while receiver.len() < QUEUE_CAPACITY {
            for read in &mut reads {
                assert!(poll!(read.as_mut()).is_pending());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(receiver.len(), QUEUE_CAPACITY);
    let remaining = generation.frame_bytes.available_permits();
    let _ordinary_bytes = generation
        .frame_bytes
        .clone()
        .try_acquire_many_owned(remaining as u32)
        .unwrap();
    assert_eq!(generation.frame_bytes.available_permits(), 0);
    assert_eq!(generation.frame_slots.available_permits(), 0);

    let mut shutdown = Box::pin(generation.call("shutdown", json!({}), deadline));
    tokio::time::timeout(Duration::from_secs(1), async {
        while receiver.len() < QUEUE_CAPACITY + 1 {
            assert!(poll!(shutdown.as_mut()).is_pending());
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        generation.pending.lock().unwrap().calls.len(),
        MAX_PENDING + 1
    );
    assert_eq!(receiver.len(), QUEUE_CAPACITY + 1);
    assert_eq!(generation.shutdown_slot.available_permits(), 0);
    assert!(generation.shutdown_bytes.available_permits() < SHUTDOWN_BYTES);
    assert_eq!(
        generation.call("shutdown", json!({}), deadline).await,
        Err(ForgeError::Busy)
    );
    assert_eq!(
        generation.call("pr.get", json!({}), deadline).await,
        Err(ForgeError::Busy)
    );

    for _ in 0..QUEUE_CAPACITY {
        assert_eq!(
            serde_json::from_slice::<Value>(&receiver.recv().await.unwrap().bytes).unwrap()["method"],
            "pr.get"
        );
    }
    let frame = receiver.recv().await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&frame.bytes).unwrap()["method"],
        "shutdown"
    );
    drop(shutdown);
    drop(reads);
    assert!(generation.pending.lock().unwrap().calls.is_empty());
}

#[tokio::test]
async fn shutdown_drains_sixty_four_held_reads_in_order() {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let backend = Arc::new(HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    }));
    let (mut generation, receiver) = generation();
    Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
    generation.status.send_replace(Status::Ready);
    *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
    let (writer, peer) = tokio::io::duplex(16_384);
    let mut peer = BufReader::new(peer);
    let (reader, mut replies) = tokio::io::duplex(16_384);
    let writer_task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
    let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
    // Stand in for child_task's reaper; the wire and supervisor tasks are real.
    let reaper = tokio::spawn({
        let owner = backend.inner.clone();
        let generation = generation.clone();
        async move {
            let mut stop = generation.stop.subscribe();
            while !*stop.borrow_and_update() {
                stop.changed().await.unwrap();
            }
            let mut machine = owner.machine.lock().unwrap();
            assert!(matches!(&*machine, Machine::Stopping(g) if Arc::ptr_eq(g, &generation)));
            *machine = Machine::Stopped;
            owner.notify();
        }
    });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut reads: Vec<_> = (0..MAX_PENDING)
        .map(|_| Box::pin(generation.call("pr.get", json!({}), deadline)))
        .collect();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            for read in &mut reads {
                assert!(poll!(read.as_mut()).is_pending());
            }
            let all_dispatched = {
                let pending = generation.pending.lock().unwrap();
                pending.calls.len() == MAX_PENDING
                    && pending.calls.values().all(|call| call.dispatched)
            };
            if all_dispatched {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("all held reads must reach the writer");

    let mut ids = Vec::new();
    for _ in 0..MAX_PENDING {
        let mut line = String::new();
        peer.read_line(&mut line).await.unwrap();
        let frame: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(frame["method"], "pr.get");
        ids.push(frame["id"].as_u64().unwrap());
    }
    let shutdown = tokio::spawn({
        let backend = backend.clone();
        async move { backend.shutdown().await }
    });
    let mut line = String::new();
    let count = tokio::time::timeout(Duration::from_secs(2), peer.read_line(&mut line))
        .await
        .expect("shutdown must reach the writer with 64 reads held")
        .unwrap();
    assert!(count > 0, "writer closed before shutdown was sent");
    let frame: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(frame["method"], "shutdown");
    let shutdown_id = frame["id"].as_u64().unwrap();

    let mut wire = Vec::new();
    for id in ids {
        serde_json::to_writer(&mut wire, &json!({"id":id,"result":{"ok":true}})).unwrap();
        wire.push(b'\n');
    }
    serde_json::to_writer(&mut wire, &json!({"id":shutdown_id,"result":{}})).unwrap();
    wire.push(b'\n');
    replies.write_all(&wire).await.unwrap();
    for result in futures_util::future::join_all(reads).await {
        assert_eq!(result, Ok(json!({"ok":true})));
    }
    assert_eq!(shutdown.await.unwrap(), Ok(()));
    reaper.await.unwrap();
    writer_task.await.unwrap();
    drop(replies);
    reader_task.await.unwrap();
}

#[test]
fn writer_budget_counts_frame_delimiters_and_active_writes() {
    let (generation, _receiver) = generation();
    let permits: Vec<_> = (0..63)
        .map(|_| generation.try_reserve(FRAME_MAX + 1).unwrap())
        .collect();
    assert!(generation.try_reserve(FRAME_MAX + 1).is_none());
    assert_eq!(generation.frame_slots.available_permits(), 1);
    assert_eq!(generation.frame_bytes.available_permits(), FRAME_MAX - 63);
    drop(permits);
    assert_eq!(generation.frame_slots.available_permits(), QUEUE_CAPACITY);
    assert_eq!(generation.frame_bytes.available_permits(), QUEUE_BYTES);
}

#[tokio::test]
async fn dispatched_cancellation_has_distinct_ids_and_late_replies_settle_once() {
    let (generation, mut receiver) = generation();
    let mut call = Box::pin(generation.call(
        "pr.get",
        json!({}),
        tokio::time::Instant::now() + generation.timeout,
    ));
    assert!(poll!(call.as_mut()).is_pending());
    let frame = receiver.recv().await.unwrap();
    generation
        .pending
        .lock()
        .unwrap()
        .calls
        .get_mut(&frame.id)
        .unwrap()
        .dispatched = true;
    drop(call);
    let cancel = receiver.recv().await.unwrap();
    assert_ne!(cancel.id, frame.id);
    let wire: Value = serde_json::from_slice(&cancel.bytes).unwrap();
    assert_eq!(wire["params"]["targetId"], frame.id);
    // A reply for an undispatched cancellation is a protocol violation.
    let unsolicited = serde_json::to_vec(&json!({"id":cancel.id,"result":{}})).unwrap();
    assert!(!receive_frame(&generation, &unsolicited));
    generation.pending.lock().unwrap().late.insert(
        cancel.id,
        Late {
            identity: None,
            dispatched: true,
            expires: tokio::time::Instant::now() + Duration::from_secs(1),
            kind: LateKind::Cancel,
        },
    );
    let cancelled = serde_json::to_vec(
        &json!({"id":frame.id,"error":{"code":"cancelled","message":"untrusted"}}),
    )
    .unwrap();
    assert!(receive_frame(&generation, &cancelled));
    assert!(receive_frame(&generation, &unsolicited));
    assert!(!receive_frame(&generation, &cancelled));
    assert!(generation.pending.lock().unwrap().late.is_empty());
}

#[tokio::test]
async fn full_cancel_queue_and_late_limit_retire_generation() {
    for late_full in [false, true] {
        let (generation, _receiver) = generation();
        let (cancelled_id, other_id) = (test_wire_id(), test_wire_id());
        if late_full {
            let mut pending = generation.pending.lock().unwrap();
            for _ in 0..MAX_LATE {
                pending.late.insert(
                    test_wire_id(),
                    Late {
                        identity: None,
                        dispatched: true,
                        expires: tokio::time::Instant::now() + Duration::from_secs(1),
                        kind: LateKind::Request,
                    },
                );
            }
        } else {
            for _ in 0..QUEUE_CAPACITY {
                let (_slot, _bytes) = generation.try_reserve(0).unwrap();
                generation
                    .writer
                    .try_send(Frame {
                        id: test_wire_id(),
                        bytes: vec![],
                        cancellation: false,
                        fence: None,
                        deadline: tokio::time::Instant::now() + Duration::from_secs(1),
                        _slot,
                        _bytes,
                    })
                    .unwrap();
            }
        }
        let (answer, receiver) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            cancelled_id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let (other, other_receiver) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            other_id,
            Pending {
                answer: other,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        generation.cancel(cancelled_id);
        assert!(generation.retired.load(Ordering::SeqCst));
        assert!(receiver.await.is_err());
        assert_eq!(other_receiver.await.unwrap(), Err(ForgeError::Transport));
        let pending = generation.pending.lock().unwrap();
        assert!(pending.calls.is_empty());
        assert!(pending.late.is_empty());
    }
}

#[tokio::test]
async fn blocked_writer_expires_and_retires_pending_calls() {
    let (generation, receiver) = generation();
    let (writer, _unread) = tokio::io::duplex(8);
    let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
    let id = test_wire_id();
    let (answer, result) = oneshot::channel();
    generation.pending.lock().unwrap().calls.insert(
        id,
        Pending {
            answer,
            dispatched: false,
            shutdown: false,
            identity: None,
        },
    );
    let (_slot, _bytes) = generation.try_reserve(4096).unwrap();
    generation
        .writer
        .send(Frame {
            id,
            bytes: vec![b'x'; 4096],
            cancellation: false,
            fence: None,
            deadline: tokio::time::Instant::now() + Duration::from_millis(50),
            _slot,
            _bytes,
        })
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), result)
            .await
            .unwrap()
            .unwrap(),
        Err(ForgeError::Transport)
    );
    task.await.unwrap();
    assert!(generation.retired.load(Ordering::SeqCst));
}

#[tokio::test]
async fn blocked_shutdown_write_retires_the_generation_at_its_deadline() {
    let (generation, receiver) = generation();
    let (writer, _unread) = tokio::io::duplex(1);
    let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
    let (answer, other) = oneshot::channel();
    generation.pending.lock().unwrap().calls.insert(
        test_wire_id(),
        Pending {
            answer,
            dispatched: true,
            shutdown: false,
            identity: None,
        },
    );
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        generation.call(
            "shutdown",
            json!({}),
            tokio::time::Instant::now() + Duration::from_millis(50),
        ),
    )
    .await
    .expect("blocked control write must finish");
    assert_eq!(result, Err(ForgeError::Transport));
    assert_eq!(other.await.unwrap(), Err(ForgeError::Transport));
    task.await.unwrap();
    assert!(generation.retired.load(Ordering::SeqCst));
}

#[tokio::test]
async fn expired_queued_request_is_skipped_without_retiring_writer() {
    let (generation, receiver) = generation();
    let (writer, mut peer) = tokio::io::duplex(128);
    let (expired_id, live_id) = (test_wire_id(), test_wire_id());
    let (expired_answer, expired_result) = oneshot::channel();
    let (live_answer, live_result) = oneshot::channel();
    {
        let mut pending = generation.pending.lock().unwrap();
        pending.calls.insert(
            expired_id,
            Pending {
                answer: expired_answer,
                dispatched: false,
                shutdown: false,
                identity: None,
            },
        );
        pending.calls.insert(
            live_id,
            Pending {
                answer: live_answer,
                dispatched: false,
                shutdown: false,
                identity: None,
            },
        );
    }
    for (id, bytes, deadline) in [
        (
            expired_id,
            b"expired\n".to_vec(),
            tokio::time::Instant::now(),
        ),
        (
            live_id,
            b"live\n".to_vec(),
            tokio::time::Instant::now() + Duration::from_secs(5),
        ),
    ] {
        let (_slot, _bytes) = generation.try_reserve(bytes.len()).unwrap();
        generation
            .writer
            .send(Frame {
                id,
                bytes,
                cancellation: false,
                fence: None,
                deadline,
                _slot,
                _bytes,
            })
            .await
            .unwrap();
    }
    let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
    assert_eq!(expired_result.await.unwrap(), Err(ForgeError::Timeout));
    let mut bytes = [0; 5];
    tokio::time::timeout(Duration::from_secs(1), peer.read_exact(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&bytes, b"live\n");
    assert!(receive_frame(
        &generation,
        &serde_json::to_vec(&json!({"id": live_id, "result": {}})).unwrap()
    ));
    assert_eq!(live_result.await.unwrap(), Ok(json!({})));
    assert!(!generation.retired.load(Ordering::SeqCst));
    generation.retire(ForgeError::Transport);
    task.await.unwrap();
}

async fn delayed_start_with_blocked_writer(cancel_before_deadline: bool) {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let timeout = Duration::from_secs(2);
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout,
        initialization_timeout: None,
        run_as_node: false,
    });
    let (mut generation, receiver) = generation();
    let state = Arc::get_mut(&mut generation).unwrap();
    state.owner = Arc::downgrade(&backend.inner);
    state.timeout = timeout;
    *backend.inner.machine.lock().unwrap() = Machine::Starting(generation.clone());
    let (writer, peer) = tokio::io::duplex(128);
    let mut peer = BufReader::new(peer);
    let (reader, mut responses) = tokio::io::duplex(128);
    let writer_task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
    let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
    let request = PullRequestRef {
        cwd: "/repo".into(),
        host: "github.com".into(),
        repository: format!("owner/{}", "r".repeat(1024)),
        number: std::num::NonZeroU32::new(1).unwrap(),
    };
    let deadline = tokio::time::Instant::now() + timeout;
    let mut first = Box::pin(backend.read_pull_request(&request));
    assert!(poll!(first.as_mut()).is_pending());
    let initialize = tokio::spawn(initialize_generation(
        generation.clone(),
        json!({"protocol": 1, "driver": "fake"}),
        deadline,
    ));
    let mut frame = Vec::new();
    tokio::time::timeout(Duration::from_secs(1), peer.read_until(b'\n', &mut frame))
        .await
        .unwrap()
        .unwrap();
    let init: Value = serde_json::from_slice(&frame).unwrap();
    assert_eq!(init["method"], "initialize");
    let mut status = generation.status.subscribe();

    // Hold the actual initialize response for half the budget, then block a larger
    // request on the bounded in-process pipe. The second call gets its own budget.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut reply = serde_json::to_vec(&json!({
        "id": init["id"], "result": {"protocol": 1, "driver": "fake"}
    }))
    .unwrap();
    reply.push(b'\n');
    responses.write_all(&reply).await.unwrap();
    tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if matches!(*status.borrow_and_update(), Status::Ready) {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await
    .expect("initialize response must make the generation ready");
    assert!(poll!(first.as_mut()).is_pending());
    tokio::time::timeout(Duration::from_secs(1), peer.read_exact(&mut [0]))
        .await
        .unwrap()
        .unwrap();
    let mut second = Box::pin(backend.read_pull_request(&request));
    assert!(poll!(second.as_mut()).is_pending());
    assert_eq!(generation.pending.lock().unwrap().calls.len(), 2);

    let second = if cancel_before_deadline {
        drop(first);
        {
            let pending = generation.pending.lock().unwrap();
            assert_eq!(pending.late.len(), 2);
            assert_eq!(pending.calls.len(), 1);
        }
        tokio::time::timeout(Duration::from_millis(1500), second).await
    } else {
        let (first, second) = tokio::join!(
            first,
            tokio::time::timeout(Duration::from_millis(1500), second)
        );
        assert!(matches!(
            first.unwrap_err().downcast_ref::<ForgeError>(),
            Some(ForgeError::Timeout | ForgeError::Transport)
        ));
        second
    };
    assert_eq!(
        second
            .expect("the first writer deadline must unblock the second call")
            .unwrap_err()
            .downcast_ref::<ForgeError>(),
        Some(&ForgeError::Transport)
    );
    assert!(generation.retired.load(Ordering::SeqCst));
    assert!(generation.pending.lock().unwrap().late.is_empty());
    writer_task.await.unwrap();
    drop(responses);
    reader_task.await.unwrap();
    initialize.await.unwrap();
}

#[tokio::test]
async fn delayed_start_does_not_extend_a_blocked_writer_deadline() {
    delayed_start_with_blocked_writer(false).await;
}

#[tokio::test]
async fn cancelling_after_delayed_start_does_not_trap_other_calls() {
    delayed_start_with_blocked_writer(true).await;
}

async fn cancelled_call() -> (Arc<Generation>, u64, u64) {
    let (generation, mut receiver) = generation();
    generation.status.send_replace(Status::Ready);
    let mut call = Box::pin(generation.call(
        "pr.get",
        json!({}),
        tokio::time::Instant::now() + generation.timeout,
    ));
    assert!(poll!(call.as_mut()).is_pending());
    let request = receiver.recv().await.unwrap();
    generation
        .pending
        .lock()
        .unwrap()
        .calls
        .get_mut(&request.id)
        .unwrap()
        .dispatched = true;
    drop(call);
    let cancel = receiver.recv().await.unwrap();
    generation
        .pending
        .lock()
        .unwrap()
        .late
        .get_mut(&cancel.id)
        .unwrap()
        .dispatched = true;
    (generation, request.id, cancel.id)
}

async fn assert_bad_cancel_ack_retires(response: Value) {
    let (generation, _request_id, cancel_id) = cancelled_call().await;
    let (answer, result) = oneshot::channel();
    generation.pending.lock().unwrap().calls.insert(
        test_wire_id(),
        Pending {
            answer,
            dispatched: true,
            shutdown: false,
            identity: None,
        },
    );
    let (reader, mut peer) = tokio::io::duplex(1024);
    let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
    let mut frame = json!({"id": cancel_id});
    frame
        .as_object_mut()
        .unwrap()
        .extend(response.as_object().unwrap().clone());
    let mut bytes = serde_json::to_vec(&frame).unwrap();
    bytes.push(b'\n');
    peer.write_all(&bytes).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(300), result)
            .await
            .expect("bad cancellation acknowledgement must retire the generation")
            .unwrap(),
        Err(ForgeError::Transport)
    );
    drop(peer);
    reader_task.await.unwrap();
    assert!(generation.retired.load(Ordering::SeqCst));
    assert!(matches!(
        *generation.status.borrow(),
        Status::Dead(ForgeError::Transport)
    ));
}

#[tokio::test]
async fn invalid_cancel_ack_retires_generation() {
    for result in [json!(null), json!([]), json!("bad"), json!({"extra": true})] {
        assert_bad_cancel_ack_retires(json!({"result": result})).await;
    }
}

#[tokio::test]
async fn failed_cancel_ack_retires_generation() {
    for code in ["busy", "transport", "not_found"] {
        assert_bad_cancel_ack_retires(json!({"error": {"code": code, "message": "fixed"}})).await;
    }
}

#[tokio::test]
async fn valid_cancel_ack_and_late_get_leave_generation_ready() {
    let (generation, request_id, cancel_id) = cancelled_call().await;
    let other_id = test_wire_id();
    let (answer, result) = oneshot::channel();
    generation.pending.lock().unwrap().calls.insert(
        other_id,
        Pending {
            answer,
            dispatched: true,
            shutdown: false,
            identity: None,
        },
    );
    let (reader, mut peer) = tokio::io::duplex(1024);
    let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
    for frame in [
        json!({"id": request_id, "result": {"old": "read"}}),
        json!({"id": cancel_id, "result": {}}),
        json!({"id": other_id, "result": "still usable"}),
    ] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        peer.write_all(&bytes).await.unwrap();
    }
    assert_eq!(result.await.unwrap(), Ok(json!("still usable")));
    assert!(matches!(*generation.status.borrow(), Status::Ready));
    assert!(!generation.retired.load(Ordering::SeqCst));
    assert!(generation.pending.lock().unwrap().late.is_empty());
    generation.retire(ForgeError::Transport);
    drop(peer);
    reader_task.await.unwrap();
}

#[tokio::test]
async fn reader_accepts_exact_byte_cap_and_retires_on_oversize_or_bad_utf8() {
    for invalid in [false, true] {
        let (generation, receiver) = generation();
        drop(receiver);
        let (reader, mut peer) = tokio::io::duplex(8192);
        let task = tokio::spawn(reader_task(generation.clone(), reader));
        if !invalid {
            let id = test_wire_id();
            let (answer, result) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: None,
                },
            );
            let prefix = format!("{{\"id\":{id},\"result\":\"").into_bytes();
            let suffix = b"\"}";
            let mut frame = prefix;
            frame.resize(FRAME_MAX - suffix.len(), b'x');
            frame.extend_from_slice(suffix);
            assert_eq!(frame.len(), FRAME_MAX);
            frame.push(b'\n');
            peer.write_all(&frame).await.unwrap();
            assert!(result.await.unwrap().is_ok());
            let _ = peer.write_all(&vec![b'x'; FRAME_MAX + 1]).await;
        } else {
            peer.write_all(&[b'{', 0xff, b'}', b'\n']).await.unwrap();
        }
        drop(peer);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(generation.retired.load(Ordering::SeqCst));
    }
}

#[tokio::test]
async fn helper_error_message_is_never_exposed() {
    let (generation, _receiver) = generation();
    let id = test_wire_id();
    let (answer, result) = oneshot::channel();
    generation.pending.lock().unwrap().calls.insert(
        id,
        Pending {
            answer,
            dispatched: true,
            shutdown: false,
            identity: None,
        },
    );
    let frame = serde_json::to_vec(
        &json!({"id":id,"error":{"code":"transport","message":"credential-canary"}}),
    )
    .unwrap();
    assert!(receive_frame(&generation, &frame));
    let error = result.await.unwrap().unwrap_err();
    assert_eq!(error, ForgeError::Transport);
    assert!(!format!("{error:?} {error}").contains("credential-canary"));
}
