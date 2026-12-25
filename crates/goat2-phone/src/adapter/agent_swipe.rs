//! Swipes an agent asked for: planned against the last observation, then sent like any other.

use super::*;

impl Goat2PhoneAdapter {
    /// [Self::swipe_with_options] for a swipe an agent asked for: a flick that would begin in a
    /// system gesture band starts at its inner end where that is safe, and the reply says so. A
    /// person's swipe is never moved.
    pub async fn agent_swipe(
        &self,
        target: impl Into<CommandTarget>,
        request: SwipeRequest,
    ) -> CommandReceipt {
        let target = target.into();
        let planned = {
            let seen = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
            crate::swipe_start::plan(&request, seen.get(&target.device_id))
        };
        let mut receipt = self.swipe_with_options(target, planned.request).await;
        if receipt.verdict == CommandVerdict::Confirmed
            && let Some(detail) = receipt.detail.as_object_mut()
        {
            detail.extend(planned.report);
        }
        receipt
    }
}
