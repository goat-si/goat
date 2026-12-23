//! One terminal subscription's output stream: replay from the attach buffer, live output, resizes,
//! and following the kept terminal to its new shell after the program was lost.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::{BlockedKind, EffectiveProgramState, ProgramStateKind};
use goat2_contracts::terminal::{
    TerminalBlockedKind, TerminalProgramKind, TerminalProgramState, TerminalWireStatus,
};
use goat2_contracts::{HostFrame, TerminalCursor as WireCursor, TerminalExitReason};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::super::history::HistoryRead;
use super::super::service::{
    AttachHandle, GridChange, Subscription, TerminalCursor, TerminalError, TerminalEvent,
    TerminalInfo, TerminalService,
};
use super::{REPLAY_CHUNK, RESTART_WAIT, outbox, reconnect};

fn program_snapshot(report: EffectiveProgramState) -> Option<TerminalProgramState> {
    let state = match report.state {
        ProgramStateKind::Idle => TerminalProgramKind::Idle,
        ProgramStateKind::Working => TerminalProgramKind::Working,
        ProgramStateKind::Done => TerminalProgramKind::Done,
        ProgramStateKind::Blocked => TerminalProgramKind::Blocked,
        ProgramStateKind::Error => TerminalProgramKind::Error,
        ProgramStateKind::Clear => return None,
    };
    Some(TerminalProgramState {
        state,
        blocked_kind: report.blocked_kind.map(|kind| match kind {
            BlockedKind::Permission => TerminalBlockedKind::Permission,
            BlockedKind::Question => TerminalBlockedKind::Question,
            BlockedKind::Auth => TerminalBlockedKind::Auth,
        }),
        title: report.title,
        message: report.message,
        progress: report.progress,
        // A revision too large for JS must not break the output stream.
        revision: report
            .revision
            .filter(|v| *v <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER),
    })
}

fn exit_frame(
    sub_id: &str,
    terminal_id: &str,
    reason: &Value,
    final_seq: Option<u64>,
) -> HostFrame {
    let word = reason["reason"].as_str().unwrap_or("exited");
    HostFrame::TerminalExited {
        sub_id: sub_id.to_string(),
        terminal_id: terminal_id.to_string(),
        reason: serde_json::from_value::<TerminalExitReason>(json!(word))
            .unwrap_or_else(|_| TerminalExitReason::Unknown(word.to_string())),
        exit_code: reason["exit_code"]
            .as_i64()
            .and_then(|c| i32::try_from(c).ok()),
        signal: reason["signal"]
            .as_i64()
            .and_then(|c| i32::try_from(c).ok()),
        final_seq,
    }
}

/// One subscription's frames: through the connection's bounded [outbox], so a slow client makes
/// the stream wait (and later catch up from the buffer) instead of growing host memory.
pub(super) struct Out {
    pub(super) frames: outbox::Sender,
    /// This subscription is still current ([crate::ws::Sub]): it stops sending once it is not.
    pub(super) live: Arc<AtomicBool>,
    pub(super) sub_id: String,
    pub(super) terminal_id: String,
    /// The client asked for `terminal_resized` frames (`resizeNotifications` on `subscribe_terminal`).
    pub(super) resizes: bool,
}

impl Out {
    async fn send(&self, frame: HostFrame) -> bool {
        if !self.live.load(Ordering::SeqCst) {
            return false;
        }
        match serde_json::to_value(frame) {
            Ok(value) => {
                self.frames
                    .send((
                        crate::ws::TerminalOutFrame::Json(value),
                        Some(self.live.clone()),
                    ))
                    .await
            }
            Err(_) => false,
        }
    }

    /// An error for this subscription, in order with its output.
    async fn error(&self, message: impl std::fmt::Display) {
        let _ = self
            .send(HostFrame::Error {
                sub_id: Some(self.sub_id.clone()),
                req_id: None,
                code: "terminal_error".into(),
                message: format!("{}: {message}", self.terminal_id),
            })
            .await;
    }

    async fn output(&self, epoch: u64, seq: u64, read: &HistoryRead, reset: bool) -> bool {
        if !self.live.load(Ordering::SeqCst) {
            return false;
        }
        self.frames
            .send((
                crate::ws::TerminalOutFrame::Output {
                    sub_id: self.sub_id.clone(),
                    terminal_id: self.terminal_id.clone(),
                    epoch,
                    position: read.position,
                    seq,
                    gap: read.gap,
                    reset,
                    data: read.data.clone(),
                },
                Some(self.live.clone()),
            ))
            .await
    }

    /// The terminal's grid, for a client that asked for it, unless a newer one of this attach was
    /// sent already (`sent`: the last `seq` sent); true when the stream may go on.
    async fn resized(&self, grid: GridChange, sent: &mut Option<u64>) -> bool {
        if !self.resizes || sent.is_some_and(|seq| seq >= grid.seq) {
            return true;
        }
        *sent = Some(grid.seq);
        self.send(HostFrame::TerminalResized {
            sub_id: self.sub_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cols: grid.cols,
            rows: grid.rows,
            leads: grid.leads,
        })
        .await
    }

    async fn status(
        &self,
        status: TerminalWireStatus,
        live: bool,
        exit_code: Option<i32>,
        signal: Option<i32>,
        program: Option<EffectiveProgramState>,
    ) -> bool {
        self.send(HostFrame::TerminalStatus {
            sub_id: self.sub_id.clone(),
            terminal_id: self.terminal_id.clone(),
            status,
            program_state: program.and_then(program_snapshot),
            live,
            exit_code,
            signal,
        })
        .await
    }

    async fn program(&self, state: Option<EffectiveProgramState>) -> bool {
        self.status(TerminalWireStatus::Running, true, None, None, state)
            .await
    }

    async fn resume(&self, cursor: WireCursor, resumed: bool) -> bool {
        self.send(HostFrame::TerminalResume {
            sub_id: self.sub_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cursor,
            resumed,
        })
        .await
    }

    async fn exit_with_status(&self, reason: &Value, final_seq: Option<u64>) -> bool {
        let code = reason["exit_code"]
            .as_i64()
            .and_then(|c| i32::try_from(c).ok());
        let signal = reason["signal"]
            .as_i64()
            .and_then(|c| i32::try_from(c).ok());
        let status = if reason["reason"] == "not_owned" {
            TerminalWireStatus::Error
        } else {
            TerminalWireStatus::Exited
        };
        self.status(status, false, code, signal, None).await
            && self
                .send(exit_frame(
                    &self.sub_id,
                    &self.terminal_id,
                    reason,
                    final_seq,
                ))
                .await
    }

    /// Everything the attach's buffer holds after `at`. Output always comes from the buffer, so a
    /// frame never splits a character and never mixes attaches; a cursor a clear made stale is a reset.
    async fn drain(&self, attach: &AttachHandle, at: &mut TerminalCursor) -> bool {
        self.drain_to(attach, at, None).await
    }

    /// [`Self::drain`], but no further than `until`: output after a resize goes out after that
    /// resize's frame, so the client parses it under its grid. An `until` of another epoch is from
    /// before a clear this stream already read past (events arrive in order): nothing to send.
    async fn drain_to(
        &self,
        attach: &AttachHandle,
        at: &mut TerminalCursor,
        until: Option<TerminalCursor>,
    ) -> bool {
        loop {
            let chunk = self.frames.chunk();
            let max = match until {
                Some(u) if u.epoch == at.epoch => {
                    if at.position >= u.position {
                        return true;
                    }
                    usize::try_from(u.position - at.position)
                        .unwrap_or(chunk)
                        .min(chunk)
                }
                // A clear this stream has not read yet (epochs only grow): a reset read from the
                // new buffer's start (position 0 after a clear), no further than `until`.
                Some(u) if u.epoch > at.epoch => {
                    usize::try_from(u.position).unwrap_or(chunk).min(chunk)
                }
                Some(_) => return true,
                None => chunk,
            };
            let r = attach.read(Some(*at), max);
            // The buffer moved on to a later clear than `until`'s: those bytes belong after
            // events this stream has not handled yet (its `Cleared`, a resize), which send them.
            if until.is_some_and(|u| r.epoch != u.epoch) {
                return true;
            }
            if (!r.read.data.is_empty() || r.read.gap || r.reset)
                && !self.output(r.epoch, r.seq, &r.read, r.reset).await
            {
                return false;
            }
            let moved = r.reset || r.read.position != at.position;
            *at = TerminalCursor {
                epoch: r.epoch,
                position: r.read.position,
            };
            if r.read.eof || !moved {
                return true;
            }
        }
    }
}

/// What a stream does after a kept terminal lost its program.
enum AfterLoss {
    /// A newer attach to follow (the new shell).
    Follow(Box<Subscription>),
    /// The terminal's end for good (the core finished it, or it is no longer GOAT's): the reason.
    Final(Value),
    Stop,
}

/// Waits for the new shell: on the core's `restarted` (remembered on the attach if it came early), or
/// by asking the core every [`RESTART_WAIT`]. Sends nothing while it waits.
async fn wait_for_new_shell(
    service: &TerminalService,
    out: &Out,
    attach: &AttachHandle,
    events: &mut broadcast::Receiver<TerminalEvent>,
    cols: u16,
    rows: u16,
) -> AfterLoss {
    loop {
        // A `restarted` is used once; every later look at the core waits a full RESTART_WAIT (or the
        // next `restarted`), so a core that restarts and loses the shell again is not hammered.
        if !attach.take_restart_seen() {
            let woke = tokio::time::timeout(RESTART_WAIT, async {
                loop {
                    match events.recv().await {
                        Ok(TerminalEvent::Restarted) | Err(broadcast::error::RecvError::Closed) => {
                            return None;
                        }
                        // The core finished it (keep turned off, the person closed it): final now.
                        Ok(TerminalEvent::Finished { reason }) => return Some(reason),
                        // A person took it over while the shell restarted.
                        Ok(TerminalEvent::Exited { reason, .. })
                            if reason["reason"] == "not_owned" =>
                        {
                            return Some(reason);
                        }
                        _ => {}
                    }
                }
            })
            .await;
            if let Ok(Some(reason)) = woke {
                return AfterLoss::Final(reason);
            }
            attach.take_restart_seen();
        }
        match service.record(&out.terminal_id).await {
            Ok(info) if !info.live => return AfterLoss::Final(final_reason(&info)),
            Ok(_) => {}
            Err(TerminalError::NotOwned(_)) => {
                return AfterLoss::Final(json!({"reason": "not_owned"}));
            }
            Err(e) => {
                out.error(e).await;
                return AfterLoss::Stop;
            }
        }
        match service
            .subscribe(&out.terminal_id, None, REPLAY_CHUNK, cols, rows)
            .await
        {
            Ok(sub) if sub.attach.id() != attach.id() => return AfterLoss::Follow(Box::new(sub)),
            Ok(_) => {}
            Err(e) => {
                out.error(e).await;
                return AfterLoss::Stop;
            }
        }
    }
}

fn final_reason(info: &TerminalInfo) -> Value {
    json!({"reason": info.reason.as_deref().unwrap_or("exited"), "exit_code": info.exit_code, "signal": info.signal})
}

pub(super) async fn stream(
    service: Arc<TerminalService>,
    out: Out,
    after: Option<TerminalCursor>,
    cols: u16,
    rows: u16,
) {
    let mut pending: Option<Subscription> = None;
    let mut after = after;
    let mut disconnects = 0u32;
    // The attach whose end was already reported: never report it again.
    let mut reported: Option<u64> = None;
    loop {
        if reported.is_some() && pending.is_none() {
            if !reconnect::wait(&mut disconnects, &out.sub_id).await {
                return out.error("could not attach again to the terminal").await;
            }
            if !out.live.load(Ordering::SeqCst) || out.frames.is_closed() {
                return;
            }
        }
        let sub = match pending.take() {
            Some(sub) => sub,
            None => match service
                .subscribe(&out.terminal_id, after, REPLAY_CHUNK, cols, rows)
                .await
            {
                Ok(sub) => sub,
                Err(e) if reported.is_some() && reconnect::transient(&e) => continue,
                Err(e) => return out.error(e).await,
            },
        };
        let attach = sub.attach.clone();
        if reported == Some(attach.id()) {
            // Reattaching gave back the attach already reported (the core says the terminal is not
            // live, or it cannot attach yet): ask the core what became of it.
            match service.record(&out.terminal_id).await {
                Ok(info) if !info.live => {
                    let _ = out
                        .exit_with_status(&final_reason(&info), attach.final_seq())
                        .await;
                    return;
                }
                Ok(_) => continue,
                Err(e) if reconnect::transient(&e) => continue,
                Err(e) => return out.error(e).await,
            }
        }
        // A cursor from before (another attach) makes this a reset for the client.
        let reset = sub.read.reset || after.is_some_and(|c| c.epoch != sub.read.epoch);
        let (status, live, code, signal) = match sub.exited.as_ref() {
            Some(reason) => (
                if reason["reason"] == "not_owned" {
                    TerminalWireStatus::Error
                } else {
                    TerminalWireStatus::Exited
                },
                false,
                reason["exit_code"]
                    .as_i64()
                    .and_then(|c| i32::try_from(c).ok()),
                reason["signal"]
                    .as_i64()
                    .and_then(|c| i32::try_from(c).ok()),
            ),
            None => (TerminalWireStatus::Running, true, None, None),
        };
        // Resumed only when the view brought a cursor of this attach; a fresh view starts one.
        let resume_at = after.filter(|_| !reset).map(|c| WireCursor {
            epoch: sub.read.epoch,
            position: c.position,
        });
        let mut program = sub.program_state.filter(|_| live);
        if !out
            .status(status, live, code, signal, program.clone())
            .await
            || !out
                .resume(
                    resume_at.unwrap_or(WireCursor {
                        epoch: sub.read.epoch,
                        position: sub.read.read.position,
                    }),
                    resume_at.is_some(),
                )
                .await
        {
            return;
        }
        let first = sub.read.read;
        if !out
            .output(sub.read.epoch, sub.read.seq, &first, reset)
            .await
        {
            return;
        }
        let mut at = TerminalCursor {
            epoch: sub.read.epoch,
            position: first.position,
        };
        // The replay up to the subscription, then the grid of this attach at that point (a
        // reconnected client may hold an older one). Later output and grid changes follow as
        // events, taken under the same lock as this grid.
        let mut grid_sent = None;
        if !out.drain_to(&attach, &mut at, Some(sub.grid.at)).await
            || !out.resized(sub.grid, &mut grid_sent).await
        {
            return;
        }
        let mut events = sub.events;
        let reason = match sub.exited {
            Some(reason) => reason,
            None => {
                disconnects = 0;
                // After a lag, buffered changes predate the recovery snapshot.
                let mut before_snapshot = 0_usize;
                loop {
                    let stale_program = before_snapshot > 0;
                    before_snapshot = before_snapshot.saturating_sub(1);
                    match events.recv().await {
                        Ok(TerminalEvent::Output { epoch, end, .. }) => {
                            let until = TerminalCursor {
                                epoch,
                                position: end,
                            };
                            if !out.drain_to(&attach, &mut at, Some(until)).await {
                                return;
                            }
                        }
                        // Only the reset itself: output after the clear follows with its events.
                        Ok(TerminalEvent::Cleared { at: cleared }) => {
                            if !out.drain_to(&attach, &mut at, Some(cleared)).await {
                                return;
                            }
                        }
                        // Fell behind: the output from the buffer, and the grid again in case a
                        // resize was among the missed events. Older resizes still queued are
                        // skipped by their `seq`.
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let (covered, snapshot) = attach.recover_program_state(&events);
                            before_snapshot = covered;
                            if !out.drain(&attach, &mut at).await
                                || !out.resized(attach.grid(), &mut grid_sent).await
                                || ((snapshot.is_some() || program.is_some())
                                    && !out.program(snapshot.clone()).await)
                            {
                                return;
                            }
                            program = snapshot;
                        }
                        // Output before the resize first, then the grid it changed to.
                        Ok(TerminalEvent::Resized(grid)) => {
                            if !out.drain_to(&attach, &mut at, Some(grid.at)).await
                                || !out.resized(grid, &mut grid_sent).await
                            {
                                return;
                            }
                        }
                        Ok(TerminalEvent::ProgramStateChanged { state }) => {
                            if !stale_program && state != program {
                                if !out.program(state.clone()).await {
                                    return;
                                }
                                program = state;
                            }
                        }
                        Ok(TerminalEvent::Exited { reason, .. }) => break reason,
                        Ok(
                            TerminalEvent::Restarted
                            | TerminalEvent::Finished { .. }
                            | TerminalEvent::LeaseHolderChanged(_),
                        ) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            break json!({"reason": "core_disconnected"});
                        }
                    }
                }
            }
        };
        // The last output (a held-back character is complete now), then one exit frame for this attach.
        if !out.drain(&attach, &mut at).await
            || !out.exit_with_status(&reason, attach.final_seq()).await
        {
            return;
        }
        reported = Some(attach.id());
        after = Some(at);
        match reason["reason"].as_str() {
            Some("signaled") => {
                match wait_for_new_shell(&service, &out, &attach, &mut events, cols, rows).await {
                    AfterLoss::Follow(sub) => pending = Some(*sub),
                    AfterLoss::Final(reason) => {
                        let _ = out.exit_with_status(&reason, attach.final_seq()).await;
                        return;
                    }
                    AfterLoss::Stop => return,
                }
            }
            Some("core_disconnected") => continue,
            _ => return,
        }
    }
}
