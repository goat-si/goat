//! Import GOAT 1 thread history into GOAT 2 (#5518): `goat2 import goat1` and the host command
//! `import_goat1_threads`.
//!
//! The GOAT 1 database is read without being written or locked ([source]). Each GOAT 1 thread that
//! is not deleted becomes a GOAT 2 thread with the same id (or a stable one derived from it), in
//! the GOAT 2 project with the same folder (created when the folder still exists), with its runs
//! and the items GOAT 1 shows converted ([convert]) and its attachment files copied into its blobs.
//! The runs are engine-less history: the next message starts a fresh engine session. Subagent
//! threads keep their parent link and side chats their main thread. Threads are built in a staging
//! store and installed one by one, so each appears whole or not at all ([stage]); new projects are
//! made only after the whole source was read unchanged, right before the install. A thread GOAT 2
//! already has is left alone, which makes a second run import only what is new.

mod convert;
mod source;
mod stage;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use goat2_contracts::{
    Goat1ImportReport, ItemId, ModelSelection, ParentRef, ProjectId, ProviderInstanceId, ThreadId,
};

use crate::history_import::{Counts, Staging, store_detail};
use crate::{StoreError, ThreadStore};

pub use source::{DATABASE_FILE, default_source_dirs};

/// What to import and how.
#[derive(Debug, Clone)]
pub struct Goat1ImportOptions {
    /// The GOAT 1 `userdata` folder holding `statev2.sqlite` (and `attachments/`).
    pub source_dir: PathBuf,
    /// The GOAT 2 data folder the store lives in: staging goes into its `threads/`.
    pub data_dir: PathBuf,
    /// Report what would be imported and write nothing.
    pub dry_run: bool,
    /// Provider instances of this GOAT 2. A thread on another instance gets `fallback_model`.
    pub known_instances: Vec<ProviderInstanceId>,
    /// The model this host gives new threads; absent when no provider is set up (a thread then
    /// keeps its GOAT 1 model).
    pub fallback_model: Option<ModelSelection>,
    /// Working folder for a thread whose GOAT 1 folders are unknown.
    pub default_cwd: String,
}

/// The GOAT 2 project a GOAT 1 project maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectChoice {
    /// An existing GOAT 2 project with the same folder.
    Matched(ProjectId),
    /// A GOAT 2 project created for the folder.
    Created(ProjectId),
    /// A project can be created for the folder (it still exists).
    WouldCreate,
    /// No project (the folder is gone): the threads are imported without one.
    Missing,
}

/// The project side of the import, which the host owns.
pub trait Goat1Projects {
    /// The GOAT 2 project for a GOAT 1 project titled `title` with folder `root`, creating
    /// nothing: [ProjectChoice::Matched], [ProjectChoice::WouldCreate] or [ProjectChoice::Missing].
    fn find(&mut self, title: &str, root: &str) -> ProjectChoice;
    /// Create project `id` titled `title` for `root`: [ProjectChoice::Created] with `id`, or
    /// anything else when it was not made (a project for the folder appeared since [Self::find],
    /// or the create failed).
    fn create(&mut self, id: &ProjectId, title: &str, root: &str) -> ProjectChoice;
}

#[derive(Debug, thiserror::Error)]
pub enum Goat1ImportError {
    /// No `statev2.sqlite` in the named folder, or in any default GOAT 1 folder.
    #[error(
        "no GOAT 1 database (statev2.sqlite) found; name the GOAT 1 userdata folder with --from"
    )]
    NotFound,
    /// The request names the GOAT 1 folder with a relative path.
    #[error("{0}")]
    Invalid(String),
    /// The source could not be read, is not a GOAT 1 database, or changed while it was read.
    #[error("{0}")]
    Source(String),
    /// This GOAT 2 data folder cannot take the import.
    #[error("{0}")]
    Target(String),
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// What a host knows when it is asked to import (`import_goat1_threads`).
#[derive(Debug, Clone)]
pub struct HostImport {
    /// The GOAT 1 `userdata` folder as the caller named it (absolute), or `None` for the first
    /// of [default_source_dirs] that holds a database.
    pub from: Option<String>,
    pub dry_run: bool,
    /// The person's home folder: where the default GOAT 1 folders are, and the working folder of
    /// threads whose GOAT 1 folders are unknown.
    pub home: Option<PathBuf>,
    /// This host's data folder.
    pub data_dir: PathBuf,
    /// This host's provider instance ids.
    pub known_instances: Vec<String>,
    pub fallback_model: Option<ModelSelection>,
}

/// No project list (`None`): imported threads come without a project.
impl<T: Goat1Projects> Goat1Projects for Option<T> {
    fn find(&mut self, title: &str, root: &str) -> ProjectChoice {
        match self {
            Some(projects) => projects.find(title, root),
            None => ProjectChoice::Missing,
        }
    }
    fn create(&mut self, id: &ProjectId, title: &str, root: &str) -> ProjectChoice {
        match self {
            Some(projects) => projects.create(id, title, root),
            None => ProjectChoice::Missing,
        }
    }
}

/// [import] for a host: find the GOAT 1 folder, then import into `store` with the host's
/// `projects`. Blocking. The host runs one import at a time (it holds its import lock, shared
/// with the Dev import, around this call).
pub fn import_for_host(
    request: HostImport,
    store: &dyn ThreadStore,
    projects: &mut dyn Goat1Projects,
) -> Result<Goat1ImportReport, Goat1ImportError> {
    let source_dir = match request.from.as_deref().map(str::trim) {
        Some(from) => {
            let path = PathBuf::from(from);
            if !path.is_absolute() {
                return Err(Goat1ImportError::Invalid(
                    "the GOAT 1 folder must be an absolute path".into(),
                ));
            }
            path
        }
        None => request
            .home
            .as_deref()
            .map(default_source_dirs)
            .unwrap_or_default()
            .into_iter()
            .find(|dir| dir.join(DATABASE_FILE).is_file())
            .ok_or(Goat1ImportError::NotFound)?,
    };
    let default_cwd = request
        .home
        .as_deref()
        .unwrap_or(&request.data_dir)
        .to_string_lossy()
        .into_owned();
    let options = Goat1ImportOptions {
        source_dir,
        data_dir: request.data_dir,
        dry_run: request.dry_run,
        known_instances: request
            .known_instances
            .into_iter()
            .map(ProviderInstanceId::new)
            .collect(),
        fallback_model: request.fallback_model,
        default_cwd,
    };
    import(&options, store, projects)
}

impl convert::Messages for source::Source {
    fn message(&self, id: &str) -> Option<serde_json::Value> {
        source::Source::message(self, id)
    }
    fn assistant_messages(&self, run: &str) -> Vec<serde_json::Value> {
        source::Source::assistant_messages(self, run)
    }
}

/// The GOAT 1 parent of a subagent thread (`OrchestrationV2AppThreadLineage`).
fn subagent_parent(payload: &serde_json::Value) -> Option<&str> {
    let lineage = payload.get("lineage")?;
    (lineage.get("relationshipToParent")?.as_str()? == "subagent")
        .then(|| lineage.get("parentThreadId")?.as_str())
        .flatten()
}

/// Thread indexes with every parent before its children, otherwise oldest first.
fn parents_first(threads: &[source::V1Thread], parents: &HashMap<&str, &str>) -> Vec<usize> {
    let depth = |id: &str| {
        let mut depth = 0usize;
        let mut at = id;
        // A cycle in the source stops at this depth instead of looping.
        while let Some(parent) = parents.get(at) {
            depth += 1;
            if depth >= 64 {
                break;
            }
            at = parent;
        }
        depth
    };
    let mut order: Vec<(usize, usize)> = threads
        .iter()
        .enumerate()
        .map(|(index, t)| (depth(&t.id), index))
        .collect();
    order.sort();
    order.into_iter().map(|(_, index)| index).collect()
}

/// Import from `options.source_dir` into `store` (the live store of `options.data_dir`). Blocking:
/// call it off an async runtime. A thread that cannot be imported is counted and named in the
/// report; an unreadable source, or one that changes while it is read, fails the whole import
/// before anything is installed.
pub fn import(
    options: &Goat1ImportOptions,
    store: &dyn ThreadStore,
    projects: &mut dyn Goat1Projects,
) -> Result<Goat1ImportReport, Goat1ImportError> {
    if !options.dry_run
        && let Some(refusal) = store.write_refusal()
    {
        return Err(Goat1ImportError::Target(refusal));
    }
    let source = source::Source::open(&options.source_dir, &options.data_dir.join("threads"))?;
    let v1_projects = source.projects()?;
    let threads = source.threads()?;
    let started_by = source.subagent_items()?;
    let mut report = Goat1ImportReport {
        dry_run: options.dry_run,
        threads_found: count(threads.len()),
        ..Goat1ImportReport::default()
    };
    let ids: HashMap<String, ThreadId> = threads
        .iter()
        .map(|t| (t.id.clone(), convert::goat2_thread_id(&t.id)))
        .collect();
    let parents: HashMap<&str, &str> = threads
        .iter()
        .filter_map(|t| {
            let parent = subagent_parent(&t.payload).filter(|p| ids.contains_key(*p))?;
            (parent != t.id).then_some((t.id.as_str(), parent))
        })
        .collect();
    let files = source.attachment_files();
    let ctx = convert::Context {
        ids: &ids,
        known_instances: &options.known_instances,
        fallback_model: options.fallback_model.as_ref(),
        default_cwd: &options.default_cwd,
    };
    let staging = if options.dry_run {
        None
    } else {
        Some(Staging::open(&options.data_dir, stage::IMPORTER).map_err(Goat1ImportError::Target)?)
    };
    let mut project_of: HashMap<String, (Option<ProjectId>, Option<String>)> = HashMap::new();
    // Projects to create once the source is known to be unchanged: id, title, folder.
    let mut new_projects: Vec<(ProjectId, String, String)> = Vec::new();
    let mut staged: Vec<(ThreadId, String, Counts, Option<ProjectId>)> = Vec::new();

    for index in parents_first(&threads, &parents) {
        let thread = &threads[index];
        let id = ids[&thread.id].clone();
        if store.card(&id).is_some() {
            report.threads_already_present += 1;
            continue;
        }
        let (project_id, project_root) = project_of
            .entry(thread.project_id.clone())
            .or_insert_with(|| match v1_projects.get(&thread.project_id) {
                None => (None, None),
                Some(project) => {
                    let id = match projects.find(&project.title, &project.root) {
                        ProjectChoice::Matched(id) => {
                            report.projects_matched += 1;
                            Some(id)
                        }
                        ProjectChoice::WouldCreate | ProjectChoice::Created(_)
                            if options.dry_run =>
                        {
                            report.projects_created += 1;
                            None
                        }
                        ProjectChoice::WouldCreate | ProjectChoice::Created(_) => {
                            let id = ProjectId::new(format!(
                                "project_{}",
                                uuid::Uuid::new_v4().simple()
                            ));
                            new_projects.push((
                                id.clone(),
                                project.title.clone(),
                                project.root.clone(),
                            ));
                            Some(id)
                        }
                        ProjectChoice::Missing => None,
                    };
                    (id, Some(project.root.clone()))
                }
            })
            .clone();
        let parent = parents.get(thread.id.as_str()).map(|parent| {
            let by_item = started_by
                .get(&thread.id)
                .map(|item| ItemId::new(item.clone()))
                .unwrap_or_else(|| ItemId::new(format!("goat1-subagent-{}", thread.id)));
            ParentRef::new(ids[*parent].clone(), by_item)
        });
        let rows = source
            .runs(&thread.id)
            .and_then(|runs| Ok((runs, source.items(&thread.id)?)));
        let (runs, items) = match rows {
            Ok(rows) => rows,
            Err(detail) => {
                report.threads_failed += 1;
                report.problem(&thread.id, detail);
                continue;
            }
        };
        let placement = convert::Placement {
            project_id: project_id.clone(),
            project_root,
            parent,
        };
        let plan = convert::thread(thread, &runs, &items, placement, &ctx, &source);
        for note in &plan.notes {
            report.problem(&thread.id, note.clone());
        }
        report.items_skipped = report.items_skipped.saturating_add(plan.items_skipped);
        match &staging {
            None => {
                report.threads_imported += 1;
                report.runs_imported = report.runs_imported.saturating_add(count(plan.runs.len()));
                report.items_imported = report
                    .items_imported
                    .saturating_add(count(plan.item_count()));
                for attachment in plan.attachment_ids() {
                    match files.find(attachment) {
                        Some((_, len)) if *len <= source::MAX_ATTACHMENT_BYTES => {
                            report.attachments_copied += 1;
                        }
                        _ => report.attachments_skipped += 1,
                    }
                }
            }
            Some(staging) => match stage::stage_thread(staging, &plan, &files) {
                Ok(counts) => staged.push((id, thread.id.clone(), counts, project_id)),
                Err(detail) => {
                    report.threads_failed += 1;
                    report.problem(&thread.id, detail);
                }
            },
        }
    }

    let Some(staging) = staging else {
        return Ok(report);
    };
    // Nothing is installed from a database that changed while it was read.
    source.verify_unchanged()?;
    let root = staging.close().map_err(Goat1ImportError::Target)?;
    // Only now are new projects made. One that was not made keeps its threads out; the next run
    // imports them under whatever project it then finds for the folder.
    let mut unmade: HashSet<ProjectId> = HashSet::new();
    for (id, title, folder) in new_projects {
        match projects.create(&id, &title, &folder) {
            ProjectChoice::Created(made) if made == id => report.projects_created += 1,
            _ => {
                unmade.insert(id);
            }
        }
    }
    for (id, v1_id, counts, project) in staged {
        if project.as_ref().is_some_and(|p| unmade.contains(p)) {
            report.threads_failed += 1;
            report.problem(
                &v1_id,
                "the GOAT 2 project for its folder could not be created; run the import again",
            );
            continue;
        }
        match store.restore_from_staged_dir(&id, &root.thread_dir(&id)) {
            Ok(_) => {
                report.threads_imported += 1;
                report.runs_imported = report.runs_imported.saturating_add(counts.runs);
                report.items_imported = report.items_imported.saturating_add(counts.items);
                report.items_skipped = report.items_skipped.saturating_add(counts.items_skipped);
                report.attachments_copied = report
                    .attachments_copied
                    .saturating_add(counts.attachments_copied);
                report.attachments_skipped = report
                    .attachments_skipped
                    .saturating_add(counts.attachments_skipped);
            }
            Err(StoreError::ThreadExists(_)) => report.threads_already_present += 1,
            Err(e) => {
                report.threads_failed += 1;
                report.problem(
                    &v1_id,
                    format!("the thread could not be installed: {}", store_detail(&e)),
                );
            }
        }
    }
    Ok(report)
}
