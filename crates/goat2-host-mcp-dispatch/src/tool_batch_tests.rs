use super::*;
use goat2_contracts::ThreadId;
use std::sync::Mutex;

struct RecordingSink(Mutex<Vec<PostToolUseNotification>>);

impl PostToolUseSink for RecordingSink {
    fn on_post_tool_use(&self, notification: PostToolUseNotification) {
        self.0.lock().unwrap().push(notification);
    }
}

fn specs(n: usize) -> Vec<ToolBatchCallSpec> {
    (1..=n)
        .map(|i| ToolBatchCallSpec::new(format!("call_{i}"), format!("tool_{i}"), true))
        .collect()
}

#[test]
fn mid_batch_interrupt_marks_in_flight_unknown_and_emits_paired_post_tool_use_for_tail() {
    let mut coord = ToolBatchCoordinator::new();
    let sink = Arc::new(RecordingSink(Mutex::new(Vec::new())));
    coord.add_hook_sink(sink.clone());

    let g1 = coord.start_batch("batch_1", None, specs(4)).unwrap();
    assert_eq!(coord.begin_next_call(g1).unwrap(), "call_1");
    let done_1 = coord.complete_in_flight(g1, "call_1", "ok").unwrap();
    assert_eq!(done_1.disposition, EffectDisposition::Completed);

    assert_eq!(coord.begin_next_call(g1).unwrap(), "call_2");
    let out = coord.interrupt_batch(g1, "user_stop").unwrap();
    assert_eq!(out.execution_generation, g1 + 1);
    assert_eq!(out.interrupted_in_flight_call_id.as_deref(), Some("call_2"));
    assert_eq!(
        out.interrupted_in_flight_disposition,
        Some(EffectDisposition::Unknown)
    );
    assert!(!EffectDisposition::Unknown.is_replay_safe());
    assert!(EffectDisposition::NotStarted.is_replay_safe());
    assert_eq!(out.cancelled_trailing_call_ids, vec!["call_3", "call_4"]);

    let pairs: Vec<(&str, EffectDisposition, bool)> = out
        .notifications
        .iter()
        .map(|n| {
            assert_eq!(n.hook_event, POST_TOOL_USE_HOOK_EVENT);
            assert_eq!(n.execution_generation, g1 + 1);
            (
                n.tool_call_id.as_str(),
                n.disposition,
                n.cancelled_by_mid_batch_stop,
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("call_2", EffectDisposition::Unknown, true),
            ("call_3", EffectDisposition::NotStarted, true),
            ("call_4", EffectDisposition::NotStarted, true),
        ]
    );
    let term = coord.last_terminated_batch().unwrap();
    assert_eq!(
        term.entry("call_2").unwrap().disposition(),
        Some(EffectDisposition::Unknown)
    );
    assert_ne!(
        term.entry("call_2").unwrap().disposition(),
        Some(EffectDisposition::Skipped)
    );
    assert_ne!(
        term.entry("call_2").unwrap().disposition(),
        Some(EffectDisposition::NotStarted)
    );
    assert_eq!(sink.0.lock().unwrap().len(), 4);
}

#[test]
fn stale_interrupt_steer_and_late_completion_fail_with_deterministic_generation_mismatch() {
    let mut coord = ToolBatchCoordinator::new();
    let g1 = coord.start_batch("batch_a", None, specs(2)).unwrap();
    assert_eq!(coord.begin_next_call(g1).unwrap(), "call_1");
    let g2 = coord
        .interrupt_batch(g1, "stop")
        .unwrap()
        .execution_generation;

    // Late completion from interrupted call fails cleanly and never overwrites Unknown.
    let late = coord.complete_in_flight(g1, "call_1", "late").unwrap_err();
    assert_eq!(late.code(), GENERATION_MISMATCH_CODE);
    assert_eq!(late.execution_generation(), Some(g2));
    assert_eq!(
        coord
            .last_terminated_batch()
            .unwrap()
            .entry("call_1")
            .unwrap()
            .disposition(),
        Some(EffectDisposition::Unknown)
    );

    let g3 = coord.start_batch("batch_b", None, specs(2)).unwrap();
    assert_eq!(coord.begin_next_call(g3).unwrap(), "call_1");
    for (kind, err) in [
        (
            ControlRequestKind::Interrupt,
            coord.interrupt_batch(g1, "late").unwrap_err(),
        ),
        (
            ControlRequestKind::Interrupt,
            coord.interrupt_batch(g2, "late").unwrap_err(),
        ),
        (
            ControlRequestKind::Steer,
            coord.steer(g1, true, "late").unwrap_err(),
        ),
        (
            ControlRequestKind::Steer,
            coord.steer(g2, false, "late").unwrap_err(),
        ),
    ] {
        let ToolBatchError::GenerationMismatch(rej) = err.clone() else {
            panic!("expected GenerationMismatch, got {err:?}");
        };
        assert_eq!(
            (
                rej.code.as_str(),
                rej.request_kind,
                rej.current_generation,
                rej.execution_generation
            ),
            (GENERATION_MISMATCH_CODE, kind, g3, g3)
        );
        let SurfaceResult::Error { error } = err.into_surface_result() else {
            panic!("expected error surface result");
        };
        assert_eq!(error.reason, GENERATION_MISMATCH_CODE);
        assert_eq!(error.details.unwrap()["executionGeneration"], json!(g3));
    }

    // Non-interrupting steer at current generation stamps rejection with execution_generation.
    let steer_rej = coord.steer(g3, false, "redirect").unwrap_err();
    assert_eq!(
        (steer_rej.code(), steer_rej.execution_generation()),
        ("steer_rejected", Some(g3))
    );

    let steered = coord.steer(g3, true, "redirect").unwrap();
    assert_eq!(steered.execution_generation, g3 + 1);
    let b_int = steered.interrupted_batch.unwrap();
    assert_eq!(
        b_int.interrupted_in_flight_disposition,
        Some(EffectDisposition::Unknown)
    );
    assert_eq!(b_int.cancelled_trailing_call_ids, vec!["call_2"]);
}

#[test]
fn registry_fences_toctou_delivers_sinks_unlocked_and_preserves_monotonic_floor() {
    struct ReentrantSink {
        reg: Arc<ToolBatchRegistry>,
        tid: ThreadId,
        observed: Mutex<Vec<u64>>,
    }
    impl PostToolUseSink for ReentrantSink {
        fn on_post_tool_use(&self, notification: PostToolUseNotification) {
            // Re-entering the registry from inside a sink must never deadlock.
            let live_gen = self.reg.current_generation(7, &self.tid);
            self.observed.lock().unwrap().push(live_gen);
            assert_eq!(live_gen, notification.execution_generation);
        }
    }

    let reg = Arc::new(ToolBatchRegistry::default());
    let tid = ThreadId::new("thr_batch_1");
    let sink = Arc::new(ReentrantSink {
        reg: reg.clone(),
        tid: tid.clone(),
        observed: Mutex::new(Vec::new()),
    });
    reg.add_default_sink(sink.clone());

    // Invalid empty batch never advances execution_generation.
    assert_eq!(reg.current_generation(7, &tid), 1);
    assert!(
        reg.start_batch_for_thread(7, &tid, "bad", None, vec![])
            .is_err()
    );
    assert_eq!(reg.current_generation(7, &tid), 1);

    let g1 = reg
        .start_batch_for_thread(7, &tid, "b_reg", None, specs(3))
        .unwrap();
    assert_eq!(
        reg.begin_next_call_for_thread(7, &tid, g1).unwrap(),
        "call_1"
    );

    // Stale generation interrupt fails closed with generation_mismatch (TOCTOU guard).
    let stale_err = reg
        .interrupt_for_thread_if_generation(7, &tid, g1 - 1, "stale_interrupt")
        .unwrap_err();
    assert_eq!(stale_err.code(), GENERATION_MISMATCH_CODE);

    let out = reg
        .interrupt_for_thread_if_generation(7, &tid, g1, "thread_interrupt")
        .unwrap()
        .expect("active batch interrupted");
    assert_eq!(out.execution_generation, g1 + 1);
    assert_eq!(
        out.interrupted_in_flight_disposition,
        Some(EffectDisposition::Unknown)
    );
    assert_eq!(out.cancelled_trailing_call_ids, vec!["call_2", "call_3"]);
    assert_eq!(sink.observed.lock().unwrap().len(), 3);

    let mut rej = SurfaceResult::err(ErrorCode::Conflict, "steer_refused", "busy", false);
    stamp_rejection_details(&mut rej, reg.current_generation(7, &tid));
    let SurfaceResult::Error { error } = rej else {
        panic!("expected error");
    };
    assert_eq!(error.details.unwrap()["executionGeneration"], json!(g1 + 1));

    // Removing the thread entry preserves the monotonic floor (never resets to 1).
    reg.remove_thread(7, &tid);
    assert_eq!(reg.current_generation(7, &tid), g1 + 1);
}

#[test]
fn state_machine_fuzz_preserves_monotonic_fence_unknown_inflight_and_unique_post_hooks() {
    let mut seed: u64 = 0x5EED_CAFE_1234_5678;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        seed
    };
    let mut coord = ToolBatchCoordinator::new();
    let mut prev_gen = coord.execution_generation();

    for round in 0..64u64 {
        let n = ((next() % 5) + 1) as usize;
        let batch_id = format!("b_{round}");
        let calls: Vec<_> = (0..n)
            .map(|i| ToolBatchCallSpec::new(format!("{batch_id}_c{i}"), "op", i % 2 == 0))
            .collect();
        let exec_gen = coord.start_batch(batch_id.clone(), None, calls).unwrap();
        assert!(exec_gen > prev_gen);
        prev_gen = exec_gen;

        let stop_at = (next() % (n as u64 + 1)) as usize;
        for step in 0..n {
            if step == stop_at {
                assert_eq!(
                    coord
                        .interrupt_batch(exec_gen - 1, "stale")
                        .unwrap_err()
                        .code(),
                    GENERATION_MISMATCH_CODE
                );
                assert_eq!(
                    coord.steer(exec_gen - 1, true, "stale").unwrap_err().code(),
                    GENERATION_MISMATCH_CODE
                );
                let mid = (next() % 2 == 0).then(|| coord.begin_next_call(exec_gen).unwrap());
                let out = coord.interrupt_batch(exec_gen, "mid_stop").unwrap();
                assert!(out.execution_generation > prev_gen);
                prev_gen = out.execution_generation;
                if let Some(id) = mid {
                    assert_eq!(
                        out.interrupted_in_flight_call_id.as_deref(),
                        Some(id.as_str())
                    );
                    assert_eq!(
                        out.interrupted_in_flight_disposition,
                        Some(EffectDisposition::Unknown)
                    );
                }
                break;
            }
            let id = coord.begin_next_call(exec_gen).unwrap();
            coord.complete_in_flight(exec_gen, &id, "done").unwrap();
        }

        let notes: Vec<_> = coord
            .emitted_notifications()
            .into_iter()
            .filter(|x| x.batch_id == batch_id)
            .collect();
        assert_eq!(notes.len(), n);
        let unique: HashSet<&str> = notes.iter().map(|x| x.tool_call_id.as_str()).collect();
        assert_eq!(unique.len(), n);
    }
}
