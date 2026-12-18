//! Deterministic project & folder grouping registry (`projectGrouping.ts` parity).

use crate::workspace::types::{
    ProjectGroupView, ProjectGroupingMode, ProjectKey, ProjectRecord, ThreadSummary,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

const SCRATCH_PROJECT_GROUP_KEY: &str = "scratch:no-project";
const SCRATCH_PROJECT_LABEL: &str = "No project";

/// Pure deterministic registry of workspace projects and logical folder/repository groupings.
#[derive(Debug, Clone, Default)]
pub struct ProjectRegistry {
    projects: BTreeMap<ProjectKey, ProjectRecord>,
    grouping_mode: ProjectGroupingMode,
    grouping_overrides: BTreeMap<String, ProjectGroupingMode>,
    group_scratch_projects: bool,
}

impl ProjectRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.projects.clear();
    }

    pub fn len(&self) -> usize {
        self.projects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
    }

    pub fn set_grouping_mode(&mut self, mode: ProjectGroupingMode) {
        self.grouping_mode = mode;
    }

    pub fn grouping_mode(&self) -> ProjectGroupingMode {
        self.grouping_mode
    }

    pub fn set_group_scratch_projects(&mut self, enabled: bool) {
        self.group_scratch_projects = enabled;
    }

    pub fn set_grouping_override(
        &mut self,
        physical_key: String,
        mode: Option<ProjectGroupingMode>,
    ) {
        match mode {
            Some(m) => {
                self.grouping_overrides.insert(physical_key, m);
            }
            None => {
                self.grouping_overrides.remove(&physical_key);
            }
        }
    }

    /// Upsert a project; returns `true` only if the stored state changed.
    pub fn upsert(&mut self, project: ProjectRecord) -> bool {
        let key = project.key();
        if self.projects.get(&key) == Some(&project) {
            return false;
        }
        self.projects.insert(key, project);
        true
    }

    /// Remove a project; returns `Some(removed)` if it existed.
    pub fn remove(&mut self, key: &ProjectKey) -> Option<ProjectRecord> {
        self.projects.remove(key)
    }

    pub fn get(&self, key: &ProjectKey) -> Option<&ProjectRecord> {
        self.projects.get(key)
    }

    pub fn get_mut(&mut self, key: &ProjectKey) -> Option<&mut ProjectRecord> {
        self.projects.get_mut(key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&ProjectKey, &ProjectRecord)> {
        self.projects.iter()
    }

    /// Derive the logical folder/group key for a project given active grouping settings.
    pub fn logical_group_key(&self, project: &ProjectRecord) -> String {
        if self.group_scratch_projects && project.is_scratch {
            return SCRATCH_PROJECT_GROUP_KEY.to_owned();
        }
        let physical = physical_project_key(project);
        let mode = self
            .grouping_overrides
            .get(&physical)
            .copied()
            .unwrap_or(self.grouping_mode);
        if mode == ProjectGroupingMode::Separate {
            return physical;
        }
        if let Some(repo_key) = project
            .repository_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('\0'))
        {
            if mode == ProjectGroupingMode::Repository {
                return repo_key.to_owned();
            }
            if let Some(rel) = relative_repository_path(project)
                && !rel.is_empty()
            {
                return format!("{repo_key}::{rel}");
            }
            return repo_key.to_owned();
        }
        physical
    }

    /// Resolve the logical group key for a `(environment_id, project_id)` pair if registered.
    pub fn resolve_group_key(&self, environment_id: &str, project_id: &str) -> Option<String> {
        let key = ProjectKey::new(environment_id, project_id);
        self.projects
            .get(&key)
            .map(|project| self.logical_group_key(project))
    }

    /// Project deterministic logical folder groups with thread counts and pin/archive aggregation.
    pub fn build_groups(
        &self,
        threads: &[&ThreadSummary],
        preferred_environment_id: Option<&str>,
        include_archived: bool,
    ) -> Vec<ProjectGroupView> {
        let mut by_group: BTreeMap<String, Vec<&ProjectRecord>> = BTreeMap::new();
        for project in self.projects.values() {
            let group_key = self.logical_group_key(project);
            by_group.entry(group_key).or_default().push(project);
        }

        let mut thread_counts: BTreeMap<String, (u32, u32)> = BTreeMap::new();
        for thread in threads {
            let folder_key = thread
                .folder_key
                .clone()
                .or_else(|| self.resolve_group_key(&thread.environment_id, &thread.project_id));
            if let Some(gk) = folder_key {
                let entry = thread_counts.entry(gk).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(1);
                if !thread.archived {
                    entry.1 = entry.1.saturating_add(1);
                }
            }
        }

        let mut groups = Vec::with_capacity(by_group.len());
        for (group_key, mut members) in by_group {
            members.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| a.environment_id.cmp(&b.environment_id))
                    .then_with(|| a.project_id.cmp(&b.project_id))
            });
            let Some(representative) = select_representative(&members, preferred_environment_id)
            else {
                continue;
            };
            let pinned = members.iter().any(|m| m.is_pinned());
            let archived = members.iter().all(|m| m.is_archived());
            if archived && !include_archived {
                continue;
            }
            let latest_updated_at_ms = members
                .iter()
                .map(|m| m.updated_at_ms.max(m.created_at_ms))
                .max()
                .unwrap_or(0);
            let label = derive_group_label(
                &group_key,
                representative,
                &members,
                self.group_scratch_projects,
            );
            let member_keys = members.iter().map(|m| m.key()).collect();
            let (thread_count, active_thread_count) =
                thread_counts.get(&group_key).copied().unwrap_or((0, 0));
            groups.push(ProjectGroupView {
                group_key,
                label,
                representative_environment_id: representative.environment_id.clone(),
                representative_project_id: representative.project_id.clone(),
                member_keys,
                pinned,
                archived,
                thread_count,
                active_thread_count,
                latest_updated_at_ms,
            });
        }

        groups.sort_by(compare_project_groups);
        groups
    }
}

pub fn physical_project_key(project: &ProjectRecord) -> String {
    format!(
        "{}:{}",
        project.environment_id,
        normalize_path(&project.workspace_root)
    )
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    let stripped = trimmed.trim_end_matches('/');
    if stripped.is_empty() && !trimmed.is_empty() {
        "/".to_owned()
    } else {
        stripped.to_owned()
    }
}

fn relative_repository_path(project: &ProjectRecord) -> Option<String> {
    let root_raw = project.repository_root_path.as_deref()?.trim();
    if root_raw.is_empty() {
        return None;
    }
    let norm_root = normalize_path(root_raw);
    let norm_proj = normalize_path(&project.workspace_root);
    if norm_root.is_empty() || norm_proj.is_empty() {
        return None;
    }
    if norm_proj == norm_root {
        return Some(String::new());
    }
    let prefix = if norm_root == "/" {
        "/".to_owned()
    } else {
        format!("{norm_root}/")
    };
    norm_proj.strip_prefix(&prefix).map(str::to_owned)
}

fn is_repo_root(project: &ProjectRecord) -> bool {
    relative_repository_path(project).as_deref() == Some("")
}

fn select_representative<'a>(
    members: &[&'a ProjectRecord],
    preferred_environment_id: Option<&str>,
) -> Option<&'a ProjectRecord> {
    if let Some(env_id) = preferred_environment_id {
        let env_members: Vec<&'a ProjectRecord> = members
            .iter()
            .copied()
            .filter(|m| m.environment_id == env_id)
            .collect();
        if let Some(root) = env_members.iter().copied().find(|m| is_repo_root(m)) {
            return Some(root);
        }
        if let Some(first) = env_members.first().copied() {
            return Some(first);
        }
    }
    members
        .iter()
        .copied()
        .find(|m| is_repo_root(m))
        .or_else(|| members.first().copied())
}

fn derive_group_label(
    group_key: &str,
    representative: &ProjectRecord,
    members: &[&ProjectRecord],
    group_scratch: bool,
) -> String {
    if group_scratch && representative.is_scratch {
        return SCRATCH_PROJECT_LABEL.to_owned();
    }
    if members.len() <= 1 {
        return representative.title.clone();
    }
    let custom_titles: BTreeSet<&str> = members
        .iter()
        .filter(|m| {
            m.has_custom_title
                && !(m.repository_key.as_deref() == Some(group_key)
                    && relative_repository_path(m).is_some_and(|rel| !rel.is_empty()))
        })
        .map(|m| m.title.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if custom_titles.len() == 1
        && let Some(only) = custom_titles.into_iter().next()
    {
        return only.to_owned();
    }
    let display_names: BTreeSet<&str> = members
        .iter()
        .filter_map(|m| m.repository_display_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if display_names.len() == 1
        && let Some(only) = display_names.into_iter().next()
    {
        return only.to_owned();
    }
    representative
        .repository_display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&representative.title)
        .to_owned()
}

fn compare_project_groups(left: &ProjectGroupView, right: &ProjectGroupView) -> Ordering {
    // Non-archived first, then pinned first, then most recently updated, then key tie-break.
    left.archived
        .cmp(&right.archived)
        .then_with(|| right.pinned.cmp(&left.pinned))
        .then_with(|| right.latest_updated_at_ms.cmp(&left.latest_updated_at_ms))
        .then_with(|| left.group_key.cmp(&right.group_key))
}
