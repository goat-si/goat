//! GOAT 1 projects as this host's projects (the GOAT 1 thread importer, #5518): the live project of
//! the same folder, or a new one titled as in GOAT 1 when the folder still exists. The importer
//! asks first ([Goat1Projects::find]) and creates only after it has read GOAT 1 unchanged.

use std::path::Path;

use goat2_contracts::{ProjectId, ProjectText};
use goat2_host_store::goat1_import::{Goat1Projects, ProjectChoice};

use super::{ProjectCreate, Projects, infer_project_title_from_path};

/// The GOAT 1 title, or one from the folder name when GOAT 1's is not a valid title.
fn title_for(title: &str, root: &str) -> Option<ProjectText> {
    ProjectText::parse(title)
        .or_else(|_| ProjectText::parse(&infer_project_title_from_path(root)))
        .ok()
}

impl Goat1Projects for &Projects {
    fn find(&mut self, title: &str, root: &str) -> ProjectChoice {
        // First, and bounded: the lookup below would wait for a drive that does not answer.
        if !crate::codex_import::folder_answers(Path::new(root)).unwrap_or(false) {
            return ProjectChoice::Missing;
        }
        if let Ok(Some(existing)) = self.get_by_workspace_root(root, false) {
            return ProjectChoice::Matched(existing.id);
        }
        if title_for(title, root).is_none() {
            return ProjectChoice::Missing;
        }
        ProjectChoice::WouldCreate
    }

    fn create(&mut self, id: &ProjectId, title: &str, root: &str) -> ProjectChoice {
        let Some(title) = title_for(title, root) else {
            return ProjectChoice::Missing;
        };
        // bootstrap looks the folder up again under the operations lock: a project made for the
        // same folder since find is matched, never duplicated.
        let create = ProjectCreate {
            project_id: id.clone(),
            title,
            workspace_root: root.to_owned(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        };
        match self.bootstrap(create) {
            Ok((project, true)) => ProjectChoice::Created(project.id),
            Ok((project, false)) => ProjectChoice::Matched(project.id),
            Err(_) => ProjectChoice::Missing,
        }
    }
}
