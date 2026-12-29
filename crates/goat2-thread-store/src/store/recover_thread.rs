//! One thread's log after a failed write, put back in use without reopening the store (#7241), and
//! the settlement of a run that was cut off, shared with [Store::open].

use std::io::{Read, Seek, SeekFrom};

use super::*;

/// What cut a run off, as the lines that settle it say it.
pub(super) const HOST_RESTARTED: &str = "The host restarted";
const LOG_FAILED: &str = "The thread's log could not be written";

/// The lines that settle what a cut-off thread left open, and the run they end.
#[derive(Default)]
pub(super) struct Settlement {
    pub events: Vec<LogEvent>,
    pub run: Option<(RunId, RunOutcome)>,
}

/// What [Store::recover_thread] did.
#[derive(Debug, Clone)]
pub struct RecoveredThread {
    /// The lines that settled a cut-off run or start, written now. None when nothing was open.
    pub settled: Option<Appended>,
    /// The log was rewritten under this epoch while it was out of use (a connector purge that
    /// failed after its rename): readers must read it again.
    pub new_epoch: Option<Epoch>,
}

impl Store {
    /// Put a thread whose last write failed back in use. Its log is cut back to the last line a
    /// writer was told is durable, so a write that was reported as failed never comes back, and
    /// those bytes and the folder are synced again. Then the tail is checked and what was open is
    /// settled as at a restart. An error leaves the thread out of use, to be tried again. A thread
    /// that is not out of use is only settled.
    ///
    /// The one exception is a write that only cancelled queued messages: it is written again here,
    /// before the thread takes anything else, so a message the person took back does not run.
    ///
    /// The caller has stopped the engine: a run open in the log is taken as cut off.
    pub fn recover_thread(&self, id: &ThreadId) -> Result<RecoveredThread> {
        let entry = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        let mut slot = lock(&entry);
        self.read_only_refusal(id)?;
        let recovered = self.recover_slot(&mut slot);
        match &recovered {
            Ok(_) => slot.forget_settled_cancels(),
            // Failed after the log was reopened. A thread still out of use already says why.
            Err(e) if matches!(slot.health, Health::Ready) => self.lock_unconfirmed(&mut slot, e),
            Err(_) => {}
        }
        recovered
    }

    fn recover_slot(&self, slot: &mut Slot) -> Result<RecoveredThread> {
        let epoch = slot.card.epoch.clone();
        let poisoned = matches!(slot.health, Health::Poisoned(_));
        if poisoned {
            self.reopen_poisoned(slot)?;
        }
        let left_open = self.make_ready(slot)?;
        let events = self.settlement(slot, LOG_FAILED)?.events;
        let settled = if events.is_empty() {
            left_open
        } else {
            Some(self.append_locked(slot, events)?)
        };
        if poisoned {
            slot.stale = true;
            let slot = &mut *slot;
            lock(&self.shared).put(&mut slot.card, &slot.fold, true);
            self.want_flush();
        }
        Ok(RecoveredThread {
            settled,
            new_epoch: (slot.card.epoch != epoch).then(|| slot.card.epoch.clone()),
        })
    }

    /// [Self::reopen_log] for a thread that is out of use. An error leaves it out of use.
    pub(super) fn reopen_poisoned(&self, slot: &mut Slot) -> Result<()> {
        let Health::Poisoned(detail) = slot.health.clone() else {
            return Ok(());
        };
        // A compaction still reads and swaps this folder without the lock.
        if slot.compacting {
            return Err(StoreError::Poisoned {
                thread: slot.id.to_string(),
                detail: format!("{detail}; its log is being compacted"),
            });
        }
        if let Err(e) = self.reopen_log(slot) {
            slot.health = match &e {
                StoreError::CorruptLog { detail, .. } if !is_refusal(&e) => {
                    Health::Corrupt(detail.clone())
                }
                _ => Health::Poisoned(detail),
            };
            return Err(e);
        }
        Ok(())
    }

    /// Check the log on disk against what this store wrote, drop what no writer was told is
    /// durable, make the rest durable and fold it.
    fn reopen_log(&self, slot: &mut Slot) -> Result<()> {
        self.drop_writer(slot);
        let path = slot.log_path();
        let file = log::open_for_verify(&path, true).map_err(|e| tail_error(&slot.id, e))?;
        let Some(now) = self.handle_identity(&file, &path) else {
            return Err(self.identity_refusal(&slot.id, &slot.dir));
        };
        if slot.log_file_id == Some(now) {
            let len = file.metadata()?.len();
            if len < slot.len {
                return Err(replaced(slot));
            }
            if len > slot.len {
                file.set_len(slot.len)?;
            }
            // After a failed sync the system may count these pages as written: write them again.
            rewrite_in_place(&file, slot.synced_len.min(slot.len), slot.len)?;
        } else if slot.swap_uncertain {
            // This store's own swap: the file is checked as a restart checks it.
            slot.log_file_id = None;
        } else {
            return Err(replaced(slot));
        }
        if self.opts.fsync {
            self.sync_file(&file)?;
            // A rename whose folder was not synced can still be undone by a power loss.
            sync_dir(&slot.dir)?;
        }
        drop(file);
        slot.hints.clear();
        slot.last_checkpoint = None;
        // The check may finish an interrupted compaction, which swaps the file again.
        slot.swap_uncertain = true;
        self.verify_and_refold(slot, &mut StartupReport::empty())?;
        slot.synced_len = slot.len;
        slot.swap_uncertain = false;
        Ok(())
    }

    /// The lines that settle a thread nothing runs on any more: cancellations whose write failed
    /// are written, starts that never became a run are withdrawn, its run's requests close, unread
    /// steers are held for resend and the run ends (interrupted when it reached the engine, else
    /// unknown). Empty when nothing is open.
    pub(super) fn settlement(&self, slot: &Slot, cause: &str) -> Result<Settlement> {
        let cancels: Vec<&InputId> = slot
            .unconfirmed_cancels
            .iter()
            .filter(|id| slot.fold.queued_inputs.iter().any(|q| &q.input_id == *id))
            .collect();
        let change = |id: &InputId, cancelled, starts_run| {
            LogEvent::InputChanged(InputChanged {
                input_id: id.clone(),
                text: None,
                mode: None,
                cancelled,
                position: None,
                starts_run,
            })
        };
        // Inputs admitted to start (startsRun) whose run never started: the start died with
        // the host. They stay queued; a store-written input.changed withdraws each admission
        // so live, replay and restart agree.
        // A cancelled one leaves the queue instead: a Stop keeps the message, a cancellation does not.
        let mut withdrawn: Vec<LogEvent> = cancels
            .iter()
            .map(|id| change(id, Some(true), None))
            .collect();
        let starting = slot.fold.starting_input_ids.iter();
        withdrawn.extend(
            starting
                .filter(|id| !cancels.contains(id))
                .map(|id| change(id, None, Some(false))),
        );
        if let Some(pending) = &slot.card.title_regeneration {
            withdrawn.push(LogEvent::ThreadChanged(Box::new(ThreadChanged {
                last_title_regeneration: Some(LastTitleRegeneration {
                    request_id: pending.request_id.clone(),
                    outcome: TitleRegenerationOutcome::Failed,
                    message: Some(format!("{cause} before the title was generated.")),
                    completed_at: now_rfc3339()?,
                }),
                ..Default::default()
            })));
        }
        let Some(run_id) = slot.fold.active_run_id.clone() else {
            return Ok(Settlement {
                events: withdrawn,
                run: None,
            });
        };
        let outcome = if slot.fold.active_run_reached_engine {
            RunOutcome::Interrupted
        } else {
            RunOutcome::KnownUnknown
        };
        // v1 ProviderRuntimeRecoveryService.ts:370 expires requests the dead run was waiting on;
        // here they resolve as cancelled before the run is settled.
        let mut events: Vec<LogEvent> = slot
            .fold
            .open_requests
            .iter()
            .filter(|r| r.run_id.as_ref() == Some(&run_id) && r.kind != RequestKind::Resend)
            .flat_map(|r| {
                let restartable = r.kind == RequestKind::Question
                    && r.origin != Some(goat2_contracts::RequestOrigin::Agent)
                    && r.restart_questions.as_ref().is_some_and(|questions| {
                        !questions.is_empty()
                            && questions.iter().all(|q| !q.question.trim().is_empty())
                    });
                if restartable {
                    let mut resumed = r.clone();
                    resumed.response_mode = Some(goat2_contracts::RequestResponseMode::Message);
                    resumed.resumed_after_restart = Some(true);
                    vec![LogEvent::RequestOpened(resumed)]
                } else {
                    vec![LogEvent::RequestResolved(RequestResolved {
                        request_id: r.request_id.clone(),
                        outcome: RequestOutcome::Cancel,
                        option_id: None,
                        text: Some(format!("{cause} before this request was answered.")),
                        answers: None,
                    })]
                }
            })
            .collect();
        // Legacy logs written before `input.steer_read` may have accepted steers whose
        // user-message echo is already persisted in the active run's log. Recover those as
        // `input.steer_read` so restart does not re-hold already-read steers, and group any
        // remaining unconfirmed steers + pending steers into ONE resend hold per thread.
        let echoed_steers = if !slot.fold.steered_inputs.is_empty() {
            self.recover_echoed_steers(slot, &run_id)?
        } else {
            std::collections::HashSet::new()
        };
        let mut unconfirmed_steers = Vec::new();
        for input in &slot.fold.steered_inputs {
            if echoed_steers.contains(&input.input_id) {
                events.push(LogEvent::InputSteerRead(InputSteerRead {
                    input_id: input.input_id.clone(),
                    run_id: run_id.clone(),
                }));
            } else {
                unconfirmed_steers.push(input.input_id.clone());
            }
        }
        let unresolved_count = unconfirmed_steers.len() + slot.fold.pending_steers.len();
        let resend_id = fold::resend_request_id(&run_id);
        if unresolved_count > 1
            && !slot
                .fold
                .open_requests
                .iter()
                .any(|r| r.request_id == resend_id)
        {
            events.push(LogEvent::RequestOpened(RequestOpened::new(resend_id, Some(run_id.clone()), RequestKind::Resend, goat2_contracts::text::clamp_chars(
                    &format!(
                        "{unresolved_count} earlier messages may not have been read. Resend unread or drop all?"
                    ),
                    goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
                ))));
        }
        // Any remaining accepted steer has no durable read confirmation and no recorded
        // user-message echo: record its uncertain delivery before finishing the dead run so
        // replay groups it into the single resend hold alongside any pending steers.
        events.extend(unconfirmed_steers.into_iter().map(|input_id| {
            LogEvent::InputDelivered(InputDelivered {
                input_id,
                run_id: run_id.clone(),
                delivered_as: DeliveredAs::Steer,
                outcome: DeliveryOutcome::KnownUnknown,
            })
        }));
        events.extend(withdrawn);
        events.push(LogEvent::RunFinished(RunFinished {
            stopped_by: None,
            run_id: run_id.clone(),
            outcome: outcome.clone(),
            reason: Some(format!("{cause} before the run finished.")),
            token_usage: None,
            model_unavailable: None,
        }));
        Ok(Settlement {
            events,
            run: Some((run_id, outcome)),
        })
    }
}

fn replaced(slot: &Slot) -> StoreError {
    StoreError::CorruptLog {
        thread: slot.id.to_string(),
        detail: REPLACED_OUTSIDE.into(),
    }
}

/// Write the bytes from start to end over themselves.
fn rewrite_in_place(mut file: &File, start: u64, end: u64) -> std::io::Result<()> {
    let mut buffer = vec![0u8; 256 * 1024];
    let mut at = start;
    while at < end {
        let want = usize::try_from(end - at).map_or(buffer.len(), |left| left.min(buffer.len()));
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut buffer[..want])?;
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&buffer[..want])?;
        at += want as u64;
    }
    Ok(())
}
