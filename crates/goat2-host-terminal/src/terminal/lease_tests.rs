use tokio::io::AsyncWriteExt;

use super::frame::{self, FrameWriteFate};
use super::lease::*;

#[test]
fn single_writer_acquire_renew_conflict_expiry_and_release() {
    let mut pane = PaneLeaseState::new(10);

    // Client A acquires initial lease -> epoch bumps to 11.
    let grant_a = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 5_000,
            lease_token: None,
        },
        1_000,
    ) {
        LeaseAcquireResult::Granted { grant, event } => {
            assert_eq!(event.holder_client_id.as_deref(), Some("client-a"));
            assert_eq!(event.previous_holder, None);
            assert_eq!(event.lease_epoch, 11);
            assert_eq!(event.reason, LeaseChangeReason::Acquired);
            assert!(event.takeover_audit.is_none());
            grant
        }
        other => panic!("expected Granted, got {other:?}"),
    };
    assert_eq!(grant_a.lease_epoch, 11);
    assert!(!grant_a.lease_token.is_empty());

    // Client B cannot acquire while Client A's lease is active.
    match pane.acquire(
        AcquireTypingLease {
            client_id: "client-b".into(),
            ttl_ms: 5_000,
            lease_token: None,
        },
        2_000,
    ) {
        LeaseAcquireResult::HeldByOther {
            holder_client_id,
            lease_epoch,
            remaining_ttl_ms,
        } => {
            assert_eq!(holder_client_id, "client-a");
            assert_eq!(lease_epoch, 11);
            assert_eq!(remaining_ttl_ms, 4_000);
        }
        other => panic!("expected HeldByOther, got {other:?}"),
    }

    // Client A renews with its token without bumping lease_epoch.
    let renewed = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 5_000,
            lease_token: Some(grant_a.lease_token.clone()),
        },
        4_000,
    ) {
        LeaseAcquireResult::Renewed(g) => g,
        other => panic!("expected Renewed, got {other:?}"),
    };
    assert_eq!(renewed.lease_epoch, 11);
    assert_eq!(renewed.lease_token, grant_a.lease_token);
    assert_eq!(renewed.expires_at_ms, 9_000);

    // Non-holder or spoofed token cannot release Client A's lease.
    assert!(matches!(
        pane.release(
            ReleaseLease {
                client_id: "client-a".into(),
                lease_epoch: 11,
                lease_token: "forged-token".into(),
            },
            4_500,
        ),
        LeaseReleaseResult::NotHolder { .. }
    ));

    // Client A releases cleanly.
    match pane.release(
        ReleaseLease {
            client_id: "client-a".into(),
            lease_epoch: 11,
            lease_token: grant_a.lease_token.clone(),
        },
        5_000,
    ) {
        LeaseReleaseResult::Released(ev) => {
            assert_eq!(ev.holder_client_id, None);
            assert_eq!(ev.previous_holder.as_deref(), Some("client-a"));
            assert_eq!(ev.lease_epoch, 11);
            assert_eq!(ev.reason, LeaseChangeReason::Released);
        }
        other => panic!("expected Released, got {other:?}"),
    }

    // Client B acquires after release -> epoch strictly increases to 12.
    let grant_b = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-b".into(),
            ttl_ms: 2_000,
            lease_token: None,
        },
        5_100,
    ) {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };
    assert_eq!(grant_b.lease_epoch, 12);

    // After TTL expires at 7_100, Client A can acquire -> epoch bumps to 13.
    let grant_a2 = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 1_000,
            lease_token: None,
        },
        7_100,
    ) {
        LeaseAcquireResult::Granted { grant, event } => {
            assert_eq!(event.previous_holder.as_deref(), Some("client-b"));
            assert_eq!(event.lease_epoch, 13);
            grant
        }
        other => panic!("expected Granted after expiry, got {other:?}"),
    };
    assert_eq!(grant_a2.lease_epoch, 13);
    assert_ne!(grant_a2.lease_token, grant_a.lease_token);
}

#[test]
fn audited_takeover_bumps_epoch_sanitizes_reason_and_bounds_audit_ring() {
    let mut pane = PaneLeaseState::new(1);
    let grant_a = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 10_000,
            lease_token: None,
        },
        100,
    ) {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };

    let (grant_b, audit, event) = match pane.takeover(
        TakeoverLease {
            client_id: "client-b".into(),
            ttl_ms: 10_000,
            reason: "operator\x00\x1b[31m\u{202E} takeover".into(),
            actor: Some("user:alice\u{202E}".into()),
        },
        200,
    ) {
        LeaseTakeoverResult::TakenOver {
            grant,
            audit,
            event,
        } => (grant, audit, event),
        other => panic!("expected TakenOver, got {other:?}"),
    };

    assert_eq!(grant_b.lease_epoch, grant_a.lease_epoch + 1);
    assert_eq!(audit.previous_holder.as_deref(), Some("client-a"));
    assert_eq!(audit.new_holder, "client-b");
    assert_eq!(audit.previous_epoch, grant_a.lease_epoch);
    assert_eq!(audit.new_epoch, grant_b.lease_epoch);
    assert!(!audit.reason.contains('\x00'));
    assert!(!audit.reason.contains('\x1b'));
    assert!(!audit.reason.contains('\u{202E}'));
    assert_eq!(audit.actor.as_deref(), Some("user:alice"));
    assert_eq!(event.reason, LeaseChangeReason::TakenOver);
    assert_eq!(event.takeover_audit.as_deref(), Some(&*audit));

    // Bound takeover audit log to MAX_LEASE_AUDIT_ENTRIES.
    for i in 0..(MAX_LEASE_AUDIT_ENTRIES + 40) {
        let res = pane.takeover(
            TakeoverLease {
                client_id: format!("client-{i}"),
                ttl_ms: 5_000,
                reason: format!("takeover-{i}"),
                actor: None,
            },
            300 + i as u64,
        );
        assert!(matches!(res, LeaseTakeoverResult::TakenOver { .. }));
    }
    assert_eq!(pane.takeover_audits().len(), MAX_LEASE_AUDIT_ENTRIES);
}

#[test]
fn monotonic_ledger_dedups_rejects_non_holder_stale_epoch_spoofed_token_and_seq_gaps() {
    let mut pane = PaneLeaseState::new(0);
    let grant_a = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 10_000,
            lease_token: None,
        },
        100,
    ) {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };

    // seq=0 is invalid.
    let seq0 = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 0,
        bytes: b"ls\n".to_vec(),
    };
    assert!(matches!(
        pane.prepare_write(&seq0, 110),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected { ref reason, .. }))
            if reason == REASON_INVALID_SEQ
    ));

    // seq=2 before seq=1 is rejected with seq_gap.
    let gap = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 2,
        bytes: b"pwd\n".to_vec(),
    };
    assert!(matches!(
        pane.prepare_write(&gap, 110),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected { ref reason, .. }))
            if reason == REASON_SEQ_GAP
    ));

    // seq=1 proceeds and completes Written -> Acked { epoch, acked_seq: 1, deduplicated: false }.
    let seq1 = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 1,
        bytes: b"echo hi\n".to_vec(),
    };
    assert_eq!(pane.prepare_write(&seq1, 120), PrepareWrite::Proceed);
    let ack1 = pane.complete_write(grant_a.lease_epoch, 1, FrameWriteFate::Written, 125);
    assert_eq!(
        ack1,
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: grant_a.lease_epoch,
                acked_seq: 1,
            },
            deduplicated: false,
        }
    );

    // Duplicate seq=1 is idempotently ignored and returns InputAck with deduplicated=true.
    assert_eq!(
        pane.prepare_write(&seq1, 130),
        PrepareWrite::Immediate(WriteOutcome::Acked {
            ack: InputAck {
                epoch: grant_a.lease_epoch,
                acked_seq: 1,
            },
            deduplicated: true,
        })
    );

    // Non-holder write rejected with reason "not_lease_holder" and current holder.
    let non_holder = PaneInput {
        client_id: "client-b".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 2,
        bytes: b"whoami\n".to_vec(),
    };
    assert_eq!(
        pane.prepare_write(&non_holder, 140),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-a".into()),
            current_epoch: grant_a.lease_epoch,
            input_seq: 2,
        }))
    );

    // Spoofed token from client-a rejected as not_lease_holder.
    let spoofed = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: "wrong-token".into(),
        input_seq: 2,
        bytes: b"whoami\n".to_vec(),
    };
    assert_eq!(
        pane.prepare_write(&spoofed, 140),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-a".into()),
            current_epoch: grant_a.lease_epoch,
            input_seq: 2,
        }))
    );

    // Takeover by client-b makes client-a's epoch stale -> rejected with not_lease_holder + holder=client-b.
    let grant_b = match pane.takeover(
        TakeoverLease {
            client_id: "client-b".into(),
            ttl_ms: 10_000,
            reason: "handoff".into(),
            actor: None,
        },
        200,
    ) {
        LeaseTakeoverResult::TakenOver { grant, .. } => grant,
        other => panic!("expected TakenOver, got {other:?}"),
    };
    let stale = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token,
        input_seq: 2,
        bytes: b"rm -rf /\n".to_vec(),
    };
    assert_eq!(
        pane.prepare_write(&stale, 210),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-b".into()),
            current_epoch: grant_b.lease_epoch,
            input_seq: 2,
        }))
    );
}

#[test]
fn outcome_unknown_fences_later_seqs_and_stays_non_retryable_even_after_takeover() {
    let mut pane = PaneLeaseState::new(5);
    let grant_a = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 10_000,
            lease_token: None,
        },
        100,
    ) {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };

    let seq1 = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 1,
        bytes: b"rm -rf ./build\n".to_vec(),
    };
    assert_eq!(pane.prepare_write(&seq1, 110), PrepareWrite::Proceed);

    let unknown = pane.complete_write(grant_a.lease_epoch, 1, FrameWriteFate::OutcomeUnknown, 120);
    assert_eq!(
        unknown,
        WriteOutcome::OutcomeUnknown {
            input_seq: 1,
            retryable: false,
        }
    );
    assert!(!unknown.is_retryable());

    // Retrying seq=1 on the same epoch MUST stay OutcomeUnknown (never re-execute!).
    assert_eq!(
        pane.prepare_write(&seq1, 130),
        PrepareWrite::Immediate(WriteOutcome::OutcomeUnknown {
            input_seq: 1,
            retryable: false,
        })
    );

    // Sending seq=2 on the fenced epoch is rejected with outcome_unknown_fence.
    let seq2 = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant_a.lease_epoch,
        lease_token: grant_a.lease_token.clone(),
        input_seq: 2,
        bytes: b"echo after\n".to_vec(),
    };
    assert!(matches!(
        pane.prepare_write(&seq2, 135),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected { ref reason, .. }))
            if reason == REASON_OUTCOME_UNKNOWN_FENCE
    ));

    // Even after another client takes over, retrying the old unknown (epoch, seq=1) still reports
    // OutcomeUnknown (retryable: false), never falsely telling client-a it was not written!
    let _ = pane.takeover(
        TakeoverLease {
            client_id: "client-b".into(),
            ttl_ms: 10_000,
            reason: "recover".into(),
            actor: None,
        },
        200,
    );
    assert_eq!(
        pane.prepare_write(&seq1, 210),
        PrepareWrite::Immediate(WriteOutcome::OutcomeUnknown {
            input_seq: 1,
            retryable: false,
        })
    );
}

#[tokio::test]
async fn transport_disconnect_after_sending_pane_input_before_ack_is_non_retryable_outcome_unknown()
{
    let (client_io, server_io) = tokio::io::duplex(4096);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (mut server_read, server_write) = tokio::io::split(server_io);

    let server = tokio::spawn(async move {
        // Receive PaneInput frame from client, then drop connection BEFORE sending InputAck!
        let f = frame::read_frame(&mut server_read).await.unwrap().unwrap();
        assert_eq!(f.kind, frame::PANE_INPUT);
        drop(server_read);
        drop(server_write);
    });

    let mut client = PaneInputTransportClient::new(client_read, client_write);
    let input = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: 7,
        lease_token: "tok-1".into(),
        input_seq: 1,
        bytes: b"rm -rf /tmp/scratch\n".to_vec(),
    };

    let outcome = client.send_pane_input(&input).await;
    server.await.unwrap();
    assert_eq!(
        outcome,
        WriteOutcome::OutcomeUnknown {
            input_seq: 1,
            retryable: false,
        }
    );
    assert!(!outcome.is_retryable());
    assert!(client.is_unknown(7, 1));

    // Attempting to retry the same (lease_epoch, input_seq) must immediately return OutcomeUnknown
    // without touching the transport.
    let retry = client.send_pane_input(&input).await;
    assert_eq!(
        retry,
        WriteOutcome::OutcomeUnknown {
            input_seq: 1,
            retryable: false,
        }
    );
}

#[test]
fn in_flight_write_blocks_duplicate_reexecution_until_writer_fate_settles() {
    let mut pane = PaneLeaseState::new(10);
    let grant = match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 10_000,
            lease_token: None,
        },
        100,
    ) {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    };
    let seq1 = PaneInput {
        client_id: "client-a".into(),
        lease_epoch: grant.lease_epoch,
        lease_token: grant.lease_token.clone(),
        input_seq: 1,
        bytes: b"rm -rf ./out\n".to_vec(),
    };
    assert_eq!(pane.prepare_write(&seq1, 110), PrepareWrite::Proceed);

    // Caller cancelled and retried before writer settled -> OutcomeUnknown (never double-send!).
    assert_eq!(
        pane.prepare_write(&seq1, 115),
        PrepareWrite::Immediate(WriteOutcome::OutcomeUnknown {
            input_seq: 1,
            retryable: false,
        })
    );

    // Once writer settles Written, a subsequent retry cleanly deduplicates as Acked.
    let ack = pane.complete_write(grant.lease_epoch, 1, FrameWriteFate::Written, 120);
    assert_eq!(
        ack,
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: grant.lease_epoch,
                acked_seq: 1,
            },
            deduplicated: false,
        }
    );
    assert_eq!(
        pane.prepare_write(&seq1, 125),
        PrepareWrite::Immediate(WriteOutcome::Acked {
            ack: InputAck {
                epoch: grant.lease_epoch,
                acked_seq: 1,
            },
            deduplicated: true,
        })
    );
}

#[tokio::test]
async fn transport_receives_input_ack_and_input_rejected_frames_cleanly() {
    let (client_io, server_io) = tokio::io::duplex(4096);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (mut server_read, mut server_write) = tokio::io::split(server_io);

    let server = tokio::spawn(async move {
        let f1 = frame::read_frame(&mut server_read).await.unwrap().unwrap();
        assert_eq!(f1.kind, frame::PANE_INPUT);
        let ack = InputAck {
            epoch: 3,
            acked_seq: 1,
        };
        let payload = serde_json::to_vec(&ack).unwrap();
        server_write
            .write_all(&frame::encode(1, frame::INPUT_ACK, &payload))
            .await
            .unwrap();

        let f2 = frame::read_frame(&mut server_read).await.unwrap().unwrap();
        assert_eq!(f2.kind, frame::PANE_INPUT);
        let rej = InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-z".into()),
            current_epoch: 4,
            input_seq: 2,
        };
        let rej_payload = serde_json::to_vec(&rej).unwrap();
        server_write
            .write_all(&frame::encode(1, frame::INPUT_REJECTED, &rej_payload))
            .await
            .unwrap();
    });

    let mut client = PaneInputTransportClient::new(client_read, client_write);
    let out1 = client
        .send_pane_input(&PaneInput {
            client_id: "client-a".into(),
            lease_epoch: 3,
            lease_token: "tok".into(),
            input_seq: 1,
            bytes: b"echo 1\n".to_vec(),
        })
        .await;
    assert_eq!(
        out1,
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: 3,
                acked_seq: 1,
            },
            deduplicated: false,
        }
    );

    let out2 = client
        .send_pane_input(&PaneInput {
            client_id: "client-a".into(),
            lease_epoch: 3,
            lease_token: "tok".into(),
            input_seq: 2,
            bytes: b"echo 2\n".to_vec(),
        })
        .await;
    assert_eq!(
        out2,
        WriteOutcome::Rejected(InputRejected {
            reason: REASON_NOT_LEASE_HOLDER.into(),
            holder: Some("client-z".into()),
            current_epoch: 4,
            input_seq: 2,
        })
    );
    server.await.unwrap();
}

fn granted(
    pane: &mut PaneLeaseState,
    client_id: &str,
    ttl_ms: u64,
    now_ms: u64,
) -> TypingLeaseGrant {
    match pane.acquire(
        AcquireTypingLease {
            client_id: client_id.into(),
            ttl_ms,
            lease_token: None,
        },
        now_ms,
    ) {
        LeaseAcquireResult::Granted { grant, .. } => grant,
        other => panic!("expected Granted, got {other:?}"),
    }
}

fn taken_over(
    pane: &mut PaneLeaseState,
    client_id: &str,
    ttl_ms: u64,
    now_ms: u64,
) -> TypingLeaseGrant {
    match pane.takeover(
        TakeoverLease {
            client_id: client_id.into(),
            ttl_ms,
            reason: "handoff".into(),
            actor: None,
        },
        now_ms,
    ) {
        LeaseTakeoverResult::TakenOver { grant, .. } => grant,
        other => panic!("expected TakenOver, got {other:?}"),
    }
}

fn leased(grant: &TypingLeaseGrant, input_seq: u64) -> PaneInput {
    PaneInput {
        client_id: grant.holder_client_id.clone(),
        lease_epoch: grant.lease_epoch,
        lease_token: grant.lease_token.clone(),
        input_seq,
        bytes: format!("cmd {input_seq}\n").into_bytes(),
    }
}

fn dedup_ack(epoch: u64, acked_seq: u64) -> PrepareWrite {
    PrepareWrite::Immediate(WriteOutcome::Acked {
        ack: InputAck { epoch, acked_seq },
        deduplicated: true,
    })
}

#[test]
fn renewal_needs_the_current_token_and_never_hands_it_to_a_copied_client_id() {
    let mut pane = PaneLeaseState::new(1);
    let grant = granted(&mut pane, "client-a", 5_000, 100);

    // The holder's id is public (LeaseHolderChanged, snapshots, InputRejected.holder): copying it
    // without the token, or with a guessed one, neither renews nor reveals the token.
    for token in [None, Some("forged-token".to_string())] {
        match pane.acquire(
            AcquireTypingLease {
                client_id: "client-a".into(),
                ttl_ms: 60_000,
                lease_token: token,
            },
            200,
        ) {
            LeaseAcquireResult::HeldByOther {
                holder_client_id,
                lease_epoch,
                remaining_ttl_ms,
            } => {
                assert_eq!(holder_client_id, "client-a");
                assert_eq!(lease_epoch, grant.lease_epoch);
                assert_eq!(
                    remaining_ttl_ms, 4_900,
                    "a refused renew must not extend the lease"
                );
            }
            other => panic!("a renew without the holder's token must be refused, got {other:?}"),
        }
    }

    match pane.acquire(
        AcquireTypingLease {
            client_id: "client-a".into(),
            ttl_ms: 5_000,
            lease_token: Some(grant.lease_token.clone()),
        },
        300,
    ) {
        LeaseAcquireResult::Renewed(renewed) => {
            assert_eq!(renewed.lease_epoch, grant.lease_epoch);
            assert_eq!(renewed.expires_at_ms, 5_300);
        }
        other => panic!("expected Renewed, got {other:?}"),
    }
}

#[test]
fn retries_after_a_takeover_or_expiry_report_the_inputs_real_fate() {
    let mut pane = PaneLeaseState::new(1);
    let a = granted(&mut pane, "client-a", 1_000, 0);

    // seq 1 written; seq 2 handed to the writer with its fate still pending.
    assert_eq!(
        pane.prepare_write(&leased(&a, 1), 10),
        PrepareWrite::Proceed
    );
    pane.complete_write(a.lease_epoch, 1, FrameWriteFate::Written, 20);
    assert_eq!(
        pane.prepare_write(&leased(&a, 2), 30),
        PrepareWrite::Proceed
    );

    let b = taken_over(&mut pane, "client-b", 1_000, 40);

    // Under the superseded epoch a retry is answered from that epoch's ledger, never as "not
    // written": the in-flight input is unknown and the written one is a duplicate.
    assert_eq!(
        pane.prepare_write(&leased(&a, 2), 50),
        PrepareWrite::Immediate(WriteOutcome::outcome_unknown(2))
    );
    assert_eq!(
        pane.prepare_write(&leased(&a, 1), 50),
        dedup_ack(a.lease_epoch, 1)
    );

    // The writer finishes seq 2 after the takeover: the old epoch records it.
    assert_eq!(
        pane.complete_write(a.lease_epoch, 2, FrameWriteFate::Written, 60),
        WriteOutcome::Acked {
            ack: InputAck {
                epoch: a.lease_epoch,
                acked_seq: 2,
            },
            deduplicated: false,
        }
    );
    assert_eq!(
        pane.prepare_write(&leased(&a, 2), 70),
        dedup_ack(a.lease_epoch, 2)
    );

    // A new input under the superseded epoch is still refused, and a forged token learns nothing.
    assert!(matches!(
        pane.prepare_write(&leased(&a, 3), 70),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected { ref reason, .. }))
            if reason == REASON_NOT_LEASE_HOLDER
    ));
    let forged = PaneInput {
        lease_token: "forged-token".into(),
        ..leased(&a, 1)
    };
    assert!(matches!(
        pane.prepare_write(&forged, 70),
        PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected { ref reason, .. }))
            if reason == REASON_NOT_LEASE_HOLDER
    ));

    // Expiry: client-b's in-flight input outlives its lease.
    assert_eq!(
        pane.prepare_write(&leased(&b, 1), 100),
        PrepareWrite::Proceed
    );
    assert_eq!(
        pane.prepare_write(&leased(&b, 1), 5_000),
        PrepareWrite::Immediate(WriteOutcome::outcome_unknown(1))
    );
    pane.complete_write(b.lease_epoch, 1, FrameWriteFate::Written, 5_010);
    assert_eq!(
        pane.prepare_write(&leased(&b, 1), 5_020),
        dedup_ack(b.lease_epoch, 1)
    );
}

#[test]
fn inputs_of_epochs_older_than_the_retained_history_fail_closed() {
    let mut pane = PaneLeaseState::new(1);
    let first = granted(&mut pane, "client-0", 10_000, 0);
    assert_eq!(
        pane.prepare_write(&leased(&first, 1), 1),
        PrepareWrite::Proceed
    );
    pane.complete_write(first.lease_epoch, 1, FrameWriteFate::Written, 2);

    // Enough busy epochs follow to push the first one out of the retained history.
    let mut last = None;
    for i in 0..=MAX_EPOCH_HISTORY as u64 {
        let grant = taken_over(&mut pane, &format!("client-{}", i + 1), 10_000, 10 + i);
        assert_eq!(
            pane.prepare_write(&leased(&grant, 1), 10 + i),
            PrepareWrite::Proceed
        );
        pane.complete_write(grant.lease_epoch, 1, FrameWriteFate::Written, 10 + i);
        last = Some(grant);
    }
    let last = last.expect("at least one takeover");

    // The first epoch's fate is gone: its retry is unknown, never "not written".
    assert_eq!(
        pane.prepare_write(&leased(&first, 1), 500),
        PrepareWrite::Immediate(WriteOutcome::outcome_unknown(1))
    );
    // A retained epoch still answers from its ledger.
    assert_eq!(
        pane.prepare_write(&leased(&last, 1), 500),
        dedup_ack(last.lease_epoch, 1)
    );
}

#[tokio::test]
async fn transport_client_keeps_failing_closed_for_epochs_its_unknown_ring_evicted() {
    let (client_io, server_io) = tokio::io::duplex(64);
    drop(server_io);
    let (client_read, client_write) = tokio::io::split(client_io);
    let mut client = PaneInputTransportClient::new(client_read, client_write);
    let input = |lease_epoch: u64| PaneInput {
        client_id: "client-a".into(),
        lease_epoch,
        lease_token: "tok".into(),
        input_seq: 1,
        bytes: b"make deploy\n".to_vec(),
    };
    for epoch in 1..=(MAX_UNKNOWN_RECORDS as u64 + 1) {
        assert_eq!(
            client.send_pane_input(&input(epoch)).await,
            WriteOutcome::outcome_unknown(1)
        );
    }
    // The first record left the ring; its input must still never be sent again.
    assert!(client.is_unknown(1, 1));
    assert!(client.is_unknown(MAX_UNKNOWN_RECORDS as u64 + 1, 1));
}
