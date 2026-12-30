//! Project view block projection for Thread List V2 partitioning.
//!
//! Delegates canonical project bucketing and section/thread ordering to
//! `domains::project_sections::project_sections` and `domains::thread_groups::order_threads`.
//! Pure Rust, deterministic, zero I/O, zero clocks.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::list_fill::FillGroupId;
use super::partition_launch_fold::is_thread_unread;
use super::partition_models::{
    PROJECT_VIEW_LONG_LIST, PROJECT_VIEW_OPEN_AT_FIRST, PartitionFillGroupKind, PartitionFillState,
    PartitionInput, PartitionProjectFillGroup, PartitionProjectHeader, PartitionProjectMoreRow,
    PartitionProjectPaging, PartitionProjectViewInput, PartitionProjectsState,
    PartitionThreadInput, PartitionThreadStatus, THREAD_LIST_V2_PAGE_COUNT,
    THREAD_LIST_V2_PREVIEW_COUNT,
};
use super::summary::GroupCounts;
use crate::composer_subagent::LaunchLift;
use crate::domains::project_sections::{
    ProjectSection, ProjectSectionKind, SectionMachine, SectionThread, project_sections,
};
use crate::domains::thread_groups::ThreadOrder;

/// A thread prepared for Project View classification (busy threads sort ahead of quiet ones
/// and stay visible even while their project section is collapsed).
#[derive(Clone, Debug)]
pub(crate) struct ProjectViewThread<'a> {
    pub thread: &'a PartitionThreadInput,
    pub is_busy: bool,
    pub counts: GroupCounts,
}

/// One resolved project block (header, visible rows, and optional `Show more`/`Show less` footer).
#[derive(Clone, Debug)]
pub(crate) struct ProjectViewBlock<'a> {
    pub header: PartitionProjectHeader,
    pub rows: Vec<ProjectViewThread<'a>>,
    pub more: Option<PartitionProjectMoreRow>,
    pub has_failed: bool,
}

/// Computes the project-view busy flag and 1-thread contribution counts (`ThreadListPartition+Projects.swift`,
/// `ThreadsProjectView.kt`).
pub(crate) fn project_view_thread<'a>(
    thread: &'a PartitionThreadInput,
    lifted_rank: Option<u8>,
    lift: Option<LaunchLift>,
    is_quiet: bool,
) -> ProjectViewThread<'a> {
    let needs_you = lifted_rank == Some(0) || thread.status == PartitionThreadStatus::Request;
    let is_running = !needs_you
        && (lifted_rank == Some(1)
            || matches!(
                thread.status,
                PartitionThreadStatus::Working | PartitionThreadStatus::Waiting
            ));
    let is_unread = is_thread_unread(thread) || lift == Some(LaunchLift::Unseen);
    let is_busy =
        needs_you || is_running || (!is_quiet && !is_unread && thread.supports_settlement);
    ProjectViewThread {
        thread,
        is_busy,
        counts: GroupCounts {
            total: 1,
            running: u64::from(is_running),
            needs_you: u64::from(needs_you),
            unread: u64::from(is_unread),
        },
    }
}

/// Builds the ordered project blocks and aggregate [`PartitionProjectsState`], or `None` when
/// nothing is known about projects yet (empty project catalog and no placement info on threads).
pub(crate) fn build_project_blocks<'a>(
    input: &PartitionInput,
    view: &PartitionProjectViewInput,
    threads: &[ProjectViewThread<'a>],
    pinned: &[&'a PartitionThreadInput],
    snoozed: &[&'a PartitionThreadInput],
    on_screen_roots: &BTreeSet<String>,
) -> Option<(Vec<ProjectViewBlock<'a>>, PartitionProjectsState)> {
    let has_any_place = threads.iter().any(|t| {
        !t.thread.project_id.is_empty()
            || t.thread.workspace_root.is_some()
            || !t.thread.cwd.is_empty()
            || t.thread.repository_key.is_some()
    });
    if view.projects.is_empty() && !has_any_place {
        return None;
    }

    let home_id = view.home_id.as_deref();
    let section_threads: Vec<SectionThread> = threads
        .iter()
        .map(|pt| to_section_thread(pt.thread, false, view))
        .chain(snoozed.iter().map(|t| to_section_thread(t, true, view)))
        .collect();

    let machines = collect_section_machines(view, threads, snoozed);
    let sections = project_sections(
        &view.projects,
        &section_threads,
        &machines,
        ThreadOrder::LastActivity,
        input.preferences.sort,
    );

    let thread_by_place: Vec<&ProjectViewThread<'a>> = threads.iter().collect();
    let shown: Vec<&ProjectSection> = sections
        .iter()
        .filter(|sec| section_in_scope(sec, input, view, home_id, &thread_by_place))
        .collect();

    let starts_short = shown.len() > PROJECT_VIEW_OPEN_AT_FIRST
        && threads.len() > PROJECT_VIEW_LONG_LIST
        && input.project_key.is_none();

    let closed_keys: BTreeSet<String> = match view.closed_keys.as_ref() {
        Some(explicit) => explicit.clone(),
        None if starts_short => shown
            .iter()
            .skip(PROJECT_VIEW_OPEN_AT_FIRST)
            .map(|s| s.key.clone())
            .collect(),
        None => BTreeSet::new(),
    };

    let mut elsewhere: Vec<&'a PartitionThreadInput> =
        Vec::with_capacity(pinned.len() + snoozed.len());
    elsewhere.extend_from_slice(pinned);
    elsewhere.extend_from_slice(snoozed);

    let blocks: Vec<ProjectViewBlock<'a>> = shown
        .iter()
        .map(|sec| {
            let rows: Vec<ProjectViewThread<'a>> = sec
                .threads
                .iter()
                .filter_map(|&place| thread_by_place.get(place).copied().cloned())
                .collect();
            let is_open = !closed_keys.contains(&sec.key);
            build_single_block(sec, input, view, rows, &elsewhere, is_open, on_screen_roots)
        })
        .collect();

    let listed_group_ids: HashSet<FillGroupId> = blocks
        .iter()
        .flat_map(|b| b.header.group_ids.iter().cloned())
        .collect();

    let shows_failure = blocks.iter().any(|b| b.has_failed && b.header.is_expanded);

    let has_more_outside = input.project_key.is_none()
        && !view.fill_is_loading
        && view.fill_groups.iter().any(|g| {
            g.state == PartitionFillState::Open
                && !g.is_stale
                && !listed_group_ids.contains(&g.fill_group_id())
                && input
                    .machine_id
                    .as_deref()
                    .is_none_or(|m| m == g.machine_id)
        });

    Some((
        blocks,
        PartitionProjectsState {
            closed_keys,
            shows_failure,
            has_more_outside,
        },
    ))
}

fn to_section_thread(
    thread: &PartitionThreadInput,
    is_snoozed: bool,
    view: &PartitionProjectViewInput,
) -> SectionThread {
    let mut project_id = (!thread.project_id.is_empty()).then(|| thread.project_id.clone());
    // Only a saved thread knows no more than the name of its project. A card that says where the thread works decides itself.
    let has_place =
        thread.has_checkout_report || thread.workspace_root.is_some() || !thread.cwd.is_empty();
    if project_id.is_none() && !has_place && !thread.project_name.is_empty() {
        let mut matches = view.projects.iter().filter(|p| {
            let p_machine = p
                .node_id
                .as_deref()
                .or(view.home_id.as_deref())
                .unwrap_or("");
            p_machine == thread.machine_id && p.title == thread.project_name
        });
        if let Some(first) = matches.next()
            && matches.next().is_none()
        {
            project_id = Some(first.id.clone());
        }
    }
    let node_id = if view.home_id.as_deref() == Some(thread.machine_id.as_str())
        || thread.machine_id.is_empty()
    {
        None
    } else {
        Some(thread.machine_id.clone())
    };
    SectionThread {
        id: thread.id.clone(),
        node_id,
        project_id,
        workspace_root: thread.workspace_root.clone(),
        cwd: thread.cwd.clone(),
        worktree_path: thread.worktree_path.clone(),
        checkout: thread.section_checkout(),
        repository_key: thread.repository_key.clone(),
        root_commit_sha: thread.root_commit_sha.clone(),
        is_pinned: false,
        is_snoozed,
        created_ms: thread.created_at_ms,
        updated_ms: thread.card_updated_at_ms.or(thread.updated_at_ms),
        latest_user_message_ms: thread.latest_user_message_ms,
    }
}

fn collect_section_machines(
    view: &PartitionProjectViewInput,
    threads: &[ProjectViewThread<'_>],
    snoozed: &[&PartitionThreadInput],
) -> Vec<SectionMachine> {
    let mut by_id: HashMap<&str, &str> = HashMap::new();
    for m in &view.machines {
        if !m.node_id.is_empty() {
            by_id.entry(m.node_id.as_str()).or_insert(m.name.as_str());
        }
    }
    for t in threads
        .iter()
        .map(|pt| pt.thread)
        .chain(snoozed.iter().copied())
    {
        if !t.machine_id.is_empty() {
            by_id
                .entry(t.machine_id.as_str())
                .or_insert(t.machine_name.as_str());
        }
    }
    let mut list: Vec<SectionMachine> = by_id
        .into_iter()
        .map(|(node_id, name)| SectionMachine {
            node_id: node_id.to_owned(),
            name: name.to_owned(),
        })
        .collect();
    list.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    list
}

fn section_members(
    section: &ProjectSection,
    view: &PartitionProjectViewInput,
    home_id: Option<&str>,
) -> HashSet<(String, String)> {
    section
        .projects
        .iter()
        .filter_map(|&idx| view.projects.get(idx))
        .map(|p| {
            let machine = p.node_id.as_deref().or(home_id).unwrap_or("").to_owned();
            (machine, p.id.clone())
        })
        .collect()
}

fn section_in_scope(
    section: &ProjectSection,
    input: &PartitionInput,
    view: &PartitionProjectViewInput,
    home_id: Option<&str>,
    thread_by_place: &[&ProjectViewThread<'_>],
) -> bool {
    let members = section_members(section, view, home_id);
    if let Some(machine_id) = input.machine_id.as_deref()
        && section.threads.is_empty()
        && !members.iter().any(|(m, _)| m == machine_id)
    {
        return false;
    }
    let Some(project_key) = input.project_key.as_deref() else {
        return true;
    };
    if section.key == project_key {
        return true;
    }
    if view.project_filter_keys.iter().any(|filter| {
        filter.key == project_key
            && members.contains(&(filter.machine_id.clone(), filter.project_id.clone()))
    }) {
        return true;
    }
    let repo_identity = project_key.strip_prefix("repo:");
    let normalized_target_repo = normalize_repo_identity(repo_identity.unwrap_or(project_key));
    if !normalized_target_repo.is_empty() {
        let normalized_section_key =
            normalize_repo_identity(section.key.strip_prefix("repo:").unwrap_or(&section.key));
        if normalized_section_key == normalized_target_repo {
            return true;
        }
    }
    if section.threads.iter().any(|&place| {
        thread_by_place
            .get(place)
            .is_some_and(|pt| matches_project_filter(pt.thread, project_key))
    }) {
        return true;
    }
    if members
        .iter()
        .any(|(m, pid)| format!("{m}:{pid}") == project_key || pid == project_key)
    {
        return true;
    }
    if normalized_target_repo.is_empty() {
        return false;
    }
    section
        .projects
        .iter()
        .filter_map(|&idx| view.projects.get(idx))
        .any(|project| {
            project.repository.as_ref().is_some_and(|repo| {
                normalize_repo_identity(&repo.canonical_key) == normalized_target_repo
                    || repo.origin.as_ref().is_some_and(|o| {
                        normalize_repo_identity(&o.canonical_key) == normalized_target_repo
                    })
            })
        })
}

/// Normalizes a repository canonical key (`ThreadProjectGrouping.swift:95-107`):
/// trims whitespace, lowercases ASCII, and strips trailing slashes and `.git`.
fn normalize_repo_identity(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    loop {
        let trimmed = s.trim_end_matches('/');
        if let Some(without_git) = trimmed.strip_suffix(".git") {
            s = without_git.to_owned();
        } else if trimmed.len() != s.len() {
            s = trimmed.to_owned();
        } else {
            break;
        }
    }
    s
}

pub(crate) fn matches_project_filter(thread: &PartitionThreadInput, project_key: &str) -> bool {
    if let Some(filter_key) = thread.project_filter_key.as_deref() {
        return filter_key == project_key;
    }
    if !thread.project_id.is_empty()
        && (thread.project_id == project_key
            || format!("{}:{}", thread.machine_id, thread.project_id) == project_key)
    {
        return true;
    }
    !thread.project_name.is_empty() && thread.project_name == project_key
}

fn build_single_block<'a>(
    section: &ProjectSection,
    input: &PartitionInput,
    view: &PartitionProjectViewInput,
    rows: Vec<ProjectViewThread<'a>>,
    elsewhere: &[&'a PartitionThreadInput],
    is_open: bool,
    on_screen_roots: &BTreeSet<String>,
) -> ProjectViewBlock<'a> {
    let members = section_members(section, view, view.home_id.as_deref());
    let in_view = |machine_id: &str| input.machine_id.as_deref().is_none_or(|m| m == machine_id);

    // A thread of a deleted coordinator or of a bot is counted under that one, and stands in its project all the same.
    let row_groups: HashSet<(&str, &str)> = rows
        .iter()
        .filter_map(|row| {
            Some((
                row.thread.machine_id.as_str(),
                row.thread.group_key.as_deref()?,
            ))
        })
        .collect();
    let groups: Vec<&PartitionProjectFillGroup> = view
        .fill_groups
        .iter()
        .filter(|g| {
            if !in_view(&g.machine_id) {
                return false;
            }
            match g.kind {
                PartitionFillGroupKind::Project => members.contains(&(
                    g.machine_id.clone(),
                    g.project_id.clone().unwrap_or_default(),
                )),
                PartitionFillGroupKind::Other => section.kind != ProjectSectionKind::Project,
                PartitionFillGroupKind::Bot | PartitionFillGroupKind::OwnerMissing => {
                    row_groups.contains(&(g.machine_id.as_str(), g.group_key.as_str()))
                }
            }
        })
        .collect();
    // A thread without a project can still belong to one by its folder, so an unread group of them leaves every number open.
    let has_unread_other = view.fill_groups.iter().any(|g| {
        g.kind == PartitionFillGroupKind::Other
            && in_view(&g.machine_id)
            && (g.state != PartitionFillState::Done || g.is_stale)
    });

    let relevant_machines_complete = view
        .fill_machines
        .iter()
        .filter(|m| {
            in_view(m)
                && (section.kind != ProjectSectionKind::Project
                    || members.iter().any(|(pm, _)| pm == m.as_str()))
        })
        .all(|m| view.fill_top_level_machines.contains(m));

    let is_complete = !view.has_unloaded_pages
        && relevant_machines_complete
        && !has_unread_other
        && groups
            .iter()
            .all(|g| g.state == PartitionFillState::Done && !g.is_stale);

    let own: Vec<&PartitionProjectFillGroup> = if section.kind == ProjectSectionKind::Folder {
        Vec::new()
    } else {
        groups
    };
    let waiting = own
        .iter()
        .any(|g| g.state == PartitionFillState::Open && !g.is_stale);
    let is_loading = own.iter().any(|g| g.state == PartitionFillState::Reading)
        || (waiting && view.fill_is_loading);
    let has_failed = !is_loading && own.iter().any(|g| g.state == PartitionFillState::Failed);

    let limit = view
        .limits
        .get(&section.key)
        .copied()
        .unwrap_or(THREAD_LIST_V2_PREVIEW_COUNT) as usize;

    let mut busy: Vec<ProjectViewThread<'a>> = Vec::new();
    let mut quiet: Vec<ProjectViewThread<'a>> = Vec::new();
    for row in rows {
        if row.is_busy {
            busy.push(row);
        } else {
            quiet.push(row);
        }
    }

    let total_rows = busy.len() + quiet.len();
    let mut listed_quiet: Vec<ProjectViewThread<'a>> = Vec::new();
    for (idx, row) in quiet.iter().enumerate() {
        if (is_open && idx < limit) || on_screen_roots.contains(&row.thread.id) {
            listed_quiet.push(row.clone());
        }
    }

    let hidden = quiet.len().saturating_sub(listed_quiet.len());
    let waits = hidden == 0;
    let offers_more = hidden > 0 || is_loading || has_failed || waiting;
    let can_show_less = limit > THREAD_LIST_V2_PREVIEW_COUNT as usize
        && quiet.len() > THREAD_LIST_V2_PREVIEW_COUNT as usize;

    // The group without a project also counts threads that stand in one by their folder, and the group of a coordinator or a
    // bot spans projects, so only the groups of projects say how many threads there are.
    let counted_groups: Vec<&PartitionProjectFillGroup> = own
        .iter()
        .copied()
        .filter(|g| g.kind == PartitionFillGroupKind::Project)
        .collect();
    let is_counted = |t: &PartitionThreadInput| {
        counted_groups.iter().any(|g| {
            g.machine_id == t.machine_id
                && match t.group_key.as_deref() {
                    Some(key) => key == g.group_key,
                    None => g.project_id.as_deref() == Some(t.project_id.as_str()),
                }
        })
    };
    let counted_total: u64 = counted_groups
        .iter()
        .fold(0u64, |acc, g| acc.saturating_add(g.total));
    let beside = busy
        .iter()
        .chain(quiet.iter())
        .filter(|row| !is_counted(row.thread))
        .count() as u64;
    let elsewhere_overlap = elsewhere.iter().filter(|t| is_counted(t)).count() as u64;
    let counted = if counted_groups.is_empty() {
        0
    } else {
        counted_total
            .saturating_add(beside)
            .saturating_sub(elsewhere_overlap)
    };
    let count_u64 = if is_complete {
        total_rows as u64
    } else {
        (total_rows as u64).max(counted)
    };
    let count = u32::try_from(count_u64).unwrap_or(u32::MAX);
    let shown_count = busy.len() + listed_quiet.len();
    let remaining = count.saturating_sub(u32::try_from(shown_count).unwrap_or(u32::MAX));

    let mut sum = GroupCounts {
        total: total_rows as u64,
        ..GroupCounts::default()
    };
    for r in busy.iter().chain(quiet.iter()) {
        sum.running = sum.running.saturating_add(r.counts.running);
        sum.needs_you = sum.needs_you.saturating_add(r.counts.needs_you);
        sum.unread = sum.unread.saturating_add(r.counts.unread);
    }

    let note = match (
        section.machine_name.as_deref().filter(|s| !s.is_empty()),
        section.path_hint.as_deref().filter(|s| !s.is_empty()),
    ) {
        (Some(m), Some(p)) => Some(format!("{m} · {p}")),
        (Some(m), None) => Some(m.to_owned()),
        (None, Some(p)) => Some(p.to_owned()),
        (None, None) => None,
    };

    let group_ids: Vec<FillGroupId> = own.iter().map(|g| g.fill_group_id()).collect();
    let paging = PartitionProjectPaging {
        hidden: u32::try_from(hidden).unwrap_or(u32::MAX),
        remaining,
        step: THREAD_LIST_V2_PAGE_COUNT,
        is_loading: waits && is_loading,
        is_failed: waits && has_failed,
        can_show_less,
        offers_more,
        has_unknown_more: waits,
        is_at_least: !is_complete,
        can_fill: waiting && !is_loading,
    };

    let more = if is_open && (paging.offers_more || paging.can_show_less) {
        Some(PartitionProjectMoreRow {
            key: section.key.clone(),
            paging,
            group_ids: group_ids.clone(),
        })
    } else {
        None
    };

    let mut visible_rows = busy;
    visible_rows.extend(listed_quiet);

    ProjectViewBlock {
        header: PartitionProjectHeader {
            key: section.key.clone(),
            label: (section.kind != ProjectSectionKind::NoProject).then(|| section.label.clone()),
            note,
            count,
            is_at_least: !is_complete,
            counts: sum,
            is_expanded: is_open,
            group_ids,
        },
        rows: visible_rows,
        more,
        has_failed,
    }
}
