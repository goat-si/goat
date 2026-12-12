//! `import_goat1_threads` (#5518): GOAT 1 thread history into this host's store, through the
//! importer in `goat2_host_store::goat1_import`. This side knows where GOAT 1 lives, this host's
//! projects and providers, and runs one import at a time.

use std::path::{Path, PathBuf};

use goat2_contracts::{
    Goat1ImportReport, ModelSelection, ProjectId, ProjectText, ProviderInstanceId,
};
use goat2_host_store::goat1_import::{
    self, DATABASE_FILE, Goat1ImportError, Goat1ImportOptions, Goat1Projects, ProjectChoice,
};

use super::*;

/// Why an import did not run (a thread that could not be imported is in the report instead).
#[derive(Debug)]
pub enum Goat1ImportFailure {
    /// No GOAT 1 data folder, or no database in it.
    NotFound(String),
    /// The named folder is not an absolute path.
    Invalid(String),
    /// The source cannot be read now (GOAT 1 is writing it, it is not a GOAT 1 database) or this
    /// data folder cannot take writes.
    Unavailable(String),
}

/// GOAT 1 projects become this host's projects with the same folder.
struct HostProjects<'a> {
    projects: Option<&'a crate::projects::Projects>,
}

impl Goat1Projects for HostProjects<'_> {
    fn project_for(&mut self, title: &str, root: &str, dry_run: bool) -> ProjectChoice {
        let Some(projects) = self.projects else {
            return ProjectChoice::Missing;
        };
        if let Ok(Some(existing)) = projects.get_by_workspace_root(root, false) {
            return ProjectChoice::Matched(existing.id);
        }
        if !Path::new(root).is_dir() {
            return ProjectChoice::Missing;
        }
        if dry_run {
            return ProjectChoice::WouldCreate;
        }
        let title = ProjectText::parse(title)
            .or_else(|_| ProjectText::parse(&crate::projects::infer_project_title_from_path(root)));
        let Ok(title) = title else {
            return ProjectChoice::Missing;
        };
        let create = crate::projects::ProjectCreate {
            project_id: ProjectId::new(format!("project_{}", uuid::Uuid::new_v4().simple())),
            title,
            workspace_root: root.to_owned(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key: None,
        };
        match projects.bootstrap(create) {
            Ok((project, true)) => ProjectChoice::Created(project.id),
            Ok((project, false)) => ProjectChoice::Matched(project.id),
            Err(_) => ProjectChoice::Missing,
        }
    }
}

impl Host {
    /// Import GOAT 1 thread history from `from` (an absolute GOAT 1 `userdata` folder) or the
    /// first default GOAT 1 folder that has a database. `dry_run` reports and writes nothing.
    pub async fn import_goat1_threads(
        &self,
        from: Option<String>,
        dry_run: bool,
    ) -> Result<Goat1ImportReport, Goat1ImportFailure> {
        let source_dir = match from {
            Some(from) => {
                let path = PathBuf::from(from.trim());
                if !path.is_absolute() {
                    return Err(Goat1ImportFailure::Invalid(
                        "the GOAT 1 folder must be an absolute path".into(),
                    ));
                }
                path
            }
            None => crate::dev_import::user_home_dir()
                .map(|home| goat1_import::default_source_dirs(&home))
                .unwrap_or_default()
                .into_iter()
                .find(|dir| dir.join(DATABASE_FILE).is_file())
                .ok_or_else(|| {
                    Goat1ImportFailure::NotFound(
                        "no GOAT 1 data folder found (~/.goat/desktop/userdata); name it with --from"
                            .into(),
                    )
                })?,
        };
        let known_instances: Vec<ProviderInstanceId> = self
            .inner
            .providers
            .instance_ids()
            .into_iter()
            .map(ProviderInstanceId::new)
            .collect();
        let fallback_model =
            crate::mcp::remote_dispatch::resolve_outside_client_model_selection(self, None)
                .unwrap_or_else(|| ModelSelection {
                    instance_id: ProviderInstanceId::new("codex"),
                    model: crate::core::commands::DEFAULT_CODEX_MODEL.to_owned(),
                    options: None,
                });
        let data_dir = self.inner.opts.data_dir.clone();
        let default_cwd = crate::dev_import::user_home_dir()
            .unwrap_or_else(|| data_dir.clone())
            .to_string_lossy()
            .into_owned();
        let options = Goat1ImportOptions {
            source_dir,
            data_dir,
            dry_run,
            known_instances,
            fallback_model,
            default_cwd,
        };
        let host = self.clone();
        tokio::task::spawn_blocking(move || {
            // One import at a time: GOAT 1 and Dev imports share the host's import lock.
            let _guard = host
                .inner
                .dev_import_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let mut projects = HostProjects {
                projects: host
                    .inner
                    .forge
                    .projects()
                    .as_ref()
                    .ok()
                    .map(|p| p.as_ref()),
            };
            goat1_import::import(&options, host.inner.store.as_ref(), &mut projects)
        })
        .await
        .map_err(|e| Goat1ImportFailure::Unavailable(format!("the import stopped: {e}")))?
        .map_err(|e| match e {
            Goat1ImportError::NotFound => Goat1ImportFailure::NotFound(e.to_string()),
            Goat1ImportError::Source(detail) | Goat1ImportError::Target(detail) => {
                Goat1ImportFailure::Unavailable(detail)
            }
        })
    }
}
