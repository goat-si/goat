//! The GOAT 1 importer against a synthetic GOAT 1 database: the v1 tables and columns of
//! `055_OrchestrationV2.ts`, `Subagents.ts` and `005_Projections.ts` @ 916b5ccc1b2, filled with
//! rows shaped like GOAT 1's. Never a real user database.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use goat2_contracts::{
    DeliveredAs, LogEvent, LogLine, ModelSelection, ProjectId, ProviderInstanceId, RunOutcome,
    ThreadKind, TurnItemBody,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;
use crate::LaneAStore;

const SCHEMA: &str = "
CREATE TABLE projection_projects (
  project_id TEXT PRIMARY KEY, title TEXT NOT NULL, workspace_root TEXT NOT NULL,
  default_model TEXT, scripts_json TEXT NOT NULL, created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL, deleted_at TEXT);
CREATE TABLE orchestration_v2_projection_threads (
  thread_id TEXT PRIMARY KEY, project_id TEXT NOT NULL, title TEXT NOT NULL,
  default_provider TEXT NOT NULL, runtime_mode TEXT NOT NULL, interaction_mode TEXT NOT NULL,
  active_provider_thread_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  archived_at TEXT, deleted_at TEXT, payload_json TEXT NOT NULL);
CREATE TABLE orchestration_v2_projection_runs (
  run_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, ordinal INTEGER NOT NULL,
  provider TEXT NOT NULL, provider_thread_id TEXT, status TEXT NOT NULL,
  requested_at TEXT NOT NULL, completed_at TEXT, payload_json TEXT NOT NULL);
CREATE TABLE orchestration_v2_projection_turn_items (
  turn_item_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, run_id TEXT, node_id TEXT,
  provider_thread_id TEXT, provider_turn_id TEXT, parent_item_id TEXT, ordinal INTEGER NOT NULL,
  type TEXT NOT NULL, status TEXT NOT NULL, updated_at TEXT NOT NULL, payload_json TEXT NOT NULL);
CREATE TABLE orchestration_v2_projection_messages (
  message_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, run_id TEXT, node_id TEXT,
  role TEXT NOT NULL, streaming INTEGER NOT NULL, created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL, payload_json TEXT NOT NULL);
CREATE TABLE orchestration_v2_projection_subagents (
  subagent_id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, run_id TEXT, parent_node_id TEXT NOT NULL,
  provider TEXT NOT NULL, provider_thread_id TEXT, child_thread_id TEXT, origin TEXT NOT NULL,
  status TEXT NOT NULL, started_at TEXT, completed_at TEXT, updated_at TEXT NOT NULL,
  payload_json TEXT NOT NULL);
";

const IMAGE_ID: &str = "thread-main-0b8b3c1e-1f0a-4c5e-9d2a-3b4c5d6e7f80-png";
const MISSING_ID: &str = "thread-main-1b8b3c1e-1f0a-4c5e-9d2a-3b4c5d6e7f81-png";
const IMAGE_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nnot really an image";

/// A GOAT 1 `userdata` folder.
struct V1 {
    dir: tempfile::TempDir,
    folders: tempfile::TempDir,
}

impl V1 {
    fn empty() -> Self {
        let v1 = Self {
            dir: tempfile::tempdir().unwrap(),
            folders: tempfile::tempdir().unwrap(),
        };
        let conn = v1.conn();
        conn.execute_batch(SCHEMA).unwrap();
        std::fs::create_dir(v1.dir.path().join("attachments")).unwrap();
        v1
    }

    fn conn(&self) -> Connection {
        Connection::open(self.db()).unwrap()
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join(DATABASE_FILE)
    }

    fn folder(&self, name: &str) -> String {
        let path = self.folders.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn project(&self, conn: &Connection, id: &str, title: &str, root: &str) {
        conn.execute(
            "INSERT INTO projection_projects VALUES (?1, ?2, ?3, NULL, '[]', ?4, ?4, NULL)",
            params![id, title, root, "2025-01-01T00:00:00.000Z"],
        )
        .unwrap();
    }

    fn thread(&self, conn: &Connection, id: &str, project: &str, title: &str, extra: Value) {
        let mut payload = json!({
            "createdBy": "user", "creationSource": "web", "id": id, "projectId": project,
            "title": title, "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "gpt-5-codex"},
            "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
            "worktreePath": null, "activeProviderThreadId": "provider-thread-1",
            "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": id},
            "createdAt": "2025-01-01T00:00:00.000Z", "updatedAt": "2025-01-03T00:00:00.000Z",
            "archivedAt": null,
        });
        merge(&mut payload, extra);
        let archived = payload["archivedAt"].as_str().map(str::to_owned);
        let deleted = payload
            .get("deletedAt")
            .and_then(Value::as_str)
            .map(str::to_owned);
        conn.execute(
            "INSERT INTO orchestration_v2_projection_threads VALUES
             (?1, ?2, ?3, 'codex', 'full-access', 'default', NULL, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                project,
                title,
                "2025-01-01T00:00:00.000Z",
                "2025-01-03T00:00:00.000Z",
                archived,
                deleted,
                payload.to_string()
            ],
        )
        .unwrap();
    }

    // discipline-allow: suppression-reason a GOAT 1 run row has this many columns.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        conn: &Connection,
        thread: &str,
        id: &str,
        ordinal: i64,
        status: &str,
        requested: &str,
        completed: Option<&str>,
        message: &str,
    ) {
        let payload = json!({
            "id": id, "threadId": thread, "ordinal": ordinal, "status": status,
            "userMessageId": message, "requestedAt": requested, "startedAt": requested,
            "completedAt": completed,
        });
        conn.execute(
            "INSERT INTO orchestration_v2_projection_runs VALUES (?1, ?2, ?3, 'codex', NULL, ?4, ?5, ?6, ?7)",
            params![id, thread, ordinal, status, requested, completed, payload.to_string()],
        )
        .unwrap();
    }

    fn item(
        &self,
        conn: &Connection,
        thread: &str,
        run: Option<&str>,
        id: &str,
        ordinal: i64,
        body: Value,
    ) {
        let mut payload = json!({
            "id": id, "threadId": thread, "runId": run, "nodeId": "node-1",
            "providerThreadId": "provider-thread-1", "providerTurnId": "provider-turn-1",
            "nativeItemRef": null, "parentItemId": null, "ordinal": ordinal,
            "status": "completed", "title": null,
            "startedAt": "2025-01-02T03:04:05.000Z", "completedAt": "2025-01-02T03:04:06.000Z",
            "updatedAt": "2025-01-02T03:04:06.000Z", "toolSurface": "terminal",
        });
        merge(&mut payload, body);
        conn.execute(
            "INSERT INTO orchestration_v2_projection_turn_items VALUES
             (?1, ?2, ?3, 'node-1', NULL, NULL, NULL, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                thread,
                run,
                ordinal,
                payload["type"].as_str().unwrap(),
                payload["status"].as_str().unwrap(),
                payload["updatedAt"].as_str().unwrap(),
                payload.to_string()
            ],
        )
        .unwrap();
    }

    fn message(
        &self,
        conn: &Connection,
        id: &str,
        thread: &str,
        run: &str,
        role: &str,
        text: &str,
        at: &str,
    ) {
        let payload = json!({
            "id": id, "threadId": thread, "runId": run, "nodeId": null, "role": role,
            "text": text, "attachments": [], "streaming": false, "createdBy": "user",
            "creationSource": "web", "createdAt": at, "updatedAt": at,
        });
        conn.execute(
            "INSERT INTO orchestration_v2_projection_messages VALUES (?1, ?2, ?3, NULL, ?4, 0, ?5, ?5, ?6)",
            params![id, thread, run, role, at, payload.to_string()],
        )
        .unwrap();
    }

    fn attachment(&self, file: &str, bytes: &[u8]) {
        std::fs::write(self.dir.path().join("attachments").join(file), bytes).unwrap();
    }
}

fn merge(target: &mut Value, extra: Value) {
    if let (Some(target), Value::Object(extra)) = (target.as_object_mut(), extra) {
        target.extend(extra);
    }
}

fn user(text: &str, message: &str, attachments: Value) -> Value {
    json!({"type": "user_message", "createdBy": "user", "creationSource": "web",
        "messageId": message, "inputIntent": "turn_start", "text": text, "attachments": attachments})
}

/// Three live threads (one a subagent of another, one with an id GOAT 2 cannot use as a folder
/// name and a run GOAT 1 never finished) and one deleted thread.
fn sample() -> V1 {
    let v1 = V1::empty();
    let conn = v1.conn();
    let matched_root = v1.folder("matched");
    let created_root = v1.folder("created");
    v1.project(&conn, "project-matched", "Matched", &matched_root);
    v1.project(&conn, "project-created", "Created", &created_root);
    v1.project(&conn, "project-gone", "Gone", "/no/such/goat1/folder");

    v1.thread(
        &conn,
        "thread-main",
        "project-matched",
        "Fix the bug",
        json!({}),
    );
    v1.run(
        &conn,
        "thread-main",
        "run-1",
        1,
        "completed",
        "2025-01-02T03:00:00.000Z",
        Some("2025-01-02T03:10:00.000Z"),
        "msg-1",
    );
    let attachments = json!([
        {"type": "image", "id": IMAGE_ID, "name": "screen.png", "mimeType": "image/png", "sizeBytes": IMAGE_BYTES.len()},
        {"type": "image", "id": MISSING_ID, "name": "gone.png", "mimeType": "image/png", "sizeBytes": 10},
    ]);
    v1.item(
        &conn,
        "thread-main",
        Some("run-1"),
        "item-1",
        1,
        user("Fix the bug please", "msg-1", attachments),
    );
    v1.item(
        &conn,
        "thread-main",
        Some("run-1"),
        "item-2",
        2,
        json!({"type": "reasoning", "text": "Looking", "streaming": true}),
    );
    v1.item(&conn, "thread-main", Some("run-1"), "item-3", 3, json!({"type": "command_execution", "input": "cargo test", "output": "test result: ok", "exitCode": 0, "commandActions": []}));
    v1.item(&conn, "thread-main", Some("run-1"), "item-4", 4, json!({"type": "file_change", "fileName": "src/lib.rs", "additions": 2, "deletions": 1, "diffStr": "@@ -1 +1,2 @@"}));
    v1.item(&conn, "thread-main", Some("run-1"), "item-5", 5, json!({"type": "subagent", "subagentId": "node-sub", "origin": "app_owned", "driver": "codex", "providerInstanceId": "codex", "childThreadId": "thread-child", "prompt": "check it", "result": "checked"}));
    v1.item(
        &conn,
        "thread-main",
        Some("run-1"),
        "item-6",
        6,
        json!({"type": "checkpoint", "checkpointId": "cp-1", "scopeId": "scope-1", "files": []}),
    );
    v1.item(&conn, "thread-main", Some("run-1"), "item-7", 7, json!({"type": "assistant_message", "messageId": "msg-answer", "text": "Fixed.", "streaming": false, "updatedAt": "2025-01-02T03:09:00.000Z", "completedAt": "2025-01-02T03:09:00.000Z"}));
    v1.item(
        &conn,
        "thread-main",
        None,
        "item-loose",
        8,
        json!({"type": "system_notice", "message": "outside any run"}),
    );
    v1.run(
        &conn,
        "thread-main",
        "run-2",
        2,
        "failed",
        "2025-01-02T04:00:00.000Z",
        Some("2025-01-02T04:01:00.000Z"),
        "msg-2",
    );
    v1.item(
        &conn,
        "thread-main",
        Some("run-2"),
        "item-8",
        9,
        user("", "msg-2", json!([])),
    );
    v1.message(
        &conn,
        "msg-2",
        "thread-main",
        "run-2",
        "user",
        "And the docs",
        "2025-01-02T04:00:00.000Z",
    );
    v1.item(&conn, "thread-main", Some("run-2"), "item-9", 10, json!({"type": "error", "failure": {"class": "provider_error", "message": "boom", "code": null, "retryable": false}}));
    v1.run(
        &conn,
        "thread-main",
        "run-3",
        3,
        "queued",
        "2025-01-02T05:00:00.000Z",
        None,
        "msg-3",
    );

    v1.thread(&conn, "thread-child", "project-created", "Check it", json!({
        "lineage": {"parentThreadId": "thread-main", "relationshipToParent": "subagent", "rootThreadId": "thread-main"},
        "createdAt": "2025-01-02T03:05:00.000Z",
    }));
    v1.run(
        &conn,
        "thread-child",
        "run-c",
        1,
        "completed",
        "2025-01-02T03:05:00.000Z",
        Some("2025-01-02T03:06:00.000Z"),
        "msg-c",
    );
    v1.item(
        &conn,
        "thread-child",
        Some("run-c"),
        "item-c1",
        1,
        user("check it", "msg-c", json!([])),
    );
    v1.item(&conn, "thread-child", Some("run-c"), "item-c2", 2, json!({"type": "assistant_message", "messageId": "msg-c2", "text": "checked", "streaming": false}));

    v1.thread(
        &conn,
        "thread:odd",
        "project-gone",
        "Odd id",
        json!({
            "archivedAt": "2025-01-05T00:00:00.000Z", "providerInstanceId": "someOtherAgent",
            "modelSelection": {"instanceId": "someOtherAgent", "model": "other"},
        }),
    );
    v1.run(
        &conn,
        "thread:odd",
        "run-o",
        1,
        "running",
        "2025-01-04T00:00:00.000Z",
        None,
        "msg-o",
    );
    v1.item(
        &conn,
        "thread:odd",
        Some("run-o"),
        "item-o1",
        1,
        user("go on", "msg-o", json!([])),
    );
    v1.item(
        &conn,
        "thread:odd",
        Some("run-o"),
        "item-o2",
        2,
        json!({"type": "command_execution", "input": "sleep 100", "status": "running"}),
    );

    v1.thread(
        &conn,
        "thread-gone",
        "project-matched",
        "Deleted",
        json!({"deletedAt": "2025-01-06T00:00:00.000Z"}),
    );
    v1.attachment(&format!("{IMAGE_ID}.png"), IMAGE_BYTES);
    v1
}

/// Projects of the GOAT 2 side: the "matched" folder is already a project.
struct Projects {
    known: HashMap<String, ProjectId>,
    created: Vec<String>,
}

impl Projects {
    fn new(v1: &V1) -> Self {
        let mut known = HashMap::new();
        known.insert(
            v1.folder("matched"),
            ProjectId::new("goat2-project-matched"),
        );
        Self {
            known,
            created: Vec::new(),
        }
    }
}

impl Goat1Projects for Projects {
    fn project_for(&mut self, _title: &str, root: &str, dry_run: bool) -> ProjectChoice {
        if let Some(id) = self.known.get(root) {
            return ProjectChoice::Matched(id.clone());
        }
        if !Path::new(root).is_dir() {
            return ProjectChoice::Missing;
        }
        if dry_run {
            return ProjectChoice::WouldCreate;
        }
        let id = ProjectId::new(format!("goat2-project-{}", self.created.len() + 1));
        self.created.push(root.to_owned());
        self.known.insert(root.to_owned(), id.clone());
        ProjectChoice::Created(id)
    }
}

fn options(v1: &V1, data: &Path, dry_run: bool) -> Goat1ImportOptions {
    Goat1ImportOptions {
        source_dir: v1.dir.path().to_path_buf(),
        data_dir: data.to_path_buf(),
        dry_run,
        known_instances: vec![ProviderInstanceId::new("codex")],
        fallback_model: ModelSelection {
            instance_id: ProviderInstanceId::new("claude"),
            model: "default-model".into(),
            options: None,
        },
        default_cwd: data.to_string_lossy().into_owned(),
    }
}

fn digest(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

fn source_files(v1: &V1) -> Vec<(String, Option<String>)> {
    ["", "-wal", "-shm"]
        .iter()
        .map(|suffix| {
            let name = format!("{DATABASE_FILE}{suffix}");
            let path = v1.dir.path().join(&name);
            (name, digest(&path))
        })
        .collect()
}

fn lines(store: &LaneAStore, id: &str) -> Vec<LogLine> {
    store.read_after(&ThreadId::new(id), 0).unwrap()
}

fn staging_leftovers(data: &Path) -> Vec<String> {
    std::fs::read_dir(data.join("threads"))
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn imports_threads_runs_items_subagents_projects_and_attachments() {
    let v1 = sample();
    let before = source_files(&v1);
    let data = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(data.path()).unwrap();
    let mut projects = Projects::new(&v1);

    let report = import(&options(&v1, data.path(), false), &store, &mut projects).unwrap();

    assert_eq!(report.threads_found, 3, "{report:?}");
    assert_eq!(report.threads_imported, 3, "{report:?}");
    assert_eq!(report.threads_failed, 0, "{report:?}");
    assert_eq!(
        report.runs_imported, 4,
        "the queued run never ran: {report:?}"
    );
    assert_eq!(report.items_imported, 8, "{report:?}");
    assert_eq!(
        report.items_skipped, 2,
        "the checkpoint and the item outside any run: {report:?}"
    );
    assert_eq!(
        (report.projects_matched, report.projects_created),
        (1, 1),
        "{report:?}"
    );
    assert_eq!(
        (report.attachments_copied, report.attachments_skipped),
        (1, 1),
        "{report:?}"
    );
    assert_eq!(projects.created, vec![v1.folder("created")]);
    assert_eq!(staging_leftovers(data.path()), Vec::<String>::new());
    assert_eq!(
        source_files(&v1),
        before,
        "the GOAT 1 database is never written"
    );

    // The main thread: original times, its project, engine-less runs.
    let main = store.card(&ThreadId::new("thread-main")).expect("imported");
    assert_eq!(main.title, "Fix the bug");
    assert_eq!(
        main.project_id,
        Some(ProjectId::new("goat2-project-matched"))
    );
    assert!(main.engine_ref.is_none());
    assert_eq!(main.engine.model_selection.model, "gpt-5-codex");
    // The store writes line times in its own RFC 3339 form (no zero fraction).
    assert_eq!(main.updated_at, "2025-01-02T04:01:00Z");
    let log = lines(&store, "thread-main");
    assert!(matches!(&log[0].event, LogEvent::ThreadCreated(_)));
    assert_eq!(log[0].at, "2025-01-01T00:00:00Z");
    let inputs: Vec<_> = log
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::InputAccepted(a) => Some(a),
            _ => None,
        })
        .collect();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].text, "Fix the bug please");
    assert_eq!(
        inputs[1].text, "And the docs",
        "an empty item text falls back to the message"
    );
    let blob = inputs[0].attachments[0]
        .blob
        .clone()
        .expect("the image was copied");
    assert_eq!(store.read_blob(&main.id, &blob).unwrap(), IMAGE_BYTES);
    assert!(
        inputs[0].attachments[1].blob.is_none(),
        "a missing file keeps only its name"
    );
    for line in &log {
        match &line.event {
            LogEvent::RunStarted(s) => assert!(s.engine_ref.is_none()),
            LogEvent::RunAccepted(a) => assert!(a.engine_turn_ref.is_none()),
            LogEvent::InputDelivered(d) => assert_eq!(d.delivered_as, DeliveredAs::Turn),
            _ => {}
        }
    }
    let outcomes: Vec<_> = log
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::RunFinished(f) => Some(f.outcome.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes, vec![RunOutcome::Completed, RunOutcome::Failed]);
    let items: Vec<_> = log
        .iter()
        .filter_map(|l| match &l.event {
            LogEvent::ItemCompleted(c) => Some((l.at.clone(), c.item.clone())),
            _ => None,
        })
        .collect();
    let kinds: Vec<&str> = items.iter().map(|(_, i)| i.body.type_tag()).collect();
    assert_eq!(
        kinds,
        vec![
            "reasoning",
            "command_execution",
            "file_change",
            "subagent",
            "assistant_message",
            "error"
        ]
    );
    assert_eq!(
        items[1].0, "2025-01-02T03:04:06Z",
        "an item keeps its own time"
    );
    for (_, item) in &items {
        assert_eq!(item.thread_id, main.id);
        assert!(item.provider_thread_id.is_none() && item.provider_turn_id.is_none());
    }
    match &items[3].1.body {
        TurnItemBody::Subagent {
            child_thread_id, ..
        } => {
            assert_eq!(
                child_thread_id.as_ref().map(|c| c.as_str()),
                Some("thread-child")
            );
        }
        other => panic!("{other:?}"),
    }

    // The subagent thread keeps its parent link.
    let child = store
        .card(&ThreadId::new("thread-child"))
        .expect("imported");
    assert_eq!(child.kind, ThreadKind::Worker);
    let parent = child.parent.clone().expect("parent link");
    assert_eq!(parent.thread_id.as_str(), "thread-main");
    assert_eq!(parent.by_item_id.as_str(), "item-5");
    assert_eq!(child.project_id, Some(ProjectId::new("goat2-project-1")));

    // An id GOAT 2 cannot use as a folder name gets a stable one; a run GOAT 1 never finished
    // reads as interrupted, and the thread stays archived.
    let odd_id = convert::goat2_thread_id("thread:odd");
    assert!(odd_id.as_str().starts_with("goat1-"));
    let odd = store.card(&odd_id).expect("imported");
    assert!(odd.archived_at.is_some());
    assert_eq!(odd.project_id, None, "its folder is gone");
    assert_eq!(
        odd.engine.provider_instance_id.as_str(),
        "claude",
        "unknown instance: fallback"
    );
    let odd_log = lines(&store, odd_id.as_str());
    assert!(odd_log.iter().any(|l| matches!(&l.event,
        LogEvent::RunFinished(f) if f.outcome == RunOutcome::Interrupted && f.reason.is_some())));
    assert!(odd_log.iter().any(|l| matches!(&l.event,
        LogEvent::ItemCompleted(c) if c.item.status == goat2_contracts::TurnItemStatus::Interrupted)));

    assert!(
        store.card(&ThreadId::new("thread-gone")).is_none(),
        "deleted in GOAT 1"
    );
}

#[test]
fn a_second_import_brings_only_what_is_new() {
    let v1 = sample();
    let data = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(data.path()).unwrap();
    let mut projects = Projects::new(&v1);
    import(&options(&v1, data.path(), false), &store, &mut projects).unwrap();
    let lines_before = lines(&store, "thread-main").len();

    let again = import(&options(&v1, data.path(), false), &store, &mut projects).unwrap();
    assert_eq!(again.threads_already_present, 3, "{again:?}");
    assert_eq!(
        (
            again.threads_imported,
            again.runs_imported,
            again.items_imported
        ),
        (0, 0, 0)
    );
    assert_eq!(projects.created.len(), 1, "no project is asked for again");
    assert_eq!(store.cards().len(), 3);
    assert_eq!(
        lines(&store, "thread-main").len(),
        lines_before,
        "nothing is duplicated"
    );

    // A thread added in GOAT 1 afterwards is the only one the next run imports.
    let conn = v1.conn();
    v1.thread(&conn, "thread-new", "project-matched", "New", json!({}));
    v1.run(
        &conn,
        "thread-new",
        "run-n",
        1,
        "completed",
        "2025-02-01T00:00:00.000Z",
        Some("2025-02-01T00:01:00.000Z"),
        "msg-n",
    );
    v1.item(
        &conn,
        "thread-new",
        Some("run-n"),
        "item-n",
        1,
        user("new", "msg-n", json!([])),
    );
    drop(conn);
    let third = import(&options(&v1, data.path(), false), &store, &mut projects).unwrap();
    assert_eq!(
        (third.threads_imported, third.threads_already_present),
        (1, 3),
        "{third:?}"
    );
}

#[test]
fn a_dry_run_reports_and_writes_nothing() {
    let v1 = sample();
    let before = source_files(&v1);
    let data = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(data.path()).unwrap();
    let mut projects = Projects::new(&v1);
    let report = import(&options(&v1, data.path(), true), &store, &mut projects).unwrap();
    assert!(report.dry_run);
    assert_eq!(report.threads_imported, 3, "{report:?}");
    assert_eq!(report.runs_imported, 4, "{report:?}");
    assert_eq!(report.items_imported, 8, "{report:?}");
    assert_eq!(
        (report.projects_matched, report.projects_created),
        (1, 1),
        "{report:?}"
    );
    assert_eq!(
        (report.attachments_copied, report.attachments_skipped),
        (1, 1),
        "{report:?}"
    );
    assert!(store.cards().is_empty());
    assert!(projects.created.is_empty());
    assert_eq!(staging_leftovers(data.path()), Vec::<String>::new());
    assert_eq!(source_files(&v1), before);
}

#[test]
fn a_running_goat1_with_rows_still_in_its_wal_is_read_from_a_private_copy() {
    let v1 = V1::empty();
    {
        let conn = v1.conn();
        conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))
            .unwrap();
    }
    // GOAT 1 "running": its connection stays open and never checkpoints, so the rows below
    // live only in statev2.sqlite-wal.
    let writer = v1.conn();
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    v1.thread(&writer, "thread-wal", "project-x", "In the WAL", json!({}));
    v1.run(
        &writer,
        "thread-wal",
        "run-w",
        1,
        "completed",
        "2025-03-01T00:00:00.000Z",
        Some("2025-03-01T00:01:00.000Z"),
        "msg-w",
    );
    v1.item(
        &writer,
        "thread-wal",
        Some("run-w"),
        "item-w",
        1,
        user("from the wal", "msg-w", json!([])),
    );
    assert!(
        std::fs::metadata(v1.dir.path().join(format!("{DATABASE_FILE}-wal")))
            .unwrap()
            .len()
            > 0
    );
    let before = source_files(&v1);

    let data = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(data.path()).unwrap();
    let report = import(
        &options(&v1, data.path(), false),
        &store,
        &mut Projects::new(&v1),
    )
    .unwrap();
    assert_eq!(report.threads_imported, 1, "{report:?}");
    let log = lines(&store, "thread-wal");
    assert!(
        log.iter()
            .any(|l| matches!(&l.event, LogEvent::InputAccepted(a) if a.text == "from the wal"))
    );
    assert_eq!(
        source_files(&v1),
        before,
        "GOAT 1's database, WAL and shm are untouched"
    );
    drop(writer);
}

#[test]
fn attachments_stay_inside_their_folder_and_under_the_size_limit() {
    let v1 = V1::empty();
    let conn = v1.conn();
    v1.thread(&conn, "thread-a", "project-x", "Attachments", json!({}));
    v1.run(
        &conn,
        "thread-a",
        "run-a",
        1,
        "completed",
        "2025-03-01T00:00:00.000Z",
        Some("2025-03-01T00:01:00.000Z"),
        "msg-a",
    );
    let big = "thread-a-2b8b3c1e-1f0a-4c5e-9d2a-3b4c5d6e7f82-bin";
    let attachments = json!([
        {"type": "file", "id": "../../secret", "name": "secret.txt", "mimeType": "text/plain", "sizeBytes": 6},
        {"type": "file", "id": big, "name": "big.bin", "mimeType": "application/octet-stream", "sizeBytes": 1},
        {"type": "file", "id": "thread-a-link", "name": "link.txt", "mimeType": "text/plain", "sizeBytes": 6},
    ]);
    v1.item(
        &conn,
        "thread-a",
        Some("run-a"),
        "item-a",
        1,
        user("files", "msg-a", attachments),
    );
    drop(conn);
    std::fs::write(v1.dir.path().join("secret"), b"secret").unwrap();
    let file = std::fs::File::create(v1.dir.path().join("attachments").join(format!("{big}.bin")))
        .unwrap();
    file.set_len(source::MAX_ATTACHMENT_BYTES + 1).unwrap();
    drop(file);
    // A link inside the folder that points outside it (where links can be made).
    let link = v1.dir.path().join("attachments").join("thread-a-link.txt");
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(v1.dir.path().join("secret"), &link);
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_file(v1.dir.path().join("secret"), &link);

    let data = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(data.path()).unwrap();
    let report = import(
        &options(&v1, data.path(), false),
        &store,
        &mut Projects::new(&v1),
    )
    .unwrap();
    assert_eq!(
        (report.attachments_copied, report.attachments_skipped),
        (0, 3),
        "{report:?}"
    );
    let log = lines(&store, "thread-a");
    let input = log
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::InputAccepted(a) => Some(a),
            _ => None,
        })
        .unwrap();
    assert_eq!(input.attachments.len(), 3);
    assert!(input.attachments.iter().all(|a| a.blob.is_none()));
    let blobs = data.path().join("threads").join("thread-a").join("blobs");
    assert!(!blobs.exists() || std::fs::read_dir(blobs).unwrap().next().is_none());
}

#[test]
fn a_missing_or_foreign_database_is_refused() {
    let data = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(data.path()).unwrap();
    let empty = tempfile::tempdir().unwrap();
    let v1 = V1::empty();
    let mut opts = options(&v1, data.path(), false);
    opts.source_dir = empty.path().to_path_buf();
    assert!(matches!(
        import(&opts, &store, &mut Projects::new(&v1)),
        Err(Goat1ImportError::NotFound)
    ));
    Connection::open(empty.path().join(DATABASE_FILE))
        .unwrap()
        .execute_batch("CREATE TABLE unrelated (x TEXT);")
        .unwrap();
    match import(&opts, &store, &mut Projects::new(&v1)) {
        Err(Goat1ImportError::Source(detail)) => {
            assert!(detail.contains("not a GOAT 1 database"), "{detail}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(staging_leftovers(data.path()), Vec::<String>::new());
}

#[test]
fn item_kinds_map_onto_goat2_items_or_are_left_out() {
    struct NoMessages;
    impl convert::Messages for NoMessages {
        fn message(&self, _: &str) -> Option<Value> {
            None
        }
        fn assistant_messages(&self, _: &str) -> Vec<Value> {
            Vec::new()
        }
    }
    let ids = HashMap::from([("thread-child".to_string(), ThreadId::new("thread-child"))]);
    let fallback = ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "m".into(),
        options: None,
    };
    let ctx = convert::Context {
        ids: &ids,
        known_instances: &[],
        fallback_model: &fallback,
        default_cwd: "/",
    };
    let thread = ThreadId::new("t");
    let run = goat2_contracts::RunId::new("r");
    let cases = [
        (
            json!({"type": "proposed_plan", "planId": "p", "markdown": "# plan", "streaming": true}),
            Some("proposed_plan"),
        ),
        (
            json!({"type": "todo_list", "planId": "p", "steps": [{"id": "1", "text": "a", "status": "completed", "durationMs": 5}]}),
            Some("todo_list"),
        ),
        (
            json!({"type": "web_search", "patterns": ["x"]}),
            Some("web_search"),
        ),
        (
            json!({"type": "file_search", "pattern": "x"}),
            Some("file_search"),
        ),
        (
            json!({"type": "dynamic_tool", "toolName": "goat_run", "input": {"a": 1}, "output": "ok"}),
            Some("dynamic_tool"),
        ),
        (
            json!({"type": "compaction", "driver": null, "summary": "s"}),
            Some("compaction"),
        ),
        (
            json!({"type": "system_notice", "message": "m"}),
            Some("system_notice"),
        ),
        (
            json!({"type": "run_interrupt_result", "message": "Stopped"}),
            Some("system_notice"),
        ),
        (
            json!({"type": "approval_request", "requestId": "q", "requestKind": "command"}),
            Some("approval_request"),
        ),
        (
            json!({"type": "thread_created", "targetThreadId": "thread-child", "targetRunId": "r9", "targetProviderInstanceId": "codex", "targetModel": "m"}),
            Some("thread_created"),
        ),
        (
            json!({"type": "command_execution", "input": "ls", "commandActions": [{"type": "unknown-shape"}]}),
            Some("command_execution"),
        ),
        (
            json!({"type": "checkpoint", "checkpointId": "c", "scopeId": "s", "files": []}),
            None,
        ),
        (json!({"type": "human_handoff", "handoff": {}}), None),
        (json!({"type": "secret_request", "label": "x"}), None),
        (json!({"type": "a_kind_from_the_future"}), None),
        (json!({"type": "command_execution"}), None),
    ];
    for (body, expected) in cases {
        let kind = body["type"].as_str().unwrap().to_owned();
        let mut payload =
            json!({"status": "running", "ordinal": 3, "updatedAt": "2025-01-01T00:00:00Z"});
        merge(&mut payload, body);
        let item = source::V1Item {
            id: "i".into(),
            run_id: Some("r".into()),
            kind: kind.clone(),
            payload,
        };
        let converted = convert::item_from_v1(
            &item,
            &thread,
            &run,
            &ctx,
            &NoMessages,
            "2025-01-01T00:00:00Z",
        );
        assert_eq!(
            converted.as_ref().map(|i| i.body.type_tag()),
            expected,
            "{kind}"
        );
        if let Some(item) = converted {
            assert_eq!(
                item.status,
                goat2_contracts::TurnItemStatus::Interrupted,
                "{kind}"
            );
            if let TurnItemBody::ThreadCreated { target_run_id, .. } = &item.body {
                assert!(target_run_id.is_none());
            }
        }
    }
}
