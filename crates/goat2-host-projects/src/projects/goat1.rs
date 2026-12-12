//! GOAT 1 projects as this host's projects (the GOAT 1 thread importer, #5518): the live project of
//! the same folder, or a new one titled as in GOAT 1 when the folder still exists.

use std::path::Path;

use goat2_contracts::{ProjectId, ProjectText};
use goat2_host_store::goat1_import::{Goat1Projects, ProjectChoice};

use super::{ProjectCreate, Projects, infer_project_title_from_path};

impl Goat1Projects for &Projects {
    fn project_for(&mut self, title: &str, root: &str, dry_run: bool) -> ProjectChoice {
        if let Ok(Some(existing)) = self.get_by_workspace_root(root, false) {
            return ProjectChoice::Matched(existing.id);
        }
        if !Path::new(root).is_dir() {
            return ProjectChoice::Missing;
        }
        if dry_run {
            return ProjectChoice::WouldCreate;
        }
        let title = ProjectText::parse(title)
            .or_else(|_| ProjectText::parse(&infer_project_title_from_path(root)));
        let Ok(title) = title else {
            return ProjectChoice::Missing;
        };
        // bootstrap looks the folder up again under the operations lock, so a concurrent create
        // of the same folder is matched rather than duplicated.
        let create = ProjectCreate {
            project_id: ProjectId::new(format!("project_{}", uuid::Uuid::new_v4().simple())),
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
