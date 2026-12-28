//! Groups of threads on the phone: the summary line of a group in the Priority list, and the sheet behind it.
//!
//! Pure state without I/O or clocks, shared by the iOS and Android apps. Text and number formats belong to the apps.

mod list_fill;
#[cfg(test)]
mod list_fill_tests;
mod rollups;
mod sheet;
mod summary;
#[cfg(test)]
mod tests;
mod thread_order;
#[cfg(test)]
mod top_level_tests;
mod wire;
#[cfg(test)]
mod wire_tests;

pub use list_fill::{
    FILL_LIMIT, FILL_PAGE_SIZE, FillGroup, FillGroupId, FillPlanner, FillRead, FillState,
    FillStatus, FilledGroup,
};
pub use rollups::{GroupRollups, SeenGroup};
pub use sheet::{GROUP_PAGE_SIZE, GroupFilter, GroupLoad, GroupPage, GroupSheet};
pub use summary::{GroupCounts, GroupKind, SummaryPart, group_summary};
pub use thread_order::{OrderedThread, ThreadOrder, order_threads};
pub(crate) use wire::ZERO_IDLE_CAPABILITY;
pub use wire::{
    GroupPageFilter, GroupRollupsFrame, INITIAL_CARD_BUDGET, PagingSupport, RollupKind, RollupRow,
    fill_page_request, group_page_request, initial_page_request, mark_group_read_request,
};
