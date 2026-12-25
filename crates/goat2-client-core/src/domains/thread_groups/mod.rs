//! Groups of threads on the phone: the summary line of a group in the Priority list, and the sheet behind it.
//!
//! Pure state without I/O or clocks, shared by the iOS and Android apps. Text and number formats belong to the apps.

mod rollups;
mod sheet;
mod summary;
#[cfg(test)]
mod tests;
mod wire;
#[cfg(test)]
mod wire_tests;

pub use rollups::{GroupRollups, SeenGroup};
pub use sheet::{GROUP_PAGE_SIZE, GroupFilter, GroupLoad, GroupPage, GroupSheet};
pub use summary::{GroupCounts, GroupKind, SummaryPart, group_summary};
pub use wire::{
    GroupPageFilter, GroupRollupsFrame, INITIAL_CARD_BUDGET, PagingSupport, RollupKind, RollupRow,
    group_page_request, initial_page_request, mark_group_read_request,
};
