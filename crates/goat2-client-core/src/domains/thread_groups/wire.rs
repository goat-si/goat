//! The wire format of thread groups (`zero_idle_bootstrap/1`), and the first cards request for every host.
//! No other file here knows field names of the host.

use serde::Deserialize;
use serde_json::{Value, json};

use super::list_fill::{FILL_PAGE_SIZE, FillRead};
use super::rollups::SeenGroup;
use super::sheet::GROUP_PAGE_SIZE;
use crate::domains::conversation_find::parse_iso8601_timestamp_ms;

/// Cards the phone asks for first. The host may send more when more threads are active.
pub const INITIAL_CARD_BUDGET: u32 = 35;

pub(crate) const ZERO_IDLE_CAPABILITY: &str = "zero_idle_bootstrap/1";
const LAUNCH_PAGES_CAPABILITY: &str = "launch_pages/1";
const CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY: &str = "launch_pages/2";

/// How a host can hold back finished threads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PagingSupport {
    /// Nothing announced, also before the host said hello. Older hosts refuse fields they do not know.
    #[default]
    Unknown,
    LaunchPages,
    CrossMachineLaunchPages,
    /// Active cards and a row of counts for each group.
    ZeroIdle,
}

impl PagingSupport {
    /// The best kind among the capabilities the host announced.
    pub fn from_capabilities<S: AsRef<str>>(capabilities: &[S]) -> Self {
        let has = |name: &str| capabilities.iter().any(|c| c.as_ref().trim() == name);
        if has(ZERO_IDLE_CAPABILITY) {
            Self::ZeroIdle
        } else if !has(LAUNCH_PAGES_CAPABILITY) {
            Self::Unknown
        } else if has(CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY) {
            Self::CrossMachineLaunchPages
        } else {
            Self::LaunchPages
        }
    }
}

/// `projectPage` of a `subscribe_cards` without a cursor.
pub fn initial_page_request(support: PagingSupport) -> Value {
    match support {
        PagingSupport::Unknown => json!({"kind": "initial", "sort": "settled"}),
        PagingSupport::LaunchPages => {
            json!({"kind": "initial", "sort": "settled", "launchChildren": true})
        }
        PagingSupport::CrossMachineLaunchPages => json!({
            "kind": "initial",
            "sort": "settled",
            "launchChildren": true,
            "crossMachineLaunchChildren": true,
        }),
        PagingSupport::ZeroIdle => json!({
            "kind": "initial",
            "zeroIdleChildren": true,
            "initialBudget": INITIAL_CARD_BUDGET,
        }),
    }
}

/// Which threads of a group the host sends. It has no filter for unread threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupPageFilter {
    All,
    Active,
    Completed,
}

/// `projectPage` for one page of a group. `node_id` only names a linked machine.
pub fn group_page_request(
    group_key: &str,
    node_id: Option<&str>,
    filter: GroupPageFilter,
    before: Option<&str>,
) -> Value {
    let filter = match filter {
        GroupPageFilter::All => "all",
        GroupPageFilter::Active => "active",
        GroupPageFilter::Completed => "completed",
    };
    let mut page = json!({
        "kind": "group",
        "groupKey": group_key,
        "filter": filter,
        "limit": GROUP_PAGE_SIZE,
        "before": before,
    });
    if let Some(node_id) = node_id {
        page["nodeId"] = json!(node_id);
    }
    page
}

/// `projectPage` for one page of the main list's fill.
pub fn fill_page_request(read: &FillRead) -> Value {
    let mut page = group_page_request(
        &read.id.group_key,
        read.id.node_id.as_deref(),
        GroupPageFilter::All,
        read.before.as_deref(),
    );
    page["limit"] = json!(FILL_PAGE_SIZE);
    page
}

/// Parameters of `mark_group_read`. Do not send them again after `invalid_request`: the new row can count news
/// the person never saw.
pub fn mark_group_read_request(seen: &SeenGroup, machine_name: Option<&str>) -> Value {
    let mut params = json!({
        "groupKey": seen.group_key,
        "untilSeq": seen.until_seq,
        "epoch": seen.epoch,
    });
    if let Some(node_id) = &seen.node_id {
        params["machine"] = json!({"nodeId": node_id, "name": machine_name.unwrap_or(node_id)});
    }
    params
}

/// What a group's threads have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollupKind {
    Thread,
    Bot,
    Project,
    /// Top-level threads without a project.
    Other,
    /// A kind this version does not know.
    #[serde(other)]
    Unknown,
}

/// Counts of one group.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollupRow {
    pub group_key: String,
    pub kind: RollupKind,
    pub owner_thread_id: Option<String>,
    pub owner_node_id: Option<String>,
    /// The owner belongs on this machine but is archived or deleted.
    #[serde(default)]
    pub owner_missing: bool,
    pub bot_id: Option<String>,
    pub project_id: Option<String>,
    pub total: u64,
    pub running: u64,
    pub needs_you: u64,
    pub unread: u64,
    /// Newest update of a thread in the group, RFC 3339.
    pub latest_activity_at: Option<String>,
    pub latest_seq: u64,
}

impl RollupRow {
    /// Whether these threads are under no other thread.
    pub fn is_top_level(&self) -> bool {
        matches!(
            self.kind,
            RollupKind::Bot | RollupKind::Project | RollupKind::Other
        )
    }

    /// Whether threads of this group can have a row in the main list: those under no thread, and those whose launcher is
    /// gone. The second kind also holds subagents and side chats, which have none.
    pub fn is_in_main_list(&self) -> bool {
        self.is_top_level() || (self.kind == RollupKind::Thread && self.owner_missing)
    }

    /// None when the host did not say, or not in a form this version reads.
    pub fn latest_activity_ms(&self) -> Option<i64> {
        parse_iso8601_timestamp_ms(self.latest_activity_at.as_deref()?)
    }
}

/// A `group_rollups` frame.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRollupsFrame {
    pub node_id: Option<String>,
    pub epoch: String,
    pub seq: u64,
    #[serde(default)]
    pub reset: bool,
    pub rows: Vec<RollupRow>,
    /// Every group of the machine, also those without a row here.
    pub group_count: u64,
    /// Threads these counts miss.
    #[serde(default)]
    pub omitted_count: u64,
    /// The machine is offline and these are its last known counts.
    #[serde(default)]
    pub stale: bool,
}
