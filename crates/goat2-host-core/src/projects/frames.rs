//! Host-bound project thread adapter (`HostThreads`; pure frame logic lives in `goat2_host_projects::frames`).

use goat2_contracts::{ProjectId, ThreadId};

use super::ProjectThreads;

pub use goat2_host_projects::frames::*;

/// A project's threads over the host's card index and [crate::core::Host::delete_thread], for
/// `delete_project` (v1 `ProjectService.ts:539-662`).
pub struct HostThreads {
    host: crate::core::Host,
    handle: tokio::runtime::Handle,
}

impl HostThreads {
    pub fn new(host: crate::core::Host) -> Self {
        Self {
            host,
            handle: tokio::runtime::Handle::current(),
        }
    }
}

impl ProjectThreads for HostThreads {
    fn thread_ids(&self, project_id: &ProjectId) -> Result<Vec<ThreadId>, String> {
        let mut cards: Vec<_> = self
            .host
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| c.project_id.as_ref() == Some(project_id))
            .collect();
        // Newest first by createdAt (v1 ProjectService.ts:600-603), tie-breaking by card_seq.
        cards.sort_by(|a, b| {
            b.created_at
                .as_ref()
                .map(|t| t.0.as_str())
                .cmp(&a.created_at.as_ref().map(|t| t.0.as_str()))
                .then_with(|| b.card_seq.cmp(&a.card_seq))
        });
        Ok(cards.into_iter().map(|c| c.id).collect())
    }

    fn delete_thread(&self, project_id: &ProjectId, thread_id: &ThreadId) -> Result<(), String> {
        let deleted = self.host.delete_project_thread(project_id, thread_id);
        match self.handle.block_on(deleted) {
            Ok(()) => Ok(()),
            // Already deleted concurrently (v1 ProjectService.ts:552).
            Err(refusal) if refusal.code == crate::api::Reason::ThreadNotFound => Ok(()),
            Err(refusal) => Err(refusal.message),
        }
    }
}
