//! Durable approval intents. Call these blocking methods from a blocking worker.
//! Draft storage only: router key admission/settlement is not coupled to this domain.
use crate::mcp::keys::{KEY_LIFETIME_MS, KeyDomain, KeyStore};
use goat2_contracts::ThreadId;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(in crate::mcp) static DOMAIN: ApprovalDomain = ApprovalDomain;
pub(in crate::mcp) struct ApprovalDomain;
impl KeyDomain for ApprovalDomain {
    fn schema(&self) -> &'static str {
        "CREATE TABLE IF NOT EXISTS approval_intents (
          domain_key TEXT PRIMARY KEY, request_id TEXT NOT NULL UNIQUE,
          args_digest TEXT NOT NULL, state TEXT NOT NULL, boot TEXT NOT NULL,
          terminal_at INTEGER, record TEXT NOT NULL)"
    }
    fn prune(&self, db: &Connection, now: i64) -> rusqlite::Result<usize> {
        db.execute("DELETE FROM approval_intents WHERE state IN ('succeeded','failed','rejected','expired') AND terminal_at <= ?1", params![now.saturating_sub(KEY_LIFETIME_MS)])
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
pub(in crate::mcp) enum Action {
    DeleteThread {
        thread_id: String,
    },
    DeleteProject {
        project_id: String,
        force: bool,
    },
    RemoveWorktree {
        target: WorktreeTarget,
        force: bool,
        delete_branch: bool,
        delete_unsaved_branch: bool,
        guard: WorktreeGuard,
    },
}
/// The sum type makes a path and a thread id mutually exclusive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(in crate::mcp) enum WorktreeTarget {
    Path(String),
    ThreadId(ThreadId),
}
/// Facts supplied by the worktree owner, to recheck immediately before execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct WorktreeGuard {
    pub resolved_path: String,
    pub dirty: bool,
    pub ahead: u64,
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
fn valid_project_id(id: &str) -> bool {
    id.len() <= 128
        && !id.chars().any(char::is_control)
        && goat2_contracts::ProjectText::parse(id).is_ok_and(|value| value.as_str() == id)
}
fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= 4096 && !path.chars().any(char::is_control)
}
impl Action {
    fn valid(&self) -> bool {
        match self {
            Self::DeleteThread { thread_id } => valid_id(thread_id),
            Self::DeleteProject { project_id, .. } => valid_project_id(project_id),
            Self::RemoveWorktree { target, guard, .. } => {
                valid_path(&guard.resolved_path)
                    && match target {
                        WorktreeTarget::Path(path) => valid_path(path),
                        WorktreeTarget::ThreadId(id) => valid_id(id.as_str()),
                    }
            }
        }
    }
    fn target(&self) -> &str {
        match self {
            Self::DeleteThread { thread_id } => thread_id,
            Self::DeleteProject { project_id, .. } => project_id,
            Self::RemoveWorktree {
                target: WorktreeTarget::Path(path),
                ..
            } => path,
            Self::RemoveWorktree {
                target: WorktreeTarget::ThreadId(id),
                ..
            } => id.as_str(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::mcp) enum State {
    Pending,
    Approved,
    Executing,
    Succeeded,
    Failed,
    Rejected,
    Expired,
    Unknown,
}
impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Executing => "executing",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
            Self::Expired => "expired",
            Self::Unknown => "unknown",
        }
    }
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Rejected | Self::Expired
        )
    }
    fn permits(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Pending,
                Self::Approved | Self::Rejected | Self::Expired
            ) | (Self::Approved, Self::Executing)
                | (
                    Self::Executing,
                    Self::Succeeded | Self::Failed | Self::Unknown
                )
        )
    }
}
/// A bounded execution receipt; no arbitrary output or prompts are stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct ActionResult {
    pub target_id: String,
    pub status: ResultStatus,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::mcp) enum ResultStatus {
    Deleted,
    AlreadyAbsent,
    Refused,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::mcp) enum CallerKind {
    User,
    Worker,
    Bot,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct Record {
    pub domain_key: String,
    pub request_id: String,
    pub generation: String,
    pub caller_thread_id: ThreadId,
    pub caller_digest: String,
    pub caller_kind: CallerKind,
    pub path_digest: String,
    pub key_digest: String,
    pub args_digest: String,
    pub action: Action,
    pub state: State,
    pub result: Option<ActionResult>,
    pub created_at: i64,
    pub updated_at: i64,
    pub version: u64,
    pub boot: String,
}
#[derive(Debug)]
pub(in crate::mcp) enum Error {
    Storage(rusqlite::Error),
    NotFound,
    Conflict,
    Stale,
    InvalidTransition,
    TooLarge,
    InvalidInput,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Storage(error) => write!(f, "approval storage: {error}"),
            Self::NotFound => f.write_str("approval not found"),
            Self::Conflict => f.write_str("approval key conflict"),
            Self::Stale => f.write_str("stale approval"),
            Self::InvalidTransition => f.write_str("invalid approval transition"),
            Self::TooLarge => f.write_str("approval payload too large"),
            Self::InvalidInput => f.write_str("invalid approval input"),
        }
    }
}
impl From<rusqlite::Error> for Error {
    fn from(value: rusqlite::Error) -> Self {
        Self::Storage(value)
    }
}
fn encode<T: Serialize>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}
fn decode(s: String) -> rusqlite::Result<Record> {
    serde_json::from_str(&s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}
fn get(db: &Connection, domain: &str) -> rusqlite::Result<Option<Record>> {
    db.query_row(
        "SELECT record FROM approval_intents WHERE domain_key=?1",
        params![domain],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .map(decode)
    .transpose()
}
fn write(db: &Connection, r: &Record) -> rusqlite::Result<()> {
    let changed = db.execute(
        "UPDATE approval_intents SET state=?2,boot=?3,terminal_at=?4,record=?5 WHERE domain_key=?1",
        params![
            r.domain_key,
            r.state.name(),
            r.boot,
            if r.state.terminal() {
                Some(r.updated_at)
            } else {
                None
            },
            encode(r)?
        ],
    )?;
    if changed == 1 {
        Ok(())
    } else {
        Err(rusqlite::Error::QueryReturnedNoRows)
    }
}
fn recover(db: &Connection, r: &mut Record, boot: &str, now: i64) -> rusqlite::Result<()> {
    if r.boot != boot && matches!(r.state, State::Pending | State::Approved | State::Executing) {
        // Pending requests need a fresh snapshot; old approvals cannot authorize this boot.
        r.state = match r.state {
            State::Pending => State::Pending,
            State::Approved => State::Expired,
            State::Executing => State::Unknown,
            _ => unreachable!(),
        };
        r.updated_at = now;
        r.version += 1;
        r.boot = boot.to_owned();
        write(db, r)?;
    }
    Ok(())
}
/// Values supplied by authenticated, canonical admission.
pub(in crate::mcp) struct Intent<'a> {
    pub caller: &'a str,
    pub caller_kind: CallerKind,
    pub path: &'a str,
    pub key: &'a str,
    pub args: &'a Value,
    pub action: Action,
}
#[allow(dead_code)] // Lane E owns the host integration.
pub(in crate::mcp) fn admit(
    store: &KeyStore,
    intent: Intent<'_>,
    now: i64,
) -> Result<Record, Error> {
    let Intent {
        caller,
        caller_kind,
        path,
        key,
        args,
        action,
    } = intent;
    if encode(&action)?.len() > 4096 {
        return Err(Error::TooLarge);
    }
    if !valid_id(caller) || !action.valid() {
        return Err(Error::InvalidInput);
    }
    let caller_digest = store.digest(&json!(caller));
    let path_digest = store.digest(&json!(path));
    let key_digest = store.digest(&json!(key));
    let domain_key = store.digest(&json!([caller_digest, path_digest, key_digest]));
    let args_digest = store.digest(args);
    store.with_db(|db| {
        let tx = db.transaction()?;
        DOMAIN.prune(&tx, now)?;
        let result = if let Some(mut old) = get(&tx, &domain_key)? {
            recover(&tx, &mut old, store.boot(), now)?;
            if old.args_digest != args_digest || old.action != action || old.caller_kind != caller_kind { Err(Error::Conflict) } else { Ok(old) }
        } else {
            let generation = uuid::Uuid::new_v4().to_string();
            let request_id = store.digest(&json!([generation,caller_digest,path_digest,key_digest,args_digest]));
            let r = Record { domain_key: domain_key.clone(), request_id, generation, caller_thread_id: ThreadId::new(caller), caller_digest, caller_kind, path_digest, key_digest, args_digest: args_digest.clone(), action, state: State::Pending, result: None, created_at: now, updated_at: now, version: 0, boot: store.boot().to_owned() };
            tx.execute("INSERT INTO approval_intents (domain_key,request_id,args_digest,state,boot,terminal_at,record) VALUES (?1,?2,?3,?4,?5,NULL,?6)", params![r.domain_key,r.request_id,r.args_digest,r.state.name(),r.boot,encode(&r)?])?;
            Ok(r)
        };
        tx.commit()?; Ok(result)
    })?
}
/// Compare generation and version as well as state; stale snapshots never make progress.
#[allow(dead_code)] // Lane E owns the host integration.
pub(in crate::mcp) fn transition(
    store: &KeyStore,
    expected: &Record,
    next: State,
    result: Option<ActionResult>,
    now: i64,
) -> Result<Record, Error> {
    if let Some(ref value) = result
        && encode(value)?.len() > 65536
    {
        return Err(Error::TooLarge);
    }
    if !expected.state.permits(next)
        || (result.is_some() && !matches!(next, State::Succeeded | State::Failed))
    {
        return Err(Error::InvalidTransition);
    }
    store.with_db(|db| {
        let tx = db.transaction()?;
        let Some(mut r) = get(&tx, &expected.domain_key)? else {
            return Ok(Err(Error::NotFound));
        };
        recover(&tx, &mut r, store.boot(), now)?;
        let target = r.action.target();
        let outcome = if result
            .as_ref()
            .is_some_and(|value| value.target_id != target)
        {
            Err(Error::InvalidTransition)
        } else if r.generation != expected.generation
            || r.version != expected.version
            || r.state != expected.state
            || r.boot != expected.boot
        {
            Err(Error::Stale)
        } else {
            r.state = next;
            r.result = result;
            r.updated_at = now;
            r.version += 1;
            r.boot = store.boot().to_owned();
            write(&tx, &r)?;
            Ok(r)
        };
        tx.commit()?;
        Ok(outcome)
    })?
}
#[allow(dead_code)] // Lane E owns the host integration.
pub(in crate::mcp) fn lookup(store: &KeyStore, domain: &str, now: i64) -> Result<Record, Error> {
    store.with_db(|db| {
        let tx = db.transaction()?;
        let mut r = get(&tx, domain)?;
        if let Some(ref mut r) = r {
            recover(&tx, r, store.boot(), now)?;
        }
        tx.commit()?;
        Ok(r.ok_or(Error::NotFound))
    })?
}
#[allow(dead_code)] // Lane E owns the host integration.
pub(in crate::mcp) fn enumerate(store: &KeyStore, now: i64) -> Result<Vec<Record>, Error> {
    store
        .with_db(|db| {
            let tx = db.transaction()?;
            let rows = {
                let mut stmt =
                    tx.prepare("SELECT record FROM approval_intents WHERE state IN ('pending','approved','executing','unknown') ORDER BY domain_key")?;
                let values = stmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                values
                    .into_iter()
                    .map(decode)
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let mut rows = rows;
            for r in &mut rows {
                recover(&tx, r, store.boot(), now)?;
            }
            rows.retain(|r| !r.state.terminal());
            tx.commit()?;
            Ok(rows)
        })
        .map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    fn action() -> Action {
        Action::DeleteThread {
            thread_id: "thread_123".into(),
        }
    }
    fn admit_one(s: &KeyStore, who: &str, key: &str, arg: i32, now: i64) -> Result<Record, Error> {
        admit(
            s,
            Intent {
                caller: who,
                caller_kind: CallerKind::Worker,
                path: "thread.delete",
                key,
                args: &json!({"x": arg}),
                action: action(),
            },
            now,
        )
    }
    #[test]
    fn concurrent_keys_conflicts_and_principals() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let s = store.clone();
                let b = barrier.clone();
                std::thread::spawn(move || {
                    b.wait();
                    admit_one(&s, "caller-secret", "raw-key", i % 2, 0)
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let ids: Vec<_> = results
            .iter()
            .filter_map(|r| r.as_ref().ok().map(|r| &r.request_id))
            .collect();
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().all(|id| *id == ids[0]));
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(Error::Conflict)))
                .count(),
            4
        );
        let other = admit_one(&store, "other-caller", "raw-key", 0, 0).unwrap();
        assert_ne!(&other.request_id, ids[0]);
        store
            .with_db(|db| {
                let mut st = db.prepare(
                    "SELECT domain_key,request_id,args_digest,record FROM approval_intents",
                )?;
                let rows = st
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for row in rows {
                    let data = format!("{row:?}");
                    assert!(!data.contains("raw-key"));
                    assert!(!data.contains("thread.delete"));
                    assert!(!data.contains("\"x\""));
                }
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn transitions_expiry_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let initial = admit_one(&store, "caller", "key", 1, 0).unwrap();
        assert!(matches!(
            transition(&store, &initial, State::Executing, None, 1),
            Err(Error::InvalidTransition)
        ));
        let approved = transition(&store, &initial, State::Approved, None, 1).unwrap();
        assert!(matches!(
            transition(&store, &initial, State::Rejected, None, 2),
            Err(Error::Stale)
        ));
        let executing = transition(&store, &approved, State::Executing, None, 2).unwrap();
        drop(store);
        let store = KeyStore::open(dir.path(), 3).unwrap();
        assert!(matches!(
            transition(&store, &executing, State::Succeeded, None, 3),
            Err(Error::Stale)
        ));
        let unknown = lookup(&store, &executing.domain_key, 3).unwrap();
        assert_eq!(unknown.state, State::Unknown);
        assert!(matches!(
            transition(&store, &unknown, State::Executing, None, 4),
            Err(Error::InvalidTransition)
        ));
        store.prune(KEY_LIFETIME_MS * 3).unwrap();
        assert_eq!(
            admit_one(&store, "caller", "key", 1, KEY_LIFETIME_MS * 3)
                .unwrap()
                .request_id,
            initial.request_id
        );
        assert!(matches!(
            admit_one(&store, "caller", "key", 2, KEY_LIFETIME_MS * 3),
            Err(Error::Conflict)
        ));
        assert_eq!(enumerate(&store, 4).unwrap().len(), 1);
        for arg in [1, 2] {
            let r = admit_one(&store, "caller", &format!("key{arg}"), arg, 0).unwrap();
            let done = transition(&store, &r, State::Rejected, None, 1).unwrap();
            store.prune(KEY_LIFETIME_MS + 1).unwrap();
            let fresh = admit_one(
                &store,
                "caller",
                &format!("key{arg}"),
                if arg == 1 { arg } else { arg + 1 },
                KEY_LIFETIME_MS + 1,
            )
            .unwrap();
            assert_ne!(fresh.request_id, done.request_id);
            assert_ne!(fresh.generation, done.generation);
            assert_eq!(fresh.state, State::Pending);
        }
    }
    #[test]
    fn restart_withdraws_approval_and_refreshes_pending_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let pending = admit_one(&store, "caller", "pending", 1, 0).unwrap();
        let approved = admit_one(&store, "caller", "approved", 1, 0).unwrap();
        let approved = transition(&store, &approved, State::Approved, None, 1).unwrap();
        let enumerated = admit_one(&store, "caller", "enumerated", 1, 0).unwrap();
        let enumerated = transition(&store, &enumerated, State::Approved, None, 1).unwrap();
        drop(store);

        let store = KeyStore::open(dir.path(), 2).unwrap();
        assert!(matches!(
            transition(&store, &approved, State::Executing, None, 2),
            Err(Error::Stale)
        ));
        let withdrawn = lookup(&store, &approved.domain_key, 2).unwrap();
        assert_eq!(withdrawn.state, State::Expired);
        assert!(matches!(
            transition(&store, &withdrawn, State::Executing, None, 2),
            Err(Error::InvalidTransition)
        ));
        assert_eq!(
            admit_one(&store, "caller", "approved", 1, 2).unwrap(),
            withdrawn
        );

        assert!(matches!(
            transition(&store, &pending, State::Approved, None, 2),
            Err(Error::Stale)
        ));
        let rows = enumerate(&store, 2).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            lookup(&store, &enumerated.domain_key, 2).unwrap().state,
            State::Expired
        );
        let fresh = &rows[0];
        assert_eq!(fresh.state, State::Pending);
        assert_eq!(fresh.request_id, pending.request_id);
        assert_ne!(fresh.boot, pending.boot);
        assert!(matches!(
            transition(&store, fresh, State::Executing, None, 3),
            Err(Error::InvalidTransition)
        ));
        let freshly_approved = transition(&store, fresh, State::Approved, None, 3).unwrap();
        assert_eq!(
            transition(&store, &freshly_approved, State::Executing, None, 4)
                .unwrap()
                .state,
            State::Executing
        );
    }
    #[test]
    fn ignored_update_is_a_storage_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let pending = admit_one(&store, "caller", "key", 1, 0).unwrap();
        store.with_db(|db| db.execute_batch("CREATE TRIGGER ignore_update BEFORE UPDATE ON approval_intents BEGIN SELECT RAISE(IGNORE); END;")).unwrap();
        assert!(matches!(
            transition(&store, &pending, State::Approved, None, 1),
            Err(Error::Storage(_))
        ));
        assert_eq!(lookup(&store, &pending.domain_key, 1).unwrap(), pending);
    }
    #[test]
    fn bounds_leave_no_partial_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let huge = Action::DeleteThread {
            thread_id: "x".repeat(4097),
        };
        assert!(matches!(
            admit(
                &store,
                Intent {
                    caller: "a",
                    caller_kind: CallerKind::Worker,
                    path: "b",
                    key: "c",
                    args: &json!({}),
                    action: huge
                },
                0
            ),
            Err(Error::TooLarge)
        ));
        assert!(enumerate(&store, 0).unwrap().is_empty());
        let r = admit_one(&store, "a", "b", 1, 0).unwrap();
        let r = transition(&store, &r, State::Approved, None, 1).unwrap();
        let r = transition(&store, &r, State::Executing, None, 2).unwrap();
        let huge = ActionResult {
            target_id: "x".repeat(65537),
            status: ResultStatus::Deleted,
        };
        assert!(matches!(
            transition(&store, &r, State::Succeeded, Some(huge), 3),
            Err(Error::TooLarge)
        ));
        assert_eq!(lookup(&store, &r.domain_key, 3).unwrap(), r);
        assert!(matches!(lookup(&store, "missing", 3), Err(Error::NotFound)));
    }
    #[test]
    fn transition_matrix_and_legacy_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        store.with_db(|db| {
            db.execute("INSERT INTO mcp_keys VALUES ('old_thread','old_path','old_key','digest','running','old',NULL,123)", [])?;
            db.execute("CREATE TABLE operation_cancel (id TEXT, digest TEXT, state TEXT, boot TEXT, expires_at INTEGER)", [])?;
            db.execute("INSERT INTO operation_cancel VALUES ('cancel','digest','unknown','old',0)", [])?;
            db.execute("DROP TABLE approval_intents", [])?;
            Ok(())
        }).unwrap();
        drop(store);
        let store = KeyStore::open(dir.path(), 0).unwrap();
        store
            .with_db(|db| {
                assert_eq!(
                    db.query_row(
                        "SELECT count(*) FROM mcp_keys WHERE state='running'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?,
                    1
                );
                assert_eq!(
                    db.query_row(
                        "SELECT count(*) FROM operation_cancel WHERE state='unknown'",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?,
                    1
                );
                Ok(())
            })
            .unwrap();
        let states = [
            State::Pending,
            State::Approved,
            State::Executing,
            State::Succeeded,
            State::Failed,
            State::Rejected,
            State::Expired,
            State::Unknown,
        ];
        let valid = [
            (State::Pending, State::Approved),
            (State::Pending, State::Rejected),
            (State::Pending, State::Expired),
            (State::Approved, State::Executing),
            (State::Executing, State::Succeeded),
            (State::Executing, State::Failed),
            (State::Executing, State::Unknown),
        ];
        for from in states {
            for to in states {
                let key = format!("{from:?}-{to:?}");
                let mut r = admit_one(&store, "caller", &key, 1, 0).unwrap();
                if from != State::Pending {
                    r = transition(&store, &r, State::Approved, None, 1).unwrap();
                }
                if !matches!(from, State::Pending | State::Approved) {
                    if matches!(from, State::Rejected | State::Expired) {
                        // Construct these through their valid pending edge.
                        let pending =
                            admit_one(&store, "caller", &format!("alternate-{key}"), 1, 0).unwrap();
                        r = transition(&store, &pending, from, None, 2).unwrap();
                    } else {
                        r = transition(&store, &r, State::Executing, None, 2).unwrap();
                        if from != State::Executing {
                            r = transition(&store, &r, from, None, 3).unwrap();
                        }
                    }
                }
                let outcome = transition(&store, &r, to, None, 4);
                assert_eq!(
                    outcome.is_ok(),
                    valid.contains(&(from, to)),
                    "{from:?} -> {to:?}: {outcome:?}"
                );
            }
        }
    }
    #[test]
    fn sqlite_failure_rolls_back_pruning() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let first = admit_one(&store, "a", "key", 1, 0).unwrap();
        let first = transition(&store, &first, State::Rejected, None, 1).unwrap();
        store.with_db(|db| db.execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON approval_intents BEGIN SELECT RAISE(ABORT, 'injected failure'); END;")).unwrap();
        assert!(matches!(
            admit_one(&store, "a", "new", 1, KEY_LIFETIME_MS + 1),
            Err(Error::Storage(_))
        ));
        assert_eq!(
            lookup(&store, &first.domain_key, KEY_LIFETIME_MS + 1).unwrap(),
            first
        );
        assert!(enumerate(&store, KEY_LIFETIME_MS + 1).unwrap().is_empty());
    }
    #[test]
    fn concurrent_principals_and_transition_claims() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let s = store.clone();
                let b = barrier.clone();
                std::thread::spawn(move || {
                    b.wait();
                    admit_one(&s, &format!("principal-{i}"), "same-key", 1, 0).unwrap()
                })
            })
            .collect();
        let records: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let ids: std::collections::HashSet<_> = records.iter().map(|r| &r.request_id).collect();
        assert_eq!(ids.len(), 8);
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let s = store.clone();
                let b = barrier.clone();
                let r = records[0].clone();
                std::thread::spawn(move || {
                    b.wait();
                    transition(&s, &r, State::Approved, None, 1)
                })
            })
            .collect();
        let outcomes: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|r| matches!(r, Err(Error::Stale)))
                .count(),
            7
        );
    }
    #[test]
    fn recovery_enumerates_only_open_records_with_caller_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let pending = admit_one(&store, "caller_one", "secret_key_1", 1, 0).unwrap();
        let running = admit_one(&store, "caller_two", "secret_key_2", 1, 0).unwrap();
        let running = transition(&store, &running, State::Approved, None, 1).unwrap();
        let running = transition(&store, &running, State::Executing, None, 2).unwrap();
        let terminal = admit_one(&store, "caller_three", "secret_key_3", 1, 0).unwrap();
        transition(&store, &terminal, State::Rejected, None, 1).unwrap();
        drop(store);
        let store = KeyStore::open(dir.path(), 3).unwrap();
        let rows = enumerate(&store, 3).unwrap();
        assert_eq!(rows.len(), 2);
        let a = rows
            .iter()
            .find(|r| r.domain_key == pending.domain_key)
            .unwrap();
        assert_eq!(a.caller_thread_id.as_str(), "caller_one");
        assert_eq!(a.caller_digest, store.digest(&json!("caller_one")));
        let b = rows
            .iter()
            .find(|r| r.domain_key == running.domain_key)
            .unwrap();
        assert_eq!(b.caller_thread_id.as_str(), "caller_two");
        assert_eq!(b.caller_digest, store.digest(&json!("caller_two")));
        assert_eq!(b.state, State::Unknown);
        assert_eq!(
            lookup(&store, &terminal.domain_key, 3).unwrap().state,
            State::Rejected
        );
    }
    #[test]
    fn worktree_actions_are_bounded_and_preserve_guard_facts() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let guard = WorktreeGuard {
            resolved_path: "/repo/worktree".into(),
            dirty: true,
            ahead: 4,
        };
        let action = Action::RemoveWorktree {
            target: WorktreeTarget::ThreadId(ThreadId::new("thread_1")),
            force: true,
            delete_branch: true,
            delete_unsaved_branch: false,
            guard: guard.clone(),
        };
        let input = |action| Intent {
            caller: "caller",
            caller_kind: CallerKind::User,
            path: "worktree.remove",
            key: "key",
            args: &serde_json::Value::Null,
            action,
        };
        let row = admit(&store, input(action.clone()), 0).unwrap();
        assert_eq!(row.action, action);
        drop(store);
        let store = KeyStore::open(dir.path(), 1).unwrap();
        assert_eq!(lookup(&store, &row.domain_key, 1).unwrap().action, action);
        let path_action = Action::RemoveWorktree {
            target: WorktreeTarget::Path("/repo/worktree".into()),
            force: false,
            delete_branch: false,
            delete_unsaved_branch: false,
            guard,
        };
        assert!(matches!(
            admit(&store, input(path_action), 1),
            Err(Error::Conflict)
        ));
        for bad in ["", ".hidden", "../escape", "bad space", "é"] {
            let bad_action = Action::DeleteThread {
                thread_id: bad.into(),
            };
            assert!(matches!(
                admit(&store, input(bad_action), 1),
                Err(Error::InvalidInput)
            ));
            assert!(matches!(
                admit_one(&store, bad, "key", 1, 1),
                Err(Error::InvalidInput)
            ));
        }
        assert!(matches!(
            admit_one(&store, &"a".repeat(129), "key", 1, 1),
            Err(Error::InvalidInput)
        ));
        let bad_path = Action::RemoveWorktree {
            target: WorktreeTarget::Path("bad\npath".into()),
            force: false,
            delete_branch: false,
            delete_unsaved_branch: false,
            guard: WorktreeGuard {
                resolved_path: "/repo".into(),
                dirty: false,
                ahead: 0,
            },
        };
        assert!(matches!(
            admit(&store, input(bad_path), 1),
            Err(Error::InvalidInput)
        ));
        let malformed = json!({"kind":"remove_worktree", "target":{"kind":"path","value":"/repo", "thread_id":"other"},"force":false,"delete_branch":false,"delete_unsaved_branch":false,"guard":{"resolved_path":"/repo","dirty":false,"ahead":0}});
        assert!(serde_json::from_value::<Action>(malformed).is_err());
    }
    #[test]
    fn project_deletion_is_only_a_record_and_has_no_filesystem_flag() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("kept"), b"keep").unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let action = Action::DeleteProject {
            project_id: "project_1".into(),
            force: true,
        };
        assert!(serde_json::from_value::<Action>(json!({"kind":"delete_project","project_id":"project_1","force":true,"delete_files":true})).is_err());
        let r = admit(
            &store,
            Intent {
                caller: "caller",
                caller_kind: CallerKind::User,
                path: "project.delete",
                key: "private_key",
                args: &json!({}),
                action,
            },
            0,
        )
        .unwrap();
        let r = transition(&store, &r, State::Approved, None, 1).unwrap();
        let r = transition(&store, &r, State::Executing, None, 2).unwrap();
        transition(&store, &r, State::Succeeded, None, 3).unwrap();
        assert_eq!(std::fs::read(repo.join("kept")).unwrap(), b"keep");
    }
    #[test]
    fn concurrent_same_key_different_actions_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let s = store.clone();
                let b = barrier.clone();
                std::thread::spawn(move || {
                    b.wait();
                    let action = Action::DeleteProject {
                        project_id: format!("project_{}", i % 2),
                        force: false,
                    };
                    admit(
                        &s,
                        Intent {
                            caller: "caller",
                            caller_kind: CallerKind::User,
                            path: "project.delete",
                            key: "secret",
                            args: &json!({}),
                            action,
                        },
                        0,
                    )
                })
            })
            .collect();
        let rows: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(rows.iter().filter(|r| r.is_ok()).count(), 4);
        assert_eq!(
            rows.iter()
                .filter(|r| matches!(r, Err(Error::Conflict)))
                .count(),
            4
        );
    }
}
