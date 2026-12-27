//! The running native subagents and workflows of each thread, as its subscribers see them.
//!
//! The actor owns the list ([super::actor]) and hands the whole of it to [Host::publish_live_work].
//! This module keeps the newest one for subscribers that join later and sends changes as
//! [ThreadLive::LiveWork], as [goat2_engine_api::native_work::NativeWorkFeed] times them.
//! Nothing here is stored: a restarted host starts with none.

use std::sync::Arc;

use goat2_contracts::{LiveWorkItem, ThreadId, ThreadLiveWork, TurnItem, TurnItemBody};
use goat2_engine_api::native_work::{NativeTaskState, NextSend};

use super::{Host, ThreadLive, new_live};

impl Host {
    /// Take secrets and invalid cards out of a text an engine reported about its running work.
    pub(super) fn clean_live_text(&self, text: &mut String) {
        *text = crate::secrets::redact::redact_text(text);
        *text = self.inner.secrets.approval_values().redact(text);
        goat2_host_kit::genui_sanitize::sanitize_string_in_place(text);
    }

    /// The workflow of a subagent item, counted, bounded and redacted before the item is stored or
    /// sent. The lists are shortened first, so only what is kept gets redacted, and the texts are cut
    /// last, so no secret is cut in half before it is recognised.
    pub(super) fn clean_item_workflow(&self, item: &mut TurnItem) {
        if let TurnItemBody::Subagent {
            workflow: Some(workflow),
            ..
        } = &mut item.body
        {
            workflow.limit_lists();
            workflow.for_each_text(|text| self.clean_live_text(text));
            workflow.normalize();
        }
    }

    /// `work` as it may leave the host now: a value registered after the text arrived is replaced
    /// too. Call it under the publication guard, held until the work is sent.
    fn outgoing_work(&self, work: &ThreadLiveWork) -> Arc<ThreadLiveWork> {
        let approvals = self.inner.secrets.approval_values();
        Arc::new(work.outgoing(|text| *text = approvals.redact(text)))
    }

    /// What runs in `id` now, or None when nothing does.
    pub fn live_work(&self, id: &ThreadId) -> Option<Arc<ThreadLiveWork>> {
        let _publication = self.inner.secrets.approval_values().publication();
        let latest = {
            let live = self.inner.live.lock().expect("live");
            live.get(id)?.live_work.running().cloned()
        };
        latest.map(|work| self.outgoing_work(&work))
    }

    pub(super) fn native_task(&self, id: &ThreadId, task_id: &str) -> NativeTaskState {
        let live = self.inner.live.lock().expect("live");
        live.get(id).map_or(NativeTaskState::Unknown, |entry| {
            entry.live_work.task(task_id)
        })
    }

    /// `items` (redacted, with whole texts, in start order) is all native work of `id` that runs now. `ended` names
    /// tasks the engine reported the end of since the last call.
    pub(super) fn publish_live_work(
        &self,
        id: &ThreadId,
        items: Vec<LiveWorkItem>,
        ended: Vec<String>,
    ) {
        {
            let mut live = self.inner.live.lock().expect("live");
            let known = live.get(id).is_some_and(|entry| entry.live_work.is_hot());
            if items.is_empty() && !known {
                return;
            }
            let entry = live.entry(id.clone()).or_insert_with(new_live);
            entry.live_work.set(items, ended);
        }
        let Some(mut wait) = self.send_live_work(id, false) else {
            return;
        };
        let (inner, id) = (Arc::downgrade(&self.inner), id.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(wait).await;
                let Some(inner) = inner.upgrade() else { return };
                match (Host { inner }).send_live_work(&id, true) {
                    Some(more) => wait = more,
                    None => return,
                }
            }
        });
    }

    /// Send the unsent list of `id` when it is due. Else how long the caller, as the thread's one
    /// timer, must wait before it asks again.
    fn send_live_work(&self, id: &ThreadId, from_timer: bool) -> Option<std::time::Duration> {
        let _publication = self.inner.secrets.approval_values().publication();
        let mut live = self.inner.live.lock().expect("live");
        let entry = live.get_mut(id)?;
        match entry.live_work.next_send(from_timer) {
            NextSend::Nothing => None,
            NextSend::Wait(wait) => Some(wait),
            NextSend::Now(work) => {
                let work = self.outgoing_work(&work);
                let _ = entry.tx.send(ThreadLive::LiveWork(work));
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "live_work_tests.rs"]
pub(super) mod tests;
