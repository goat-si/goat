//! Live cards from the store to `cards_tx`, in cardSeq order ([goat2_host_ports::core::card_forward]).

use std::sync::Arc;

use super::Inner;
pub use goat2_host_ports::core::card_forward::CardForward;

/// Subscribe to the store's cards now and relay every later one on a thread of its own. The
/// thread holds nothing of the host but weak references (no `Weak<Inner>` either: a test may
/// still take `Arc::get_mut` of a host it has not started): it ends when the host stops it or
/// is dropped.
pub(crate) fn spawn(inner: &Arc<Inner>) {
    inner
        .card_forward
        .spawn(&inner.store, inner.cards_tx.clone());
}
