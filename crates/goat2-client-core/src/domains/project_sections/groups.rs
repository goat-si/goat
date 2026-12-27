//! Registered projects grouped by repository, as `buildProjectGroups`
//! (`packages/goat2-client/runtime/state/projectGrouping.ts`), and the group a thread is in, as `remoteCardMatch` and
//! `projectHoldingCard` find it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use super::{SectionProject, SectionRepository, node_of, paths};

/// The web's id of the paired host. It is in the key of a project without a repository.
const PAIRED_HOST: &str = "goat2-local";

struct Project<'a> {
    of: &'a SectionProject,
    /// The list has the same project before it.
    is_repeated: bool,
    title: &'a str,
    path: String,
}

struct Group {
    key: String,
    representative: usize,
    /// One project per folder.
    members: Vec<usize>,
    /// Every project, also a second one of a folder.
    projects: Vec<usize>,
}

pub(super) struct ProjectGroups<'a> {
    projects: Vec<Project<'a>>,
    groups: Vec<Group>,
    by_project: HashMap<(Option<&'a str>, &'a str), usize>,
    by_repository: HashMap<&'a str, usize>,
    /// The group with a project folder of that name, None when several have one.
    by_folder: HashMap<&'a str, Option<usize>>,
    /// The same, of projects whose repository is not known.
    by_plain_folder: HashMap<&'a str, Option<usize>>,
    paired_roots: Vec<(&'a str, usize)>,
}

impl SectionRepository {
    fn key(&self) -> &str {
        self.origin
            .as_ref()
            .map_or(&self.canonical_key, |origin| &origin.canonical_key)
    }

    fn group_key(&self) -> Option<&str> {
        Some(self.key()).filter(|key| !key.is_empty() && !key.contains('\0'))
    }

    fn shown_name(&self) -> Option<&str> {
        match &self.origin {
            Some(origin) => origin
                .display_name
                .as_deref()
                .or(Some(&origin.canonical_key)),
            None => self.display_name.as_deref(),
        }
    }
}

fn physical_key(project: &Project) -> String {
    let node = node_of(project.of.node_id.as_ref()).unwrap_or(PAIRED_HOST);
    format!("{node}:{}", project.path)
}

/// None for a project that is not in its repository's folder.
fn path_in_repository<'p>(project: &'p Project) -> Option<&'p str> {
    let root = project.of.repository.as_ref()?.root_path.as_deref()?.trim();
    paths::path_in_repository(&project.path, &paths::comparable_path(root))
}

/// The repository's root checkout, else the first.
fn default_project(
    projects: &[Project],
    mut members: impl Iterator<Item = usize> + Clone,
) -> Option<usize> {
    let is_root = |at: &usize| path_in_repository(&projects[*at]) == Some("");
    members.clone().find(is_root).or_else(|| members.next())
}

/// The one text all of them share. None when they differ or when there is none.
fn only_one<'t>(texts: impl Iterator<Item = Option<&'t str>>) -> Option<&'t str> {
    let mut texts = texts
        .flatten()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let first = texts.next()?;
    texts.all(|text| text == first).then_some(first)
}

fn group_projects(projects: &[Project]) -> Vec<Group> {
    let mut folders: Vec<(String, Vec<usize>)> = Vec::new();
    let mut folder_at: HashMap<String, usize> = HashMap::new();
    let mut folder_of = Vec::with_capacity(projects.len());
    for (at, project) in projects.iter().enumerate() {
        let key = physical_key(project);
        let folder = *folder_at.entry(key).or_insert_with_key(|key| {
            folders.push((key.clone(), Vec::new()));
            folders.len() - 1
        });
        folders[folder].1.push(at);
        folder_of.push(folder);
    }

    let age = |at: usize| {
        let project = projects[at].of;
        (
            project.updated_ms.or(project.created_ms).unwrap_or(0),
            &project.id,
        )
    };
    let newer = |a: usize, b: usize| if age(b) > age(a) { b } else { a };
    let mut groups: Vec<Group> = Vec::new();
    let mut group_at: HashMap<String, usize> = HashMap::new();
    let mut group_of_folder = Vec::with_capacity(folders.len());
    for (physical, held) in folders {
        let Some(winner) = held.iter().copied().reduce(newer) else {
            continue;
        };
        // The newest project of a folder stands for it. It also names the repository, for a host leaves an unknown one out
        // and the web looks further only for null.
        let repository = projects[winner].of.repository.as_ref();
        let key = repository
            .and_then(SectionRepository::group_key)
            .map_or(physical, str::to_owned);
        let group = *group_at.entry(key).or_insert_with_key(|key| {
            groups.push(Group {
                key: key.clone(),
                representative: winner,
                members: Vec::new(),
                projects: Vec::new(),
            });
            groups.len() - 1
        });
        groups[group].members.push(winner);
        group_of_folder.push(group);
    }
    for (at, folder) in folder_of.into_iter().enumerate() {
        groups[group_of_folder[folder]].projects.push(at);
    }
    for group in &mut groups {
        let members = group.members.iter().copied();
        let paired = members
            .clone()
            .filter(|at| node_of(projects[*at].of.node_id.as_ref()).is_none());
        if let Some(at) =
            default_project(projects, paired).or_else(|| default_project(projects, members))
        {
            group.representative = at;
        }
    }
    groups
}

/// Keeps the group that has the name alone.
fn note_folder<'a>(folders: &mut HashMap<&'a str, Option<usize>>, name: &'a str, group: usize) {
    folders
        .entry(name)
        .and_modify(|held| *held = held.filter(|held| *held == group))
        .or_insert(Some(group));
}

impl<'a> ProjectGroups<'a> {
    pub(super) fn new(all: &'a [SectionProject]) -> Self {
        let mut seen = HashSet::new();
        let projects: Vec<Project> = all
            .iter()
            .map(|of| Project {
                of,
                is_repeated: !seen.insert((node_of(of.node_id.as_ref()), of.id.as_str())),
                title: paths::folder_label(&of.workspace_root, Some(&of.title))
                    .unwrap_or(paths::NO_PROJECT_TITLE),
                path: paths::comparable_path(&of.workspace_root),
            })
            .collect();
        let mut held = Self {
            groups: group_projects(&projects),
            projects,
            by_project: HashMap::new(),
            by_repository: HashMap::new(),
            by_folder: HashMap::new(),
            by_plain_folder: HashMap::new(),
            paired_roots: Vec::new(),
        };
        held.index();
        held
    }

    fn index(&mut self) {
        for (at, group) in self.groups.iter_mut().enumerate() {
            group.projects.retain(|project| {
                let project = &self.projects[*project];
                if !project.is_repeated {
                    let node = node_of(project.of.node_id.as_ref());
                    self.by_project.insert((node, &project.of.id), at);
                }
                !project.is_repeated
            });
            for member in &group.members {
                let project = self.projects[*member].of;
                let folder = paths::folder_name(&project.workspace_root);
                if !folder.is_empty() {
                    note_folder(&mut self.by_folder, folder, at);
                }
                if let Some(repository) = &project.repository {
                    if let Some(key) = repository.group_key() {
                        self.by_repository.insert(key, at);
                    }
                } else if !folder.is_empty() {
                    note_folder(&mut self.by_plain_folder, folder, at);
                }
                let root = paths::trim_folder(&project.workspace_root);
                if node_of(project.node_id.as_ref()).is_none() && !matches!(root, "" | "~") {
                    self.paired_roots.push((root, at));
                }
            }
        }
    }

    pub(super) fn len(&self) -> usize {
        self.groups.len()
    }

    pub(super) fn key(&self, group: usize) -> &str {
        &self.groups[group].key
    }

    /// Places in the projects given.
    pub(super) fn projects(&self, group: usize) -> &[usize] {
        &self.groups[group].projects
    }

    pub(super) fn representative(&self, group: usize) -> &SectionProject {
        self.projects[self.groups[group].representative].of
    }

    /// The name of the project that stands for the group. The order of groups uses it, not the label.
    pub(super) fn title(&self, group: usize) -> &str {
        self.projects[self.groups[group].representative].title
    }

    pub(super) fn label(&self, group: usize) -> String {
        let Group {
            key,
            representative,
            members,
            ..
        } = &self.groups[group];
        let representative = &self.projects[*representative];
        if members.len() <= 1 {
            return representative.title.to_owned();
        }
        let members = || members.iter().map(|at| &self.projects[*at]);
        let is_whole = |project: &Project| {
            let repository = project.of.repository.as_ref();
            repository.is_some_and(|repository| repository.key() == key)
        };
        // A renamed folder inside the repository does not name the repository.
        let renamed = members().filter(|project| {
            let is_inside = path_in_repository(project).is_some_and(|path| !path.is_empty());
            project.of.has_custom_title && !(is_whole(project) && is_inside)
        });
        if let Some(title) = only_one(renamed.map(|project| Some(project.title))) {
            return title.to_owned();
        }
        let repositories = || members().map(|project| project.of.repository.as_ref());
        let shown = || repositories().map(|of| of?.shown_name());
        let names = || repositories().map(|of| of?.name.as_deref());
        if let Some(title) = only_one(members().map(|project| Some(project.title))) {
            let is_repository_name = shown()
                .chain(names())
                .flatten()
                .any(|name| name.trim() == title);
            if !is_repository_name || members().any(|project| project.of.has_custom_title) {
                return title.to_owned();
            }
        }
        if let Some(name) = only_one(shown()).or_else(|| only_one(names())) {
            return name.to_owned();
        }
        // Checkouts can write the name of one repository in different ways.
        let repository = representative.of.repository.as_ref();
        repository
            .filter(|_| is_whole(representative))
            .and_then(|of| of.shown_name().or(of.name.as_deref()))
            .unwrap_or(representative.title)
            .to_owned()
    }

    pub(super) fn of_project(&self, node: Option<&str>, project: &str) -> Option<usize> {
        self.by_project.get(&(node, project)).copied()
    }

    pub(super) fn of_repository(&self, key: &str) -> Option<usize> {
        self.by_repository.get(key).copied()
    }

    /// The group of a thread on a linked machine: that of its repository. Without one, the only group with a folder of
    /// the same name.
    pub(super) fn of_linked_thread(&self, key: Option<&str>, folder: &str) -> Option<usize> {
        let folders = match key {
            Some(key) => match self.by_repository.get(key) {
                Some(group) => return Some(*group),
                None => &self.by_plain_folder,
            },
            None => &self.by_folder,
        };
        folders.get(folder).copied().flatten()
    }

    /// The innermost project of the paired host that holds the folder or its main checkout. `rank` is the place of each
    /// group in the list, for two that are as deep.
    pub(super) fn holding(&self, folder: &str, root: &str, rank: &[usize]) -> Option<usize> {
        self.paired_roots
            .iter()
            .filter(|(project, _)| {
                *project == root
                    || paths::is_same_or_inside(folder, project)
                    || paths::is_same_or_inside(root, project)
            })
            .min_by_key(|(project, group)| (Reverse(project.encode_utf16().count()), rank[*group]))
            .map(|(_, group)| *group)
    }
}
