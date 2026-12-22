use std::collections::VecDeque;

use super::{
    DeepLinkError, DeepLinkTarget, DispatchOutcome, PendingNavigation, PendingNavigationSource,
    parse_deep_link, validate_target,
};

/// Maximum number of cold-start deep links / push taps buffered before oldest entries are evicted.
pub const MAX_BUFFERED_LINKS: usize = 32;

/// Pure deterministic cold-start deep-link and push-tap navigation buffer.
///
/// Until the native shell finishes mounting its navigation tree and signals [`Self::mark_ready`],
/// incoming validated deep links and notification taps are buffered in FIFO order (bounded to
/// [`MAX_BUFFERED_LINKS`]). Once ready, subsequent links return [`DispatchOutcome::Immediate`].
#[derive(Debug, Clone)]
pub struct ColdStartLinkBuffer {
    ready: bool,
    max_entries: usize,
    queue: VecDeque<PendingNavigation>,
    dropped_count: u64,
}

impl Default for ColdStartLinkBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl ColdStartLinkBuffer {
    /// Create a new cold-start buffer (starts unready) with capacity [`MAX_BUFFERED_LINKS`].
    pub fn new() -> Self {
        Self::with_capacity(MAX_BUFFERED_LINKS)
    }

    /// Create a new cold-start buffer with an explicit bounded capacity (`1..=MAX_BUFFERED_LINKS`).
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            ready: false,
            max_entries: max_entries.clamp(1, MAX_BUFFERED_LINKS),
            queue: VecDeque::new(),
            dropped_count: 0,
        }
    }

    /// Whether the UI navigation tree has signaled readiness.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Number of currently buffered cold-start navigations awaiting [`Self::mark_ready`].
    pub fn pending_count(&self) -> usize {
        self.queue.len()
    }

    /// Number of oldest buffered navigations evicted due to capacity limits.
    pub fn dropped_count(&self) -> u64 {
        self.dropped_count
    }

    /// Parse and validate `raw_url`, then dispatch immediately if ready or buffer if cold-starting.
    pub fn submit_url(
        &mut self,
        raw_url: &str,
        received_at_ms: u64,
    ) -> Result<DispatchOutcome, DeepLinkError> {
        let parsed = parse_deep_link(raw_url)?;
        let nav = PendingNavigation {
            source: PendingNavigationSource::DeepLink,
            scheme: Some(parsed.scheme),
            target: parsed.target,
            prompt: parsed.prompt,
            received_at_ms,
        };
        Ok(self.enqueue_or_dispatch(nav))
    }

    /// Validate and submit a notification tap target for immediate dispatch or cold-start buffering.
    pub fn submit_push_tap(
        &mut self,
        target: DeepLinkTarget,
        received_at_ms: u64,
    ) -> Result<DispatchOutcome, DeepLinkError> {
        validate_target(&target)?;
        let nav = PendingNavigation {
            source: PendingNavigationSource::PushTap,
            scheme: None,
            target,
            prompt: None,
            received_at_ms,
        };
        Ok(self.enqueue_or_dispatch(nav))
    }

    /// Mark the UI ready and drain all buffered cold-start navigations in FIFO order.
    pub fn mark_ready(&mut self) -> Vec<PendingNavigation> {
        self.ready = true;
        self.queue.drain(..).collect()
    }

    /// Mark the UI unready (e.g., navigation container remount or background suspension) so
    /// subsequent links buffer until the next [`Self::mark_ready`].
    pub fn mark_not_ready(&mut self) {
        self.ready = false;
    }

    /// Clear all buffered entries without changing readiness.
    pub fn clear(&mut self) {
        self.queue.clear();
    }

    fn enqueue_or_dispatch(&mut self, nav: PendingNavigation) -> DispatchOutcome {
        if self.ready {
            return DispatchOutcome::Immediate { navigation: nav };
        }
        if let Some(last) = self.queue.back()
            && last.source == nav.source
            && last.target == nav.target
            && last.prompt == nav.prompt
        {
            return DispatchOutcome::Deduplicated {
                pending_count: self.queue.len() as u32,
            };
        }
        if self.queue.len() >= self.max_entries {
            self.queue.pop_front();
            self.dropped_count = self.dropped_count.saturating_add(1);
        }
        self.queue.push_back(nav);
        DispatchOutcome::Buffered {
            pending_count: self.queue.len() as u32,
        }
    }
}
