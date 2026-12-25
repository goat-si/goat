//! Reading the live screen, and typing only on the screen that was read.

use std::future::Future as _;

use serde_json::json;

use super::super::fake_core::{FakeCore, record};
use super::super::lease::{
    AcquireTypingLease, LeaseAcquireResult, PaneInput, TakeoverLease, TypingLeaseGrant,
    WriteOutcome,
};
use super::*;

const PASTE: &[u8] = b"\x1b[200~do it\x1b[201~";

struct Pane {
    core: FakeCore,
    terminals: Arc<TerminalService>,
    lease: TypingLeaseGrant,
    _view: Subscription,
    _dir: tempfile::TempDir,
}

impl Pane {
    async fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let labels = json!({
            LABEL_DATA: dir.path().display().to_string(),
            LABEL_THREAD: "thr_1",
            LABEL_ROLE: "mirror",
        });
        let core = FakeCore::start(vec![record("t1", labels, "live")]).await;
        let terminals = Arc::new(TerminalService::new(TerminalConfig {
            data_dir: dir.path().to_path_buf(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 500,
            history_bytes: 64 * 1024,
        }));
        let view = terminals.subscribe("t1", None, 4096, 80, 24).await.unwrap();
        let request = AcquireTypingLease {
            client_id: "mirror".into(),
            ttl_ms: 60_000,
            lease_token: None,
        };
        let lease = match terminals.acquire_typing_lease("t1", request).await.unwrap() {
            LeaseAcquireResult::Granted { grant, .. } => grant,
            other => panic!("{other:?}"),
        };
        let pane = Self {
            core,
            terminals,
            lease,
            _view: view,
            _dir: dir,
        };
        pane.shows("PAINT t1").await;
        pane
    }

    fn input(&self, input_seq: u64, bytes: &[u8]) -> PaneInput {
        PaneInput {
            client_id: self.lease.holder_client_id.clone(),
            lease_epoch: self.lease.lease_epoch,
            lease_token: self.lease.lease_token.clone(),
            input_seq,
            bytes: bytes.to_vec(),
        }
    }

    /// Waits until `text` is in the buffer.
    async fn shows(&self, text: &str) {
        let shown = async {
            loop {
                let read = self.terminals.read("t1", None, 64 * 1024).unwrap();
                if String::from_utf8_lossy(&read.read.data).contains(text) {
                    return;
                }
                tokio::task::yield_now().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), shown)
            .await
            .unwrap_or_else(|_| panic!("never showed {text:?}"));
    }

    async fn screen(&self) -> StableScreen {
        match self.terminals.read_screen("t1").await.unwrap() {
            ScreenRead::Stable(screen) => screen,
            ScreenRead::Moved => panic!("the screen is quiet"),
        }
    }

    /// What the core got. The call before it goes over the same connection, so nothing written is still under way.
    async fn typed(&self) -> Vec<String> {
        self.terminals.record("t1").await.unwrap();
        let log = self.core.log();
        log.iter()
            .filter_map(|line| line.strip_prefix("input t1 ").map(str::to_owned))
            .collect()
    }

    /// Pastes and waits for the echo; the Enter that may follow.
    async fn paste(&self) -> PendingEnter {
        let before = self.screen().await.revision;
        let paste = self
            .terminals
            .paste_at_revision("t1", self.input(1, PASTE), before)
            .await
            .unwrap();
        assert!(paste.outcome.is_written(), "{:?}", paste.outcome);
        self.shows("do it").await;
        paste.enter.unwrap()
    }

    async fn enter(
        &self,
        pending: PendingEnter,
        expected: ScreenRevision,
        delay: Duration,
    ) -> CheckedWrite {
        self.terminals
            .enter_at_revision("t1", pending, expected, delay)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_screen_is_read_without_history_and_with_its_revision() {
    let pane = Pane::open().await;
    let screen = pane.screen().await;
    assert_eq!(
        (screen.text.as_str(), screen.cols, screen.rows),
        ("screen", 80, 24)
    );
    assert!(screen.complete);
    assert!(pane.core.log().contains(&"read t1 lines=0".to_owned()));
    assert_eq!(pane.screen().await.revision, screen.revision);

    pane.core.emit("t1", b"more");
    pane.shows("more").await;
    let after = pane.screen().await.revision;
    assert_eq!(after.attach_id, screen.revision.attach_id);
    assert!(after.output_seq > screen.revision.output_seq);

    // A core that scrolled the program to answer did not return the live screen.
    pane.core
        .set_read_result(json!({"text": "x", "complete": true, "how": "stitched"}));
    assert!(matches!(
        pane.terminals.read_screen("t1").await,
        Err(TerminalError::Core(HcError::Protocol(_)))
    ));
}

#[tokio::test]
async fn a_screen_that_moved_while_it_was_read_is_not_returned() {
    let pane = Pane::open().await;
    for resize in [false, true] {
        let (held, release) = pane.core.hold_next_read();
        let reading = {
            let terminals = pane.terminals.clone();
            tokio::spawn(async move { terminals.read_screen("t1").await })
        };
        held.await.unwrap();
        if resize {
            pane.core.resized_elsewhere("t1", 100, 30);
        } else {
            pane.core.emit("t1", b"moved");
        }
        // Not awaited first: output that has only just arrived counts too.
        release.send(()).unwrap();
        assert_eq!(reading.await.unwrap().unwrap(), ScreenRead::Moved);
        // Quiet again.
        let quiet =
            async { while pane.terminals.read_screen("t1").await.unwrap() == ScreenRead::Moved {} };
        tokio::time::timeout(Duration::from_secs(10), quiet)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn output_that_arrived_but_is_not_buffered_counts_as_movement() {
    let pane = Pane::open().await;
    let revision = pane.screen().await.revision;
    let attached = pane.terminals.registered("t1").unwrap();
    attached.state.lock().unwrap().handled -= 1;
    assert_eq!(
        pane.terminals.read_screen("t1").await.unwrap(),
        ScreenRead::Moved
    );
    assert_eq!(attached.stale_against(revision), Some(StaleInput::Output));
}

#[tokio::test]
async fn a_paste_and_its_enter_each_need_the_current_screen() {
    let pane = Pane::open().await;
    let before = pane.screen().await.revision;
    let pending = pane.paste().await;
    let after = pane.screen().await.revision;
    assert_ne!(before, after, "the paste was drawn");
    assert!(
        pane.enter(pending, after, Duration::ZERO)
            .await
            .is_written()
    );
    assert_eq!(
        pane.typed().await,
        [String::from_utf8_lossy(PASTE).into_owned(), "\r".into()]
    );
}

#[tokio::test]
async fn an_enter_for_the_screen_before_the_paste_types_nothing() {
    let pane = Pane::open().await;
    let before = pane.screen().await.revision;
    let pending = pane.paste().await;
    assert_eq!(
        pane.enter(pending, before, Duration::ZERO).await,
        CheckedWrite::Stale(StaleInput::Output)
    );
    assert_eq!(pane.typed().await.len(), 1);
}

#[tokio::test]
async fn a_paste_for_another_attach_grid_or_output_types_nothing() {
    let pane = Pane::open().await;
    let now = pane.screen().await.revision;
    for (expected, stale) in [
        (
            ScreenRevision {
                attach_id: now.attach_id + 1,
                ..now
            },
            StaleInput::Attach,
        ),
        (
            ScreenRevision {
                grid_seq: now.grid_seq + 1,
                ..now
            },
            StaleInput::Grid,
        ),
        (
            ScreenRevision {
                output_seq: now.output_seq - 1,
                ..now
            },
            StaleInput::Output,
        ),
    ] {
        let paste = pane
            .terminals
            .paste_at_revision("t1", pane.input(1, PASTE), expected)
            .await
            .unwrap();
        assert_eq!(paste.outcome, CheckedWrite::Stale(stale));
        assert!(paste.enter.is_none());
    }
    assert!(pane.typed().await.is_empty());
    // The sequence number was not used up.
    pane.paste().await;
}

#[tokio::test]
async fn the_writer_checks_again_after_the_input_was_queued() {
    let pane = Pane::open().await;
    let attached = pane.terminals.registered("t1").unwrap();
    let queued_then =
        |pending: Option<PendingEnter>, now: ScreenRevision, change: fn(&Attached)| {
            let (terminals, attached) = (pane.terminals.clone(), attached.clone());
            let input = pane.input(1, PASTE);
            async move {
                let write = async {
                    match pending {
                        Some(pending) => terminals
                            .enter_at_revision("t1", pending, now, Duration::ZERO)
                            .await
                            .unwrap(),
                        None => {
                            terminals
                                .paste_at_revision("t1", input, now)
                                .await
                                .unwrap()
                                .outcome
                        }
                    }
                };
                let mut write = std::pin::pin!(write);
                // This runtime has one thread, so the writer cannot run before the next await. Polled until the
                // input holds the write gate, which it keeps until the writer is done with it.
                std::future::poll_fn(|cx| {
                    assert!(write.as_mut().poll(cx).is_pending());
                    match attached.control.input_order.try_lock() {
                        Ok(_) => std::task::Poll::Pending,
                        Err(_) => std::task::Poll::Ready(()),
                    }
                })
                .await;
                change(&attached);
                write.await
            }
        };
    let output: fn(&Attached) = |attached| attached.state.lock().unwrap().output_seq += 1;
    let resize: fn(&Attached) = |attached| attached.state.lock().unwrap().size_seq += 1;
    let interrupt: fn(&Attached) = |attached| attached.control.note_interrupt(b"\x03");

    let now = pane.screen().await.revision;
    assert_eq!(
        queued_then(None, now, output).await,
        CheckedWrite::Stale(StaleInput::Output)
    );
    let now = pane.screen().await.revision;
    assert_eq!(
        queued_then(None, now, resize).await,
        CheckedWrite::Stale(StaleInput::Grid)
    );
    assert!(pane.typed().await.is_empty());

    let pending = pane.paste().await;
    let now = pane.screen().await.revision;
    assert_eq!(
        queued_then(Some(pending), now, interrupt).await,
        CheckedWrite::Stale(StaleInput::OtherInput)
    );
    assert_eq!(pane.typed().await.len(), 1);
}

#[tokio::test]
async fn an_interrupt_during_the_delay_goes_first_and_voids_the_enter() {
    let pane = Pane::open().await;
    let pending = pane.paste().await;
    let now = pane.screen().await.revision;
    let entering = {
        let terminals = pane.terminals.clone();
        tokio::spawn(async move {
            terminals
                .enter_at_revision("t1", pending, now, Duration::from_millis(500))
                .await
                .unwrap()
        })
    };
    // The interrupt takes the number the Enter would have used: the ledger must not call the Enter written.
    let interrupt = pane
        .terminals
        .write_leased("t1", pane.input(2, b"\x03"))
        .await
        .unwrap();
    assert!(matches!(interrupt, WriteOutcome::Acked { .. }));
    assert!(!entering.is_finished(), "the delay does not hold the gate");
    assert_eq!(
        entering.await.unwrap(),
        CheckedWrite::Stale(StaleInput::OtherInput)
    );
    assert_eq!(pane.typed().await[1..], ["\x03"]);
}

#[tokio::test]
async fn an_interrupt_the_lease_refuses_still_voids_the_enter() {
    for key in [
        &b"\x03"[..],
        b"\x1b[99;5u",
        b"\x1b[27;5;99~",
        b"\x1b[99;69u",
        b"\x1b[99;133:1u",
        b"\x1b[99:67;5u",
        b"\x1b[1089::99;5u",
        b"\x1b[67;46;3;1;8;1_",
    ] {
        let pane = Pane::open().await;
        let pending = pane.paste().await;
        let now = pane.screen().await.revision;
        assert!(matches!(
            pane.terminals.write("t1", key).await,
            Err(TerminalError::NotLeaseHolder { .. })
        ));
        assert_eq!(
            pane.enter(pending, now, Duration::ZERO).await,
            CheckedWrite::Stale(StaleInput::OtherInput)
        );
        assert_eq!(pane.typed().await.len(), 1);
    }
}

#[tokio::test]
async fn an_interrupt_while_the_paste_waits_leaves_no_enter() {
    let pane = Pane::open().await;
    let now = pane.screen().await.revision;
    let attached = pane.terminals.registered("t1").unwrap();
    // Another write has the gate.
    let gate = attached.control.input_order.clone().lock_owned().await;
    let paste = pane
        .terminals
        .paste_at_revision("t1", pane.input(1, PASTE), now);
    let mut paste = std::pin::pin!(paste);
    std::future::poll_fn(|cx| {
        assert!(paste.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    // Refused by the lease, but it was pressed after the paste was asked for.
    let interrupt = pane.terminals.write("t1", b"\x03");
    let mut interrupt = std::pin::pin!(interrupt);
    std::future::poll_fn(|cx| {
        assert!(interrupt.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(gate);
    let (paste, interrupt) = tokio::join!(paste, interrupt);
    assert!(matches!(
        interrupt,
        Err(TerminalError::NotLeaseHolder { .. })
    ));
    let paste = paste.unwrap();
    assert!(paste.outcome.is_written());
    pane.shows("do it").await;
    let now = pane.screen().await.revision;
    assert_eq!(
        pane.enter(paste.enter.unwrap(), now, Duration::ZERO).await,
        CheckedWrite::Stale(StaleInput::OtherInput)
    );
    assert_eq!(pane.typed().await.len(), 1);
}

#[tokio::test]
async fn a_lost_lease_refuses_the_enter() {
    let pane = Pane::open().await;
    let pending = pane.paste().await;
    let now = pane.screen().await.revision;
    let takeover = TakeoverLease {
        client_id: "person".into(),
        reason: "typing".into(),
        actor: None,
        ttl_ms: 60_000,
    };
    pane.terminals
        .takeover_typing_lease("t1", takeover)
        .await
        .unwrap();
    assert!(matches!(
        pane.enter(pending, now, Duration::ZERO).await,
        CheckedWrite::Lease(WriteOutcome::Rejected(_))
    ));
    assert_eq!(pane.typed().await.len(), 1);
}
