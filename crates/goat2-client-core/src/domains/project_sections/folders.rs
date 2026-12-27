//! Sections for threads that no known project holds, as `folderBucketsOf`
//! (`apps/web/src/sidebar/projectFolderBuckets.ts`) with the default grouping: by repository on every machine, else by a
//! shared first commit, else by folder.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use super::name_order::NameKey;
use super::{ProjectSection, ProjectSectionKind, paths};

pub(super) struct FolderMember<'a> {
    pub thread: usize,
    /// The linked machine, empty for the paired host.
    pub scope: &'a str,
    pub machine_name: Option<&'a str>,
    pub repository_key: Option<&'a str>,
    pub root_commit_sha: Option<&'a str>,
    pub root: &'a str,
    pub title: &'a str,
    pub exact: bool,
}

struct Node<'a> {
    up: Option<usize>,
    repository: Option<&'a str>,
    /// Of the member itself. Joining does not change it.
    own_commit: Option<&'a str>,
    /// The first of its set in the order of text.
    first_commit: Option<&'a str>,
}

/// Members joined into sets. Two sets of different repositories never join.
struct Sets<'a> {
    nodes: Vec<Node<'a>>,
}

impl<'a> Sets<'a> {
    fn top(&mut self, node: usize) -> usize {
        let mut top = node;
        while let Some(up) = self.nodes[top].up {
            top = up;
        }
        let mut at = node;
        while at != top {
            let next = self.nodes[at].up.replace(top);
            at = next.unwrap_or(top);
        }
        top
    }

    fn join(&mut self, node: usize, into: usize) {
        let (a, b) = (self.top(node), self.top(into));
        let (repository, other) = (self.nodes[a].repository, self.nodes[b].repository);
        if a == b || (repository.is_some() && other.is_some() && repository != other) {
            return;
        }
        let commits = [self.nodes[a].first_commit, self.nodes[b].first_commit];
        self.nodes[b].repository = repository.or(other);
        self.nodes[b].first_commit = commits.into_iter().flatten().min();
        self.nodes[a].up = Some(b);
    }

    fn join_all(&mut self, nodes: &[usize]) {
        if let [first, rest @ ..] = nodes {
            for node in rest {
                self.join(*node, *first);
            }
        }
    }

    fn repositories(&self, nodes: &[usize]) -> HashSet<&'a str> {
        let keys = nodes.iter().filter_map(|node| self.nodes[*node].repository);
        keys.collect()
    }

    fn join_same_repository(&mut self) {
        let mut first: HashMap<&str, usize> = HashMap::new();
        for node in 0..self.nodes.len() {
            if let Some(key) = self.nodes[node].repository {
                let first = *first.entry(key).or_insert(node);
                self.join(node, first);
            }
        }
    }

    /// Sets that share a first commit are copies of one repository, unless two of them name different ones.
    fn join_same_first_commit(&mut self) {
        let commits: Vec<Option<&str>> = self.nodes.iter().map(|node| node.own_commit).collect();
        let mut links = CommitLinks::default();
        let mut starts = Vec::new();
        for (node, commit) in commits.into_iter().enumerate() {
            if let Some(commit) = commit {
                let set = self.top(node);
                if links.add(set, commit) {
                    starts.push(set);
                }
            }
        }
        let mut seen = HashSet::new();
        for start in starts {
            let linked = links.reachable(start, &mut seen, |_| true);
            if self.repositories(&linked).len() <= 1 {
                self.join_all(&linked);
                continue;
            }
            let nameless: HashSet<usize> = linked
                .iter()
                .copied()
                .filter(|set| self.nodes[*set].repository.is_none())
                .collect();
            let mut seen_nameless = HashSet::new();
            for start in linked.iter().filter(|set| nameless.contains(set)) {
                let linked =
                    links.reachable(*start, &mut seen_nameless, |set| nameless.contains(&set));
                self.join_all(&linked);
            }
        }
    }

    fn join_same_folder(&mut self, members: &[FolderMember]) {
        let mut folders: Vec<Vec<usize>> = Vec::new();
        let mut folder_at: HashMap<(&str, &str), usize> = HashMap::new();
        for (node, member) in members.iter().enumerate() {
            let folder = *folder_at
                .entry((member.scope, member.root))
                .or_insert_with(|| {
                    folders.push(Vec::new());
                    folders.len() - 1
                });
            folders[folder].push(node);
        }
        for mut nodes in folders {
            if self.repositories(&nodes).len() > 1 {
                nodes.retain(|node| self.nodes[*node].repository.is_none());
            }
            self.join_all(&nodes);
        }
    }
}

/// Which sets have which first commits.
#[derive(Default)]
struct CommitLinks<'a> {
    commits: HashMap<usize, Vec<&'a str>>,
    sets: HashMap<&'a str, Vec<usize>>,
    pairs: HashSet<(usize, &'a str)>,
}

impl<'a> CommitLinks<'a> {
    /// Whether the set is new.
    fn add(&mut self, set: usize, commit: &'a str) -> bool {
        let is_new = !self.commits.contains_key(&set);
        if self.pairs.insert((set, commit)) {
            self.commits.entry(set).or_default().push(commit);
            self.sets.entry(commit).or_default().push(set);
        }
        is_new
    }

    /// The sets linked with `start` that were not seen, nearest first. Empty when it was seen itself.
    fn reachable(
        &self,
        start: usize,
        seen: &mut HashSet<usize>,
        may_pass: impl Fn(usize) -> bool,
    ) -> Vec<usize> {
        if !seen.insert(start) {
            return Vec::new();
        }
        let mut found = vec![start];
        let mut read: HashSet<&str> = HashSet::new();
        let mut at = 0;
        while let Some(set) = found.get(at).copied() {
            at += 1;
            for commit in self.commits.get(&set).into_iter().flatten() {
                if !read.insert(commit) {
                    continue;
                }
                for next in self.sets.get(commit).into_iter().flatten() {
                    if may_pass(*next) && seen.insert(*next) {
                        found.push(*next);
                    }
                }
            }
        }
        found
    }
}

/// A 40-digit commit id in lower case, else None.
fn commit_id(text: &str) -> Option<&str> {
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    (text.len() == 40 && text.bytes().all(is_digit)).then_some(text)
}

fn repository_name(key: &str) -> String {
    let name = key.split("::").next().unwrap_or(key);
    let name = name.split('/').rfind(|part| !part.is_empty());
    name.unwrap_or_default().to_lowercase()
}

fn repository_owner(key: &str) -> String {
    let base = key.split("::").next().unwrap_or(key);
    let parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    match parts.as_slice() {
        [_, owner @ .., _] if !owner.is_empty() => owner.join("/"),
        _ => base.to_owned(),
    }
}

/// A checkout made for one job. Its folder does not name the repository.
fn is_side_checkout(root: &str) -> bool {
    let leaf = paths::segments(root).pop().unwrap_or_default();
    let lower = leaf.to_ascii_lowercase();
    paths::bare_repository_suffix(leaf).is_some()
        || ["review", "shard", "devbuild", "bare"].iter().any(|job| {
            lower
                .strip_suffix(job)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with(['_', '-']))
        })
}

struct Folder<'a> {
    section: ProjectSection,
    repository: Option<&'a str>,
    root: &'a str,
    /// Two folders with one label get a hint only when this is the same too.
    hint_scope: String,
}

/// By label, then the paired host before linked machines.
pub(super) fn folder_sections(members: &[FolderMember]) -> Vec<ProjectSection> {
    let nodes = members.iter().map(|member| {
        let commit = member.root_commit_sha.and_then(commit_id);
        Node {
            up: None,
            repository: member.repository_key,
            own_commit: commit,
            first_commit: commit,
        }
    });
    let mut sets = Sets {
        nodes: nodes.collect(),
    };
    sets.join_same_repository();
    sets.join_same_first_commit();
    sets.join_same_folder(members);

    let mut held: Vec<(usize, Vec<&FolderMember>)> = Vec::new();
    let mut held_at: HashMap<usize, usize> = HashMap::new();
    for (node, member) in members.iter().enumerate() {
        let top = sets.top(node);
        let at = *held_at.entry(top).or_insert_with(|| {
            held.push((top, Vec::new()));
            held.len() - 1
        });
        held[at].1.push(member);
    }
    let mut folders: Vec<Folder> = held
        .iter()
        .filter_map(|(top, members)| {
            let set = &sets.nodes[*top];
            folder_of(set.repository, set.first_commit, members)
        })
        .collect();
    add_path_hints(&mut folders);

    let mut sections: Vec<ProjectSection> =
        folders.into_iter().map(|folder| folder.section).collect();
    sections.sort_by_cached_key(|section| {
        (
            NameKey::new(&section.label),
            NameKey::new(section.machine_name.as_deref().unwrap_or_default()),
            NameKey::new(section.path_hint.as_deref().unwrap_or_default()),
        )
    });
    sections
}

fn folder_of<'a>(
    repository: Option<&'a str>,
    first_commit: Option<&str>,
    members: &[&FolderMember<'a>],
) -> Option<Folder<'a>> {
    let slug = repository.map(repository_name).unwrap_or_default();
    // The member whose folder names the section.
    let (_, named) = members
        .iter()
        .map(|member| {
            let title = paths::strip_bare_repository_suffix(member.title);
            let is_own = !is_side_checkout(member.root);
            let is_repository = !slug.is_empty() && title.to_lowercase() == slug;
            let rank = (
                Reverse(is_own && is_repository),
                Reverse(is_own),
                Reverse(is_repository),
                Reverse(member.exact),
                !member.scope.is_empty(),
                member.root.encode_utf16().count(),
            );
            (rank, member)
        })
        .min_by(|(a, left), (b, right)| {
            a.cmp(b)
                .then_with(|| NameKey::new(left.root).cmp(&NameKey::new(right.root)))
        })?;
    let is_on_one_machine = members.iter().all(|member| member.scope == named.scope);
    let machine_name = named.machine_name.filter(|_| is_on_one_machine);
    let (key, hint_scope) = match (repository, first_commit) {
        (Some(key), _) => (format!("folder:repo:{key}"), "repo"),
        (None, Some(commit)) => (format!("folder:root:{commit}"), "root"),
        (None, None) if named.scope.is_empty() => {
            (format!("folder:{}", named.root), machine_name.unwrap_or(""))
        }
        (None, None) => (
            format!("folder:@{}:{}", named.scope, named.root),
            machine_name.unwrap_or(""),
        ),
    };
    Some(Folder {
        section: ProjectSection {
            key,
            kind: ProjectSectionKind::Folder,
            label: paths::strip_bare_repository_suffix(named.title).to_owned(),
            machine_name: machine_name.map(str::to_owned),
            path_hint: None,
            projects: Vec::new(),
            threads: members.iter().map(|member| member.thread).collect(),
        },
        repository,
        root: named.root,
        hint_scope: hint_scope.to_owned(),
    })
}

/// Folders with one label are told apart by the folders above them, else by the owner of the repository.
fn add_path_hints(folders: &mut [Folder]) {
    let mut same: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (at, folder) in folders.iter().enumerate() {
        let name = (folder.hint_scope.clone(), folder.section.label.clone());
        same.entry(name).or_default().push(at);
    }
    for clash in same.into_values().filter(|clash| clash.len() > 1) {
        let above: Vec<Vec<&str>> = clash
            .iter()
            .map(|at| {
                let mut parts = paths::segments(folders[*at].root);
                parts.pop();
                parts
            })
            .collect();
        let hints = |depth: usize| -> Vec<String> {
            let last = |parts: &Vec<&str>| parts[parts.len().saturating_sub(depth)..].join("/");
            above.iter().map(last).collect()
        };
        let are_different =
            |hints: &[String]| hints.iter().collect::<HashSet<_>>().len() == hints.len();
        let deepest = above.iter().map(Vec::len).max().unwrap_or(0);
        let mut depth = 1;
        while depth < deepest && !are_different(&hints(depth)) {
            depth += 1;
        }
        let mut hints = hints(depth);
        for hint in &mut hints {
            if hint.is_empty() {
                hint.push('/');
            }
        }
        let are_different = are_different(&hints);
        for (at, hint) in clash.into_iter().zip(hints) {
            let owner = folders[at].repository.map(repository_owner);
            folders[at].section.path_hint = Some(match owner {
                Some(owner) if !are_different => owner,
                _ => hint,
            });
        }
    }
}
