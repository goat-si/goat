//! Only signal changes to the selected thread. Keep the sole sender in
//! Call so a disconnect discards even already buffered observations.
use super::*;
use crate::api::ThreadLive;
use goat2_contracts::{BoardId, LiveV2Notice};
use goat2_host_ports::board::{
    BoardEffectHub, BoardEffectListenerId, BoardEffects, PostOutcome, TombstoneOutcome,
};

struct BoardWatch(BoardId, watch::Sender<u64>);
impl BoardEffects for BoardWatch {
    fn post_committed(&self, id: &BoardId, out: &PostOutcome) {
        if id == &self.0 && !out.result.replayed {
            self.1.send_if_modified(|seq| {
                let newer = out.result.event.seq > *seq;
                if newer {
                    *seq = out.result.event.seq
                }
                newer
            });
        }
    }
    fn tombstoned(&self, id: &BoardId, _: &TombstoneOutcome) {
        if id == &self.0 {
            self.1.send_replace(u64::MAX);
        }
    }
}
struct Registration(Arc<BoardEffectHub>, BoardEffectListenerId);
impl Drop for Registration {
    fn drop(&mut self) {
        self.0.unregister(self.1);
    }
}

pub(super) fn priority(state: State) -> u8 {
    match state {
        State::NeedsInput | State::NeedsConfirmation => 0,
        State::Failed | State::Unknown => 1,
        State::Succeeded => 2,
        _ => 3,
    }
}

impl Call {
    fn flush(&mut self) -> LiveResult<()> {
        let Some(tx) = &self.updates else {
            return Ok(());
        };
        let mut pending = self
            .jobs
            .values_mut()
            .filter(|j| j.announced < j.work.revision)
            .collect::<Vec<_>>();
        pending.sort_by_key(|j| priority(j.work.state));
        for j in pending {
            let notice = match j.work.state {
                State::NeedsInput => Some("Answer needed in thread"),
                State::Failed => Some("Work failed"),
                State::Succeeded if j.receipt.is_some() => Some("Turn completed"),
                _ => None,
            };
            let count = if notice.is_some() { 2 } else { 1 };
            if tx.capacity() < count {
                return Ok(());
            }
            if notice.is_some() && j.work.notice_id.is_none() {
                j.work.notice_id = Some(fresh()?);
            }
            if tx.try_send(LiveUpdate::Work(j.work.clone())).is_err() {
                return Ok(());
            }
            if let (Some(text), Some(id)) = (notice, &j.work.notice_id) {
                let notice = LiveV2Notice {
                    job_id: j.work.job_id.clone(),
                    notice_id: id.clone(),
                    text: input(text)?,
                };
                if tx.try_send(LiveUpdate::Notice(notice)).is_err() {
                    return Ok(());
                }
            }
            j.announced = j.work.revision;
        }
        Ok(())
    }
}
impl Bridge {
    pub(super) fn listen(&self, s: &LiveScope) -> LiveResult<LiveSubscription> {
        let (tx, rx) = LiveSubscription::channel();
        let subscription = tx.downgrade();
        let (mut changes, mut stop) = self.with_call(s, |c| {
            if c.updates.as_ref().is_some_and(|t| !t.is_closed()) {
                return Err(Code::NotAllowed);
            }
            c.updates = Some(tx);
            for j in c.jobs.values_mut() {
                j.announced = 0
            }
            Ok((c.changes.subscribe(), c.stop.subscribe()))
        })?;
        let id = ThreadId::new(s.target.as_str());
        let (mut lines, _) = self.host.watch_thread(&id);
        let hub = self.host.board().effects().clone();
        let (board, mut posts) = watch::channel(0);
        let key = hub.register(Arc::new(BoardWatch(BoardId::for_owner(&id), board)));
        let registration = Registration(hub, key);
        let bridge = self.clone();
        let s = s.clone();
        tokio::spawn(async move {
            let _registration = registration;
            let mut timer = tokio::time::interval(Duration::from_millis(200));
            let mut refresh = true;
            loop {
                if refresh {
                    if bridge.refresh(&s).await.is_err() && bridge.resync(&s).is_err() {
                        break;
                    }
                    refresh = false;
                }
                if bridge
                    .with_call(&s, |c| {
                        if subscription.upgrade().is_none_or(|t| t.is_closed()) {
                            return Err(Code::Disconnected);
                        }
                        c.expire(Instant::now());
                        c.flush()
                    })
                    .is_err()
                {
                    break;
                }
                tokio::select! {
                    biased;
                    _ = stop.changed() => break,
                    _ = timer.tick() => {},
                    result = changes.changed() => {
                        if result.is_err() { break }
                        refresh = true;
                    },
                    result = posts.changed() => {
                        if result.is_err() { break }
                        match bridge.with_call(&s,|c|Ok(c.observing)) {
                            Ok(true) => if bridge.resync(&s).is_err() { break },
                            Ok(false) => {},
                            Err(_) => break,
                        }
                    },
                    line = lines.recv() => match line {
                        Ok(ThreadLive::Line(line)) => {
                            let result = bridge.with_call(&s, |c| {
                                // A question can belong to the earlier turn blocking a
                                // queued input, outside the receipt's replay window.
                                if c.missed(&line) || matches!(line.event,
                                    goat2_contracts::LogEvent::RequestOpened(_) |
                                    goat2_contracts::LogEvent::RequestResolved(_)) {
                                    refresh = true;
                                } else {
                                    c.line(&line)?;
                                }
                                Ok(c.observing && observation_changed(&line.event))
                            });
                            match result {
                                Ok(true) => if bridge.resync(&s).is_err() { break },
                                Ok(false) => {},
                                Err(_) => break,
                            }
                        }
                        Ok(_) => {},
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            refresh = true;
                            if bridge.resync(&s).is_err() { break }
                        }
                        Err(_) => break,
                    }
                }
            }
            let _ = bridge.with_call(&s, |c| {
                if let Some(tx) = subscription.upgrade()
                    && c.updates.as_ref().is_some_and(|u| u.same_channel(&tx))
                {
                    c.updates = None;
                }
                Ok(())
            });
        });
        Ok(rx)
    }
    fn resync(&self, s: &LiveScope) -> LiveResult<()> {
        self.with_call(s, |c| {
            if let Some(tx) = &c.updates {
                tx.try_send(LiveUpdate::Resync)
                    .map_err(|_| Code::Overloaded)?;
            }
            Ok(())
        })
    }
}

// Only an explicitly observed thread produces out-of-band refreshes. Never
// forward the payload of a request, tool result or child report into speech.
fn observation_changed(event: &goat2_contracts::LogEvent) -> bool {
    use goat2_contracts::LogEvent::*;
    matches!(
        event,
        RunStarted(_)
            | RunFinished(_)
            | RequestOpened(_)
            | RequestResolved(_)
            | ChildStarted(_)
            | ChildReported(_)
    )
}
