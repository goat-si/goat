//! Progressive per-provider quota probe streaming (Spec L1-P2-03).
//!
//! As soon as any fast provider completes its first probe, remaining slow providers still probing
//! receive `Checking status…` placeholders (`row_gen = 0`) so the initial provider list becomes
//! ready and streams fast quota cards immediately instead of blocking behind the slowest provider.

use goat2_contracts::ServerProviderState;

use super::CHECKING;
use super::refresh::status_only;
use super::*;

impl Providers {
    /// Seeds `Checking status…` placeholders for any remaining unprobed listed instances once at
    /// least one probe has landed, so fast providers publish immediately without breaking
    /// zero-completed cold-start timeout semantics.
    pub(super) fn seed_progressive_checking_rows_locked(&self, state: &mut State) {
        if state.ready || state.probes.is_empty() {
            return;
        }
        let missing: Vec<String> = state
            .instances
            .iter()
            .filter(|i| self.listed(i) && !state.probes.contains_key(&i.instance_id))
            .map(|i| i.instance_id.clone())
            .collect();
        for id in missing {
            state
                .probes
                .insert(id, status_only(ServerProviderState::Warning, CHECKING));
        }
    }
}
