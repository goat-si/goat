use goat2_engine_claude::skills::{DiscoveryOptions, Scope, discover};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = PathBuf::from(
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .expect("home directory is required for scratch fixtures"),
        )
        .join(".cache/goat2/scratch/pc-claude")
        .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn put(&self, path: &str, contents: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    fn options(&self) -> DiscoveryOptions {
        DiscoveryOptions::new(self.0.join("home"), self.0.join("config"))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn skill(f: &Fixture, path: &str, text: &str) {
    f.put(&format!("{path}/SKILL.md"), text);
}
fn names(skills: &[goat2_engine_claude::skills::Skill]) -> Vec<&str> {
    skills.iter().map(|s| s.name.as_str()).collect()
}

#[test]
fn windows_managed_paths_use_case_insensitive_launch_environment() {
    let f = Fixture::new();
    let mut options = f.options();
    options
        .environment
        .insert("programfiles".into(), "  C:/Program Files  ".into());
    options
        .environment
        .insert("PROGRAMDATA".into(), "C:/ProgramData".into());
    options.set_windows_managed_paths();
    assert_eq!(
        options.managed_dir,
        Some(PathBuf::from("C:/Program Files/ClaudeCode"))
    );
    assert_eq!(
        options.managed_settings,
        [PathBuf::from(
            "C:/ProgramData/ClaudeCode/managed-settings.json"
        )]
    );
}

#[test]
fn precedence_settings_invocability_and_launch_directories() {
    let f = Fixture::new();
    let metadata = "---\ndescription: user description\ndisable-model-invocation: yes\nuser-invocable: no\n---\n";
    skill(&f, "managed/.claude/skills/shared", "managed");
    skill(&f, "config/skills/shared", "user");
    skill(&f, "config/skills/user", metadata);
    skill(&f, "project/.claude/skills/shared", "project");
    skill(
        &f,
        "project/.claude/skills/project",
        "---\ninvalid: [\n---\n",
    );
    skill(&f, "extra/.claude/skills/launch", "body");
    f.put(
        "config/settings.json",
        r#"{"skillOverrides":{"user":"off"}}"#,
    );
    f.put(
        "project/.claude/settings.local.json",
        r#"{"skillOverrides":{"user":"user-invocable-only"}}"#,
    );
    let mut options = f.options();
    options.managed_dir = Some(f.0.join("managed"));
    options.cwd = Some(f.0.join("project"));
    options.launch_args = vec![
        "--add-dir".into(),
        f.0.join("extra").to_string_lossy().into_owned(),
    ];
    let result = discover(&options);
    assert_eq!(names(&result), ["launch", "shared", "user"]);
    let shared = result.iter().find(|s| s.name == "shared").unwrap();
    assert_eq!(
        shared.path,
        f.0.join("managed/.claude/skills/shared/SKILL.md")
    );
    assert_eq!(shared.scope, Scope::User);
    let user = result.iter().find(|s| s.name == "user").unwrap();
    assert!(user.enabled && user.user_invocation_only && !user.user_invocable);
    assert_eq!(user.description.as_deref(), Some("user description"));
}

#[test]
fn plugins_are_scoped_and_declared_paths_cannot_escape_install() {
    let f = Fixture::new();
    f.put("project/.git", "gitdir: ../git/worktrees/w\n");
    f.put("git/worktrees/w/commondir", "../..\n");
    f.put("git/worktrees/w/gitdir", "../../../project/.git\n");
    f.put(
        "config/settings.json",
        r#"{"enabledPlugins":{"demo@market":true}}"#,
    );
    f.put("config/plugins/installed_plugins.json", &format!(r#"{{"plugins":{{"demo@market":[{{"scope":"project","projectPath":"{}","installPath":"{}"}}]}}}}"#, f.0.join("project").to_string_lossy().replace(r"\", r"\\"), f.0.join("plugin").to_string_lossy().replace(r"\", r"\\")));
    f.put(
        "plugin/.claude-plugin/plugin.json",
        r#"{"name":"demo","skills":["../outside"]}"#,
    );
    skill(&f, "plugin/skills/native", "body");
    skill(&f, "outside/escape", "body");
    let mut options = f.options();
    options.cwd = Some(f.0.join("project"));
    let result = discover(&options);
    assert_eq!(names(&result), ["demo:native"]);
    assert_eq!(result[0].scope, Scope::Project);
    assert!(Path::new(&result[0].path).starts_with(f.0.join("plugin")));
}

#[test]
fn inline_plugins_override_installed_and_managed_locks_inline() {
    let f = Fixture::new();
    f.put(
        "config/settings.json",
        r#"{"enabledPlugins":{"demo@market":true}}"#,
    );
    f.put(
        "config/plugins/installed_plugins.json",
        &format!(
            r#"{{"plugins":{{"demo@market":[{{"scope":"user","installPath":"{}"}}]}}}}"#,
            f.0.join("installed").to_string_lossy().replace(r"\", r"\\")
        ),
    );
    f.put("inline/.claude-plugin/plugin.json", r#"{"name":"demo"}"#);
    skill(&f, "inline/skills/from-inline", "body");
    f.put("installed/.claude-plugin/plugin.json", r#"{"name":"demo"}"#);
    skill(&f, "installed/skills/from-installed", "body");
    let mut options = f.options();
    options.launch_args = vec![
        "--plugin-dir".into(),
        f.0.join("inline").to_string_lossy().into_owned(),
    ];
    assert_eq!(names(&discover(&options)), ["demo:from-inline"]);
    f.put(
        "managed/managed-settings.json",
        r#"{"enabledPlugins":{"demo@market":true}}"#,
    );
    options.managed_dir = Some(f.0.join("managed"));
    assert_eq!(names(&discover(&options)), ["demo:from-installed"]);
}

#[test]
fn linked_worktrees_share_project_plugins_only_with_valid_backlinks() {
    let f = Fixture::new();
    fs::create_dir_all(f.0.join("repo/.git/worktrees/one")).unwrap();
    fs::create_dir_all(f.0.join("repo/.git/worktrees/two")).unwrap();
    for (name, dir) in [("one", "w1"), ("two", "w2")] {
        f.put(
            &format!("{dir}/.git"),
            &format!("gitdir: ../repo/.git/worktrees/{name}\n"),
        );
        f.put(&format!("repo/.git/worktrees/{name}/commondir"), "../..\n");
        f.put(
            &format!("repo/.git/worktrees/{name}/gitdir"),
            &format!("../../../../{dir}/.git\n"),
        );
    }
    f.put(
        "config/settings.json",
        r#"{"enabledPlugins":{"demo@market":true}}"#,
    );
    f.put("config/plugins/installed_plugins.json", &format!(r#"{{"plugins":{{"demo@market":[{{"scope":"project","projectPath":"{}","installPath":"{}"}}]}}}}"#, f.0.join("w1").to_string_lossy().replace(r"\", r"\\"), f.0.join("plugin").to_string_lossy().replace(r"\", r"\\")));
    f.put("plugin/.claude-plugin/plugin.json", r#"{"name":"demo"}"#);
    skill(&f, "plugin/skills/shared", "body");
    let mut options = f.options();
    options.cwd = Some(f.0.join("w2"));
    assert_eq!(names(&discover(&options)), ["demo:shared"]);
    f.put("repo/.git/worktrees/one/gitdir", "../../../../w2/.git\n");
    assert!(discover(&options).is_empty());
}

#[test]
fn private_config_synced_plugins_never_use_the_host_account() {
    let f = Fixture::new();
    let org = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let host = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    let private = "cccccccc-cccc-cccc-cccc-cccccccccccc";
    f.put(
        "home/.claude.json",
        &format!(r#"{{"oauthAccount":{{"organizationUuid":"{org}","accountUuid":"{host}"}}}}"#),
    );
    f.put(
        "config/.claude.json",
        &format!(r#"{{"oauthAccount":{{"organizationUuid":"{org}","accountUuid":"{private}"}}}}"#),
    );
    for (account, skill_name) in [(host, "host-secret"), (private, "private")] {
        let bucket = format!("{org}_{account}");
        f.put(&format!("config/plugins/synced/.bucket-{bucket}"), "");
        f.put(
            &format!("config/plugins/synced/{bucket}/manifest.json"),
            r#"{"plugins":[{"pluginId":"1","name":"demo"}]}"#,
        );
        skill(
            &f,
            &format!("config/plugins/synced/{bucket}/demo/skills/{skill_name}"),
            "body",
        );
    }
    let options = f.options();
    assert_eq!(names(&discover(&options)), ["demo:private"]);
    f.put("config/.claude.json", "{}");
    assert!(discover(&options).is_empty());
}

#[test]
fn bounded_reads_skip_oversize_files_and_cap_results() {
    let f = Fixture::new();
    skill(&f, "config/skills/oversize", &"x".repeat(256 * 1024 + 1));
    for i in 0..270 {
        skill(&f, &format!("config/skills/s{i:03}"), "body");
    }
    let result = discover(&f.options());
    assert_eq!(result.len(), 256);
    assert!(result.iter().all(|s| s.name != "oversize"));
}

#[cfg(unix)]
#[test]
fn plugin_declared_symlink_cannot_escape_install() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    f.put(
        "plugin/.claude-plugin/plugin.json",
        r#"{"name":"demo","skills":"link"}"#,
    );
    skill(&f, "outside/stolen", "body");
    symlink(f.0.join("outside"), f.0.join("plugin/link")).unwrap();
    let mut options = f.options();
    options.launch_args = vec![
        "--plugin-dir".into(),
        f.0.join("plugin").to_string_lossy().into_owned(),
    ];
    assert!(discover(&options).is_empty());
}

#[test]
fn marketplace_root_override_and_invalid_manifest_are_handled() {
    let f = Fixture::new();
    f.put(
        "config/settings.json",
        r#"{"enabledPlugins":{"demo@market":true}}"#,
    );
    f.put(
        "config/plugins/installed_plugins.json",
        &format!(
            r#"{{"plugins":{{"demo@market":[{{"scope":"user","installPath":"{}"}}]}}}}"#,
            f.0.join("plugin").to_string_lossy().replace(r"\", r"\\")
        ),
    );
    f.put(
        "config/plugins/known_marketplaces.json",
        &format!(
            r#"{{"market":{{"installLocation":"{}"}}}}"#,
            f.0.join("market").to_string_lossy().replace(r"\", r"\\")
        ),
    );
    f.put(
        "market/.claude-plugin/marketplace.json",
        r#"{"plugins":[{"name":"demo","source":"./","skills":"extra"}]}"#,
    );
    f.put("plugin/.claude-plugin/plugin.json", r#"{"name":"demo"}"#);
    skill(&f, "plugin/skills/default", "body");
    skill(&f, "plugin/extra/custom", "body");
    assert_eq!(names(&discover(&f.options())), ["demo:custom"]);
    f.put(
        "plugin/.claude-plugin/plugin.json",
        r#"{"name":"demo","skills":42}"#,
    );
    // Inline invalid manifests are rejected outright.
    let mut options = f.options();
    options.config_dir = f.0.join("empty-config");
    options.launch_args = vec![
        "--plugin-dir".into(),
        f.0.join("plugin").to_string_lossy().into_owned(),
    ];
    assert!(discover(&options).is_empty());
}

#[test]
fn yaml_frontmatter_handles_block_scalars_repair_and_invalid_documents() {
    let f = Fixture::new();
    skill(
        &f,
        "config/skills/block",
        "---\r\ndescription: >-\r\n  first line\r\n  second line\r\ndisable-model-invocation: 1\r\nuser-invocable: OFF\r\n---\r\nbody",
    );
    skill(
        &f,
        "config/skills/repair",
        "---\ndescription: Use this: now # comment\n---\nbody",
    );
    skill(&f, "config/skills/malformed", "---\nname: [\n---\nbody");
    skill(&f, "config/skills/missing", "plain text");
    let result = discover(&f.options());
    assert_eq!(names(&result), ["block", "missing", "repair"]);
    assert_eq!(
        result[0].description.as_deref(),
        Some("first line second line")
    );
    assert!(result[0].user_invocation_only && !result[0].user_invocable);
    assert_eq!(result[2].description.as_deref(), Some("Use this: now"));
}

#[test]
fn invalid_override_rejects_whole_settings_file_but_not_its_plugin_environment() {
    let f = Fixture::new();
    skill(&f, "config/skills/a", "body");
    f.put("config/settings.json", &format!(r#"{{"skillOverrides":{{"a":"off","bad":false}},"env":{{"CLAUDE_CODE_PLUGIN_DIRS":"{}"}}}}"#, f.0.join("plugin").to_string_lossy().replace(r"\", r"\\")));
    f.put("plugin/.claude-plugin/plugin.json", r#"{"name":"demo"}"#);
    skill(&f, "plugin/skills/a", "body");
    let result = discover(&f.options());
    assert_eq!(names(&result), ["a", "demo:a"]);
    assert!(result[0].enabled);
}
