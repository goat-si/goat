//! The queue calls of [goat2_host_ports::core::queue_ops] on the running host.
use goat2_contracts::{InputId, RunId, ThreadId};
pub use goat2_host_ports::core::queue_ops::*;

use crate::core::{Host, actor::Refusal};

#[async_trait::async_trait]
impl QueueHost for Host {
    fn revision(&self, thread: &ThreadId) -> u64 {
        self.queue_revision(thread)
    }
    fn held(&self, thread: &ThreadId) -> bool {
        self.is_queue_held(thread)
    }
    async fn start_now(
        &self,
        thread: &ThreadId,
        input: &InputId,
    ) -> Result<Option<RunId>, Refusal> {
        Ok(self.start_queued_input(thread, input).await?.run_id)
    }
}
