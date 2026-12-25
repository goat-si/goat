//! The Codex home on disk, read only (#7315): session files, their first line, and what the Codex
//! desktop app keeps about projects and names.
//!
//! Files are opened for reading and nothing else. No SQLite file is opened, because even a
//! read-only open of a WAL database can create side files. Links are not followed.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use super::folders::{Folder, Folders};
use serde_json::Value;

/// Longest first line read (it holds the base instructions, about 55 KB in practice).
const HEAD_MAX_BYTES: u64 = 1024 * 1024;
/// Largest desktop state or name index read.
const STATE_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// `sessions/<year>/<month>/<day>/<file>`.
const SESSION_DEPTH: usize = 3;

/// One session file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFile {
    pub id: String,
    pub path: PathBuf,
    pub archived: bool,
    pub size: u64,
    pub modified: SystemTime,
}

/// Who started a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A person, in one of Codex's own apps.
    Person,
    Subagent,
    /// `codex exec`.
    Automated,
    OtherApp,
}

/// The first line of a session file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub cwd: String,
    pub started_at: String,
    pub origin: Origin,
}

type HeadKey = (u64, SystemTime);
type HeadCache = HashMap<PathBuf, (HeadKey, Option<Arc<Head>>)>;

/// Heads by path. A head is read again when the file's size or time changed.
static HEADS: LazyLock<Mutex<HeadCache>> = LazyLock::new(Default::default);

/// The id in `rollout-<time>-<uuid>.jsonl`.
fn id_in_name(name: &str) -> Option<String> {
    let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    goat2_contracts::is_codex_session_id(id).then(|| id.to_ascii_lowercase())
}

fn collect(dir: &Path, depth: usize, archived: bool, out: &mut HashMap<String, SessionFile>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth > 0 {
            collect(&entry.path(), depth - 1, archived, out);
            continue;
        }
        let Some(id) = entry.file_name().to_str().and_then(id_in_name) else {
            continue;
        };
        if !kind.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let file = SessionFile {
            id: id.clone(),
            path: entry.path(),
            archived,
            size: meta.len(),
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        };
        // Two files of one session: the active one, then the newest.
        let better = out
            .get(&id)
            .is_none_or(|held| (!file.archived, file.modified) > (!held.archived, held.modified));
        if better {
            out.insert(id, file);
        }
    }
}

/// Every session file under `home`, by session id.
pub fn session_files(home: &Path) -> HashMap<String, SessionFile> {
    let mut out = HashMap::new();
    for (name, depth, archived) in [
        ("sessions", SESSION_DEPTH, false),
        ("archived_sessions", 0, true),
    ] {
        let dir = home.join(name);
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            collect(&dir, depth, archived, &mut out);
        }
    }
    out
}

fn origin(payload: &Value) -> Origin {
    let text = |key: &str| payload.get(key).and_then(Value::as_str);
    match payload.get("source") {
        Some(Value::Object(_)) => return Origin::Subagent,
        Some(Value::String(source)) if source == "exec" => return Origin::Automated,
        _ => {}
    }
    if text("parent_thread_id").is_some() {
        return Origin::Subagent;
    }
    let own_app = text("originator").is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        name.starts_with("codex") && name != "codex_exec"
    });
    match text("source") {
        Some("cli" | "vscode") if own_app => Origin::Person,
        _ if text("originator") == Some("codex_exec") => Origin::Automated,
        _ => Origin::OtherApp,
    }
}

fn read_head(path: &Path) -> Option<Head> {
    let mut line = Vec::new();
    BufReader::new(File::open(path).ok()?)
        .take(HEAD_MAX_BYTES)
        .read_until(b'\n', &mut line)
        .ok()?;
    let record: Value = serde_json::from_slice(&line).ok()?;
    if record.get("type").and_then(Value::as_str) != Some("session_meta") {
        return None;
    }
    let payload = record.get("payload")?;
    let text = |key: &str| payload.get(key).and_then(Value::as_str);
    Some(Head {
        cwd: text("cwd").unwrap_or_default().to_owned(),
        started_at: text("timestamp")
            .or_else(|| record.get("timestamp").and_then(Value::as_str))?
            .to_owned(),
        origin: origin(payload),
    })
}

/// The session's first line, or `None` when it is not one GOAT can read.
pub fn head(file: &SessionFile) -> Option<Arc<Head>> {
    let key = (file.size, file.modified);
    let cached = |heads: &HashMap<PathBuf, (HeadKey, Option<Arc<Head>>)>| {
        heads
            .get(&file.path)
            .filter(|(held, _)| *held == key)
            .map(|(_, head)| head.clone())
    };
    if let Some(head) = cached(&HEADS.lock().unwrap_or_else(PoisonError::into_inner)) {
        return head;
    }
    let head = read_head(&file.path).map(Arc::new);
    HEADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(file.path.clone(), (key, head.clone()));
    head
}

/// Drop cached heads of files that are gone.
pub fn forget_missing(home: &Path, files: &HashMap<String, SessionFile>) {
    let live: HashSet<&Path> = files.values().map(|f| f.path.as_path()).collect();
    HEADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|path, _| !path.starts_with(home) || live.contains(path.as_path()));
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > STATE_MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(STATE_MAX_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// The folder a conversation belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFolder {
    pub root: String,
    pub title: String,
}

/// What the Codex desktop app knows about projects, and the names of conversations.
#[derive(Debug, Default)]
pub struct Desktop {
    projectless: HashSet<String>,
    /// Conversation id to local project id.
    assigned: HashMap<String, String>,
    projects: HashMap<String, ProjectFolder>,
    saved_roots: Vec<String>,
    names: HashMap<String, String>,
}

fn strings(value: Option<&Value>) -> impl Iterator<Item = String> + '_ {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
}

fn title_of(root: &str) -> String {
    crate::projects::infer_project_title_from_path(root)
}

/// The folder that decides a conversation's project did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Silent;

impl Desktop {
    pub fn read(home: &Path) -> Self {
        let mut desktop = Self::default();
        if let Some(state) = read_small(&home.join(".codex-global-state.json"))
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        {
            desktop.read_state(&state);
        }
        let names = read_small(&home.join("session_index.jsonl")).unwrap_or_default();
        for line in names.split(|b| *b == b'\n') {
            let Ok(row) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let text = |key: &str| row.get(key).and_then(Value::as_str);
            if let (Some(id), Some(name)) = (text("id"), text("thread_name"))
                && !name.trim().is_empty()
            {
                // A renamed conversation gets another row, so the last one holds.
                desktop
                    .names
                    .insert(id.to_ascii_lowercase(), name.trim().to_owned());
            }
        }
        desktop
    }

    fn read_state(&mut self, state: &Value) {
        self.projectless = strings(state.get("projectless-thread-ids"))
            .map(|id| id.to_ascii_lowercase())
            .collect();
        self.saved_roots = strings(state.get("electron-saved-workspace-roots")).collect();
        let entries = |key: &str| {
            state
                .get(key)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
        };
        for (id, project) in entries("local-projects") {
            let Some(root) = strings(project.get("rootPaths")).next() else {
                continue;
            };
            let title = project
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map_or_else(|| title_of(&root), str::to_owned);
            self.projects
                .insert(id.clone(), ProjectFolder { root, title });
        }
        for (thread, assigned) in entries("thread-project-assignments") {
            let text = |key: &str| assigned.get(key).and_then(Value::as_str);
            if text("projectKind") == Some("local")
                && let Some(project) = text("projectId")
            {
                self.assigned
                    .insert(thread.to_ascii_lowercase(), project.to_owned());
            }
        }
    }

    pub fn name(&self, id: &str) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }

    /// The project folder of conversation `id` that ran in `cwd`. `person_home` and the Codex home
    /// are no project folders.
    pub fn project(
        &self,
        id: &str,
        cwd: &str,
        (codex_home, person_home): (&Path, Option<&Path>),
        folders: &Folders<'_>,
    ) -> Result<Option<ProjectFolder>, Silent> {
        if self.projectless.contains(id) {
            return Ok(None);
        }
        if let Some(project) = self.assigned.get(id).and_then(|p| self.projects.get(p)) {
            return Ok(Some(project.clone()));
        }
        let path = Path::new(cwd);
        // A path with `..` could look like it is inside a root it is not in.
        if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
            return Ok(None);
        }
        let saved = self
            .projects
            .values()
            .map(|p| (p.root.as_str(), Some(p.title.as_str())))
            .chain(self.saved_roots.iter().map(|root| (root.as_str(), None)))
            .filter(|(root, _)| !root.is_empty() && path.starts_with(root))
            .max_by_key(|(root, title)| (root.len(), title.is_some()));
        if let Some((root, title)) = saved {
            return Ok(Some(ProjectFolder {
                root: root.to_owned(),
                title: title.map_or_else(|| title_of(root), str::to_owned),
            }));
        }
        if Some(path) == person_home || path.starts_with(codex_home) {
            return Ok(None);
        }
        match folders.look(path) {
            Folder::Present => Ok(Some(ProjectFolder {
                root: cwd.to_owned(),
                title: title_of(cwd),
            })),
            Folder::Missing => Ok(None),
            Folder::Silent => Err(Silent),
        }
    }
}
