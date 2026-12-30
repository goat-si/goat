//! `MemoryService`: removing what given threads put into memory, for a confirmed connector disconnect.

use std::collections::BTreeSet;

use goat2_contracts::TurnMemoryEntryKind;
use goat2_memory::thread_entries::ThreadsSince;

use super::*;

/// How long queued notes may take before their extraction is cancelled. They are then not written.
const EXTRACTION_GRACE: Duration = Duration::from_secs(60);

impl MemoryService {
    /// How many entries [Self::purge_threads] would remove now.
    pub async fn count_thread_entries(&self, since: ThreadsSince) -> Result<usize, MemoryError> {
        Ok(self.thread_entries(since).await?.len())
    }

    /// Remove the entries that the threads of `since` wrote since their time, the threads' turn
    /// receipts and their saved session blocks. Notes still being taken are finished first, so none
    /// can appear afterwards. The caller makes sure these threads finish no further run. Returns how
    /// many entries went.
    pub async fn purge_threads(&self, since: ThreadsSince) -> Result<usize, MemoryError> {
        // The next completed run of any thread starts a new extractor.
        let extractor = self
            .extractor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(extractor) = extractor {
            extractor.shutdown_with_grace(EXTRACTION_GRACE).await;
        }
        let entries = self.thread_entries(since.clone()).await?;
        for id in &entries {
            self.forget(ForgetRequest {
                memory_id: Some(id.clone()),
                actor: "connector-disconnect".to_owned(),
                ..ForgetRequest::default()
            })
            .await?;
        }
        for thread in since.keys() {
            let thread = ThreadId::from(thread.as_str());
            self.receipts.clear_thread(&thread)?;
            super::super::context::remove_session_memory_state(self.memory_root(), &thread)?;
        }
        Ok(entries.len())
    }

    async fn thread_entries(&self, since: ThreadsSince) -> Result<BTreeSet<String>, MemoryError> {
        let receipts = Arc::clone(&self.receipts);
        self.run_blocking(move |store| {
            store.entries_of_threads(&since, &|thread, id| {
                receipts
                    .receipts_for_thread(&ThreadId::from(thread))
                    .iter()
                    .flat_map(|receipt| &receipt.entries)
                    .filter(|entry| {
                        entry.kind == TurnMemoryEntryKind::Write
                            && entry.memory_id.as_deref() == Some(id)
                    })
                    .map(|entry| entry.recorded_at.clone())
                    .max()
            })
        })
        .await
    }
}
