//! Background write tasks for `goat.call` replies and the delivery guard for site notes.

use super::*;

pub(super) struct PendingWrite {
    pub(super) call_id: u64,
    pub(super) step_index: u32,
    pub(super) path: String,
    pub(super) args: Value,
    pub(super) key: String,
    pub(super) fingerprint: String,
    pub(super) line: Option<u32>,
    pub(super) parallel: bool,
}

pub(super) struct GoatDone {
    pub(super) call_id: u64,
    pub(super) step_index: Option<u32>,
    pub(super) path: String,
    pub(super) args: Value,
    pub(super) key: Option<String>,
    pub(super) fingerprint: Option<String>,
    pub(super) line: Option<u32>,
    pub(super) is_read: bool,
    pub(super) outcome: crate::screen::goat_port::GoatCallOutcome,
}

pub(super) struct InFlightWrite {
    pub(super) call_id: u64,
    pub(super) step_index: u32,
    pub(super) path: String,
    pub(super) key: String,
    pub(super) fingerprint: String,
    pub(super) thread_id: String,
    pub(super) lineage_id: String,
    pub(super) journal: Arc<crate::screen::journal::CellJournalStore>,
    pub(super) landed: Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
    pub(super) settled: bool,
    pub(super) handle: JoinHandle<GoatDone>,
}

impl InFlightWrite {
    pub(super) fn mark_settled(&mut self) {
        self.settled = true;
    }
}

impl Drop for InFlightWrite {
    fn drop(&mut self) {
        if !self.settled {
            self.handle.abort();
            self.landed.lock().unwrap().insert(self.call_id);
            let _ = self.journal.record_unknown_outcome(
                &self.thread_id,
                &self.lineage_id,
                self.step_index,
                &self.path,
                self.fingerprint.clone(),
                self.key.clone(),
            );
        }
    }
}

pub(super) fn spawn_write_task(
    write: PendingWrite,
    thread_id: &str,
    lineage_id: &str,
    journal: Arc<crate::screen::journal::CellJournalStore>,
    port: Arc<dyn crate::screen::goat_port::GoatCallPort>,
    landed: Arc<std::sync::Mutex<std::collections::BTreeSet<u64>>>,
) -> InFlightWrite {
    let call_id = write.call_id;
    let step_index = write.step_index;
    let path = write.path.clone();
    let key = write.key.clone();
    let fingerprint = write.fingerprint.clone();
    landed.lock().unwrap().insert(call_id);
    let task_landed = landed.clone();
    let handle = tokio::spawn(async move {
        let meta = crate::screen::goat_port::CodeCellCallMeta {
            step_index: Some(write.step_index),
            fingerprint: Some(write.fingerprint.clone()),
            call_line: write.line,
            parallel: write.parallel,
        };
        let outcome = port
            .call(
                &write.path,
                write.args.clone(),
                Some(write.key.clone()),
                meta,
            )
            .await;
        match &outcome {
            crate::screen::goat_port::GoatCallOutcome::Error {
                effect_started: false,
                ..
            }
            | crate::screen::goat_port::GoatCallOutcome::NeedsHuman { .. } => {
                task_landed.lock().unwrap().remove(&write.call_id);
            }
            _ => {}
        }
        GoatDone {
            call_id: write.call_id,
            step_index: Some(write.step_index),
            path: write.path,
            args: write.args,
            key: Some(write.key),
            fingerprint: Some(write.fingerprint),
            line: write.line,
            is_read: false,
            outcome,
        }
    });
    InFlightWrite {
        call_id,
        step_index,
        path,
        key,
        fingerprint,
        thread_id: thread_id.to_owned(),
        lineage_id: lineage_id.to_owned(),
        journal,
        landed,
        settled: false,
        handle,
    }
}

pub(super) struct DeliveryGuard<'a> {
    pub(super) store: Option<&'a crate::screen::site_notes::SiteNotesStore>,
    pub(super) thread: &'a str,
    pub(super) origins: Vec<String>,
}

impl DeliveryGuard<'_> {
    pub(super) fn commit(&mut self) {
        self.origins.clear();
    }
}

impl Drop for DeliveryGuard<'_> {
    fn drop(&mut self) {
        if let Some(store) = self.store {
            for origin in self.origins.drain(..) {
                store.release_delivery(self.thread, &origin);
            }
        }
    }
}
