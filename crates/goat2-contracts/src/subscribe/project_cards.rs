//! Optional project windows on the cards stream, independent of the live card cursor.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

/// The host pages quiet launched threads per launcher ([ProjectCardRequest::Initial]
/// `launchChildren`, [ProjectCardRequest::Children], [ProjectCardPage::parent_thread_id]).
/// Advertised in `phone_hello.hello.capabilities` and as `host_status.launchPages`. A client
/// sends none of these to a host that does not advertise it: an older host refuses the fields.
pub const LAUNCH_PAGES_CAPABILITY: &str = "launch_pages/1";
/// The host rolls up and pages quiet launched threads per launcher across local and linked remote
/// machines ([ProjectCardRequest::Initial] `crossMachineLaunchChildren`,
/// [ProjectCardRequest::Children]). Advertised in `phone_hello.hello.capabilities` and as
/// `host_status.crossMachineLaunchPages`. A client sends `crossMachineLaunchChildren` only to a
/// host that advertises it: an older host refuses the unknown field.
pub const CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY: &str = "launch_pages/2";
/// The host also holds back finished subagents and quiet launched threads whose descendants are all
/// quiet ([ProjectCardRequest::Initial] `foldDescendants`, [ProjectCardRequest::Children]
/// `subagents` and `unreadOnly`, [ProjectCardPage] `subagents` and `unreadCount`, `card_page.update`).
/// Advertised in `phone_hello.hello.capabilities` and as `host_status.descendantPages`. A client
/// sends none of these to a host that does not advertise it: an older host refuses the fields.
pub const DESCENDANT_PAGES_CAPABILITY: &str = "launch_pages/3";
/// Quiet launched threads each launcher keeps in the first answer of a paged subscription.
pub const LAUNCH_PAGE_INITIAL: usize = 10;
/// Most launched threads one [ProjectCardRequest::Children] read answers.
pub const LAUNCH_PAGE_STEP: usize = 25;
/// Most cards one [ProjectCardRequest::Children] read with `subagents` answers.
pub const DESCENDANT_PAGE_STEP: usize = 100;

/// The host serves cursor-paged all-threads / per-machine / status / title-filtered listing
/// ([ProjectCardRequest::List]) across the local host and all linked remote peers.
/// Advertised in `phone_hello.hello.capabilities` and as `host_status.fleetThreadPages`.
pub const FLEET_THREAD_PAGES_CAPABILITY: &str = "fleet_thread_pages/1";
/// Default page size for [ProjectCardRequest::List].
pub const FLEET_LIST_PAGE_STEP: usize = 50;
/// Maximum page size for [ProjectCardRequest::List].
pub const FLEET_LIST_PAGE_MAX: usize = 100;

/// The host leaves archived threads out of a subscription that asks for it
/// ([ProjectCardRequest::Initial] `archivedPages`) and serves them in pages
/// ([ProjectCardRequest::Archived], [ProjectCardPage::archived]) for itself and its linked machines.
/// Advertised in `phone_hello.hello.capabilities` and as `host_status.archivedPages`. An older host refuses
/// `archivedPages` with a `bad_frame` that names the `subId`, and the client subscribes again without it.
pub const ARCHIVED_PAGES_CAPABILITY: &str = "archived_pages/1";
/// Default page size for [ProjectCardRequest::Archived]. The maximum is [FLEET_LIST_PAGE_MAX].
pub const ARCHIVED_PAGE_STEP: usize = 50;

/// Only `initial` starts a live subscription. Use a fresh subId for each other request
/// after the host acknowledges paging. Remote reads also require `includeRemote`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProjectCardRequest {
    /// First ten ordinary roots per project, plus priority and context cards.
    Initial {
        /// Defaults to updated_at. Also supports created_at and settled.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        sort: Option<String>,
        /// Also page quiet launched threads: each launcher keeps its newest
        /// [LAUNCH_PAGE_INITIAL], and a `card_page` with `parentThreadId` counts the rest
        /// ([LAUNCH_PAGES_CAPABILITY]). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        launch_children: bool,
        /// Also fold and page quiet launched threads across local and linked remote machines
        /// ([CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY]). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        cross_machine_launch_children: bool,
        /// Leave archived threads out of the answer and of later changes, until one is unarchived
        /// or read ([ARCHIVED_PAGES_CAPABILITY]). `card_page` then has one page per machine with
        /// `archived: true` that counts them. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        archived_pages: bool,
        /// Leave quiet threads of an external job ([crate::ThreadCard::external_job_id]) out of the first answer and its
        /// counts: the client lists them under their job. Send it only to a host with `host_status.externalJobs`: an
        /// older host refuses the field. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        fold_external_jobs: bool,
        /// Also hold back finished subagents and quiet launched threads whose descendants are all
        /// quiet ([DESCENDANT_PAGES_CAPABILITY]). Implies `crossMachineLaunchChildren`. Running and
        /// waiting threads, unread failures and everything above them are always sent. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        fold_descendants: bool,
        /// Send no idle thread beyond `initialBudget`: active cards, a recent window and
        /// `group_rollups` ([crate::ZERO_IDLE_BOOTSTRAP_CAPABILITY]). Not together with the
        /// launch, descendant, external job or archived fields, nor with a `sort` other than updated_at. Omitted when
        /// false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        zero_idle_children: bool,
        /// Most cards that are not active in the first answer (default
        /// [crate::ZERO_IDLE_BUDGET_DEFAULT]). Only with `zeroIdleChildren`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_budget"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 200))]
        initial_budget: Option<u32>,
    },
    /// One group's threads on one machine, newest update first
    /// ([crate::ZERO_IDLE_BOOTSTRAP_CAPABILITY]).
    Group {
        /// `groupKey` of the group's row.
        #[serde(deserialize_with = "read_group_key")]
        #[schemars(length(min = 1, max = 1024))]
        group_key: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::push::read_node",
            serialize_with = "crate::push::write_node"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        node_id: Option<String>,
        /// Defaults to `all`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::GroupPageFilter")]
        filter: Option<crate::GroupPageFilter>,
        /// Page size (default [crate::GROUP_PAGE_DEFAULT]).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_list_limit"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 100))]
        limit: Option<u32>,
        /// Opaque page cursor from the group's last `card_page`.
        #[serde(deserialize_with = "read_nullable::<_, 4096>")]
        #[schemars(
            with = "crate::serde_util::Nullable<String>",
            length(min = 1, max = 4096)
        )]
        before: Option<String>,
    },
    /// Up to twenty more roots from one machine and project.
    Next {
        #[serde(deserialize_with = "read_nullable::<_, 256>")]
        #[schemars(
            with = "crate::serde_util::Nullable<String>",
            length(min = 1, max = 256)
        )]
        project_id: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::push::read_node",
            serialize_with = "crate::push::write_node"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        node_id: Option<String>,
        /// Opaque page cursor. Pass null to start a different sort order.
        #[serde(deserialize_with = "read_nullable::<_, 4096>")]
        #[schemars(
            with = "crate::serde_util::Nullable<String>",
            length(min = 1, max = 4096)
        )]
        before: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        sort: Option<String>,
        /// Leave quiet threads of an external job ([crate::ThreadCard::external_job_id]) out of the page and its
        /// counts: the client lists them under their job. Send it only to a host with `host_status.externalJobs`: an
        /// older host refuses the field. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        fold_external_jobs: bool,
    },
    /// Hydrate selected threads without changing the project window.
    Lookup {
        #[serde(deserialize_with = "read_ids")]
        #[schemars(length(min = 1, max = 20), inner(length(min = 1, max = 256)))]
        thread_ids: Vec<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::push::read_node",
            serialize_with = "crate::push::write_node"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        node_id: Option<String>,
    },
    /// Search card titles without changing the project window.
    Search {
        #[serde(deserialize_with = "read_query")]
        #[schemars(length(min = 1, max = 256))]
        query: String,
        /// Continue this query from the previous card_page's opaque cursor.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_search_cursor"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        before: Option<String>,
        /// Restrict the title scan before ranking so another project cannot consume the window.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "read_scopes"
        )]
        #[ts(optional, as = "Option<Vec<ProjectCardScope>>")]
        #[schemars(length(min = 1, max = 200))]
        scopes: Vec<ProjectCardScope>,
    },
    /// Up to [LAUNCH_PAGE_STEP] more quiet threads launched by one thread on one machine
    /// ([LAUNCH_PAGES_CAPABILITY]), newest update first.
    Children {
        #[serde(deserialize_with = "read_query")]
        #[schemars(length(min = 1, max = 256))]
        parent_thread_id: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::push::read_node",
            serialize_with = "crate::push::write_node"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        node_id: Option<String>,
        /// Opaque page cursor from the launcher's last `card_page`.
        #[serde(deserialize_with = "read_nullable::<_, 4096>")]
        #[schemars(
            with = "crate::serde_util::Nullable<String>",
            length(min = 1, max = 4096)
        )]
        before: Option<String>,
        /// Read the finished subagents of `parentThreadId` instead, up to [DESCENDANT_PAGE_STEP]
        /// ([DESCENDANT_PAGES_CAPABILITY]). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        subagents: bool,
        /// Read every unread thread held anywhere under this launcher
        /// ([DESCENDANT_PAGES_CAPABILITY]). `before` is ignored. Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        unread_only: bool,
    },
    /// Cursor-paged listing of all threads across this host and (when `includeRemote` is true)
    /// all linked remote machines, or scoped to one machine (`nodeId`), with optional status,
    /// title query, sort, and page size ([FLEET_THREAD_PAGES_CAPABILITY]).
    List {
        /// Restrict to one remote machine (requires `includeRemote: true`). Omit for all machines.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::push::read_node",
            serialize_with = "crate::push::write_node"
        )]
        #[ts(optional)]
        #[schemars(
            with = "String",
            length(min = 1, max = 256),
            regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
        )]
        node_id: Option<String>,
        /// Restrict to this host's local threads only (ignored when `nodeId` is set). Omitted when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        local_only: bool,
        /// Optional status filter: `all` (default), `needs_you`, `active`, or `quiet`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        status: Option<String>,
        /// Optional case-insensitive title substring filter.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        query: Option<String>,
        /// Defaults to `updated_at`. Also supports `created_at` and `settled`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        sort: Option<String>,
        /// Page size (default [FLEET_LIST_PAGE_STEP]; must be within `1..=FLEET_LIST_PAGE_MAX`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_list_limit"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 100))]
        limit: Option<u32>,
        /// Opaque keyset cursor from the previous `card_page`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_search_cursor"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        before: Option<String>,
    },
    /// Archived threads of this host and (when `includeRemote` is true) its linked machines, newest
    /// archive first ([ARCHIVED_PAGES_CAPABILITY]). Bots, side chats and subagents are not listed. The
    /// archived side chats and subagents of a listed thread come with it when the connection's
    /// subscription left them out, beyond `limit`.
    Archived {
        /// Optional case-insensitive title substring filter.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        query: Option<String>,
        /// Defaults to `archived_at`. Also supports `created_at`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_sort"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 256))]
        sort: Option<String>,
        /// Only threads of these projects. Omit for every thread.
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "read_scopes"
        )]
        #[ts(optional, as = "Option<Vec<ProjectCardScope>>")]
        #[schemars(length(min = 1, max = 200))]
        scopes: Vec<ProjectCardScope>,
        /// Page size (default [ARCHIVED_PAGE_STEP]; must be within `1..=FLEET_LIST_PAGE_MAX`).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_list_limit"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 100))]
        limit: Option<u32>,
        /// Opaque cursor from the previous `card_page` of the same query, sort and scopes.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "read_search_cursor"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 4096))]
        before: Option<String>,
    },
}

/// Coverage for ordinary project roots on one machine, or for the quiet threads one thread
/// launched (`parentThreadId`), or for archived threads (`archived`). A null cursor marks the end,
/// except on the archived count of a first answer, whose pages start without one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCardPage {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub project_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::push::read_node",
        serialize_with = "crate::push::write_node"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub before: Option<String>,
    pub total_count: u32,
    pub remaining: u32,
    /// The launcher whose quiet launched threads this page counts ([LAUNCH_PAGES_CAPABILITY]).
    /// Omitted on project and search pages.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 256))]
    pub parent_thread_id: Option<String>,
    /// The group a `projectPage.group` read answers ([crate::ZERO_IDLE_BOOTSTRAP_CAPABILITY]).
    /// Omitted on other pages.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 1024))]
    pub group_key: Option<String>,
    /// Cards omitted from held remote projections in scope when a peer exceeded
    /// `REMOTE_CARDS_CAP`; non-zero signals partial fleet coverage (deeper history lives on the
    /// owning machine). Omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32")]
    pub omitted_count: u32,
    /// This page counts archived threads ([ARCHIVED_PAGES_CAPABILITY]). Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub archived: bool,
    /// This page counts the finished subagents of `parentThreadId`, not its launched threads
    /// ([DESCENDANT_PAGES_CAPABILITY]). Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub subagents: bool,
    /// Unread threads among the held ones of this launch page, including those held under another
    /// held thread ([DESCENDANT_PAGES_CAPABILITY]). A held thread is never running, waiting on a
    /// person or an unread failure, so those counts need only the cards a client has. Omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32")]
    pub unread_count: u32,
}

pub(crate) fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn valid_field(value: &str, max: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max
}

fn read_nullable<'de, D: Deserializer<'de>, const MAX: usize>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = crate::serde_util::required_nullable::<_, String>(d)?;
    if value.as_deref().is_some_and(|v| !valid_field(v, MAX)) {
        return Err(de::Error::custom("invalid project page field"));
    }
    Ok(value)
}

fn read_query<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if !valid_field(&value, 256) {
        return Err(de::Error::custom("invalid project page text"));
    }
    Ok(value)
}

fn read_sort<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    read_query(d).map(Some)
}

fn read_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let ids = Vec::<String>::deserialize(d)?;
    if !(1..=20).contains(&ids.len()) || ids.iter().any(|id| !valid_field(id, 256)) {
        return Err(de::Error::custom("invalid project page thread ids"));
    }
    Ok(ids)
}

/// One physical project. An omitted node names the serving machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCardScope {
    #[serde(deserialize_with = "read_query")]
    #[schemars(length(min = 1, max = 256))]
    pub project_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::push::read_node",
        serialize_with = "crate::push::write_node"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: Option<String>,
}

fn read_scopes<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ProjectCardScope>, D::Error> {
    let scopes = Vec::<ProjectCardScope>::deserialize(d)?;
    if !(1..=200).contains(&scopes.len()) {
        return Err(de::Error::custom("invalid project search scopes"));
    }
    Ok(scopes)
}

fn read_search_cursor<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = String::deserialize(d)?;
    if !valid_field(&value, 4096) {
        return Err(de::Error::custom("invalid project search cursor"));
    }
    Ok(Some(value))
}

fn read_group_key<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if !valid_field(&value, 1024) {
        return Err(de::Error::custom("invalid group key"));
    }
    Ok(value)
}

fn read_budget<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let value = u32::deserialize(d)?;
    if !(1..=crate::ZERO_IDLE_BUDGET_MAX).contains(&value) {
        return Err(de::Error::custom("invalid initial budget"));
    }
    Ok(Some(value))
}

fn read_list_limit<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let value = u32::deserialize(d)?;
    if !(1..=FLEET_LIST_PAGE_MAX as u32).contains(&value) {
        return Err(de::Error::custom("invalid fleet list page limit"));
    }
    Ok(Some(value))
}
