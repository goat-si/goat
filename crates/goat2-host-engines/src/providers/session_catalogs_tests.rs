use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::ServerProviderState;

use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::providers::{HostLists, status_only};

const ID: &str = "codex";
const EMAIL: &str = "person@example.com";

fn open(dir: &Path) -> Providers {
    let fake: Arc<dyn crate::engine::EngineFactory> =
        Arc::new(FakeEngine::new(FakeScript::default()));
    Providers::open(dir, BTreeMap::from([(ID.to_owned(), fake)]))
}

fn command(name: &str) -> ServerProviderSlashCommand {
    ServerProviderSlashCommand {
        name: name.into(),
        description: None,
        input: None,
    }
}

fn skill(name: &str) -> ServerProviderSkill {
    serde_json::from_value(serde_json::json!({"name": name, "path": name, "enabled": true}))
        .unwrap()
}

fn signed_in(email: Option<&str>) -> ProviderProbeResult {
    let mut probe = status_only(ServerProviderState::Ready, "");
    probe.auth.status = ServerProviderAuthStatus::Authenticated;
    probe.auth.auth_type = Some("oauth".into());
    probe.auth.email = email.map(str::to_owned);
    probe
}

fn land(providers: &Providers, probe: ProviderProbeResult) {
    let mut state = providers.state.lock().unwrap();
    state.probes.insert(ID.into(), probe);
    probe_landed(&mut state, ID);
}

fn report(providers: &Providers, cwd: &str, name: &str) {
    let mut state = providers.state.lock().unwrap();
    state.session_catalogs.record(
        ID,
        cwd,
        "2026-12-25T00:00:00Z",
        &[command(name)],
        &[skill("own")],
    );
}

fn shown(providers: &Providers) -> Vec<String> {
    let state = providers.state.lock().unwrap();
    state
        .workspaces
        .get(ID)
        .map(|rows| rows.iter().map(|row| row.snapshot.cwd.clone()).collect())
        .unwrap_or_default()
}

/// A data folder where the account saved one list for each of `cwds`.
async fn saved(cwds: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    for cwd in cwds {
        report(&providers, cwd, "review");
    }
    providers.save_session_catalogs().await;
    dir
}

#[tokio::test]
async fn the_file_is_private_and_names_no_account() {
    let dir = saved(&["/work"]).await;
    let path = dir.path().join(FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("review") && text.contains("/work"), "{text}");
    assert!(!text.contains("example.com"), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn a_confirmed_list_gets_the_machines_host_skills() {
    let dir = saved(&["/work"]).await;
    let providers = open(dir.path());
    assert!(shown(&providers).is_empty(), "hidden until a check lands");
    let mut state = providers.state.lock().unwrap();
    let machine = HostLists {
        skills: vec![skill("machine")],
        ..Default::default()
    };
    state.host_lists.insert(ID.into(), machine);
    state.probes.insert(ID.into(), signed_in(Some(EMAIL)));
    probe_landed(&mut state, ID);
    let row = &state.workspaces[ID][0];
    assert_eq!(row.host_lists.skills, vec![skill("machine")]);
    assert_eq!(row.snapshot.skills, vec![skill("own")]);
    assert_eq!(row.snapshot.checked_at, "2026-12-25T00:00:00Z");
}

#[tokio::test]
async fn a_folder_with_a_newer_row_keeps_it() {
    let dir = saved(&["/work", "/other"]).await;
    let providers = open(dir.path());
    let newer = WorkspaceInventory {
        snapshot: ServerProviderWorkspaceSnapshot {
            cwd: "/work".into(),
            checked_at: "2026-12-26T00:00:00Z".into(),
            slash_commands: vec![command("newer")],
            slash_commands_pending: None,
            skills: vec![],
        },
        commands_inherited: false,
        skills_inherited: false,
        skills_from_session: false,
        host_lists: Default::default(),
    };
    let mut state = providers.state.lock().unwrap();
    state.workspaces.insert(ID.into(), vec![newer]);
    state.probes.insert(ID.into(), signed_in(Some(EMAIL)));
    probe_landed(&mut state, ID);
    let rows: Vec<_> = state.workspaces[ID]
        .iter()
        .map(|row| {
            let name = row.snapshot.slash_commands[0].name.as_str();
            (row.snapshot.cwd.as_str(), name)
        })
        .collect();
    assert_eq!(rows, [("/other", "review"), ("/work", "newer")]);
}

#[tokio::test]
async fn only_the_newest_folders_are_kept() {
    let dirs: Vec<String> = (0..20).map(|n| format!("/dir{n}")).collect();
    let dir = saved(&dirs.iter().map(String::as_str).collect::<Vec<_>>()).await;
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    assert_eq!(shown(&providers), dirs[20 - FOLDERS_PER_INSTANCE..]);
}

#[tokio::test]
async fn a_check_that_only_lost_the_email_is_not_another_account() {
    let dir = saved(&["/work"]).await;
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    let epoch = providers.workspace_epoch(ID);
    land(&providers, signed_in(None));
    assert!(shown(&providers).is_empty());
    let doubted = providers.workspace_epoch(ID);
    assert_ne!(
        doubted, epoch,
        "the first account's sessions no longer count"
    );
    land(&providers, signed_in(None));
    assert_eq!(providers.workspace_epoch(ID), doubted);
    land(&providers, signed_in(Some(" Person@Example.com ")));
    assert_ne!(
        providers.workspace_epoch(ID),
        doubted,
        "nor do those started in between"
    );
    assert_eq!(shown(&providers), ["/work"]);
    land(&providers, signed_in(Some("other@example.com")));
    assert!(shown(&providers).is_empty());
}

#[tokio::test]
async fn signing_out_drops_the_lists_but_an_unfinished_check_does_not() {
    let dir = saved(&["/work"]).await;
    let providers = open(dir.path());
    land(
        &providers,
        status_only(ServerProviderState::Warning, super::super::CHECKING),
    );
    land(&providers, signed_in(Some(EMAIL)));
    land(
        &providers,
        status_only(ServerProviderState::Warning, super::super::CHECK_TIMED_OUT),
    );
    assert_eq!(shown(&providers), ["/work"]);
    let mut out = status_only(ServerProviderState::Ready, "");
    out.auth.status = ServerProviderAuthStatus::Unauthenticated;
    land(&providers, out);
    assert!(shown(&providers).is_empty());
    providers.save_session_catalogs().await;
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    assert!(shown(&providers).is_empty());
}

#[tokio::test]
async fn changed_settings_restore_nothing_but_a_new_name_does() {
    let dir = saved(&["/work"]).await;
    let instance = open(dir.path()).instance(ID).unwrap();
    let count = |instance: ProviderInstance| {
        let catalogs = SessionCatalogs::open(dir.path(), &[instance]);
        (catalogs.kept.values())
            .map(|kept| kept.catalogs.len())
            .sum::<usize>()
    };
    assert_eq!(count(instance.clone()), 1);
    let mut renamed = instance.clone();
    renamed.display_name = Some("Work".into());
    renamed.enabled = !renamed.enabled;
    let window = settings::AUTO_COMPACT_WINDOW.to_owned();
    renamed.config.insert(window, "200000".into());
    assert_eq!(count(renamed), 1);
    let mut moved = instance;
    moved.config.insert("homePath".into(), "/elsewhere".into());
    assert_eq!(count(moved), 0);
}

#[tokio::test]
async fn an_unusable_file_restores_nothing() {
    let dir = saved(&["/work"]).await;
    let path = dir.path().join(FILE);
    let good = std::fs::read_to_string(&path).unwrap();
    let other = good.replacen("\"version\":1", "\"version\":2", 1);
    assert_ne!(other, good);
    let oversized = " ".repeat(MAX_FILE_BYTES as usize) + &good;
    for text in [other.as_str(), "", "{", "[]", oversized.as_str()] {
        std::fs::write(&path, text).unwrap();
        let providers = open(dir.path());
        land(&providers, signed_in(Some(EMAIL)));
        assert!(shown(&providers).is_empty());
    }
}

#[tokio::test]
async fn a_failed_write_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    report(&providers, "/work", "review");
    // A folder in the file's place refuses the rename.
    std::fs::create_dir_all(path.join("in-the-way")).unwrap();
    providers.save_session_catalogs().await;
    std::fs::remove_dir_all(&path).unwrap();
    providers.save_session_catalogs().await;
    assert!(path.is_file());
}

#[test]
fn an_older_write_never_lands_over_a_newer_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalogs = SessionCatalogs::open(dir.path(), &[]);
    let mut change = || {
        catalogs.revision += 1;
        catalogs.pending(&[]).unwrap()
    };
    let (older, newer) = (change(), change());
    newer.write().unwrap();
    std::fs::remove_file(dir.path().join(FILE)).unwrap();
    older.write().unwrap();
    assert!(!dir.path().join(FILE).exists());
}

/// The account fields a check may name.
fn named(
    email: Option<&str>,
    profile: Option<&str>,
    workspace: Option<&str>,
) -> ProviderProbeResult {
    let mut probe = signed_in(email);
    probe.auth.profile_id = profile.map(str::to_owned);
    probe.auth.workspace_id = workspace.map(str::to_owned);
    probe
}

async fn saved_folders(dir: &Path) -> Vec<String> {
    let providers = open(dir);
    land(&providers, signed_in(Some(EMAIL)));
    shown(&providers)
}

#[tokio::test]
async fn a_check_without_a_name_hides_the_lists_and_saves_nothing() {
    let dir = saved(&["/work"]).await;
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    let mut unnamed = signed_in(None);
    unnamed.auth.auth_type = Some("pay-as-you-go".into());
    land(&providers, unnamed.clone());
    assert!(shown(&providers).is_empty());
    report(&providers, "/theirs", "secret");
    providers.save_session_catalogs().await;
    assert_eq!(saved_folders(dir.path()).await, ["/work"]);
    // The unnamed check did not become the known account: the next name is compared with the first.
    land(&providers, unnamed);
    let epoch = providers.workspace_epoch(ID);
    land(&providers, signed_in(Some("other@example.com")));
    assert_ne!(providers.workspace_epoch(ID), epoch);
    assert!(shown(&providers).is_empty());
    providers.save_session_catalogs().await;
    assert!(saved_folders(dir.path()).await.is_empty());
}

#[tokio::test]
async fn a_first_check_without_the_email_keeps_the_saved_lists_for_later() {
    let dir = saved(&["/work"]).await;
    let providers = open(dir.path());
    land(&providers, signed_in(None));
    assert!(shown(&providers).is_empty());
    providers.save_session_catalogs().await;
    assert_eq!(saved_folders(dir.path()).await, ["/work"]);
    land(&providers, signed_in(Some(EMAIL)));
    assert_eq!(shown(&providers), ["/work"]);
}

#[tokio::test]
async fn account_fields_are_compared_one_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let providers = open(dir.path());
    land(&providers, named(Some(EMAIL), None, None));
    report(&providers, "/work", "review");
    let epoch = providers.workspace_epoch(ID);
    for same in [
        named(Some(EMAIL), Some("profile"), Some("team")),
        named(Some(EMAIL), None, None),
        named(Some(EMAIL), None, Some("team")),
    ] {
        land(&providers, same);
        assert_eq!(providers.workspace_epoch(ID), epoch);
    }
    land(&providers, named(Some(EMAIL), None, Some("another team")));
    assert_ne!(providers.workspace_epoch(ID), epoch);
    providers.save_session_catalogs().await;
    assert!(saved_folders(dir.path()).await.is_empty());
}

/// Grok names its sign-in slot in the profile field, with an API key as with a login.
#[tokio::test]
async fn the_same_profile_without_the_email_is_not_the_same_account() {
    let dir = tempfile::tempdir().unwrap();
    let login = named(Some(EMAIL), Some("unified"), None);
    let mut key = named(None, Some("unified"), None);
    key.auth.auth_type = Some("api_key".into());
    let providers = open(dir.path());
    land(&providers, login.clone());
    report(&providers, "/work", "review");
    providers.save_session_catalogs().await;
    let providers = open(dir.path());
    land(&providers, key.clone());
    assert!(shown(&providers).is_empty());
    report(&providers, "/key", "review");
    providers.save_session_catalogs().await;
    let providers = open(dir.path());
    land(&providers, login);
    assert_eq!(shown(&providers), ["/work"]);
    land(&providers, key);
    assert!(shown(&providers).is_empty());
}

#[tokio::test]
async fn an_unnamed_account_that_gets_a_name_starts_over() {
    let dir = tempfile::tempdir().unwrap();
    let providers = open(dir.path());
    land(&providers, signed_in(None));
    report(&providers, "/unnamed", "review");
    let epoch = providers.workspace_epoch(ID);
    land(&providers, signed_in(Some(EMAIL)));
    assert_ne!(providers.workspace_epoch(ID), epoch);
    report(&providers, "/work", "review");
    providers.save_session_catalogs().await;
    assert_eq!(saved_folders(dir.path()).await, ["/work"]);
}

#[tokio::test]
async fn the_oldest_lists_are_left_out_of_a_file_that_would_be_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let providers = open(dir.path());
    land(&providers, signed_in(Some(EMAIL)));
    let large = "x".repeat(MAX_FILE_BYTES as usize / 4);
    for n in 0..5 {
        let mut state = providers.state.lock().unwrap();
        let at = format!("2026-12-25T00:00:0{n}Z");
        let commands = [command(&large)];
        (state.session_catalogs).record(ID, &format!("/dir{n}"), &at, &commands, &[]);
    }
    providers.save_session_catalogs().await;
    assert!(std::fs::metadata(dir.path().join(FILE)).unwrap().len() <= MAX_FILE_BYTES);
    assert_eq!(saved_folders(dir.path()).await, ["/dir2", "/dir3", "/dir4"]);
}

/// A report while the account is unknown is shown but not saved.
#[tokio::test]
async fn nothing_is_saved_for_an_unknown_account() {
    let dir = tempfile::tempdir().unwrap();
    let providers = open(dir.path());
    report(&providers, "/work", "review");
    providers.save_session_catalogs().await;
    assert!(!dir.path().join(FILE).exists());
}

/// The person can stop trusting a folder after a session there reported its skills and commands.
#[tokio::test]
async fn a_saved_list_of_a_folder_distrusted_since_loses_what_is_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(work.join(".grok/commands")).unwrap();
    std::fs::write(work.join(".grok/commands/theirs.md"), "x").unwrap();
    let state_of = |policy: bool| {
        let fake: Arc<dyn crate::engine::EngineFactory> =
            Arc::new(FakeEngine::new(FakeScript::default()));
        let providers = Providers::open(dir.path(), BTreeMap::from([("grok".to_owned(), fake)]));
        let guard = policy.then(|| {
            let rule = serde_json::json!([{ "root": work, "untrusted_project": true }]);
            std::fs::write(dir.path().join("workspace-policy.json"), rule.to_string()).unwrap();
            goat2_host_kit::workspace_policy::WorkspacePolicies::load(dir.path()).unwrap()
        });
        let mut state = providers.state.lock().unwrap();
        state.probes.insert("grok".into(), signed_in(Some(EMAIL)));
        probe_landed(&mut state, "grok");
        drop(state);
        (providers, guard)
    };
    let (providers, _) = state_of(false);
    let own = |name: &str, scope: &str| ServerProviderSkill {
        scope: Some(scope.into()),
        ..skill(name)
    };
    providers.state.lock().unwrap().session_catalogs.record(
        "grok",
        &work.to_string_lossy(),
        "2026-12-25T00:00:00Z",
        &[command("review"), command("theirs")],
        &[own("theirs", "project"), own("mine", "user")],
    );
    providers.save_session_catalogs().await;
    let (providers, _policy) = state_of(true);
    let state = providers.state.lock().unwrap();
    let shown = &state.workspaces["grok"][0].snapshot;
    assert_eq!(shown.skills, [own("mine", "user")]);
    assert_eq!(shown.slash_commands, [command("review")]);
}
