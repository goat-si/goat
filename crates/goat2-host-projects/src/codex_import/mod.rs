//! Lists and imports the conversations of the Codex apps (#7315, `list_codex_threads` and
//! `import_codex_threads`).
//!
//! The Codex home is only read ([home]). A conversation becomes the GOAT 2 thread `codex-<uuid>`,
//! so a second import leaves it alone. An active one keeps its Codex session: the next message
//! resumes it. Codex refuses to resume an archived one, and unarchiving would move the person's
//! file, so that one hands its history to a new session instead.

pub mod convert;
pub mod home;
pub mod rollout;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{
    CODEX_CATALOG_MAX_THREADS, CODEX_CATALOG_TITLE_MAX_CHARS, CodexCatalog, CodexCatalogCursor,
    CodexCatalogProject, CodexCatalogThread, CodexImportProblem, CodexImportProblemReason as Why,
    CodexImportReport, EngineConfig, EngineDriver, EngineRef, FollowUpMode, ModelSelection,
    ProjectId, RunId, RuntimeMode, ThreadCreated, ThreadId, ThreadKind, codex_thread_id,
};
use goat2_host_store::goat1_import::{Goat1Projects, ProjectChoice};
use goat2_host_store::history_import::{Clock, Counts, RunPlan, Staging, StagingRoot};
use goat2_host_store::{StoreError, ThreadStore};

use convert::Converter;
use home::{Desktop, Head, Origin, ProjectFolder, SessionFile};
use rollout::Line;

/// Largest session file imported.
const FILE_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// A batch stops after the file that brings it to this many bytes.
const BATCH_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// A session whose last turn is open counts as running this long after its last write.
const IN_USE_FOR: Duration = Duration::from_secs(10 * 60);
/// Lines read to find the first message of a conversation without a name.
const TITLE_LINES_MAX: usize = 60;

/// What the host knows about the conversations it already has.
pub struct Known {
    /// Codex session ids GOAT 2 threads run on.
    pub engine_sessions: HashSet<String>,
    /// Threads deleted a short time ago, which can still be restored.
    pub recently_deleted: HashSet<ThreadId>,
}

/// The engine an imported thread runs on.
pub struct Engine {
    pub model_selection: ModelSelection,
    /// The provider runs Codex on the home that was read, so it can resume the session.
    pub resumes: bool,
}

/// The host side of an import.
pub struct Host<'a> {
    pub codex_home: PathBuf,
    pub person_home: Option<PathBuf>,
    pub data_dir: PathBuf,
    /// Working folder of a conversation whose own folder is gone.
    pub default_cwd: String,
    pub runtime_mode: RuntimeMode,
    pub known: Known,
    /// The engine for a conversation whose last model was this one.
    pub engine: &'a dyn Fn(Option<&str>) -> Engine,
}

fn millis(at: SystemTime) -> String {
    DateTime::<Utc>::from(at).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(goat2_contracts::text::clamp_chars(
        line,
        CODEX_CATALOG_TITLE_MAX_CHARS,
    ))
}

/// The first message of a conversation.
fn first_message(file: &SessionFile) -> Option<String> {
    let mut converter = Converter::new(ThreadId::new("title"), Clock::default());
    let (mut left, mut found) = (TITLE_LINES_MAX, None);
    let _ = rollout::read(&file.path, &mut |line| {
        if let Line::Record(record) = line {
            found = converter.first_user_text(&record);
        }
        left -= 1;
        if found.is_some() || left == 0 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    found
}

fn title_for(file: &SessionFile, desktop: &Desktop) -> String {
    desktop
        .name(&file.id)
        .and_then(title)
        .or_else(|| first_message(file).as_deref().and_then(title))
        .unwrap_or_else(|| "Codex".to_owned())
}

/// One page of the conversations that are not in GOAT 2 yet, newest first. Blocking.
pub fn catalog(
    host: &Host<'_>,
    store: &dyn ThreadStore,
    projects: &mut dyn Goat1Projects,
    archived: Option<bool>,
    before: Option<&CodexCatalogCursor>,
) -> CodexCatalog {
    let mut out = CodexCatalog {
        home_found: host.codex_home.is_dir(),
        ..CodexCatalog::default()
    };
    let files = home::session_files(&host.codex_home);
    home::forget_missing(&host.codex_home, &files);
    let mut rows: Vec<(String, SessionFile, Arc<Head>)> = Vec::new();
    for file in files.into_values() {
        let Some(thread) = codex_thread_id(&file.id) else {
            continue;
        };
        if store.card(&thread).is_some() {
            out.already_imported += 1;
            continue;
        }
        if host.known.recently_deleted.contains(&thread) {
            out.recently_deleted += 1;
            continue;
        }
        let Some(head) = home::head(&file) else {
            out.left_out.unreadable += 1;
            continue;
        };
        match head.origin {
            Origin::Subagent => out.left_out.subagents += 1,
            Origin::Automated => out.left_out.automated += 1,
            Origin::OtherApp => out.left_out.other_apps += 1,
            Origin::Person if host.known.engine_sessions.contains(&file.id) => {
                out.left_out.in_goat += 1;
            }
            Origin::Person => rows.push((millis(file.modified), file, head)),
        }
    }
    rows.retain(|(updated_at, file, _)| {
        archived.is_none_or(|wanted| wanted == file.archived)
            && before.is_none_or(|cursor| {
                (updated_at.as_str(), file.id.as_str())
                    < (cursor.updated_at.as_str(), cursor.id.as_str())
            })
    });
    rows.sort_by(|a, b| (&b.0, &b.1.id).cmp(&(&a.0, &a.1.id)));
    let more = rows.len() > CODEX_CATALOG_MAX_THREADS;
    rows.truncate(CODEX_CATALOG_MAX_THREADS);
    if more {
        out.next = rows.last().map(|(updated_at, file, _)| CodexCatalogCursor {
            updated_at: updated_at.clone(),
            id: file.id.clone(),
        });
    }
    let desktop = Desktop::read(&host.codex_home);
    let mut listed: HashSet<String> = HashSet::new();
    for (updated_at, file, head) in rows {
        let project = project_of(host, &desktop, &file.id, &head.cwd);
        if let Some(folder) = &project
            && listed.insert(folder.root.clone())
        {
            let found = projects.find(&folder.title, &folder.root);
            out.projects.push(CodexCatalogProject {
                key: folder.root.clone(),
                title: goat2_contracts::text::clamp_chars(
                    &folder.title,
                    CODEX_CATALOG_TITLE_MAX_CHARS,
                ),
                folder: folder.root.clone(),
                exists: found != ProjectChoice::Missing,
                project_id: match found {
                    ProjectChoice::Matched(id) => Some(id),
                    _ => None,
                },
            });
        }
        out.threads.push(CodexCatalogThread {
            title: title_for(&file, &desktop),
            project_key: project.map(|p| p.root),
            archived: file.archived,
            updated_at,
            size_bytes: file.size,
            id: file.id,
        });
    }
    out
}

fn project_of(host: &Host<'_>, desktop: &Desktop, id: &str, cwd: &str) -> Option<ProjectFolder> {
    desktop.project(id, cwd, &host.codex_home, host.person_home.as_deref())
}

/// Finds or makes the project of a folder, once for each folder of a batch.
struct ProjectIds<'a> {
    projects: &'a mut dyn Goat1Projects,
    made: HashMap<String, Result<Option<ProjectId>, ()>>,
    created: u32,
}

impl ProjectIds<'_> {
    /// The project's id, `None` when the folder is gone, or an error when it could not be made.
    fn id(&mut self, folder: &ProjectFolder) -> Result<Option<ProjectId>, ()> {
        if let Some(known) = self.made.get(&folder.root) {
            return known.clone();
        }
        let id = match self.projects.find(&folder.title, &folder.root) {
            ProjectChoice::Matched(id) => Ok(Some(id)),
            ProjectChoice::Missing => Ok(None),
            ProjectChoice::WouldCreate | ProjectChoice::Created(_) => {
                let id = ProjectId::new(format!("project_{}", uuid::Uuid::new_v4().simple()));
                match self.projects.create(&id, &folder.title, &folder.root) {
                    ProjectChoice::Created(id) => {
                        self.created += 1;
                        Ok(Some(id))
                    }
                    ProjectChoice::Matched(id) => Ok(Some(id)),
                    ProjectChoice::WouldCreate | ProjectChoice::Missing => Err(()),
                }
            }
        };
        self.made.insert(folder.root.clone(), id.clone());
        id
    }
}

/// The size and time of the file now.
fn state(file: &SessionFile) -> Option<(u64, SystemTime)> {
    let meta = std::fs::symlink_metadata(&file.path).ok()?;
    meta.is_file().then(|| {
        (
            meta.len(),
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        )
    })
}

/// Drives whose folders did not answer lately: when, and how many folders.
type Silent = HashMap<PathBuf, (Instant, u8)>;
/// A drive is not asked again for this long, after this many of its folders did not answer.
const SILENT_FOR: Duration = Duration::from_secs(60);
const SILENT_FOLDERS: u8 = 2;

/// Whether `path` is a folder. One on a drive that does not answer counts as missing, so it cannot hold
/// up the list or the import.
pub(crate) fn is_folder(path: &Path) -> bool {
    static SILENT: LazyLock<Mutex<Silent>> = LazyLock::new(Default::default);
    let folder = path.to_owned();
    ask(&SILENT, path, || {
        goat2_engine_api::fs_gate::probe_blocking(path, move || folder.is_dir()).ok()
    })
}

/// `probe` answers nothing when the drive did not answer in time.
fn ask(silent: &Mutex<Silent>, path: &Path, probe: impl FnOnce() -> Option<bool>) -> bool {
    // As in /Volumes/share, /mnt/share or /Users/name.
    let drive: PathBuf = path.components().take(3).collect();
    let known = || silent.lock().unwrap_or_else(PoisonError::into_inner);
    let given_up = known()
        .get(&drive)
        .is_some_and(|(at, folders)| *folders >= SILENT_FOLDERS && at.elapsed() < SILENT_FOR);
    if given_up {
        return false;
    }
    let answer = probe();
    if answer.is_some() {
        known().remove(&drive);
    } else {
        let mut known = known();
        let entry = known.entry(drive).or_insert((Instant::now(), 0));
        *entry = (Instant::now(), entry.1.saturating_add(1));
    }
    answer.unwrap_or(false)
}

/// What one reading of the whole session tells.
struct Scan {
    /// The model of the last turn.
    model: Option<String>,
    /// The last turn has not ended.
    open: bool,
    /// The person took turns back.
    rewound: bool,
}

fn scan(file: &SessionFile) -> std::io::Result<Scan> {
    let mut converter = Converter::new(ThreadId::new("scan"), Clock::default());
    let mut rewound = false;
    rollout::read(&file.path, &mut |line| {
        if let Line::Record(record) = line {
            converter.mark(&record);
            rewound |= convert::takes_back(&record);
        }
        ControlFlow::Continue(())
    })?;
    Ok(Scan {
        model: converter.model.take(),
        open: converter.in_turn(),
        rewound,
    })
}

/// The runs, counted from 1, that the person took back in Codex.
fn taken_back(file: &SessionFile) -> std::io::Result<HashSet<u32>> {
    let mut converter = Converter::new(ThreadId::new("scan"), Clock::default());
    rollout::read(&file.path, &mut |line| {
        if let Line::Record(record) = line {
            converter.record(&record);
        }
        ControlFlow::Continue(())
    })?;
    Ok(converter.taken_back)
}

/// Write one conversation into the staging store.
fn stage(
    host: &Host<'_>,
    staging: &Staging,
    thread: &ThreadId,
    file: &SessionFile,
    desktop: &Desktop,
    projects: &mut ProjectIds<'_>,
) -> Result<Counts, Why> {
    if file.size > FILE_MAX_BYTES {
        return Err(Why::TooLarge);
    }
    let before = state(file).ok_or(Why::NotFound)?;
    let head = home::head(file).ok_or(Why::Unreadable)?;
    // The list leaves these out too.
    if head.origin != Origin::Person {
        return Err(Why::NotFound);
    }
    let Scan {
        model,
        open,
        rewound,
    } = scan(file).map_err(|_| Why::Unreadable)?;
    let gone = if rewound {
        taken_back(file).map_err(|_| Why::Unreadable)?
    } else {
        HashSet::new()
    };
    let quiet = SystemTime::now()
        .duration_since(before.1)
        .is_ok_and(|age| age > IN_USE_FOR);
    if (open && !quiet) || state(file) != Some(before) {
        return Err(Why::InUse);
    }
    // Only now, with the file read once, is a project made for it.
    let project = project_of(host, desktop, &file.id, &head.cwd);
    let project_id = match &project {
        Some(folder) => projects.id(folder).map_err(|()| Why::NotWritten)?,
        None => None,
    };
    let cwd = [
        Some(head.cwd.as_str()),
        project.as_ref().map(|p| p.root.as_str()),
    ]
    .into_iter()
    .flatten()
    .find(|folder| Path::new(folder).is_absolute() && is_folder(Path::new(folder)))
    .unwrap_or(&host.default_cwd)
    .to_owned();
    let engine = (host.engine)(model.as_deref());
    let resumes = engine.resumes && !file.archived;
    let mut clock = Clock::default();
    let created_at = clock.at(&[Some(&head.started_at)]);
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title_for(file, desktop),
        project_id,
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: resumes.then(|| EngineRef {
            driver: EngineDriver::Codex,
            id: file.id.clone(),
        }),
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig::new(engine.model_selection, host.runtime_mode.clone(), cwd),
        follow_up_mode: FollowUpMode::Steer,
    };
    let refused = |detail: String| {
        tracing::warn!(thread = %thread, detail, "a Codex conversation was not imported");
        Why::NotWritten
    };
    staging
        .create(thread, created, &created_at)
        .map_err(refused)?;
    let mut converter = Converter::new(thread.clone(), clock);
    let mut counts = Counts::default();
    let mut last: Option<(RunId, String)> = None;
    let mut failed = None;
    let mut place = 0u32;
    let mut write = |run: Option<RunPlan>| -> ControlFlow<()> {
        let Some(run) = run else {
            return ControlFlow::Continue(());
        };
        place += 1;
        if gone.contains(&place) {
            return ControlFlow::Continue(());
        }
        if let Err(detail) = staging.run(thread, &run, &|_| None, &mut counts) {
            failed = Some(detail);
            return ControlFlow::Break(());
        }
        last = Some((run.run_id, run.finish_at));
        ControlFlow::Continue(())
    };
    let mut skipped = 0u32;
    rollout::read(&file.path, &mut |line| match line {
        Line::Record(record) => write(converter.record(&record)),
        Line::Skipped => {
            skipped = skipped.saturating_add(1);
            ControlFlow::Continue(())
        }
    })
    .map_err(|_| Why::Unreadable)?;
    let _ = write(converter.finish());
    if let Some(detail) = failed {
        return Err(refused(detail));
    }
    counts.items_skipped = counts
        .items_skipped
        .saturating_add(skipped)
        .saturating_add(converter.skipped);
    if !resumes && let Some((head, at)) = &last {
        staging.carry_over(thread, head, at).map_err(refused)?;
    }
    if file.archived {
        let at = converter.time(&millis(file.modified));
        staging.archive(thread, &at).map_err(refused)?;
    }
    // Codex wrote to it meanwhile: what was read may end in the middle of a turn.
    if state(file) != Some(before) {
        return Err(Why::InUse);
    }
    Ok(counts)
}

/// Import conversations by id. Blocking; the host runs one import at a time. `installed` runs for
/// each thread that is new in GOAT 2. An error is a data folder that cannot take the import.
pub fn import(
    host: &Host<'_>,
    store: &dyn ThreadStore,
    projects: &mut dyn Goat1Projects,
    ids: &[String],
    installed: &dyn Fn(&ThreadId),
) -> Result<CodexImportReport, String> {
    if let Some(refusal) = store.write_refusal() {
        return Err(refusal);
    }
    let files = home::session_files(&host.codex_home);
    let desktop = Desktop::read(&host.codex_home);
    let mut report = CodexImportReport::default();
    let mut projects = ProjectIds {
        projects,
        made: HashMap::new(),
        created: 0,
    };
    let staging = Staging::open(&host.data_dir, "codex")?;
    let mut staged: Vec<(String, ThreadId, Counts)> = Vec::new();
    let mut seen: HashSet<ThreadId> = HashSet::new();
    let mut read = 0u64;
    let mut problems = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        if read >= BATCH_MAX_BYTES {
            report.not_reached = ids[index..].to_vec();
            break;
        }
        let Some(thread) = codex_thread_id(id) else {
            problems.push((id.clone(), Why::NotFound));
            continue;
        };
        if !seen.insert(thread.clone()) {
            continue;
        }
        if store.card(&thread).is_some() {
            report.already_present += 1;
            continue;
        }
        if host.known.recently_deleted.contains(&thread) {
            problems.push((id.clone(), Why::RecentlyDeleted));
            continue;
        }
        // Another GOAT 2 thread already runs this session.
        if (host.known.engine_sessions).contains(&id.to_ascii_lowercase()) {
            report.already_present += 1;
            continue;
        }
        let Some(file) = files.get(&id.to_ascii_lowercase()) else {
            problems.push((id.clone(), Why::NotFound));
            continue;
        };
        read = read.saturating_add(file.size.min(FILE_MAX_BYTES));
        match stage(host, &staging, &thread, file, &desktop, &mut projects) {
            Ok(counts) => staged.push((id.clone(), thread, counts)),
            Err(why) => problems.push((id.clone(), why)),
        }
    }
    report.projects_created = projects.created;
    let root: StagingRoot = staging.close()?;
    for (id, thread, counts) in staged {
        match store.restore_from_staged_dir(&thread, &root.thread_dir(&thread)) {
            Ok(_) => {
                installed(&thread);
                report.imported += 1;
                report.runs_imported = report.runs_imported.saturating_add(counts.runs);
                report.items_imported = report.items_imported.saturating_add(counts.items);
                report.items_skipped = report.items_skipped.saturating_add(counts.items_skipped);
            }
            Err(StoreError::ThreadExists(_)) => report.already_present += 1,
            Err(error) => {
                tracing::warn!(thread = %thread, %error, "a Codex conversation was not installed");
                problems.push((id, Why::NotWritten));
            }
        }
    }
    report.problems = problems
        .into_iter()
        .map(|(id, reason)| CodexImportProblem { id, reason })
        .collect();
    Ok(report)
}
