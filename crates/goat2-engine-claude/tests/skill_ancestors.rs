//! The skills of the folders above the session's, and the host's workspace policy on project skills.

use goat2_engine_claude::WorkspaceTrust;
use goat2_engine_claude::skills::{DiscoveryOptions, discover};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("goat2-claude-up-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        Self(fs::canonicalize(root).unwrap())
    }

    /// One skill named after itself in the `.claude/skills` of `folder`.
    fn skill(&self, folder: &str, name: &str) {
        let dir = self.0.join(folder).join(".claude/skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\ndescription: from {folder}\n---\n"),
        )
        .unwrap();
    }

    fn repository(&self, folder: &str) {
        fs::create_dir_all(self.0.join(folder).join(".git")).unwrap();
    }

    fn options(&self, home: &str, cwd: &str, trust: Option<WorkspaceTrust>) -> DiscoveryOptions {
        let mut options = DiscoveryOptions::new(self.0.join(home), self.0.join("config"));
        options.managed_dir = None;
        options.cwd = Some(self.0.join(cwd));
        fs::create_dir_all(self.0.join(cwd)).unwrap();
        options.workspace_trust = trust;
        options
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn trusted() -> Option<WorkspaceTrust> {
    Some(WorkspaceTrust::new(|_| true))
}

fn found(options: &DiscoveryOptions) -> Vec<(String, String)> {
    discover(options)
        .into_iter()
        .map(|skill| (skill.name, skill.description.unwrap_or_default()))
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|(name, folder)| ((*name).to_owned(), format!("from {folder}")))
        .collect()
}

#[test]
fn folders_up_to_the_repository_root_add_their_skills_and_the_nearest_wins_a_name() {
    let f = Fixture::new();
    f.repository("above/repo");
    f.skill("above", "outside");
    f.skill("above/repo", "root");
    f.skill("above/repo", "shared");
    f.skill("above/repo/pkg", "shared");
    f.skill("above/repo/pkg/app", "own");
    let options = f.options("home", "above/repo/pkg/app", trusted());
    assert_eq!(
        found(&options),
        pairs(&[
            ("own", "above/repo/pkg/app"),
            ("root", "above/repo"),
            ("shared", "above/repo/pkg"),
        ])
    );
}

#[test]
fn a_folder_outside_any_repository_has_only_its_own_skills() {
    let f = Fixture::new();
    f.skill("above", "parent");
    f.skill("above/work", "own");
    let options = f.options("home", "above/work", trusted());
    assert_eq!(found(&options), pairs(&[("own", "above/work")]));
}

#[test]
fn the_walk_stops_after_eight_folders() {
    let f = Fixture::new();
    f.repository("r");
    f.skill("r", "ninth");
    f.skill("r/1", "eighth");
    let options = f.options("home", "r/1/2/3/4/5/6/7/8/9", trusted());
    assert_eq!(found(&options), pairs(&[("eighth", "r/1")]));
}

#[test]
fn the_walk_never_reaches_the_home_folder() {
    let f = Fixture::new();
    // A home folder kept in a repository of its own.
    f.repository("home");
    f.skill("home", "personal");
    f.skill("home/code", "between");
    let options = f.options("home", "home/code/app", trusted());
    assert_eq!(found(&options), pairs(&[("between", "home/code")]));
}

#[cfg(unix)]
#[test]
fn a_linked_home_folder_still_ends_the_walk() {
    let f = Fixture::new();
    f.repository("real");
    f.skill("real", "personal");
    std::os::unix::fs::symlink(f.0.join("real"), f.0.join("home")).unwrap();
    let options = f.options("home", "real/app", trusted());
    assert_eq!(found(&options), []);
}

#[test]
fn without_the_hosts_policy_only_the_session_folder_is_read() {
    let f = Fixture::new();
    f.repository("repo");
    f.skill("repo", "root");
    f.skill("repo/app", "own");
    let options = f.options("home", "repo/app", None);
    assert_eq!(found(&options), pairs(&[("own", "repo/app")]));
}

#[test]
fn an_untrusted_workspace_offers_no_project_skill_and_changes_no_setting() {
    let f = Fixture::new();
    f.repository("repo");
    f.skill("repo", "root");
    f.skill("repo/app", "own");
    f.skill("repo/extra", "added-inside");
    f.skill("extra", "added-outside");
    let user = f.0.join("config/skills/user");
    fs::create_dir_all(&user).unwrap();
    fs::write(user.join("SKILL.md"), "---\ndescription: from user\n---\n").unwrap();
    fs::write(
        f.0.join("repo/app/.claude/settings.json"),
        r#"{"skillOverrides":{"user":"off"}}"#,
    )
    .unwrap();
    let distrusted = f.0.join("repo");
    let trust = WorkspaceTrust::new(move |path: &Path| !path.starts_with(&distrusted));
    let mut options = f.options("home", "repo/app", Some(trust));
    options.launch_args = vec![
        "--add-dir".into(),
        f.0.join("extra").to_string_lossy().into_owned(),
        f.0.join("repo/extra").to_string_lossy().into_owned(),
    ];
    assert_eq!(
        found(&options),
        pairs(&[("added-outside", "extra"), ("user", "user")])
    );
    assert!(discover(&options).iter().all(|skill| skill.enabled));
}

#[test]
fn a_plugin_enabled_for_an_untrusted_project_is_left_out() {
    let f = Fixture::new();
    f.repository("repo");
    let plugin = f.0.join("plugin");
    fs::create_dir_all(plugin.join(".claude-plugin")).unwrap();
    fs::create_dir_all(plugin.join("skills/tool")).unwrap();
    fs::write(
        plugin.join(".claude-plugin/plugin.json"),
        r#"{"name":"demo"}"#,
    )
    .unwrap();
    fs::write(plugin.join("skills/tool/SKILL.md"), "body").unwrap();
    fs::create_dir_all(f.0.join("config/plugins")).unwrap();
    fs::write(
        f.0.join("config/settings.json"),
        r#"{"enabledPlugins":{"demo@market":true}}"#,
    )
    .unwrap();
    let installed = serde_json::json!({"plugins": {"demo@market": [
        {"scope": "project", "projectPath": f.0.join("repo"), "installPath": plugin}
    ]}});
    fs::write(
        f.0.join("config/plugins/installed_plugins.json"),
        installed.to_string(),
    )
    .unwrap();
    let names = |options: &DiscoveryOptions| -> Vec<(String, Option<String>)> {
        discover(options)
            .into_iter()
            .map(|skill| (skill.name, skill.plugin_name))
            .collect()
    };
    assert_eq!(
        names(&f.options("home", "repo", trusted())),
        [("demo:tool".to_owned(), Some("demo".to_owned()))]
    );
    let distrust = Some(WorkspaceTrust::new(|_| false));
    assert_eq!(names(&f.options("home", "repo", distrust)), []);
}
#[test]
fn settings_of_an_untrusted_repository_root_are_not_read() {
    let f = Fixture::new();
    f.repository("repo");
    f.skill("repo/app", "own");
    fs::create_dir_all(f.0.join("repo/.claude")).unwrap();
    fs::write(
        f.0.join("repo/.claude/settings.local.json"),
        r#"{"skillOverrides":{"own":"off"}}"#,
    )
    .unwrap();
    let root = f.0.join("repo");
    let trust = WorkspaceTrust::new(move |path: &Path| path != root);
    let skills = discover(&f.options("home", "repo/app", Some(trust)));
    assert!(skills[0].enabled, "{skills:?}");
    assert!(!discover(&f.options("home", "repo/app", trusted()))[0].enabled);
}

/// Claude runs in the real folder, so its parents are the ones Claude walks.
#[cfg(unix)]
#[test]
fn a_linked_session_folder_walks_the_parents_of_the_real_one() {
    let f = Fixture::new();
    f.repository("real");
    f.skill("real", "real-root");
    f.repository("other");
    f.skill("other", "other-root");
    fs::create_dir_all(f.0.join("real/app")).unwrap();
    std::os::unix::fs::symlink(f.0.join("real/app"), f.0.join("other/link")).unwrap();
    let options = f.options("home", "other/link", trusted());
    assert_eq!(found(&options), pairs(&[("real-root", "real")]));
}
