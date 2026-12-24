//! The jobs of one data directory: held in memory, written through to SQLite before memory changes.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

use goat2_contracts::{
    EXTERNAL_JOB_KEY_MAX_CHARS, EXTERNAL_JOB_TITLE_MAX_CHARS, ExternalJobGrouping, ExternalJobId,
    OriginClient, ProjectId, ThreadCard, ThreadId,
};
use hmac::{Hmac, Mac};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::Sha256;

use super::{db, origin::shown};

/// How long after its last launch a branch's job takes the next launch on that branch.
pub const BRANCH_WINDOW_MS: i64 = 2 * 60 * 60 * 1000;
/// Most jobs one client may have.
pub const JOBS_PER_ORIGIN_MAX: usize = 1000;
/// Most clients whose last `clientInfo.name` is remembered.
const CLIENT_NAMES_MAX: usize = 512;
const DEFAULT_KEY: &str = "default";

/// Why a job call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct JobError {
    /// `invalid_params`, `job_not_found`, `limit_reached` or `not_available`.
    pub reason: &'static str,
    pub message: String,
}

impl JobError {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new("not_available", message)
    }

    /// One answer for a job that does not exist and one of another client.
    pub fn not_found() -> Self {
        Self::new("job_not_found", "This job does not exist.")
    }
}

impl From<rusqlite::Error> for JobError {
    fn from(error: rusqlite::Error) -> Self {
        Self::unavailable(format!("external jobs could not be read or saved: {error}"))
    }
}

/// A thread of a job. `machine` is None on this host, else the device id of the machine it runs on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobThread {
    pub machine: Option<String>,
    pub thread_id: ThreadId,
}

impl JobThread {
    pub fn local(thread_id: ThreadId) -> Self {
        Self {
            machine: None,
            thread_id,
        }
    }
}

/// A job as it is stored, without counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    pub job_id: ExternalJobId,
    pub job_key: String,
    pub grouping: ExternalJobGrouping,
    pub title: String,
    pub origin: OriginClient,
    pub project_id: Option<ProjectId>,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// The last launch into the job: what the branch window counts from.
    pub launched_ms: i64,
    pub archived_ms: Option<i64>,
}

/// Which job a launch asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobSelector {
    Id(ExternalJobId),
    Key(String),
    Session(String),
    Branch,
    Default,
}

/// Where a launched thread goes and what a new job is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub selector: JobSelector,
    /// The client's own title for the job.
    pub job_title: Option<String>,
    pub launch_title: String,
    pub project_id: Option<ProjectId>,
    pub repo: Option<String>,
    pub branch: Option<String>,
}

/// `job.create`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewJob {
    pub job_key: Option<String>,
    pub title: String,
    pub project_id: Option<ProjectId>,
    pub repo: Option<String>,
    pub branch: Option<String>,
}

/// A thread's job and client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub job_id: ExternalJobId,
    pub origin: OriginClient,
}

#[derive(Default)]
struct State {
    jobs: HashMap<ExternalJobId, JobRow>,
    bindings: HashMap<JobThread, Binding>,
    threads: HashMap<ExternalJobId, BTreeSet<JobThread>>,
}

pub struct ExternalJobStore {
    /// Keyed with this host's secret, ready to hash a token id.
    origin_mac: Hmac<Sha256>,
    db: Mutex<Connection>,
    state: Mutex<State>,
    changes: tokio::sync::watch::Sender<u64>,
    used: std::sync::atomic::AtomicBool,
}

/// The last `clientInfo.name` of each client, by origin key (which differs for every store). For display, in memory
/// only, and kept when a store that nothing holds is closed between two requests.
static CLIENT_NAMES: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static SHARED: LazyLock<Mutex<HashMap<PathBuf, Weak<ExternalJobStore>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn json<T: serde::Serialize>(value: &T) -> Result<String, JobError> {
    serde_json::to_string(value).map_err(|e| JobError::unavailable(e.to_string()))
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn grouping(text: String) -> ExternalJobGrouping {
    match text.as_str() {
        "explicit" => ExternalJobGrouping::Explicit,
        "session" => ExternalJobGrouping::Session,
        "branch" => ExternalJobGrouping::Branch,
        "default" => ExternalJobGrouping::Default,
        _ => ExternalJobGrouping::Unknown(text),
    }
}

/// A key a client sent: trimmed, 1 to [EXTERNAL_JOB_KEY_MAX_CHARS] characters, no control characters and no token.
pub(super) fn valid_key(name: &str, key: &str) -> Result<String, JobError> {
    let key = key.trim();
    let safe = shown(key, EXTERNAL_JOB_KEY_MAX_CHARS + 1);
    if key.is_empty()
        || key.chars().count() > EXTERNAL_JOB_KEY_MAX_CHARS
        || safe.as_deref() != Some(key)
    {
        return Err(JobError::new(
            "invalid_params",
            format!(
                "{name} must be 1 to {EXTERNAL_JOB_KEY_MAX_CHARS} characters, without control characters or access tokens."
            ),
        ));
    }
    Ok(key.to_owned())
}

fn title(text: &str) -> Option<String> {
    shown(text, EXTERNAL_JOB_TITLE_MAX_CHARS)
}

impl ExternalJobStore {
    /// The one store of `data_dir` in this process: opened on first use, kept while anyone holds it.
    pub fn shared(data_dir: &Path) -> Result<Arc<Self>, JobError> {
        let mut shared = lock(&SHARED);
        shared.retain(|_, store| store.strong_count() > 0);
        if let Some(store) = shared.get(data_dir).and_then(Weak::upgrade) {
            return Ok(store);
        }
        let store = Arc::new(Self::open(data_dir)?);
        shared.insert(data_dir.to_path_buf(), Arc::downgrade(&store));
        Ok(store)
    }

    pub fn open(data_dir: &Path) -> Result<Self, JobError> {
        let conn = db::open(data_dir)?;
        let kept: Option<Vec<u8>> = conn
            .query_row(
                "SELECT value FROM meta WHERE name = 'origin_secret'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let secret = match kept {
            Some(secret) => secret,
            None => {
                use rand::RngCore as _;
                let mut secret = vec![0u8; 32];
                rand::rng().fill_bytes(&mut secret);
                conn.execute(
                    "INSERT INTO meta (name, value) VALUES ('origin_secret', ?1)",
                    params![secret],
                )?;
                secret
            }
        };
        let origin_mac = Hmac::<Sha256>::new_from_slice(&secret).map_err(|error| {
            JobError::unavailable(format!("external jobs have no usable key: {error}"))
        })?;
        let mut state = State::default();
        {
            let mut read = conn.prepare(
                "SELECT job_id, grouping, job_key, title, origin, project_id, repo, branch, created_ms, updated_ms,
                        launched_ms, archived_ms FROM jobs",
            )?;
            for row in read.query_map([], |r| {
                Ok(JobRow {
                    job_id: ExternalJobId(r.get(0)?),
                    grouping: grouping(r.get(1)?),
                    job_key: r.get(2)?,
                    title: r.get(3)?,
                    origin: from_json(&r.get::<_, String>(4)?)?,
                    project_id: r.get::<_, Option<String>>(5)?.map(ProjectId),
                    repo: r.get(6)?,
                    branch: r.get(7)?,
                    created_ms: r.get(8)?,
                    updated_ms: r.get(9)?,
                    launched_ms: r.get(10)?,
                    archived_ms: r.get(11)?,
                })
            })? {
                let row = row?;
                state.jobs.insert(row.job_id.clone(), row);
            }
            let mut read =
                conn.prepare("SELECT machine, thread_id, job_id, origin FROM members")?;
            for row in read.query_map([], |r| {
                let machine: String = r.get(0)?;
                Ok((
                    JobThread {
                        machine: (!machine.is_empty()).then_some(machine),
                        thread_id: ThreadId(r.get(1)?),
                    },
                    Binding {
                        job_id: ExternalJobId(r.get(2)?),
                        origin: from_json(&r.get::<_, String>(3)?)?,
                    },
                ))
            })? {
                let (thread, binding) = row?;
                state.add(thread, binding);
            }
        }
        Ok(Self {
            origin_mac,
            db: Mutex::new(conn),
            state: Mutex::new(state),
            changes: tokio::sync::watch::channel(0).0,
            used: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// The opaque key of a client: a keyed hash of its token id, so it differs on every host and cannot be tested
    /// against a guessed id.
    pub fn origin_key(&self, token_id: &str) -> String {
        let mut mac = self.origin_mac.clone();
        mac.update(b"goat2.external-job.origin/1\0");
        mac.update(token_id.as_bytes());
        let digest = mac.finalize().into_bytes();
        let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
        format!("oc_{hex}")
    }

    /// Remember what a client called itself at `initialize`, for display.
    pub fn note_client_name(&self, origin_key: &str, name: &str) {
        let Some(name) = super::origin::agent_hint(name) else {
            return;
        };
        let mut names = lock(&CLIENT_NAMES);
        if names.len() >= CLIENT_NAMES_MAX && !names.contains_key(origin_key) {
            names.clear();
        }
        names.insert(origin_key.to_owned(), name);
    }

    pub fn client_name(&self, origin_key: &str) -> Option<String> {
        lock(&CLIENT_NAMES).get(origin_key).cloned()
    }

    /// True once, for the caller that sets this store up.
    pub(super) fn first_use(&self) -> bool {
        !self.used.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    /// Changes after every write.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn changed(&self) {
        self.changes.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Every job, or one client's, latest launch first.
    pub fn jobs(&self, origin_key: Option<&str>) -> Vec<JobRow> {
        let state = lock(&self.state);
        let mut jobs: Vec<JobRow> = state
            .jobs
            .values()
            .filter(|job| origin_key.is_none_or(|key| job.origin.key == key))
            .cloned()
            .collect();
        jobs.sort_by(|a, b| (b.updated_ms, &b.job_id).cmp(&(a.updated_ms, &a.job_id)));
        jobs
    }

    /// One job. With `origin_key`, only when it is that client's.
    pub fn job(&self, id: &ExternalJobId, origin_key: Option<&str>) -> Result<JobRow, JobError> {
        lock(&self.state)
            .jobs
            .get(id)
            .filter(|job| origin_key.is_none_or(|key| job.origin.key == key))
            .cloned()
            .ok_or_else(JobError::not_found)
    }

    pub fn threads(&self, id: &ExternalJobId) -> Vec<JobThread> {
        lock(&self.state)
            .threads
            .get(id)
            .map(|threads| threads.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn binding(&self, thread: &JobThread) -> Option<Binding> {
        lock(&self.state).bindings.get(thread).cloned()
    }

    /// [Self::check] for a launch: also that a new key still has room for its job.
    pub fn check_launch(
        &self,
        origin_key: &str,
        selector: &JobSelector,
        exists: &dyn Fn(&JobThread) -> bool,
    ) -> Result<(), JobError> {
        self.check(origin_key, selector)?;
        let JobSelector::Key(key) = selector else {
            return Ok(());
        };
        let state = lock(&self.state);
        let known = state.keyed(origin_key, &ExternalJobGrouping::Explicit, key.trim());
        if known.is_none() && state.room(origin_key, exists).is_none() {
            return Err(JobError::full());
        }
        Ok(())
    }

    /// Checks an explicit selector before anything is made.
    pub fn check(&self, origin_key: &str, selector: &JobSelector) -> Result<(), JobError> {
        match selector {
            JobSelector::Id(id) => self.job(id, Some(origin_key)).map(|_| ()),
            JobSelector::Key(key) => valid_key("jobKey", key).map(|_| ()),
            JobSelector::Session(key) => valid_key("sessionKey", key).map(|_| ()),
            JobSelector::Branch | JobSelector::Default => Ok(()),
        }
    }

    /// `job.create`: a new job, or the client's job that already has this key.
    pub fn create(
        &self,
        origin: &OriginClient,
        new: NewJob,
        now_ms: i64,
        exists: &dyn Fn(&JobThread) -> bool,
    ) -> Result<(JobRow, bool), JobError> {
        let title = title(&new.title)
            .ok_or_else(|| JobError::new("invalid_params", "title must not be empty."))?;
        let job_id = new_job_id();
        let job_key = match &new.job_key {
            Some(key) => valid_key("jobKey", key)?,
            None => job_id.0.clone(),
        };
        let mut db = lock(&self.db);
        let mut state = lock(&self.state);
        if let Some(found) = state.keyed(&origin.key, &ExternalJobGrouping::Explicit, &job_key) {
            return Ok((found.clone(), false));
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dropped = make_room(&tx, &state, &origin.key, exists)?.ok_or_else(JobError::full)?;
        let row = JobRow {
            job_id,
            job_key,
            grouping: ExternalJobGrouping::Explicit,
            title,
            origin: origin.clone(),
            project_id: new.project_id,
            repo: new.repo.as_deref().and_then(self::title),
            branch: new.branch.as_deref().and_then(self::title),
            created_ms: now_ms,
            updated_ms: now_ms,
            launched_ms: now_ms,
            archived_ms: None,
        };
        write_job(&tx, &row)?;
        tx.commit()?;
        state.remove_jobs(&dropped);
        state.jobs.insert(row.job_id.clone(), row.clone());
        drop((state, db));
        self.changed();
        Ok((row, true))
    }

    /// Put a launched thread in its job, made when there is none. A thread that has a job keeps it.
    pub fn bind(
        &self,
        origin: &OriginClient,
        placement: &Placement,
        thread: &JobThread,
        now_ms: i64,
        exists: &dyn Fn(&JobThread) -> bool,
    ) -> Result<JobRow, JobError> {
        self.check(&origin.key, &placement.selector)?;
        let mut db = lock(&self.db);
        let mut state = lock(&self.state);
        if let Some(job) = state
            .bindings
            .get(thread)
            .and_then(|binding| state.jobs.get(&binding.job_id))
        {
            return Ok(job.clone());
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut dropped = Vec::new();
        let mut row = match state.select(&origin.key, placement, now_ms) {
            Some(row) => row,
            None => {
                let mut row = placement.new_row(origin, now_ms);
                match make_room(&tx, &state, &origin.key, exists)? {
                    Some(empty) => dropped = empty,
                    // The thread is made already, so it goes to the default job, which may pass the limit by itself.
                    // A new key is refused before that ([Self::check_launch]).
                    None => {
                        let default = Placement {
                            selector: JobSelector::Default,
                            job_title: None,
                            ..placement.clone()
                        };
                        row = state
                            .select(&origin.key, &default, now_ms)
                            .unwrap_or_else(|| default.new_row(origin, now_ms));
                    }
                }
                row
            }
        };
        row.origin = origin.clone();
        row.updated_ms = now_ms.max(row.updated_ms);
        row.launched_ms = now_ms.max(row.launched_ms);
        row.archived_ms = None;
        let binding = Binding {
            job_id: row.job_id.clone(),
            origin: origin.clone(),
        };
        write_job(&tx, &row)?;
        write_member(&tx, thread, &binding)?;
        tx.commit()?;
        state.remove_jobs(&dropped);
        state.jobs.insert(row.job_id.clone(), row.clone());
        state.add(thread.clone(), binding);
        drop((state, db));
        self.changed();
        Ok(row)
    }

    /// Archive a job or bring it back. True when that changed it.
    pub fn set_archived(
        &self,
        id: &ExternalJobId,
        archived: bool,
        now_ms: i64,
    ) -> Result<bool, JobError> {
        let db = lock(&self.db);
        let mut state = lock(&self.state);
        let mut row = state
            .jobs
            .get(id)
            .cloned()
            .ok_or_else(JobError::not_found)?;
        if row.archived_ms.is_some() == archived {
            return Ok(false);
        }
        row.archived_ms = archived.then_some(now_ms);
        write_job(&db, &row)?;
        state.jobs.insert(id.clone(), row);
        drop((state, db));
        self.changed();
        Ok(true)
    }

    /// Make the record again for cards of this host that name a job the store does not have (its file was lost), so a
    /// card's `externalJobId` always names a job a client can list. Returns how many jobs came back.
    pub fn recover<'a>(
        &self,
        cards: impl IntoIterator<Item = &'a ThreadCard>,
        now_ms: i64,
    ) -> Result<usize, JobError> {
        let mut db = lock(&self.db);
        let mut state = lock(&self.state);
        let mut found: Vec<(JobThread, Binding)> = Vec::new();
        let mut rows: HashMap<ExternalJobId, JobRow> = HashMap::new();
        for card in cards {
            let (Some(job_id), Some(origin), None) =
                (&card.external_job_id, &card.origin_client, &card.machine)
            else {
                continue;
            };
            let thread = JobThread::local(card.id.clone());
            if state.bindings.contains_key(&thread) {
                continue;
            }
            if !state.jobs.contains_key(job_id) {
                rows.entry(job_id.clone()).or_insert_with(|| JobRow {
                    job_id: job_id.clone(),
                    job_key: job_id.0.clone(),
                    grouping: ExternalJobGrouping::Explicit,
                    title: title(&card.title).unwrap_or_else(|| origin.label.clone()),
                    origin: origin.clone(),
                    project_id: card.project_id.clone(),
                    repo: None,
                    branch: None,
                    created_ms: now_ms,
                    updated_ms: now_ms,
                    launched_ms: now_ms,
                    archived_ms: None,
                });
            }
            found.push((
                thread,
                Binding {
                    job_id: job_id.clone(),
                    origin: origin.clone(),
                },
            ));
        }
        if found.is_empty() {
            return Ok(0);
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for row in rows.values() {
            write_job(&tx, row)?;
        }
        for (thread, binding) in &found {
            write_member(&tx, thread, binding)?;
        }
        tx.commit()?;
        let count = rows.len();
        state.jobs.extend(rows);
        for (thread, binding) in found {
            state.add(thread, binding);
        }
        drop((state, db));
        self.changed();
        Ok(count)
    }
}

impl Placement {
    fn grouping(&self) -> ExternalJobGrouping {
        match self.selector {
            JobSelector::Id(_) | JobSelector::Key(_) => ExternalJobGrouping::Explicit,
            JobSelector::Session(_) => ExternalJobGrouping::Session,
            JobSelector::Branch => ExternalJobGrouping::Branch,
            JobSelector::Default => ExternalJobGrouping::Default,
        }
    }

    fn key(&self) -> String {
        match &self.selector {
            JobSelector::Id(id) => id.0.clone(),
            JobSelector::Key(key) | JobSelector::Session(key) => key.trim().to_owned(),
            JobSelector::Branch => format!(
                "{}#{}",
                self.repo.as_deref().unwrap_or_default(),
                self.branch.as_deref().unwrap_or_default()
            ),
            JobSelector::Default => DEFAULT_KEY.to_owned(),
        }
    }

    fn new_title(&self, origin: &OriginClient) -> String {
        let general = || format!("{} · General", origin.label);
        let named = match &self.selector {
            JobSelector::Default => None,
            JobSelector::Id(_) | JobSelector::Key(_) => self
                .job_title
                .clone()
                .or_else(|| self.branch.clone())
                .or_else(|| Some(self.key())),
            JobSelector::Session(_) => self
                .job_title
                .clone()
                .or_else(|| self.branch.clone())
                .or_else(|| Some(self.launch_title.clone())),
            JobSelector::Branch => self
                .job_title
                .clone()
                .or_else(|| self.branch.clone())
                .or_else(|| self.repo.clone()),
        };
        named
            .as_deref()
            .and_then(title)
            .or_else(|| title(&general()))
            .unwrap_or_else(|| "General".to_owned())
    }

    fn new_row(&self, origin: &OriginClient, now_ms: i64) -> JobRow {
        // The default job takes launches from anywhere, so it names no project or branch.
        let placed = self.selector != JobSelector::Default;
        JobRow {
            job_id: new_job_id(),
            job_key: self.key(),
            grouping: self.grouping(),
            title: self.new_title(origin),
            origin: origin.clone(),
            project_id: self.project_id.clone().filter(|_| placed),
            repo: self.repo.as_deref().filter(|_| placed).and_then(title),
            branch: self.branch.as_deref().filter(|_| placed).and_then(title),
            created_ms: now_ms,
            updated_ms: now_ms,
            launched_ms: now_ms,
            archived_ms: None,
        }
    }
}

impl JobError {
    fn full() -> Self {
        Self::new(
            "limit_reached",
            format!("This client already has {JOBS_PER_ORIGIN_MAX} jobs with threads."),
        )
    }
}

impl State {
    /// Below the limit: nothing to drop. At it: the client's jobs without a thread left, or None when every job still
    /// has one. A job with threads is never dropped, since their cards name it.
    fn room(
        &self,
        origin_key: &str,
        exists: &dyn Fn(&JobThread) -> bool,
    ) -> Option<Vec<ExternalJobId>> {
        let own: Vec<&JobRow> = self
            .jobs
            .values()
            .filter(|job| job.origin.key == origin_key)
            .collect();
        if own.len() < JOBS_PER_ORIGIN_MAX {
            return Some(Vec::new());
        }
        let empty: Vec<ExternalJobId> = own
            .into_iter()
            .filter(|job| {
                self.threads
                    .get(&job.job_id)
                    .is_none_or(|threads| !threads.iter().any(exists))
            })
            .map(|job| job.job_id.clone())
            .collect();
        (!empty.is_empty()).then_some(empty)
    }

    fn add(&mut self, thread: JobThread, binding: Binding) {
        self.threads
            .entry(binding.job_id.clone())
            .or_default()
            .insert(thread.clone());
        self.bindings.insert(thread, binding);
    }

    fn remove_jobs(&mut self, ids: &[ExternalJobId]) {
        for id in ids {
            self.jobs.remove(id);
            for thread in self.threads.remove(id).unwrap_or_default() {
                self.bindings.remove(&thread);
            }
        }
    }

    fn keyed(
        &self,
        origin_key: &str,
        grouping: &ExternalJobGrouping,
        key: &str,
    ) -> Option<&JobRow> {
        self.jobs.values().find(|job| {
            job.origin.key == origin_key && job.grouping == *grouping && job.job_key == key
        })
    }

    /// The job this launch joins, always one of `origin_key`.
    fn select(&self, origin_key: &str, placement: &Placement, now_ms: i64) -> Option<JobRow> {
        match &placement.selector {
            JobSelector::Id(id) => self
                .jobs
                .get(id)
                .filter(|job| job.origin.key == origin_key)
                .cloned(),
            JobSelector::Branch => {
                let key = placement.key();
                self.jobs
                    .values()
                    .filter(|job| {
                        job.origin.key == origin_key
                            && job.grouping == ExternalJobGrouping::Branch
                            && job.job_key == key
                            && now_ms.saturating_sub(job.launched_ms) <= BRANCH_WINDOW_MS
                    })
                    .max_by_key(|job| job.launched_ms)
                    .cloned()
            }
            _ => self
                .keyed(origin_key, &placement.grouping(), &placement.key())
                .cloned(),
        }
    }
}

fn new_job_id() -> ExternalJobId {
    ExternalJobId(crate::util::new_id("job"))
}

/// [State::room], with the jobs it names dropped from the file.
fn make_room(
    tx: &Transaction<'_>,
    state: &State,
    origin_key: &str,
    exists: &dyn Fn(&JobThread) -> bool,
) -> Result<Option<Vec<ExternalJobId>>, JobError> {
    let empty = state.room(origin_key, exists);
    for id in empty.iter().flatten() {
        tx.execute("DELETE FROM jobs WHERE job_id = ?1", params![id.0])?;
    }
    Ok(empty)
}

fn write_job(conn: &Connection, row: &JobRow) -> Result<(), JobError> {
    conn.execute(
        "INSERT INTO jobs (job_id, origin_key, grouping, job_key, title, origin, project_id, repo, branch, created_ms,
                           updated_ms, launched_ms, archived_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(job_id) DO UPDATE SET title = excluded.title, origin = excluded.origin,
             updated_ms = excluded.updated_ms, launched_ms = excluded.launched_ms, archived_ms = excluded.archived_ms",
        params![
            row.job_id.0,
            row.origin.key,
            row.grouping.as_str(),
            row.job_key,
            row.title,
            json(&row.origin)?,
            row.project_id.as_ref().map(|p| p.0.as_str()),
            row.repo,
            row.branch,
            row.created_ms,
            row.updated_ms,
            row.launched_ms,
            row.archived_ms,
        ],
    )?;
    Ok(())
}

fn write_member(conn: &Connection, thread: &JobThread, binding: &Binding) -> Result<(), JobError> {
    conn.execute(
        "INSERT INTO members (machine, thread_id, job_id, origin) VALUES (?1, ?2, ?3, ?4)",
        params![
            thread.machine.as_deref().unwrap_or_default(),
            thread.thread_id.0,
            binding.job_id.0,
            json(&binding.origin)?,
        ],
    )?;
    Ok(())
}
