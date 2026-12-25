//! The `list_codex_threads` and `import_codex_threads` commands (#7315) without the running host: the
//! host names its store, providers and projects in a [CodexImport] and runs it off its async runtime.
//! Kept out of goat2-host-core (`host-core-src-lines` ratchet).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::{CodexCatalogCursor, EngineDriver, ModelSelection, RuntimeMode, ThreadId};
use goat2_host_engines::providers::{ProviderInstance, Providers, settings};
use goat2_host_projects::Projects;
use goat2_host_projects::codex_import::{self as importer, Engine, Known};
use goat2_host_service::service::opencodex_child_link::effective_codex_home;

use crate::api::{CommandValue, Reason};
use crate::store::ThreadStore;
use crate::thread_actions::read_delete_receipts;

pub enum Step {
    List {
        archived: Option<bool>,
        before: Option<CodexCatalogCursor>,
    },
    Import {
        thread_ids: Vec<String>,
    },
}

pub struct CodexImport {
    pub data_dir: PathBuf,
    pub default_cwd: String,
    /// The host's default for new threads, used when no Codex provider reads this Codex home.
    pub fallback_model: Option<ModelSelection>,
    pub providers: Arc<Providers>,
}

/// The Codex home an instance keeps its sessions in. Only the default instance follows CODEX_HOME.
fn sessions_home(instance: &ProviderInstance, person_home: &Path) -> Option<PathBuf> {
    match instance.config.get(settings::HOME_PATH) {
        Some(path) => settings::expand_home(path),
        None if instance.instance_id == instance.driver => Some(effective_codex_home(person_home)),
        None => Some(person_home.join(".codex")),
    }
}

impl CodexImport {
    /// The Codex instance whose sessions are in `codex_home`, the driver's default one first.
    fn codex_instance(&self, codex_home: &Path, person_home: &Path) -> Option<ProviderInstance> {
        let real = |path: &Path| std::fs::canonicalize(path).ok();
        let wanted = real(codex_home)?;
        let mut found: Vec<ProviderInstance> = (self.providers.instance_ids().iter())
            .filter_map(|id| self.providers.instance(id))
            .filter(|i| i.enabled && i.driver == EngineDriver::Codex.driver_kind())
            .filter(|i| {
                sessions_home(i, person_home).and_then(|home| real(&home)) == Some(wanted.clone())
            })
            .collect();
        found.sort_by_key(|i| i.instance_id != i.driver);
        found.into_iter().next()
    }

    /// The model a session goes on with: its own when the instance lists it, else the default. An
    /// instance that was not probed yet lists nothing; the session then keeps its own.
    fn model(&self, instance_id: &str, last: Option<&str>) -> Option<ModelSelection> {
        let listed = |model: &&str| {
            self.providers.current().is_some_and(|list| {
                list.iter()
                    .filter(|entry| entry.instance_id.as_str() == instance_id)
                    .any(|entry| entry.probe.models.iter().any(|m| m.slug == **model))
            })
        };
        let model = match last.filter(listed) {
            Some(model) => model.to_owned(),
            None => {
                (self.providers.default_model(instance_id)).or_else(|| last.map(str::to_owned))?
            }
        };
        Some(ModelSelection {
            instance_id: instance_id.into(),
            model,
            options: None,
        })
    }

    /// Runs one step (blocking). `one_import` is the host's import lock, shared with the other
    /// imports. `installed` runs for each new thread. An error is the refusal's reason and message.
    pub fn run(
        self,
        step: Step,
        one_import: &Mutex<()>,
        store: &dyn ThreadStore,
        projects: &Result<Arc<Projects>, String>,
        installed: &dyn Fn(&ThreadId),
    ) -> Result<CommandValue, (Reason, String)> {
        let unavailable = |message: String| (Reason::NotAvailable, message);
        let person_home = goat2_host_service::config::home_dir()
            .ok_or_else(|| unavailable("This user has no home folder.".into()))?;
        let codex_home = effective_codex_home(&person_home);
        let instance = self.codex_instance(&codex_home, &person_home);
        let resumed = instance.as_ref().map(|i| i.instance_id.as_str());
        let fallback = (resumed.and_then(|id| self.model(id, None)))
            .or_else(|| self.fallback_model.clone())
            .ok_or_else(|| unavailable("Set up a provider first, then import again.".into()))?;
        let engine = |last: Option<&str>| match resumed.and_then(|id| self.model(id, last)) {
            Some(model_selection) => Engine {
                model_selection,
                resumes: true,
            },
            None => Engine {
                model_selection: fallback.clone(),
                resumes: false,
            },
        };
        // Taken before the threads and receipts are read, so a delete while this import waited is seen.
        let _one_import = matches!(step, Step::Import { .. })
            .then(|| one_import.lock().unwrap_or_else(PoisonError::into_inner));
        let engine_sessions = (store.cards().into_iter())
            .filter_map(|card| card.engine_ref)
            .filter(|engine| engine.driver == EngineDriver::Codex)
            .map(|engine| engine.id)
            .collect();
        // Without the receipts a restorable delete could be overwritten by a new import.
        let recently_deleted: HashSet<ThreadId> = read_delete_receipts(&self.data_dir)
            .map_err(|e| unavailable(format!("Deleted threads could not be read: {}", e.kind())))?
            .into_iter()
            .map(|receipt| receipt.thread_id)
            .collect();
        let host = importer::Host {
            codex_home,
            person_home: Some(person_home),
            data_dir: self.data_dir.clone(),
            default_cwd: self.default_cwd.clone(),
            runtime_mode: RuntimeMode::FullAccess,
            known: Known {
                engine_sessions,
                recently_deleted,
            },
            folder: &importer::folder_answers,
            engine: &engine,
        };
        let mut projects = projects.as_ref().ok().map(|p| &**p);
        match step {
            Step::List { archived, before } => {
                let catalog =
                    importer::catalog(&host, store, &mut projects, archived, before.as_ref());
                Ok(CommandValue {
                    codex_catalog: Some(Box::new(catalog)),
                    ..CommandValue::default()
                })
            }
            Step::Import { thread_ids } => {
                importer::import(&host, store, &mut projects, &thread_ids, installed)
                    .map(|report| CommandValue {
                        codex_import: Some(Box::new(report)),
                        ..CommandValue::default()
                    })
                    .map_err(unavailable)
            }
        }
    }
}
