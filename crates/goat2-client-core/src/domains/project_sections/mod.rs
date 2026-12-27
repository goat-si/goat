//! The thread list by project, as the web sidebar has it: which section a thread is in, and the order of the sections and
//! of their threads.
//!
//! Follows `projectBucketsOf` (`apps/web/src/sidebar/projectBuckets.ts`) and `sidebarProjectGroupsOf`
//! (`sidebarProjects.ts`) with the default grouping, by repository and without overrides. Both sides run
//! `tests/fixtures/project-sections.json`. `workspace::projects::ProjectRegistry` is an older port with other labels and
//! another order, so it is not used here.

mod folders;
mod groups;
mod name_order;
mod paths;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use super::thread_groups::{OrderedThread, ThreadOrder, order_threads};
use folders::FolderMember;
use groups::ProjectGroups;
use name_order::NameKey;
use paths::Placement;

/// The key of the section for threads outside every project.
pub const NO_PROJECT_KEY: &str = "folder:none";

/// The repository of a project as its machine reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionRepository {
    pub canonical_key: String,
    pub display_name: Option<String>,
    pub name: Option<String>,
    pub root_path: Option<String>,
    /// `origin` of the identity. It names the repository of a fork's checkout, so it goes first.
    pub origin: Option<SectionRepositoryOrigin>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionRepositoryOrigin {
    pub canonical_key: String,
    pub display_name: Option<String>,
}

/// A registered project. Archived and deleted projects are left out by the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionProject {
    /// None for the paired host.
    pub node_id: Option<String>,
    pub id: String,
    pub title: String,
    pub has_custom_title: bool,
    pub workspace_root: String,
    pub repository: Option<SectionRepository>,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
}

/// What a machine says about the git checkout a thread works in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SectionCheckout {
    /// An older host, or not read yet.
    #[default]
    NotReported,
    OutsideRepository,
    MainRoot(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionThread {
    pub id: String,
    /// None for the paired host.
    pub node_id: Option<String>,
    pub project_id: Option<String>,
    pub workspace_root: Option<String>,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub checkout: SectionCheckout,
    pub repository_key: Option<String>,
    pub root_commit_sha: Option<String>,
    /// In no section, and does not move its project.
    pub is_pinned: bool,
    /// In no section, but still counts for the place of its project.
    pub is_snoozed: bool,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
    pub latest_user_message_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SectionMachine {
    pub node_id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectSectionKind {
    /// One or more registered projects of one repository or folder.
    Project,
    /// Threads of a folder or repository no known project holds.
    Folder,
    /// Threads outside every project. Always last.
    NoProject,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSection {
    pub key: String,
    pub kind: ProjectSectionKind,
    /// Empty for `NoProject`.
    pub label: String,
    /// Of a folder on one linked machine.
    pub machine_name: Option<String>,
    /// Tells folders with one label apart.
    pub path_hint: Option<String>,
    /// Places in `projects`.
    pub projects: Vec<usize>,
    /// Places in `threads`, in their order.
    pub threads: Vec<usize>,
}

fn node_of(node_id: Option<&String>) -> Option<&str> {
    node_id
        .map(String::as_str)
        .filter(|node| !node.trim().is_empty())
}

fn filled(text: Option<&String>) -> Option<&str> {
    text.map(|text| text.trim()).filter(|text| !text.is_empty())
}

/// The sections in order. Every project is in one, also without a thread. Threads that are pinned or snoozed are in none.
///
/// The web orders projects and the threads in them by two settings, both last activity unless the person changes them.
pub fn project_sections(
    projects: &[SectionProject],
    threads: &[SectionThread],
    machines: &[SectionMachine],
    project_order: ThreadOrder,
    thread_order: ThreadOrder,
) -> Vec<ProjectSection> {
    let groups = ProjectGroups::new(projects);
    let machine_names: HashMap<&str, &str> = machines
        .iter()
        .map(|machine| (machine.node_id.as_str(), machine.name.trim()))
        .filter(|(_, name)| !name.is_empty())
        .collect();

    // The project of a thread by its id, or by the repository of a linked machine's thread. The web knows no projects of
    // linked machines, so there it goes by the repository alone.
    let known: Vec<Option<usize>> = threads
        .iter()
        .map(|thread| {
            let node = node_of(thread.node_id.as_ref());
            let project = thread.project_id.as_ref();
            project
                .and_then(|project| groups.of_project(node, project))
                .or_else(|| {
                    node?;
                    let key = filled(thread.repository_key.as_ref());
                    groups.of_linked_thread(key, paths::repository_folder_of(thread))
                })
        })
        .collect();
    let order = group_order(&groups, threads, &known, project_order);
    let mut rank = vec![0; order.len()];
    for (at, group) in order.iter().enumerate() {
        rank[*group] = at;
    }

    let mut in_group: Vec<Vec<usize>> = vec![Vec::new(); groups.len()];
    let mut folder_members: Vec<FolderMember> = Vec::new();
    let mut no_project: Vec<usize> = Vec::new();
    let mut held: HashMap<(&str, &str), Option<usize>> = HashMap::new();
    for (place, thread) in threads.iter().enumerate() {
        if thread.is_pinned || thread.is_snoozed {
            continue;
        }
        let node = node_of(thread.node_id.as_ref());
        let repository_key = filled(thread.repository_key.as_ref());
        let placement = paths::placement_of(thread);
        let mut group = known[place];
        // A thread of the paired host without a project id joins the project that holds its folder.
        if group.is_none() && node.is_none() && thread.project_id.is_none() {
            if let Placement::Checkout { root, .. } = placement {
                let folder = paths::folder_of(thread);
                group = *held
                    .entry((folder, root))
                    .or_insert_with(|| groups.holding(folder, root, &rank));
            }
            group = group.or_else(|| groups.of_repository(repository_key?));
        }
        if let Some(group) = group {
            in_group[group].push(place);
            continue;
        }
        match placement {
            Placement::NoProject => no_project.push(place),
            Placement::Checkout { root, exact } => folder_members.push(FolderMember {
                thread: place,
                scope: node.unwrap_or_default(),
                machine_name: node.map(|id| machine_names.get(id).copied().unwrap_or(id)),
                repository_key,
                root_commit_sha: filled(thread.root_commit_sha.as_ref()),
                root,
                title: paths::thread_folder_label(thread).unwrap_or(paths::NO_PROJECT_TITLE),
                exact,
            }),
        }
    }

    let mut sections: Vec<ProjectSection> = order
        .into_iter()
        .map(|group| ProjectSection {
            key: groups.key(group).to_owned(),
            kind: ProjectSectionKind::Project,
            label: groups.label(group),
            machine_name: None,
            path_hint: None,
            projects: groups.projects(group).to_vec(),
            threads: std::mem::take(&mut in_group[group]),
        })
        .collect();
    sections.extend(folders::folder_sections(&folder_members));
    if !no_project.is_empty() {
        sections.push(ProjectSection {
            key: NO_PROJECT_KEY.to_owned(),
            kind: ProjectSectionKind::NoProject,
            label: String::new(),
            machine_name: None,
            path_hint: None,
            projects: Vec::new(),
            threads: no_project,
        });
    }

    let rank = ranks(threads, thread_order);
    for section in &mut sections {
        section.threads.sort_by_key(|place| rank[*place]);
    }
    sections
}

/// The groups from the newest. A group without a thread goes by the times of its project. A thread of the paired host
/// without a project id does not count, also when it is listed in the group.
fn group_order(
    groups: &ProjectGroups,
    threads: &[SectionThread],
    known: &[Option<usize>],
    order: ThreadOrder,
) -> Vec<usize> {
    // Some(None) for a group with threads of which none has a time.
    let mut newest: Vec<Option<Option<i64>>> = vec![None; groups.len()];
    for (thread, group) in threads.iter().zip(known) {
        if let Some(group) = group
            && !thread.is_pinned
        {
            let time = match order {
                ThreadOrder::Created => thread.created_ms.or(thread.updated_ms),
                ThreadOrder::LastActivity => thread
                    .latest_user_message_ms
                    .or(thread.updated_ms)
                    .or(thread.created_ms),
            };
            newest[*group] = newest[*group].max(Some(time));
        }
    }
    let mut placed: Vec<(Option<i64>, NameKey, NameKey, usize)> = (0..groups.len())
        .map(|group| {
            let project = groups.representative(group);
            let own_time = match order {
                ThreadOrder::Created => project.created_ms,
                ThreadOrder::LastActivity => project.updated_ms.or(project.created_ms),
            };
            (
                newest[group].unwrap_or(own_time),
                NameKey::new(groups.title(group)),
                NameKey::new(groups.key(group)),
                group,
            )
        })
        .collect();
    placed.sort_by(|a, b| (b.0, &a.1, &a.2).cmp(&(a.0, &b.1, &b.2)));
    placed.into_iter().map(|(_, _, _, group)| group).collect()
}

/// The place of each thread in the order of all of them.
fn ranks(threads: &[SectionThread], order: ThreadOrder) -> Vec<usize> {
    let ordered: Vec<OrderedThread> = threads
        .iter()
        .map(|thread| OrderedThread {
            id: thread.id.clone(),
            created_ms: thread.created_ms,
            updated_ms: thread.updated_ms,
        })
        .collect();
    let mut rank = vec![0; threads.len()];
    for (at, place) in order_threads(&ordered, order).into_iter().enumerate() {
        rank[place] = at;
    }
    rank
}
