//! Task folder projects (P15-PR5): member roots on a project row, the upgrade from one folder, what
//! members inherit, and the secrets a script started in a member gets.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use goat2_contracts::{
    Project, ProjectId, ProjectScript, ProjectSecretBinding, ProjectSecrets, ProjectText,
    TaskFolderMemberInput,
};
use goat2_host_secrets::{ReadFailure, ReadOptions, ReferenceReader, SecretValue};
use serde_json::json;

use super::task_folder::*;
use super::*;

struct Env {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    repos: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let (data, repos) = (tmp.path().join("data"), tmp.path().join("repos"));
    std::fs::create_dir_all(&repos).unwrap();
    Env {
        data,
        repos,
        _tmp: tmp,
    }
}

impl Env {
    fn open(&self) -> Projects {
        Projects::open(ProjectsOptions {
            path: self.data.join(PROJECTS_FILE_NAME),
            home: Some(self.repos.clone()),
            fsync: false,
        })
        .unwrap()
    }

    /// A folder under the repos dir; `git` gives it a `.git` folder.
    fn repo(&self, name: &str, git: bool) -> PathBuf {
        let dir = self.repos.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        if git {
            std::fs::create_dir_all(dir.join(".git")).unwrap();
        }
        dir
    }

    fn project(&self, projects: &Projects, id: &str, root: &Path) -> Project {
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new(id),
                title: text(id),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap()
    }
}

fn text(s: &str) -> ProjectText {
    ProjectText::parse(s).unwrap()
}

fn real(path: &Path) -> String {
    goat2_engine_api::verbatim::plain_path(&std::fs::canonicalize(path).unwrap())
        .to_string_lossy()
        .into_owned()
}

fn member(path: &str) -> TaskFolderMemberInput {
    TaskFolderMemberInput {
        path: text(path),
        id: None,
        label: None,
        primary: None,
        scripts: None,
        secrets: None,
    }
}

fn set_members(
    projects: &Projects,
    id: &str,
    members: Vec<TaskFolderMemberInput>,
) -> Result<Project, ProjectsError> {
    let mut patch = ProjectPatch::new(ProjectId::new(id));
    patch.member_roots = Some(members);
    projects.update(patch)
}

fn script(id: &str, command: &str) -> ProjectScript {
    serde_json::from_value(json!({
        "id": id, "name": id, "command": command, "icon": "test", "runOnWorktreeCreate": false
    }))
    .unwrap()
}

fn secrets(env: &[(&str, &str)]) -> ProjectSecrets {
    ProjectSecrets {
        env: env
            .iter()
            .map(|(key, reference)| ProjectSecretBinding {
                key: (*key).to_owned(),
                reference: (*reference).to_owned(),
            })
            .collect(),
        ..ProjectSecrets::default()
    }
}

// A row written before task folders reads with no members and no secrets, and writes back the same.
#[test]
fn a_single_folder_row_reads_and_writes_as_before() {
    let row = json!({
        "id": "p1", "title": "P", "workspaceRoot": "/w/p", "defaultModelSelection": null,
        "scripts": [], "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z",
        "deletedAt": null
    });
    let project: Project = serde_json::from_value(row.clone()).unwrap();
    assert!(project.member_roots.is_empty());
    assert_eq!(project.secrets, None);
    assert_eq!(serde_json::to_value(&project).unwrap(), row);
}

#[test]
fn upgrading_to_a_task_folder_keeps_the_root_and_adds_it_as_primary() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.repo("lib", false);
    let before = env.project(&projects, "p1", &api);

    let upgraded = set_members(
        &projects,
        "p1",
        vec![member(&web.display().to_string()), member("~/lib")],
    )
    .unwrap();
    assert_eq!(
        upgraded.workspace_root, before.workspace_root,
        "threads keep their folder"
    );
    assert_eq!(upgraded.created_at, before.created_at);
    let shown: Vec<_> = upgraded
        .member_roots
        .iter()
        .map(|m| (m.id.as_str(), m.label.as_str(), m.is_git, m.primary))
        .collect();
    assert_eq!(
        shown,
        [
            ("api", "api", true, true),
            ("web", "web", true, false),
            ("lib", "lib", false, false)
        ]
    );
    assert_eq!(
        upgraded.member_roots[0].path,
        before.workspace_root.as_str()
    );
    assert_eq!(upgraded.member_roots[1].path, real(&web));

    // Stored: a reopened service has the same row.
    drop(projects);
    let reopened = env.open();
    assert_eq!(
        reopened.get(&ProjectId::new("p1"), false).unwrap(),
        upgraded
    );
}

#[test]
fn members_are_validated_and_a_refused_update_changes_nothing() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    let before = env.project(&projects, "p1", &api);
    let web_text = web.display().to_string();
    let refused = |members: Vec<TaskFolderMemberInput>| {
        let err = set_members(&projects, "p1", members)
            .unwrap_err()
            .to_string();
        assert_eq!(projects.get(&ProjectId::new("p1"), false).unwrap(), before);
        err
    };
    assert!(refused(vec![member("/nonexistent/goat2-member")]).contains("does not exist"));
    assert!(
        refused(vec![member(&web_text), member(&format!("{web_text}/."))]).contains("listed twice")
    );
    let primary = |path: &str| TaskFolderMemberInput {
        primary: Some(true),
        ..member(path)
    };
    assert!(refused(vec![primary(&web_text)]).contains("primary member is the project's folder"));
    assert!(
        refused(vec![
            primary(&api.display().to_string()),
            primary(&web_text)
        ])
        .contains("Only one")
    );
    let with_id = |path: &str, id: &str| TaskFolderMemberInput {
        id: Some(id.to_owned()),
        ..member(path)
    };
    assert!(refused(vec![with_id(&web_text, "Web")]).contains("Member ids"));
    assert!(
        refused(vec![
            with_id(&web_text, "x"),
            with_id(&api.display().to_string(), "x")
        ])
        .contains("used twice")
    );
    let many: Vec<_> = (0..17)
        .map(|i| member(&env.repo(&format!("m{i}"), false).display().to_string()))
        .collect();
    assert!(refused(many).contains("at most 16"));
    let bad_script = TaskFolderMemberInput {
        scripts: Some(vec![script("Bad Id", "x")]),
        ..member(&web_text)
    };
    assert!(refused(vec![bad_script]).contains("Script IDs"));
}

#[test]
fn ids_and_labels_stay_with_their_folder_and_an_empty_list_ends_the_task_folder() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    let named = TaskFolderMemberInput {
        id: Some("frontend".into()),
        label: Some(text("Web UI")),
        ..member(&web.display().to_string())
    };
    set_members(&projects, "p1", vec![named]).unwrap();
    let again = set_members(&projects, "p1", vec![member(&web.display().to_string())]).unwrap();
    let web_member = again.member_roots.iter().find(|m| !m.primary).unwrap();
    assert_eq!(
        (web_member.id.as_str(), web_member.label.as_str()),
        ("frontend", "Web UI")
    );

    let single = set_members(&projects, "p1", Vec::new()).unwrap();
    assert!(single.member_roots.is_empty());
    let stored = std::fs::read_to_string(env.data.join(PROJECTS_FILE_NAME)).unwrap();
    assert!(!stored.contains("memberRoots"), "{stored}");
}

#[test]
fn moving_a_task_folder_s_root_needs_its_members_and_the_primary_follows() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    set_members(&projects, "p1", vec![member(&web.display().to_string())]).unwrap();

    let mut move_only = ProjectPatch::new(ProjectId::new("p1"));
    move_only.workspace_root = Some(web.display().to_string());
    let err = projects.update(move_only).unwrap_err().to_string();
    assert!(err.contains("send memberRoots together"), "{err}");

    let mut both = ProjectPatch::new(ProjectId::new("p1"));
    both.workspace_root = Some(web.display().to_string());
    both.member_roots = Some(vec![
        member(&api.display().to_string()),
        member(&web.display().to_string()),
    ]);
    let moved = projects.update(both).unwrap();
    let primary = moved.member_roots.iter().find(|m| m.primary).unwrap();
    assert_eq!(primary.path, moved.workspace_root.as_str());
    assert_eq!(primary.id, "web");
}

#[test]
fn members_inherit_scripts_and_secrets_unless_they_set_their_own() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    let mut patch = ProjectPatch::new(ProjectId::new("p1"));
    patch.scripts = Some(vec![
        script("test", "pnpm test"),
        script("lint", "pnpm lint"),
    ]);
    patch.secrets = Some(Some(ProjectSecrets {
        aws_profile: Some("prod".into()),
        ..secrets(&[("A", "op://v/i/a"), ("B", "aws://us-east-1/b")])
    }));
    patch.member_roots = Some(vec![TaskFolderMemberInput {
        scripts: Some(vec![
            script("lint", "eslint ."),
            script("deploy", "./deploy"),
        ]),
        secrets: Some(ProjectSecrets {
            one_password_vault: Some("Web".into()),
            ..secrets(&[("B", "op://item/b"), ("C", "aws://eu-west-1/c")])
        }),
        ..member(&web.display().to_string())
    }]);
    let project = projects.update(patch).unwrap();
    let web_member = project.member_roots.iter().find(|m| m.id == "web").unwrap();

    let config = effective_config(&project, Some(web_member));
    let scripts: Vec<_> = config
        .scripts
        .iter()
        .map(|s| (s.id.as_str(), s.command.as_str()))
        .collect();
    assert_eq!(
        scripts,
        [
            ("test", "pnpm test"),
            ("lint", "eslint ."),
            ("deploy", "./deploy")
        ]
    );
    let secrets = config.secrets.unwrap();
    let env_pairs: Vec<_> = secrets
        .env
        .iter()
        .map(|b| (b.key.as_str(), b.reference.as_str()))
        .collect();
    assert_eq!(
        env_pairs,
        [
            ("A", "op://v/i/a"),
            ("B", "op://item/b"),
            ("C", "aws://eu-west-1/c")
        ]
    );
    assert_eq!(secrets.aws_profile.as_deref(), Some("prod"), "inherited");
    assert_eq!(
        secrets.one_password_vault.as_deref(),
        Some("Web"),
        "the member's own"
    );
    assert_eq!(effective_config(&project, None).scripts, project.scripts);

    assert_eq!(
        member_for_path(&project, &web.join("src"))
            .unwrap()
            .unwrap()
            .id,
        "web"
    );
    assert!(
        member_for_path(&project, Path::new("/elsewhere/worktree"))
            .unwrap()
            .unwrap()
            .primary
    );

    // A symlinked folder is matched by its real path.
    #[cfg(unix)]
    {
        let link = env.repos.join("web-link");
        std::os::unix::fs::symlink(&web, &link).unwrap();
        assert_eq!(member_for_path(&project, &link).unwrap().unwrap().id, "web");
    }

    // Sending the members again without their overrides keeps them; an empty override ends one.
    let again = set_members(&projects, "p1", vec![member(&web.display().to_string())]).unwrap();
    let kept = again.member_roots.iter().find(|m| m.id == "web").unwrap();
    assert_eq!(kept.scripts, web_member.scripts);
    assert_eq!(kept.secrets, web_member.secrets);
    let cleared = set_members(
        &projects,
        "p1",
        vec![TaskFolderMemberInput {
            scripts: Some(Vec::new()),
            secrets: Some(ProjectSecrets::default()),
            ..member(&web.display().to_string())
        }],
    )
    .unwrap();
    let web_member = cleared.member_roots.iter().find(|m| m.id == "web").unwrap();
    assert_eq!(
        (web_member.scripts.as_ref(), web_member.secrets.as_ref()),
        (None, None)
    );
}

#[test]
fn secrets_are_validated_with_what_a_member_inherits() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    let mut bad = ProjectPatch::new(ProjectId::new("p1"));
    bad.secrets = Some(Some(secrets(&[("A", "https://not-a-reference")])));
    assert!(
        projects
            .update(bad)
            .unwrap_err()
            .to_string()
            .contains("op:// (1Password) or aws://")
    );

    // `op://item/field` needs a default vault, which the member may inherit from the project.
    let short = || TaskFolderMemberInput {
        secrets: Some(secrets(&[("B", "op://item/b")])),
        ..member(&web.display().to_string())
    };
    let mut no_vault = ProjectPatch::new(ProjectId::new("p1"));
    no_vault.member_roots = Some(vec![short()]);
    assert!(
        projects
            .update(no_vault)
            .unwrap_err()
            .to_string()
            .contains("Member web")
    );
    let mut with_vault = ProjectPatch::new(ProjectId::new("p1"));
    with_vault.secrets = Some(Some(ProjectSecrets {
        one_password_vault: Some("Team".into()),
        ..ProjectSecrets::default()
    }));
    with_vault.member_roots = Some(vec![short()]);
    projects.update(with_vault).unwrap();

    // Removing the vault the member relies on is refused; with the member gone it is fine, and empty
    // secrets are stored as none.
    let mut clear = ProjectPatch::new(ProjectId::new("p1"));
    clear.secrets = Some(None);
    assert!(
        projects
            .update(clear)
            .unwrap_err()
            .to_string()
            .contains("Member web")
    );
    let mut clear = ProjectPatch::new(ProjectId::new("p1"));
    clear.secrets = Some(Some(ProjectSecrets::default()));
    clear.member_roots = Some(Vec::new());
    let cleared = projects.update(clear).unwrap();
    assert_eq!((cleared.secrets, cleared.member_roots.len()), (None, 0));
}

#[test]
fn a_thread_started_in_a_member_folder_is_filed_under_the_project() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    assert!(
        projects
            .containing(&web.join("src").display().to_string())
            .is_none()
            || !web.join("src").exists()
    );
    std::fs::create_dir_all(web.join("src")).unwrap();
    assert!(
        projects
            .containing(&web.join("src").display().to_string())
            .is_none()
    );
    set_members(&projects, "p1", vec![member(&web.display().to_string())]).unwrap();
    let held = projects
        .containing(&web.join("src").display().to_string())
        .unwrap();
    assert_eq!(held.id, ProjectId::new("p1"));
}

/// Answers by reference with options recorded.
#[derive(Default)]
struct Answers(
    HashMap<String, &'static str>,
    std::sync::Mutex<Vec<ReadOptions>>,
);

#[async_trait]
impl ReferenceReader for Answers {
    async fn read(&self, _reference: &goat2_contracts::SecretReference) -> Result<SecretValue, ()> {
        Err(())
    }

    async fn read_with(
        &self,
        reference: &goat2_contracts::SecretReference,
        options: &ReadOptions,
    ) -> Result<SecretValue, ReadFailure> {
        self.1.lock().unwrap().push(options.clone());
        self.0
            .get(&reference.reference)
            .map(|v| SecretValue::new(*v))
            .ok_or_else(ReadFailure::unavailable)
    }
}

#[tokio::test]
async fn a_script_in_a_member_gets_its_merged_secrets_and_the_check_reports_keys_only() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    let mut patch = ProjectPatch::new(ProjectId::new("p1"));
    patch.secrets = Some(Some(secrets(&[("A", "op://v/i/a")])));
    patch.member_roots = Some(vec![TaskFolderMemberInput {
        secrets: Some(secrets(&[("C", "aws://us-east-1/c")])),
        ..member(&web.display().to_string())
    }]);
    let project = projects.update(patch).unwrap();
    let reader = Answers(
        HashMap::from([
            ("op://v/i/a".to_owned(), "member-value-a"),
            ("aws://us-east-1/c".to_owned(), "member-value-c"),
        ]),
        Default::default(),
    );

    let in_web = secret_env_for(&project, &web, &reader).await.unwrap();
    assert_eq!(
        in_web.vars().collect::<Vec<_>>(),
        [("A", "member-value-a"), ("C", "member-value-c")]
    );
    let in_root = secret_env_for(&project, &api, &reader).await.unwrap();
    assert_eq!(in_root.keys().collect::<Vec<_>>(), ["A"]);

    let checks = check_secrets(&project, Some("web"), &reader).await.unwrap();
    let payload = serde_json::to_string(&checks).unwrap();
    assert!(
        payload.contains("\"key\":\"C\"") && !payload.contains("member-value"),
        "{payload}"
    );
    assert!(
        check_secrets(&project, Some("nope"), &reader)
            .await
            .is_err()
    );

    // A project without secrets reads nothing.
    let plain = env.project(&projects, "p2", &env.repo("other", false));
    assert!(
        secret_env_for(&plain, Path::new("/x"), &reader)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(reader.1.lock().unwrap().len(), 5);
}

/// The id of the member `path` names in `project` (its folder's real path).
fn member_id(project: &Project, path: &Path) -> String {
    let real = real(path);
    (project.member_roots.iter())
        .find(|m| m.path == real)
        .map(|m| m.id.clone())
        .unwrap()
}

// #5662: the member a folder belongs to decides whose scripts and secrets its processes get, so it is found however
// the folder is spelled: through a symlinked parent to a folder not created yet, in other letter case on a
// case-insensitive volume, and in the deepest of nested members. A folder outside every member is still the
// primary's, and a folder that only shares a member's name in other case on a case-sensitive volume is another
// folder. A folder whose path cannot be resolved (below an unreadable folder, through a symlink loop or a dangling
// symlink) has no member at all, the primary included.
#[cfg(unix)]
#[test]
fn a_folder_finds_its_member_however_its_path_is_spelled() {
    use std::os::unix::fs::PermissionsExt;
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    std::fs::create_dir_all(web.join("src")).unwrap();
    let ui = web.join("packages").join("ui");
    std::fs::create_dir_all(&ui).unwrap();
    env.project(&projects, "p1", &api);
    let project = set_members(
        &projects,
        "p1",
        vec![
            member(&web.display().to_string()),
            member(&ui.display().to_string()),
        ],
    )
    .unwrap();
    let (web_id, ui_id) = (member_id(&project, &web), member_id(&project, &ui));
    let primary_id = (project.member_roots.iter())
        .find(|m| m.primary)
        .map(|m| m.id.clone())
        .unwrap();
    let found = |path: &Path| member_for_path(&project, path).unwrap().unwrap().id.clone();

    // Folders not created yet, reached through a symlinked parent; the deepest member wins.
    let link = env.repos.parent().unwrap().join("repos-link");
    std::os::unix::fs::symlink(&env.repos, &link).unwrap();
    assert_eq!(found(&link.join("web").join("pending-sub")), web_id);
    assert_eq!(found(&link.join("web/packages/ui/new/deeper")), ui_id);

    let variant = env.repos.join("WEB");
    if std::fs::metadata(&variant).is_ok() {
        // A case-insensitive volume (the macOS default): the same folder in other case.
        assert_eq!(found(&variant.join("src")), web_id);
        assert_eq!(found(&link.join("Web").join("pending")), web_id);
    } else {
        // A case-sensitive volume: WEB is another folder, never the member.
        std::fs::create_dir(&variant).unwrap();
        assert_eq!(found(&variant.join("src")), primary_id);
    }
    // Outside every member: the primary's.
    assert_eq!(found(&link.join("elsewhere").join("worktree")), primary_id);

    // Below a folder this user cannot read: `sub` could be a symlink into another member.
    let locked = web.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads anything: there the folder below is simply not created yet.
    let unreadable = std::fs::read_dir(&locked).is_err();
    let below_locked =
        member_for_path(&project, &link.join("web/locked/sub")).map(|m| m.map(|m| m.id.clone()));
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    if unreadable {
        assert!(below_locked.is_err(), "{below_locked:?}");
    } else {
        assert_eq!(below_locked, Ok(Some(web_id.clone())));
    }

    // Through a symlink loop, or a symlink whose target is missing: where it leads is unknown.
    std::os::unix::fs::symlink(web.join("loop-b"), web.join("loop-a")).unwrap();
    std::os::unix::fs::symlink(web.join("loop-a"), web.join("loop-b")).unwrap();
    assert!(member_for_path(&project, &web.join("loop-a").join("sub")).is_err());
    std::os::unix::fs::symlink(env.repos.join("nowhere"), web.join("dangling")).unwrap();
    assert!(member_for_path(&project, &web.join("dangling").join("sub")).is_err());

    // A single-folder project never resolves anything: no member, whatever the folder.
    let single = env.project(&projects, "p2", &env.repo("solo", false));
    assert_eq!(
        member_for_path(&single, &web.join("loop-a").join("sub")),
        Ok(None)
    );
}

// #5662: a member whose folder is gone can still be named by the same letters in other case. Only the file system
// could say whether that is the same folder (it is, on a case-insensitive volume), and neither folder is there to ask:
// such a folder has no member, never the primary's. The member's own spelling still finds it.
#[cfg(unix)]
#[test]
fn a_case_variant_of_a_member_folder_that_is_gone_has_no_member() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("MemberRepo", true);
    env.project(&projects, "p1", &api);
    let project = set_members(&projects, "p1", vec![member(&web.display().to_string())]).unwrap();
    let web_id = member_id(&project, &web);
    std::fs::remove_dir_all(&web).unwrap();
    let variant = member_for_path(&project, &env.repos.join("memberrepo").join("new"));
    assert!(
        variant.is_err(),
        "{:?}",
        variant.map(|m| m.map(|m| m.id.clone()))
    );
    assert_eq!(
        member_for_path(&project, &env.repos.join("MemberRepo").join("new"))
            .unwrap()
            .unwrap()
            .id,
        web_id
    );
    // Another folder whose name differs in more than case stays outside every member: the primary's.
    assert!(
        member_for_path(&project, &env.repos.join("OtherRepo").join("new"))
            .unwrap()
            .unwrap()
            .primary
    );
}

// #5662 on Windows: canonicalize answers `\\?\C:\...`, which never started with a member stored in plain form, and a
// member stored before R-FP-8a may itself be verbatim. Both still hold their folders.
#[cfg(windows)]
#[test]
fn a_member_stored_in_verbatim_or_plain_form_holds_its_folders() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    let mut project =
        set_members(&projects, "p1", vec![member(&web.display().to_string())]).unwrap();
    let web_id = member_id(&project, &web);
    let found = |project: &Project| {
        member_for_path(project, &web.join("src").join("new"))
            .unwrap()
            .unwrap()
            .id
            .clone()
    };
    assert_eq!(found(&project), web_id);
    let legacy = std::fs::canonicalize(&web)
        .unwrap()
        .into_os_string()
        .into_string()
        .unwrap();
    assert!(legacy.starts_with(r"\\?\"), "{legacy}");
    for m in &mut project.member_roots {
        if m.id == web_id {
            m.path = legacy.clone();
        }
    }
    assert_eq!(found(&project), web_id);
}

// #5662: a process started in a member folder that does not exist yet, reached through a symlinked parent, gets
// that member's secret, never the primary's.
#[cfg(unix)]
#[tokio::test]
async fn a_process_in_a_member_folder_not_created_yet_gets_that_member_s_secrets() {
    let env = env();
    let projects = env.open();
    let api = env.repo("api", true);
    let web = env.repo("web", true);
    env.project(&projects, "p1", &api);
    let mut patch = ProjectPatch::new(ProjectId::new("p1"));
    patch.secrets = Some(Some(secrets(&[(
        "DB_TOKEN",
        "op://PrimaryVault/Item/primary_secret",
    )])));
    patch.member_roots = Some(vec![TaskFolderMemberInput {
        secrets: Some(secrets(&[(
            "DB_TOKEN",
            "op://SecondaryVault/Item/secondary_secret",
        )])),
        ..member(&web.display().to_string())
    }]);
    let project = projects.update(patch).unwrap();
    let reader = Answers(
        HashMap::from([
            (
                "op://PrimaryVault/Item/primary_secret".to_owned(),
                "primary-value",
            ),
            (
                "op://SecondaryVault/Item/secondary_secret".to_owned(),
                "secondary-value",
            ),
        ]),
        Default::default(),
    );
    let link = env.repos.parent().unwrap().join("repos-link");
    std::os::unix::fs::symlink(&env.repos, &link).unwrap();
    let in_member = secret_env_for(&project, &link.join("web").join("pending-sub"), &reader)
        .await
        .unwrap();
    assert_eq!(
        in_member.vars().collect::<Vec<_>>(),
        [("DB_TOKEN", "secondary-value")]
    );
    // A folder whose member cannot be told gets no secrets, the primary's included.
    std::os::unix::fs::symlink(web.join("loop-b"), web.join("loop-a")).unwrap();
    std::os::unix::fs::symlink(web.join("loop-a"), web.join("loop-b")).unwrap();
    let refused = secret_env_for(&project, &web.join("loop-a").join("sub"), &reader).await;
    assert!(
        matches!(refused, Err(ProcessSecretsError::UnresolvedFolder(_))),
        "{:?}",
        refused.map(|env| env.keys().map(str::to_owned).collect::<Vec<_>>())
    );
}
