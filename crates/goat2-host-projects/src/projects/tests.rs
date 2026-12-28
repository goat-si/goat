//! Host tests for the projects module. Cases lifted from v1 @ 916b5ccc1b2 cite their v1 test.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Duration, Utc};
use goat2_contracts::{
    KnownProjectIcon, ProjectId, ProjectScript, ProjectText, ProjectsFile, ThreadEnvMode,
    ThreadEnvModeKnown, ThreadId,
};
use serde_json::json;

use super::*;

struct Env {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    repos: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repos = tmp.path().join("repos");
    std::fs::create_dir_all(&repos).unwrap();
    Env {
        data,
        repos,
        _tmp: tmp,
    }
}

impl Env {
    fn options(&self) -> ProjectsOptions {
        ProjectsOptions {
            path: self.data.join(PROJECTS_FILE_NAME),
            home: Some(self.repos.clone()),
            fsync: false,
        }
    }
    fn open(&self) -> Projects {
        Projects::open(self.options()).unwrap()
    }
    fn repo(&self, name: &str) -> PathBuf {
        let dir = self.repos.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

fn pid(id: &str) -> ProjectId {
    ProjectId::new(id)
}

fn text(s: &str) -> ProjectText {
    ProjectText::parse(s).unwrap()
}

fn create(id: &str, root: &Path) -> ProjectCreate {
    ProjectCreate {
        project_id: pid(id),
        title: text(id),
        workspace_root: root.display().to_string(),
        create_workspace_root_if_missing: false,
        scripts: None,
        key: None,
    }
}

fn script(id: &str) -> ProjectScript {
    serde_json::from_value(json!({
        "id": id, "name": "Test", "command": "pnpm test", "icon": "test", "runOnWorktreeCreate": false
    }))
    .unwrap()
}

/// The stored form of a workspace root: the real path, plain on Windows (no `\\?\` prefix; R-FP-8a).
fn real(path: &Path) -> String {
    goat2_engine_api::verbatim::plain_path(&std::fs::canonicalize(path).unwrap())
        .to_string_lossy()
        .into_owned()
}

#[derive(Default)]
struct FakeThreads {
    ids: Vec<ThreadId>,
    deleted: Mutex<Vec<ThreadId>>,
    fail_on: Option<ThreadId>,
}

impl ProjectThreads for FakeThreads {
    fn thread_ids(&self, _: &ProjectId) -> Result<Vec<ThreadId>, String> {
        Ok(self
            .ids
            .iter()
            .filter(|id| !self.deleted.lock().unwrap().contains(id))
            .cloned()
            .collect())
    }
    fn delete_thread(&self, _: &ProjectId, id: &ThreadId) -> Result<(), String> {
        if self.fail_on.as_ref() == Some(id) {
            return Err("thread is running".into());
        }
        self.deleted.lock().unwrap().push(id.clone());
        Ok(())
    }
}

#[test]
fn a_project_is_written_atomically_and_survives_a_restart() {
    let env = env();
    let root = env.repo("opencodex");
    let projects = env.open();
    let created = projects.create(create("p1", &root)).unwrap();
    assert_eq!(created.workspace_root.as_str(), real(&root));
    assert_eq!(created.created_at, created.updated_at);
    assert!(created.deleted_at.is_none() && created.scripts.is_empty());

    // The file is a version 1 ProjectsFile, and no temporary file is left beside it.
    let bytes = std::fs::read(env.data.join(PROJECTS_FILE_NAME)).unwrap();
    let file: ProjectsFile = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(file.version, 1);
    assert_eq!(file.projects, vec![created.clone()]);
    let names: Vec<_> = std::fs::read_dir(&env.data)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    let mut names = names;
    names.sort();
    assert_eq!(
        names,
        vec![
            PROJECTS_FILE_NAME.to_string(),
            format!("{PROJECTS_FILE_NAME}.lock")
        ]
    );

    // "Restart": a new instance reads the same rows.
    drop(projects);
    let reopened = env.open();
    assert_eq!(reopened.list(false), vec![created.clone()]);
    assert_eq!(reopened.get(&pid("p1"), false), Some(created));
}

#[test]
fn no_file_means_no_projects() {
    let env = env();
    let projects = env.open();
    assert!(projects.list(true).is_empty());
    assert!(!env.data.join(PROJECTS_FILE_NAME).exists());
}

#[test]
fn an_unreadable_or_newer_file_is_refused_and_left_alone() {
    let env = env();
    std::fs::create_dir_all(&env.data).unwrap();
    let path = env.data.join(PROJECTS_FILE_NAME);
    for body in [r#"{"version":2,"projects":[]}"#, "{not json"] {
        std::fs::write(&path, body).unwrap();
        let err = Projects::open(env.options()).err().unwrap();
        assert!(matches!(err, ProjectsError::Unreadable { .. }), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
    }
}

// v1 ProjectCommands.test.ts "rejects a workspace root held by another active project" and
// ProjectService.test.ts "rejects a workspace another active project holds".
#[cfg(unix)]
#[cfg(unix)]
#[test]
fn the_same_folder_is_refused_under_any_spelling() {
    let env = env();
    let root = env.repo("app");
    let projects = env.open();
    projects.create(create("p1", &root)).unwrap();

    let link = env.repos.join("app-link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    let spellings = vec![
        root.display().to_string(),
        format!("  {}/  ", root.display()),
        format!("{}/../app", root.display()),
        link.display().to_string(),
        "~/app".to_string(),
    ];
    for spelling in spellings {
        let mut input = create("p2", &root);
        input.workspace_root = spelling.clone();
        match projects.create(input) {
            Err(ProjectsError::Conflict {
                conflicting_project_id,
                ..
            }) => assert_eq!(conflicting_project_id, pid("p1"), "{spelling}"),
            other => panic!("{spelling}: {other:?}"),
        }
    }
    assert_eq!(projects.list(true).len(), 1);
}

#[test]
fn a_different_letter_case_is_the_same_folder_only_on_a_case_insensitive_volume() {
    let env = env();
    let root = env.repo("Dev");
    let projects = env.open();
    projects.create(create("p1", &root)).unwrap();
    let other_case = env.repos.join("dev");
    let case_insensitive = other_case.exists();
    if !case_insensitive {
        std::fs::create_dir_all(&other_case).unwrap();
    }
    let result = projects.create(create("p2", &other_case));
    if case_insensitive {
        assert!(
            matches!(result, Err(ProjectsError::Conflict { .. })),
            "{result:?}"
        );
    } else {
        assert!(result.is_ok(), "{result:?}");
    }
}

#[test]
fn workspace_roots_follow_v1_normalization() {
    let env = env();
    let projects = env.open();
    let missing = env.repos.join("missing");
    assert!(matches!(
        projects.create(create("p1", &missing)),
        Err(ProjectsError::Workspace(
            WorkspaceRootError::NotExists { .. }
        ))
    ));
    let file = env.repos.join("file.txt");
    std::fs::write(&file, "x").unwrap();
    assert!(matches!(
        projects.create(create("p1", &file)),
        Err(ProjectsError::Workspace(
            WorkspaceRootError::NotDirectory { .. }
        ))
    ));
    let mut blank = create("p1", &missing);
    blank.workspace_root = "   ".into();
    assert!(matches!(
        projects.create(blank),
        Err(ProjectsError::Invalid { .. })
    ));
    // createWorkspaceRootIfMissing makes the folder (a new project by name).
    let mut input = create("p1", &missing);
    input.create_workspace_root_if_missing = true;
    let created = projects.create(input).unwrap();
    assert!(missing.is_dir());
    assert_eq!(created.workspace_root.as_str(), real(&missing));
    assert!(projects.list(true).len() == 1);
}

// v1 ProjectCommands.test.ts "requires the project to exist, and to be absent on create".
#[test]
fn a_project_id_is_created_once_and_must_exist_to_change() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    assert!(matches!(
        projects.create(create("p1", &env.repo("b"))),
        Err(ProjectsError::Invalid { .. })
    ));
    let patch = ProjectPatch {
        project_id: pid("nope"),
        title: Some(text("x")),
        ..ProjectPatch::new(pid("unused"))
    };
    assert!(matches!(
        projects.update(patch),
        Err(ProjectsError::NotFound { .. })
    ));
}

// v1 ProjectCommands.test.ts "keeps the first pin and archive time, and clears both on undo".
#[test]
fn pin_and_archive_keep_the_first_time_and_clear_on_undo() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let flags = |pinned, archived| ProjectPatch {
        project_id: pid("p1"),
        pinned: Some(pinned),
        archived: Some(archived),
        ..ProjectPatch::new(pid("unused"))
    };
    let first = projects.update(flags(true, true)).unwrap();
    let pinned_at = first.pinned_at.clone().unwrap();
    let archived_at = first.archived_at.clone().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let again = projects.update(flags(true, true)).unwrap();
    assert_eq!(again.pinned_at.as_deref(), Some(pinned_at.as_str()));
    assert_eq!(again.archived_at.as_deref(), Some(archived_at.as_str()));
    assert!(again.updated_at > first.updated_at);
    let undone = projects.update(flags(false, false)).unwrap();
    assert!(undone.pinned_at.is_none() && undone.archived_at.is_none());
    // Archived projects stay listed (the picker hides them); threads and files are kept.
    drop(projects);
    assert_eq!(env.open().get(&pid("p1"), false), Some(undone));
}

#[test]
fn settings_change_and_persist() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let selection =
        serde_json::from_value(json!({"instanceId": "codex", "model": "gpt-6.1-terra"})).unwrap();
    let icon: KnownProjectIcon =
        serde_json::from_value(json!({"kind": "lucide", "name": "rocket", "color": "blue"}))
            .unwrap();
    let updated = projects
        .update(ProjectPatch {
            project_id: pid("p1"),
            title: Some(text("Renamed")),
            default_model_selection: Some(Some(selection)),
            default_thread_env_mode: Some(Some(ThreadEnvMode::from(ThreadEnvModeKnown::Worktree))),
            auto_pull: Some(true),
            project_icon: Some(Some(icon)),
            scripts: Some(vec![script("test")]),
            ..ProjectPatch::new(pid("unused"))
        })
        .unwrap();
    assert_eq!(updated.title.as_str(), "Renamed");
    assert_eq!(updated.auto_pull, Some(true));
    assert_eq!(updated.scripts.len(), 1);
    drop(projects);
    let projects = env.open();
    assert_eq!(projects.get(&pid("p1"), false), Some(updated.clone()));
    // Clearing the nullable defaults.
    let cleared = projects
        .update(ProjectPatch {
            project_id: pid("p1"),
            default_model_selection: Some(None),
            default_thread_env_mode: Some(None),
            project_icon: Some(None),
            ..ProjectPatch::new(pid("unused"))
        })
        .unwrap();
    assert!(cleared.default_model_selection.is_none());
    assert!(cleared.default_thread_env_mode.is_none() && cleared.project_icon.is_none());
}

// v1 ProjectCommands.test.ts "keeps legacy scripts editable and removable while rejecting new invalid ones".
#[test]
fn stored_invalid_script_ids_stay_editable_while_new_ones_are_refused() {
    let env = env();
    let projects = env.open();
    let mut input = create("p1", &env.repo("a"));
    input.scripts = Some(vec![script("Legacy_ID")]);
    projects.create(input).unwrap();
    let set = |scripts| ProjectPatch {
        project_id: pid("p1"),
        scripts: Some(scripts),
        ..ProjectPatch::new(pid("unused"))
    };
    projects
        .update(set(vec![script("Legacy_ID"), script("lint")]))
        .unwrap();
    for bad in ["Bad", "-lead", "a.b", "abcdefghijklmnopqrstuvwxy"] {
        match projects.update(set(vec![script(bad)])) {
            Err(ProjectsError::Invalid { detail, .. }) => {
                assert!(detail.starts_with("Script IDs must be 1-24"), "{detail}")
            }
            other => panic!("{bad}: {other:?}"),
        }
    }
    assert!(projects.update(set(vec![])).unwrap().scripts.is_empty());
}

#[test]
fn a_monogram_has_at_most_two_characters() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let icon = |t: &str| ProjectPatch {
        project_id: pid("p1"),
        project_icon: Some(Some(
            serde_json::from_value(json!({"kind": "monogram", "text": t, "color": "red"})).unwrap(),
        )),
        ..ProjectPatch::new(pid("unused"))
    };
    projects.update(icon("GO")).unwrap();
    projects.update(icon("한글")).unwrap();
    assert!(matches!(
        projects.update(icon("GOA")),
        Err(ProjectsError::Invalid { .. })
    ));
}

#[test]
fn moving_a_project_onto_another_projects_folder_is_refused() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    projects.create(create("p2", &env.repo("b"))).unwrap();
    let mv = |root: &Path| ProjectPatch {
        project_id: pid("p2"),
        workspace_root: Some(root.display().to_string()),
        ..ProjectPatch::new(pid("unused"))
    };
    assert!(matches!(
        projects.update(mv(&env.repos.join("a"))),
        Err(ProjectsError::Conflict { .. })
    ));
    let moved = projects.update(mv(&env.repo("c"))).unwrap();
    assert_eq!(moved.workspace_root.as_str(), real(&env.repos.join("c")));
}

// v1 ProjectService.test.ts "treats a deleted project as missing for updates and new deletes".
#[test]
fn delete_needs_force_with_threads_then_hides_the_project() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    projects.create(create("p1", &root)).unwrap();
    let threads = FakeThreads {
        ids: vec![ThreadId::new("t-new"), ThreadId::new("t-old")],
        ..Default::default()
    };
    assert!(matches!(
        projects.delete(&pid("p1"), false, None, &threads),
        Err(ProjectsError::NotEmpty { .. })
    ));
    assert!(threads.deleted.lock().unwrap().is_empty());
    let deleted = projects.delete(&pid("p1"), true, None, &threads).unwrap();
    assert_eq!(*threads.deleted.lock().unwrap(), threads.ids);
    assert!(deleted.deleted_at.is_some());
    assert!(root.is_dir(), "the folder stays on disk");
    assert!(projects.get(&pid("p1"), false).is_none());
    assert!(projects.list(false).is_empty());
    assert_eq!(projects.list(true), vec![deleted.clone()]);
    assert!(matches!(
        projects.delete(&pid("p1"), true, None, &threads),
        Err(ProjectsError::NotFound { .. })
    ));
    let patch = ProjectPatch {
        project_id: pid("p1"),
        title: Some(text("x")),
        ..ProjectPatch::new(pid("unused"))
    };
    assert!(matches!(
        projects.update(patch),
        Err(ProjectsError::NotFound { .. })
    ));
    // The folder is free again for a new project.
    projects.create(create("p2", &root)).unwrap();
    drop(projects);
    assert_eq!(env.open().get(&pid("p1"), true), Some(deleted));
}

#[test]
fn a_failed_thread_delete_keeps_the_project_for_a_retry() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let mut threads = FakeThreads {
        ids: vec![ThreadId::new("t1"), ThreadId::new("t2")],
        fail_on: Some(ThreadId::new("t2")),
        ..Default::default()
    };
    assert!(matches!(
        projects.delete(&pid("p1"), true, None, &threads),
        Err(ProjectsError::Operation {
            operation: "delete-thread",
            ..
        })
    ));
    assert!(projects.get(&pid("p1"), false).is_some());
    threads.fail_on = None;
    projects.delete(&pid("p1"), true, None, &threads).unwrap();
    assert_eq!(*threads.deleted.lock().unwrap(), threads.ids);
}

#[test]
fn deleted_rows_are_dropped_thirty_days_after_deletion() {
    let env = env();
    let projects = env.open();
    projects.create(create("old", &env.repo("a"))).unwrap();
    projects.create(create("recent", &env.repo("b"))).unwrap();
    projects.create(create("live", &env.repo("c"))).unwrap();
    projects
        .delete(&pid("old"), false, None, &FakeThreads::default())
        .unwrap();
    projects
        .delete(&pid("recent"), false, None, &FakeThreads::default())
        .unwrap();
    drop(projects);
    // Backdate "old" to 31 days and "recent" to 29 days ago.
    let path = env.data.join(PROJECTS_FILE_NAME);
    let mut file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for row in file["projects"].as_array_mut().unwrap() {
        let days = match row["id"].as_str().unwrap() {
            "old" => 31,
            "recent" => 29,
            _ => continue,
        };
        row["deletedAt"] = json!((Utc::now() - Duration::days(days)).to_rfc3339());
    }
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();

    let reopened = env.open();
    let mut ids: Vec<_> = reopened.list(true).into_iter().map(|p| p.id).collect();
    ids.sort();
    assert_eq!(ids, vec![pid("live"), pid("recent")]);
    let on_disk: ProjectsFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(on_disk.projects.len(), 2);
}

#[test]
fn bootstrap_creates_a_workspace_project_exactly_once() {
    // v1 ProjectService.test.ts "auto-bootstraps a workspace exactly once".
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    let (first, created) = projects.bootstrap(create("p1", &root)).unwrap();
    assert!(created);
    let (second, created) = projects.bootstrap(create("p2", &root)).unwrap();
    assert!(!created);
    assert_eq!(first, second);
    assert_eq!(
        projects.get_by_workspace_root("~/a", false).unwrap(),
        Some(first)
    );
}

#[cfg(unix)]
#[test]
fn a_failed_write_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let env = env();
    let projects = env.open();
    let before = projects.create(create("p1", &env.repo("a"))).unwrap();
    std::fs::set_permissions(&env.data, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = projects.update(ProjectPatch {
        project_id: pid("p1"),
        title: Some(text("x")),
        ..ProjectPatch::new(pid("unused"))
    });
    std::fs::set_permissions(&env.data, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        matches!(result, Err(ProjectsError::Operation { .. })),
        "{result:?}"
    );
    assert_eq!(projects.get(&pid("p1"), false), Some(before.clone()));
    drop(projects);
    assert_eq!(env.open().list(true), vec![before]);
}

// goat.json: v1 GoatProjectFileLoader.test.ts cases.
#[test]
fn goat_json_is_read_with_v1_rules() {
    let env = env();
    let root = env.repo("a");
    // "returns none when both project files are missing"
    assert!(load_goat_project_file(&root).is_none());
    // "falls back to the legacy project file"
    std::fs::write(
        root.join("t3.json"),
        r#"{"defaultThreadEnvMode":"worktree"}"#,
    )
    .unwrap();
    let legacy = load_goat_project_file(&root).unwrap();
    assert_eq!(
        legacy.default_thread_env_mode,
        Some(ThreadEnvMode::from(ThreadEnvModeKnown::Worktree))
    );
    // "prefers goat.json over a legacy file", with comments and trailing commas (v1 lenient JSON).
    std::fs::write(
        root.join("goat.json"),
        r#"{
          // checked in by the team
          "$schema": "https://goat-si.github.io/goat/schema/goat.json", /* a URL keeps its // */
          "scripts": [
            {"name": "Test", "command": "pnpm test // not a comment", "runOnWorktreeCreate": true,},
          ],
        }"#,
    )
    .unwrap();
    let file = load_goat_project_file(&root).unwrap();
    assert_eq!(
        file.schema.as_deref(),
        Some("https://goat-si.github.io/goat/schema/goat.json")
    );
    let scripts = file.scripts.unwrap();
    assert_eq!(scripts[0].command.as_str(), "pnpm test // not a comment");
    assert_eq!(scripts[0].run_on_worktree_create, Some(true));
    assert!(file.default_thread_env_mode.is_none());
    // "reports invalid goat.json without falling back"
    std::fs::write(root.join("goat.json"), r#"{"scripts":[{"name":"x"}]}"#).unwrap();
    assert!(load_goat_project_file(&root).is_none());
    // "returns none for malformed JSON without failing"
    std::fs::write(root.join("goat.json"), "{").unwrap();
    assert!(load_goat_project_file(&root).is_none());
}

#[test]
fn the_contract_fixture_goat_json_loads() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../goat2-contracts/tests/fixtures/goat_project_file/example.json");
    let env = env();
    let root = env.repo("a");
    std::fs::copy(fixture, root.join("goat.json")).unwrap();
    let file = load_goat_project_file(&root).unwrap();
    assert!(!file.scripts.unwrap_or_default().is_empty());
}

// Review round 1 (30962c9) findings.

#[test]
fn new_projects_store_auto_pull_false_like_v1() {
    // v1 ProjectStore.ts:249 (autoPull: false on project.created).
    let env = env();
    let created = env.open().create(create("p1", &env.repo("a"))).unwrap();
    assert_eq!(created.auto_pull, Some(false));
}

#[test]
fn a_folder_sync_failure_after_the_rename_keeps_memory_equal_to_disk() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    projects
        .fail_dir_sync
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let result = projects.update(ProjectPatch {
        title: Some(text("Renamed")),
        ..ProjectPatch::new(pid("p1"))
    });
    // Applied but not durable: the caller hears about it, and memory holds what the file holds.
    assert!(
        matches!(result, Err(ProjectsError::NotDurable { .. })),
        "{result:?}"
    );
    projects
        .fail_dir_sync
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let renamed = projects.get(&pid("p1"), false).unwrap();
    assert_eq!(renamed.title.as_str(), "Renamed");
    let on_disk: ProjectsFile =
        serde_json::from_slice(&std::fs::read(env.data.join(PROJECTS_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(on_disk.projects, vec![renamed]);
    // A later change builds on the renamed row instead of overwriting it with the old one.
    let pinned = projects
        .update(ProjectPatch {
            pinned: Some(true),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    assert_eq!(pinned.title.as_str(), "Renamed");
    drop(projects);
    assert_eq!(env.open().get(&pid("p1"), false), Some(pinned));
}

#[test]
fn only_one_instance_owns_projects_json() {
    let env = env();
    let first = env.open();
    match Projects::open(env.options()) {
        Err(ProjectsError::Busy { .. }) => {}
        other => panic!("{:?}", other.err()),
    }
    first.create(create("p1", &env.repo("a"))).unwrap();
    drop(first);
    assert_eq!(env.open().list(false).len(), 1);
}

/// Threads that keep a count of deletes; with `appear_once` one more thread shows up after the first
/// round of deletes, as a thread created while the project is deleted would.
#[derive(Default)]
struct RacingThreads {
    live: Mutex<Vec<ThreadId>>,
    deleted: Mutex<Vec<ThreadId>>,
    appear_once: Mutex<Option<ThreadId>>,
}

impl ProjectThreads for RacingThreads {
    fn thread_ids(&self, _: &ProjectId) -> Result<Vec<ThreadId>, String> {
        let mut live = self.live.lock().unwrap();
        if !self.deleted.lock().unwrap().is_empty()
            && let Some(late) = self.appear_once.lock().unwrap().take()
        {
            live.push(late);
        }
        Ok(live.clone())
    }
    fn delete_thread(&self, _: &ProjectId, id: &ThreadId) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        let at = live.iter().position(|t| t == id).ok_or("already deleted")?;
        live.remove(at);
        self.deleted.lock().unwrap().push(id.clone());
        Ok(())
    }
}

#[test]
fn a_forced_delete_also_deletes_a_thread_created_during_the_cascade() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let threads = RacingThreads {
        live: Mutex::new(vec![ThreadId::new("t1")]),
        appear_once: Mutex::new(Some(ThreadId::new("late"))),
        ..Default::default()
    };
    projects.delete(&pid("p1"), true, None, &threads).unwrap();
    assert_eq!(
        *threads.deleted.lock().unwrap(),
        vec![ThreadId::new("t1"), ThreadId::new("late")]
    );
    assert!(threads.live.lock().unwrap().is_empty());
}

#[test]
fn concurrent_deletes_cascade_once() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let threads = RacingThreads {
        live: Mutex::new((0..20).map(|i| ThreadId::new(format!("t{i}"))).collect()),
        ..Default::default()
    };
    let results: Vec<_> = std::thread::scope(|s| {
        let a = s.spawn(|| projects.delete(&pid("p1"), true, None, &threads));
        let b = s.spawn(|| projects.delete(&pid("p1"), true, None, &threads));
        vec![a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .any(|r| matches!(r, Err(ProjectsError::NotFound { .. })))
    );
    assert_eq!(threads.deleted.lock().unwrap().len(), 20);
}

#[test]
fn while_live_runs_only_for_a_live_project() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let title = projects
        .while_live(&pid("p1"), |p| p.title.as_str().to_owned())
        .unwrap();
    assert_eq!(title, "p1");
    projects
        .delete(&pid("p1"), false, None, &FakeThreads::default())
        .unwrap();
    assert!(matches!(
        projects.while_live(&pid("p1"), |_| ()),
        Err(ProjectsError::NotFound { .. })
    ));
}

#[cfg(unix)]
#[cfg(unix)]
#[test]
fn an_update_naming_the_current_root_is_no_move() {
    // v1 ProjectService.ts:508: the current root is dropped from the command. Here it is compared with
    // the row under the planning lock, so another spelling of the same folder changes nothing.
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    let created = projects.create(create("p1", &root)).unwrap();
    let link = env.repos.join("a-link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    let updated = projects
        .update(ProjectPatch {
            workspace_root: Some(link.display().to_string()),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    assert_eq!(updated.workspace_root, created.workspace_root);
}

// Keyed calls: ProjectsFile receipts (C5-2a) carry v1's command receipts (ProjectService.ts:276-355).

fn key(k: &str, args: &str) -> ProjectKey {
    ProjectKey {
        client_request_id: serde_json::from_value(json!(k)).unwrap(),
        args_digest: goat2_contracts::project_args_digest(&json!({ "args": args })).unwrap(),
    }
}

fn keyed_create(id: &str, root: &Path, k: &str) -> ProjectCreate {
    ProjectCreate {
        key: Some(key(k, &format!("create {id}"))),
        ..create(id, root)
    }
}

// v1 ProjectService.test.ts:309 "commits the event, the row and the receipt together, once per command id".
#[test]
fn a_keyed_create_is_replayed_after_a_restart_without_running_again() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    let first = projects.create(keyed_create("p1", &root, "k1")).unwrap();
    drop(projects);
    let on_disk: ProjectsFile =
        serde_json::from_slice(&std::fs::read(env.data.join(PROJECTS_FILE_NAME)).unwrap()).unwrap();
    assert_eq!(on_disk.receipts.len(), 1);
    assert_eq!(on_disk.receipts[0].status.as_str(), "accepted");
    assert_eq!(on_disk.receipts[0].tool.as_str(), "project.create");
    assert_eq!(on_disk.receipts[0].result.as_ref().unwrap().project, first);

    // After a restart the retry returns the stored result, even though the folder is gone now.
    std::fs::remove_dir(&root).unwrap();
    let reopened = env.open();
    assert_eq!(
        reopened.create(keyed_create("p1", &root, "k1")).unwrap(),
        first
    );
    assert_eq!(reopened.list(true).len(), 1);
    assert_eq!(reopened.receipts().len(), 1);
}

#[test]
fn an_accepted_retry_returns_the_result_as_first_stored() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    let first = projects.create(keyed_create("p1", &root, "k1")).unwrap();
    projects
        .update(ProjectPatch {
            title: Some(text("Renamed")),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    let replayed = projects.create(keyed_create("p1", &root, "k1")).unwrap();
    assert_eq!(replayed, first);
    assert_eq!(replayed.title.as_str(), "p1");
}

// v1 ProjectService.test.ts:357 "replays a rejected receipt instead of re-planning the command" and
// :563 "replays a workspace conflict after the workspace frees up".
#[test]
fn a_keyed_refusal_is_recorded_and_replayed_after_the_folder_frees_up() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    projects.create(create("p1", &root)).unwrap();
    let conflict = projects.create(keyed_create("p2", &root, "k2"));
    assert!(
        matches!(conflict, Err(ProjectsError::Conflict { .. })),
        "{conflict:?}"
    );
    let receipts = projects.receipts();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].status.as_str(), "rejected");
    assert!(receipts[0].result.is_none());
    projects
        .delete(&pid("p1"), false, None, &FakeThreads::default())
        .unwrap();
    drop(projects);
    let reopened = env.open();
    match reopened.create(keyed_create("p2", &root, "k2")) {
        Err(ProjectsError::Conflict {
            conflicting_project_id,
            ..
        }) => assert_eq!(conflicting_project_id, pid("p1")),
        other => panic!("{other:?}"),
    }
    // An unkeyed call plans again and succeeds.
    reopened.create(create("p2", &root)).unwrap();
}

#[test]
fn an_unkeyed_refusal_writes_nothing() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    projects.create(create("p1", &root)).unwrap();
    let path = env.data.join(PROJECTS_FILE_NAME);
    let before = std::fs::read(&path).unwrap();
    assert!(projects.create(create("p2", &root)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(projects.receipts().is_empty());
}

// v1 ProjectService.ts:331-335 (a command id belongs to one command) and ToolAdmission's argument check.
#[test]
fn a_key_reused_for_another_tool_project_or_arguments_is_refused() {
    let env = env();
    let projects = env.open();
    projects
        .create(keyed_create("p1", &env.repo("a"), "k"))
        .unwrap();
    match projects.create(ProjectCreate {
        key: Some(key("k", "create p1")),
        ..create("p2", &env.repo("b"))
    }) {
        Err(ProjectsError::Operation { detail, .. }) => {
            assert_eq!(
                detail,
                "Command k was already used by project.create for p1."
            )
        }
        other => panic!("{other:?}"),
    }
    let other_tool = projects.update(ProjectPatch {
        title: Some(text("x")),
        key: Some(key("k", "create p1")),
        ..ProjectPatch::new(pid("p1"))
    });
    assert!(
        matches!(other_tool, Err(ProjectsError::Operation { .. })),
        "{other_tool:?}"
    );
    match projects.create(ProjectCreate {
        key: Some(key("k", "other arguments")),
        ..create("p1", &env.repo("a"))
    }) {
        Err(ProjectsError::Operation { detail, .. }) => {
            assert_eq!(detail, "Command k was already used with other arguments.")
        }
        other => panic!("{other:?}"),
    }
    assert!(projects.get(&pid("p2"), true).is_none());
    assert_eq!(
        projects.get(&pid("p1"), false).unwrap().title.as_str(),
        "p1"
    );
}

// v1 ProjectService.test.ts:593 "returns the deleted project when a completed delete is retried".
#[test]
fn a_keyed_delete_retried_returns_the_deleted_project() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let threads = FakeThreads::default();
    let deleted = projects
        .delete(&pid("p1"), false, Some(&key("d1", "delete")), &threads)
        .unwrap();
    drop(projects);
    let projects = env.open();
    let retried = projects
        .delete(&pid("p1"), false, Some(&key("d1", "delete")), &threads)
        .unwrap();
    assert_eq!(retried, deleted);
    // A new key on the deleted project is "not found", as in v1 (:622).
    assert!(matches!(
        projects.delete(&pid("p1"), false, Some(&key("d2", "delete")), &threads),
        Err(ProjectsError::NotFound { .. })
    ));
}

#[test]
fn receipts_are_kept_a_day_and_at_most_two_hundred() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    for i in 0..(PROJECT_RECEIPTS_MAX + 5) {
        projects
            .update(ProjectPatch {
                pinned: Some(i % 2 == 0),
                key: Some(key(&format!("u{i}"), "pin")),
                ..ProjectPatch::new(pid("p1"))
            })
            .unwrap();
    }
    let receipts = projects.receipts();
    assert_eq!(receipts.len(), PROJECT_RECEIPTS_MAX);
    assert_eq!(
        receipts[0].client_request_id.as_str(),
        "u5",
        "the oldest go first"
    );
    drop(projects);

    // Age every receipt past 24 hours: the next write drops them, and keeps its own.
    let path = env.data.join(PROJECTS_FILE_NAME);
    let mut file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let old = (Utc::now() - Duration::hours(25)).to_rfc3339();
    for r in file["receipts"].as_array_mut().unwrap() {
        r["at"] = json!(old);
    }
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    let projects = env.open();
    assert_eq!(
        projects.receipts().len(),
        PROJECT_RECEIPTS_MAX,
        "pruned on write, not on open"
    );
    projects
        .update(ProjectPatch {
            title: Some(text("t")),
            key: Some(key("fresh", "rename")),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    let left: Vec<_> = projects
        .receipts()
        .into_iter()
        .map(|r| r.client_request_id.as_str().to_owned())
        .collect();
    assert_eq!(left, vec!["fresh".to_string()]);
}

#[test]
fn an_unkeyed_change_keeps_the_receipts() {
    let env = env();
    let projects = env.open();
    projects
        .create(keyed_create("p1", &env.repo("a"), "k1"))
        .unwrap();
    projects
        .update(ProjectPatch {
            pinned: Some(true),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    drop(projects);
    assert_eq!(env.open().receipts().len(), 1);
}

// v1 ProjectStore.ts:189-194, 273: a rename makes the title custom, and it stays custom.
#[test]
fn a_rename_marks_the_title_custom() {
    let env = env();
    let projects = env.open();
    let created = projects.create(create("p1", &env.repo("a"))).unwrap();
    assert_eq!(created.has_custom_title, None);
    projects
        .update(ProjectPatch {
            title: Some(text("Named")),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    let pinned = projects
        .update(ProjectPatch {
            pinned: Some(true),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    assert_eq!(pinned.has_custom_title, Some(true));
    drop(projects);
    assert_eq!(
        env.open().get(&pid("p1"), false).unwrap().has_custom_title,
        Some(true)
    );
}

#[test]
fn the_mcp_update_arguments_become_a_patch() {
    let input: goat2_contracts::ProjectUpdateInput = serde_json::from_value(json!({
        "projectId": "p1", "title": "T", "defaultModelSelection": null,
        "defaultThreadEnvMode": "worktree", "pinned": true
    }))
    .unwrap();
    let patch = ProjectPatch::from(input);
    assert_eq!(patch.title.unwrap().as_str(), "T");
    assert_eq!(patch.default_model_selection, Some(None));
    assert_eq!(
        patch.default_thread_env_mode,
        Some(Some(ThreadEnvMode::from(ThreadEnvModeKnown::Worktree)))
    );
    assert_eq!(patch.pinned, Some(true));
    assert!(patch.archived.is_none() && patch.workspace_root.is_none());
}

#[test]
fn repository_actions_setting_survives_restart_and_is_project_scoped() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    projects.create(create("p2", &env.repo("b"))).unwrap();
    let input: goat2_contracts::ProjectUpdateInput = serde_json::from_value(json!({
        "projectId": "p1", "repositoryActionsEnabled": false
    }))
    .unwrap();
    projects.update(ProjectPatch::from(input)).unwrap();
    projects.update(ProjectPatch::new(pid("p1"))).unwrap();
    drop(projects);
    let projects = env.open();
    let p1 = serde_json::to_value(projects.get(&pid("p1"), false).unwrap()).unwrap();
    let p2 = serde_json::to_value(projects.get(&pid("p2"), false).unwrap()).unwrap();
    assert_eq!(p1["repositoryActionsEnabled"], false);
    assert_ne!(p2["repositoryActionsEnabled"], false);
}

#[test]
fn the_live_list_follows_every_change() {
    let env = env();
    let projects = env.open();
    let mut rx = projects.subscribe();
    assert!(rx.borrow_and_update().is_empty());
    projects.create(create("p1", &env.repo("a"))).unwrap();
    assert!(rx.has_changed().unwrap());
    assert_eq!(rx.borrow_and_update()[0].id, pid("p1"));
    // A refused change publishes nothing.
    assert!(projects.create(create("p1", &env.repo("b"))).is_err());
    assert!(!rx.has_changed().unwrap());
    projects
        .delete(&pid("p1"), false, None, &FakeThreads::default())
        .unwrap();
    assert!(
        rx.borrow_and_update().is_empty(),
        "deleted projects leave the list"
    );
}

// Another process holding projects.json (review round 2): the lock is an OS file lock, so a second
// process is refused too. The child is this test binary running the ignored lock_holder_child test.
#[test]
fn another_process_holding_projects_json_is_refused() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let env = env();
    let mut child = Command::new(crate::test_self_exe())
        .args([
            "--exact",
            "projects::tests::lock_holder_child",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("P5P_LOCK_HOLDER_PATH", env.data.join(PROJECTS_FILE_NAME))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    loop {
        let line = lines.next().expect("child output").unwrap();
        if line.contains("LOCK HELD") {
            break;
        }
    }
    match Projects::open(env.options()) {
        Err(ProjectsError::Busy { .. }) => {}
        other => panic!("{:?}", other.err()),
    }
    // Closing the child's stdin lets it exit, which releases the lock.
    child.stdin.take().unwrap().flush().unwrap();
    assert!(child.wait().unwrap().success());
    env.open();
}

#[test]
#[ignore = "child process of another_process_holding_projects_json_is_refused"]
fn lock_holder_child() {
    use std::io::Read;
    let Some(path) = std::env::var_os("P5P_LOCK_HOLDER_PATH") else {
        return;
    };
    let _projects = Projects::open(ProjectsOptions {
        path: PathBuf::from(path),
        home: None,
        fsync: false,
    })
    .unwrap();
    println!("LOCK HELD");
    let mut rest = Vec::new();
    std::io::stdin().read_to_end(&mut rest).unwrap();
}

// Windows (review round 2, paths.rs same_file without a stable file id): a letter-case spelling on an
// ordinary (case-insensitive) folder is the same folder.
#[cfg(windows)]
#[test]
fn windows_letter_case_spellings_of_one_folder_conflict() {
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("Dev"))).unwrap();
    let result = projects.create(create("p2", &env.repos.join("DEV")));
    assert!(
        matches!(result, Err(ProjectsError::Conflict { .. })),
        "{result:?}"
    );
}

// Windows case-sensitive folders (fsutil file setCaseSensitiveInfo): `dev` and `Dev` are two folders and
// both may be projects. Ignored by default: marking a folder case-sensitive needs fsutil and the
// Windows feature behind it; run with --ignored on a Windows host.
#[cfg(windows)]
#[test]
#[ignore = "needs fsutil file setCaseSensitiveInfo on the test machine"]
fn windows_case_sensitive_folders_stay_distinct() {
    let env = env();
    let status = std::process::Command::new("fsutil.exe")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(&env.repos)
        .arg("enable")
        .status()
        .expect("fsutil runs");
    assert!(
        status.success(),
        "fsutil could not mark the folder case-sensitive"
    );
    let projects = env.open();
    projects.create(create("p1", &env.repo("dev"))).unwrap();
    projects.create(create("p2", &env.repo("Dev"))).unwrap();
    assert_eq!(projects.list(false).len(), 2);
}

// Review round 3: the feed sends whole lists, so changes made before a subscriber reads come as one
// newest list that holds them all.
#[test]
fn changes_before_a_subscriber_reads_arrive_in_the_newest_list() {
    let env = env();
    let projects = env.open();
    let mut rx = projects.subscribe();
    rx.borrow_and_update();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    projects.create(create("p2", &env.repo("b"))).unwrap();
    projects
        .update(ProjectPatch {
            title: Some(text("Renamed")),
            ..ProjectPatch::new(pid("p1"))
        })
        .unwrap();
    assert!(rx.has_changed().unwrap());
    let list = rx.borrow_and_update().clone();
    let mut ids: Vec<_> = list.iter().map(|p| p.id.clone()).collect();
    ids.sort();
    assert_eq!(ids, vec![pid("p1"), pid("p2")]);
    assert_eq!(
        list.iter()
            .find(|p| p.id == pid("p1"))
            .unwrap()
            .title
            .as_str(),
        "Renamed"
    );
    assert_eq!(list, projects.list(false));
}

// Review round 4: a keyed retry of a change whose folder sync failed reports success only once the
// folder is synced.
#[test]
fn a_keyed_retry_reports_success_only_after_the_folder_is_synced() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    projects
        .fail_dir_sync
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let first = projects.create(keyed_create("p1", &root, "k1"));
    assert!(
        matches!(first, Err(ProjectsError::NotDurable { .. })),
        "{first:?}"
    );
    // Still failing: the retry does not claim success.
    let retry = projects.create(keyed_create("p1", &root, "k1"));
    assert!(
        matches!(retry, Err(ProjectsError::NotDurable { .. })),
        "{retry:?}"
    );
    projects
        .fail_dir_sync
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let replayed = projects.create(keyed_create("p1", &root, "k1")).unwrap();
    assert_eq!(replayed, projects.get(&pid("p1"), false).unwrap());
    assert_eq!(projects.list(true).len(), 1);
}

// Review round 4: a receipt older than 24 hours no longer counts, even before a write prunes it.
#[test]
fn an_expired_receipt_no_longer_replays_or_refuses() {
    let env = env();
    let projects = env.open();
    projects
        .create(keyed_create("p1", &env.repo("a"), "k"))
        .unwrap();
    drop(projects);
    let path = env.data.join(PROJECTS_FILE_NAME);
    let mut file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    file["receipts"][0]["at"] = json!((Utc::now() - Duration::hours(25)).to_rfc3339());
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    let projects = env.open();
    assert_eq!(
        projects.receipts().len(),
        1,
        "still on disk until the next write"
    );
    // The same key with other arguments for another project runs instead of being refused.
    let created = projects
        .create(ProjectCreate {
            key: Some(key("k", "other arguments")),
            ..create("p2", &env.repo("b"))
        })
        .unwrap();
    assert_eq!(created.id, pid("p2"));
    let left: Vec<_> = projects
        .receipts()
        .into_iter()
        .map(|r| r.project_id)
        .collect();
    assert_eq!(
        left,
        vec![pid("p2")],
        "the expired receipt was pruned by that write"
    );
}

// Review round 5: after a restart, a keyed retry of a change whose folder sync failed still syncs the
// folder before it reports success.
#[test]
fn a_keyed_retry_after_a_restart_syncs_the_folder_before_replaying() {
    let env = env();
    let root = env.repo("a");
    let projects = env.open();
    projects
        .fail_dir_sync
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let first = projects.create(keyed_create("p1", &root, "k1"));
    assert!(
        matches!(first, Err(ProjectsError::NotDurable { .. })),
        "{first:?}"
    );
    drop(projects);
    let projects = env.open();
    // The sync still fails after the restart: the retry must not claim success.
    projects
        .fail_dir_sync
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let retry = projects.create(keyed_create("p1", &root, "k1"));
    assert!(
        matches!(retry, Err(ProjectsError::NotDurable { .. })),
        "{retry:?}"
    );
    projects
        .fail_dir_sync
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let replayed = projects.create(keyed_create("p1", &root, "k1")).unwrap();
    assert_eq!(replayed.id, pid("p1"));
    assert_eq!(projects.list(true).len(), 1);
}

// v1 inferProjectTitleFromPath (packages/client-runtime/src/state/projects.ts:149-157).
#[test]
fn an_opened_folder_is_titled_after_its_last_segment_like_v1() {
    use super::infer_project_title_from_path as title;
    assert_eq!(title("/Users/me/notes"), "notes");
    assert_eq!(title("/Users/me/notes/"), "notes");
    assert_eq!(title(" C:\\code\\app\\ "), "app");
    assert_eq!(title("/"), "/");
}

fn open_key(k: &str, root: &str) -> ProjectKey {
    ProjectKey {
        client_request_id: serde_json::from_value(json!(k)).unwrap(),
        args_digest: goat2_contracts::project_args_digest(&json!({ "workspaceRoot": root }))
            .unwrap(),
    }
}

/// Review r1 (ae81c8b) P1: a keyed open replays its first outcome from the receipt, also after a restart,
/// and the key cannot be reused for another folder.
#[test]
fn a_keyed_open_replays_after_a_restart_and_refuses_other_arguments() {
    let env = env();
    let a = env.repo("a").display().to_string();
    let b = env.repo("b").display().to_string();
    {
        let projects = env.open();
        let (p, created) = projects
            .open_folder(&a, pid("open-1"), Some(open_key("k1", &a)))
            .unwrap();
        assert!(created);
        assert_eq!(p.id, pid("open-1"));
    }
    let projects = env.open();
    let (p, created) = projects
        .open_folder(&a, pid("open-1"), Some(open_key("k1", &a)))
        .unwrap();
    assert!(
        created,
        "the retry after a restart answers as the first time"
    );
    assert_eq!(p.id, pid("open-1"));
    let err = projects
        .open_folder(&b, pid("open-1"), Some(open_key("k1", &b)))
        .unwrap_err();
    assert!(err.to_string().contains("other arguments"), "{err}");
    assert!(projects.get_by_workspace_root(&b, false).unwrap().is_none());
}

#[test]
fn a_keyed_unarchive_by_open_replays_as_not_created() {
    let env = env();
    let a = env.repo("a").display().to_string();
    let projects = env.open();
    projects.create(create("p1", Path::new(&a))).unwrap();
    let mut patch = ProjectPatch::new(pid("p1"));
    patch.archived = Some(true);
    projects.update(patch).unwrap();
    let (p, created) = projects
        .open_folder(&a, pid("open-x"), Some(open_key("k2", &a)))
        .unwrap();
    assert!(!created && p.archived_at.is_none() && p.id == pid("p1"));
    drop(projects);
    let projects = env.open();
    let (p, created) = projects
        .open_folder(&a, pid("open-x"), Some(open_key("k2", &a)))
        .unwrap();
    assert!(!created && p.id == pid("p1"));
}

/// Review r2 (ab77e05) P1: a keyed open of a live project records its answer too, so after a restart
/// its retry replays it (also once the project is deleted) and the key cannot be reused elsewhere.
#[test]
fn a_keyed_open_of_a_live_project_replays_after_restart_delete_and_refuses_other_arguments() {
    let env = env();
    let a = env.repo("a").display().to_string();
    let b = env.repo("b").display().to_string();
    {
        let projects = env.open();
        projects.create(create("p1", Path::new(&a))).unwrap();
        let (p, created) = projects
            .open_folder(&a, pid("open-y"), Some(open_key("k3", &a)))
            .unwrap();
        assert!(!created && p.id == pid("p1"));
        projects
            .delete(&pid("p1"), false, None, &FakeThreads::default())
            .unwrap();
    }
    let projects = env.open();
    let (p, created) = projects
        .open_folder(&a, pid("open-y"), Some(open_key("k3", &a)))
        .unwrap();
    assert!(!created && p.id == pid("p1"), "replayed, not a new project");
    assert!(projects.get_by_workspace_root(&a, false).unwrap().is_none());
    let err = projects
        .open_folder(&b, pid("open-y"), Some(open_key("k3", &b)))
        .unwrap_err();
    assert!(err.to_string().contains("other arguments"), "{err}");
}

#[test]
fn named_project_slug_icon_readme_and_commit_failure_match_v1() {
    use super::named::{
        describe_commit_failure, fold_latin_diacritics, is_windows_reserved_file_name,
        named_project_icon_svg, named_project_readme, new_project_folder_name,
    };
    assert_eq!(
        fold_latin_diacritics("tìm café Łukasz ß"),
        "tim cafe Lukasz ss"
    );
    assert_eq!(new_project_folder_name("My Demo App!"), "my-demo-app");
    assert_eq!(new_project_folder_name("   !!!   "), "project");
    assert_eq!(new_project_folder_name("CON"), "con-project");
    assert_eq!(new_project_folder_name("lpt1"), "lpt1-project");
    assert!(is_windows_reserved_file_name("aux.txt"));
    assert!(!is_windows_reserved_file_name("auxiliary"));
    let long = "a".repeat(80);
    assert_eq!(new_project_folder_name(&long).len(), 64);

    let svg = named_project_icon_svg("Alpha & Beta");
    assert!(svg.contains("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\">"));
    assert!(svg.contains(">AB</text>"));
    let single_svg = named_project_icon_svg("Solo");
    assert!(single_svg.contains("font-size=\"32\""));
    assert!(single_svg.contains(">S</text>"));

    assert_eq!(
        named_project_readme("Notes"),
        "<img src=\"assets/icon.svg\" width=\"64\" height=\"64\" alt=\"\">\n\n# Notes\n\nCreated in GOAT.\n"
    );
    assert_eq!(
        describe_commit_failure("Author identity unknown\n*** Please tell me who you are."),
        "Git has no name or email on this machine. Set user.name and user.email, then commit."
    );
    assert_eq!(
        describe_commit_failure("line 1\nfatal: disk full\n"),
        "fatal: disk full"
    );
    assert_eq!(
        describe_commit_failure("   \n"),
        "Git could not make the first commit."
    );
}

#[cfg(unix)]
#[test]
fn create_named_preserves_commit_error_on_keyed_replay_and_cleans_up_on_scaffold_failure() {
    use std::os::unix::fs::PermissionsExt;
    let env = env();
    let projects = env.open();

    // Fake git that succeeds on config/init/add and fails commit with identity error.
    let fake_git = env.data.join("fake-git-no-id.sh");
    std::fs::write(
        &fake_git,
        "#!/bin/sh\nif [ \"$1\" = \"commit\" ]; then\n  echo 'Author identity unknown' >&2\n  exit 128\nfi\nexec git \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let key = ProjectKey {
        client_request_id: serde_json::from_value(json!("k-named-commit-err")).unwrap(),
        args_digest: "a".repeat(64),
    };
    let created = projects
        .create_named_with_git(
            pid("named-1"),
            ProjectText::parse("No Identity Repo").unwrap(),
            Some(key.clone()),
            Some(&fake_git),
        )
        .unwrap();
    assert_eq!(
        created.commit_error.as_deref(),
        Some(
            "Git has no name or email on this machine. Set user.name and user.email, then commit."
        )
    );
    assert!(Path::new(created.project.workspace_root.as_str()).is_dir());

    // Keyed replay returns the exact same ProjectCreateResult including commit_error without creating a second folder.
    let replayed = projects
        .create_named_with_git(
            pid("named-1"),
            ProjectText::parse("No Identity Repo").unwrap(),
            Some(key),
            Some(&fake_git),
        )
        .unwrap();
    assert_eq!(replayed, created);
    assert!(
        !projects
            .named_projects_root()
            .join("no-identity-repo-2")
            .exists()
    );

    // Missing git executable keeps the created folder + scaffolded files with a warning instead of failing.
    let missing_git = env.data.join("definitely-missing-git");
    let gitless = projects
        .create_named_with_git(
            pid("named-2"),
            ProjectText::parse("Missing Git Repo").unwrap(),
            None,
            Some(&missing_git),
        )
        .expect("missing git should still create and register the project folder");
    assert!(
        gitless
            .commit_error
            .as_deref()
            .is_some_and(|m| m.contains("Git isn't installed")),
        "{:?}",
        gitless.commit_error
    );
    let gitless_root = Path::new(gitless.project.workspace_root.as_str());
    assert!(gitless_root.join("README.md").is_file());
    assert!(gitless_root.join("assets/icon.svg").is_file());

    // A failing git init still returns an error and cleans up the claimed folder.
    let broken_git = env.data.join("fake-git-init-fail.sh");
    std::fs::write(&broken_git, "#!/bin/sh\necho 'init boom' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&broken_git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let err = projects
        .create_named_with_git(
            pid("named-3"),
            ProjectText::parse("Broken Git Repo").unwrap(),
            None,
            Some(&broken_git),
        )
        .unwrap_err();
    assert!(err.to_string().contains("init boom"), "{err}");
    assert!(
        !projects
            .named_projects_root()
            .join("broken-git-repo")
            .exists(),
        "claimed folder must be removed on scaffold failure"
    );
}

#[test]
fn goat_json_loads_symlink_directories_and_build_outputs() {
    let env = env();
    let root = env.repo("symlink-build-outputs");
    std::fs::write(
        root.join("goat.json"),
        r#"{
          // Shared local directories and build outputs
          "symlinkDirectories": ["vendor/cache", "assets/models",],
          "buildOutputs": ["out", "apps/web/.turbo",],
        }"#,
    )
    .unwrap();

    let file = load_goat_project_file(&root).expect("valid goat.json");
    let symlinks: Vec<&str> = file
        .symlink_directories
        .as_ref()
        .expect("symlinkDirectories")
        .iter()
        .map(goat2_contracts::GoatProjectFilePath::as_str)
        .collect();
    let outputs: Vec<&str> = file
        .build_outputs
        .as_ref()
        .expect("buildOutputs")
        .iter()
        .map(goat2_contracts::GoatProjectFilePath::as_str)
        .collect();
    assert_eq!(symlinks, vec!["vendor/cache", "assets/models"]);
    assert_eq!(outputs, vec!["out", "apps/web/.turbo"]);

    // Over-cap symlinkDirectories makes goat.json invalid and returns None cleanly.
    let over_cap: Vec<String> = (0..=goat2_contracts::GOAT_PROJECT_FILE_MAX_SYMLINK_DIRECTORIES)
        .map(|i| format!("dir-{i}"))
        .collect();
    std::fs::write(
        root.join("goat.json"),
        json!({ "symlinkDirectories": over_cap }).to_string(),
    )
    .unwrap();
    assert!(load_goat_project_file(&root).is_none());
}

#[test]
fn a_path_belongs_to_the_innermost_project_that_holds_it() {
    let env = env();
    let outer = env.repo("mono");
    let inner = env.repo("mono/apps/web");
    let other = env.repo("other");
    std::fs::create_dir_all(inner.join("src")).unwrap();
    let projects = env.open();
    projects.create(create("outer", &outer)).unwrap();
    projects.create(create("inner", &inner)).unwrap();
    let id = |path: &Path| {
        projects
            .containing(&path.display().to_string())
            .map(|p| p.id)
    };
    assert_eq!(id(&outer), Some(pid("outer")));
    assert_eq!(id(&outer.join("apps")), Some(pid("outer")));
    assert_eq!(id(&inner.join("src")), Some(pid("inner")));
    assert_eq!(id(&other), None);
    assert_eq!(id(&env.repos.join("missing")), None);
    // A symlinked spelling resolves to the same project (Unix: a Windows symlink needs a privilege).
    #[cfg(unix)]
    {
        let link = env.repos.join("web-link");
        std::os::unix::fs::symlink(&inner, &link).unwrap();
        assert_eq!(id(&link), Some(pid("inner")));
    }
}

#[test]
fn a_linked_worktree_outside_every_root_belongs_to_its_main_checkout() {
    let env = env();
    let main = env.repo("app");
    let worktree = env.repo("worktrees/app-feature");
    let git_dir = main.join(".git/worktrees/app-feature");
    std::fs::create_dir_all(&git_dir).unwrap();
    std::fs::create_dir_all(worktree.join("crates")).unwrap();
    let projects = env.open();
    projects.create(create("app", &main)).unwrap();
    let found = || {
        let path = worktree.join("crates").display().to_string();
        projects.containing(&path).map(|p| p.id)
    };
    // A pointer without the main checkout's link back is not trusted.
    let pointer = format!("gitdir: {}\n", git_dir.display());
    std::fs::write(worktree.join(".git"), pointer).unwrap();
    assert_eq!(found(), None);
    let back = format!("{}\n", worktree.join(".git").display());
    std::fs::write(git_dir.join("gitdir"), back).unwrap();
    assert_eq!(found(), Some(pid("app")));
    // A relative pointer is read from the .git file's folder.
    let relative = "gitdir: ../../app/.git/worktrees/app-feature\n";
    std::fs::write(worktree.join(".git"), relative).unwrap();
    assert_eq!(found(), Some(pid("app")));
    // So is a relative link back (git worktree --relative-paths), from the admin folder.
    let back_relative = "../../../../worktrees/app-feature/.git\n";
    std::fs::write(git_dir.join("gitdir"), back_relative).unwrap();
    assert_eq!(found(), Some(pid("app")));
}

#[test]
fn an_explicit_project_must_hold_the_cwd() {
    let env = env();
    let app = env.repo("app");
    let other = env.repo("other");
    let loose = env.repo("loose");
    let projects = env.open();
    projects.create(create("app", &app)).unwrap();
    projects.create(create("other", &other)).unwrap();
    let place = |explicit: Option<&str>, cwd: Option<&Path>| {
        let cwd = cwd.map(|c| c.display().to_string());
        projects.place(explicit.map(pid), cwd.as_deref())
    };
    assert_eq!(place(Some("app"), Some(&app)), Ok(Some(pid("app"))));
    assert_eq!(place(Some("app"), None), Ok(Some(pid("app"))));
    assert_eq!(place(None, Some(&other)), Ok(Some(pid("other"))));
    assert_eq!(place(None, Some(&loose)), Ok(None));
    let clash = place(Some("app"), Some(&other)).unwrap_err();
    assert!(
        clash.contains("app") && clash.contains("project other"),
        "{clash}"
    );
    let unheld = place(Some("app"), Some(&loose)).unwrap_err();
    assert!(unheld.contains("no registered project"), "{unheld}");
    assert!(place(Some("app"), Some(&env.repos.join("missing"))).is_err());
}
/// Review R1 P2: moving a project's root drops the identity read for the old root.
#[test]
fn a_root_move_clears_the_repository_identity() {
    let env = env();
    let projects = env.open();
    let first = env.repo("first");
    let second = env.repo("second");
    projects.create(create("p", &first)).unwrap();
    let identity = goat2_contracts::RepositoryIdentity {
        canonical_key: text("github.com/o/r"),
        locator: goat2_contracts::RepositoryIdentityLocator {
            source: goat2_contracts::RepositoryLocatorSourceKnown::GitRemote.into(),
            remote_name: text("origin"),
            remote_url: text("https://github.com/o/r.git"),
        },
        web_url: None,
        root_path: None,
        display_name: None,
        provider: None,
        owner: None,
        name: None,
        origin: None,
    };
    let root = projects.get(&pid("p"), false).unwrap().workspace_root;
    assert!(
        projects
            .set_repository_identity(&pid("p"), root.as_str(), Some(identity))
            .unwrap()
    );
    let mut patch = ProjectPatch::new(pid("p"));
    patch.workspace_root = Some(second.display().to_string());
    let moved = projects.update(patch).unwrap();
    assert!(
        moved.repository_identity.is_none(),
        "identity of the old root kept"
    );
}

/// Both ways to start a project script keep out what the host's own process inherited: the folders GOAT 1
/// names in its terminals and this host's token. The child is this test binary, so no test changes its own
/// environment.
#[cfg(unix)]
#[test]
fn project_scripts_do_not_inherit_goat1_folders_or_the_host_token() {
    let out = std::process::Command::new(crate::test_self_exe())
        .args([
            "--exact",
            "projects::tests::inherited_env_child",
            "--ignored",
            "--nocapture",
        ])
        .env("T3CODE_PROJECT_ROOT", "/other/project")
        .env("T3CODE_WORKTREE_PATH", "/other/worktree")
        .env("GOAT2_HOST_TOKEN", "inherited")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.contains("BOTH SCRIPTS CHECKED"), "{stdout}");
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "run by project_scripts_do_not_inherit_goat1_folders_or_the_host_token"]
async fn inherited_env_child() {
    assert_eq!(
        std::env::var("T3CODE_PROJECT_ROOT").unwrap(),
        "/other/project"
    );
    let env = env();
    std::fs::create_dir_all(&env.data).unwrap();
    let repo = env.repos.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    let command = |file: &str| {
        format!(
            "printf '%s|%s|%s|%s' \"$GOAT_PROJECT_ROOT\" \"${{T3CODE_PROJECT_ROOT-}}\" \
             \"${{T3CODE_WORKTREE_PATH-}}\" \"${{GOAT2_HOST_TOKEN-}}\" > '{}'",
            env.repos.join(file).display()
        )
    };
    let expected = format!("{}|||", repo.display());

    let outcome = scripts::run_shell_script(
        Path::new("/bin/sh"),
        &command("run.txt"),
        &repo,
        Some(&repo),
        &repo,
        &env.data,
        None,
        None,
        false,
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        scripts::ScriptOutcome::Completed {
            exit_code: Some(0),
            ..
        }
    ));
    assert_eq!(
        std::fs::read_to_string(env.repos.join("run.txt")).unwrap(),
        expected
    );

    let tracked = scripts::ProjectScripts::open(&env.data);
    let thread = ThreadId::from("thr-env");
    let handle = tracked
        .spawn_tracked_script(
            tracked.script_epochs(&thread),
            thread.clone(),
            repo.display().to_string(),
            "env",
            Path::new("/bin/sh"),
            &command("tracked.txt"),
            &repo,
            true,
        )
        .await
        .unwrap();
    assert_eq!(handle.wait_exit().await, Some(0));
    assert_eq!(
        std::fs::read_to_string(env.repos.join("tracked.txt")).unwrap(),
        expected
    );
    println!("BOTH SCRIPTS CHECKED");
}

#[cfg(unix)]
#[test]
fn sensitive_registration_rejects_symlink_aliases_and_home() {
    let e = env();
    let projects = e.open();
    let alias = e.repos.join("alias");
    std::os::unix::fs::symlink("/usr", &alias).unwrap();
    for path in [&alias, &e.repos, Path::new("/"), Path::new("/etc")] {
        assert!(projects.create(create("unsafe", path)).is_err(), "{path:?}");
        assert!(projects.list(false).is_empty());
    }
}

#[test]
fn host_policy_acknowledges_only_the_named_root() {
    let e = env();
    std::fs::create_dir(&e.data).unwrap();
    std::fs::write(
        e.data.join("workspace-policy.json"),
        json!([{"root":e.repos,"acknowledge_sensitive_root":true,"untrusted_project":true}])
            .to_string(),
    )
    .unwrap();
    let projects = e.open();
    assert!(projects.create(create("home", &e.repos)).is_ok());
    assert!(goat2_host_kit::workspace_policy::for_path(&e.repo("nested")).untrusted_project);
}

#[test]
fn absent_policy_root_preserves_distrust_without_granting_access() {
    let e = env();
    let missing = e.repos.join("offline");
    std::fs::create_dir(&e.data).unwrap();
    std::fs::write(
        e.data.join("workspace-policy.json"),
        json!([{"root":missing,"untrusted_project":true,"acknowledge_sensitive_root":true}])
            .to_string(),
    )
    .unwrap();
    let projects = e.open();
    assert!(projects.list(false).is_empty());
    let child = e.repo("offline/child");
    assert!(goat2_host_kit::workspace_policy::for_path(&child).untrusted_project);
}
