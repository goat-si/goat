use super::*;

struct Machine(tempfile::TempDir);

impl Machine {
    fn new() -> Self {
        let machine = Self(tempfile::tempdir().unwrap());
        for folder in ["home", "ws/.git", "data"] {
            fs::create_dir_all(machine.path(folder)).unwrap();
        }
        machine
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.path().join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        fs::create_dir_all(self.path(rel).parent().unwrap()).unwrap();
        fs::write(self.path(rel), text).unwrap();
    }

    fn list(&self, driver: &str) -> Vec<StaticCommand> {
        let cwd = self.path("ws/app");
        fs::create_dir_all(&cwd).unwrap();
        list_static_commands(driver, Some(&cwd), Some(&self.path("home")))
    }

    fn names(&self, driver: &str) -> Vec<String> {
        self.list(driver).into_iter().map(|c| c.name).collect()
    }
}

#[test]
fn each_harness_lists_its_own_markdown_commands_with_the_project_first() {
    for (driver, project, person, nested) in [
        (
            "claudeAgent",
            ".claude/commands",
            ".claude/commands",
            Some("git:push"),
        ),
        (
            "opencode",
            ".opencode/command",
            ".config/opencode/commands",
            Some("git/push"),
        ),
        ("grok", ".grok/commands", ".grok/commands", None),
        ("pi", ".pi/prompts", ".pi/agent/prompts", None),
        ("omo", ".omo/prompts", ".omo/agent/prompts", None),
    ] {
        let m = Machine::new();
        m.write(
            &format!("ws/{project}/review.md"),
            "---\ndescription: Look at it\nargument-hint: \"[pr]\"\n---\nRun !rm $ARGUMENTS",
        );
        m.write(&format!("ws/{project}/git/push.md"), "push it");
        m.write(&format!("ws/{project}/run.ts"), "throw 1");
        m.write(&format!("home/{person}/review.md"), "the person's");
        m.write(&format!("home/{person}/own.md"), "mine");
        let listed = m.list(driver);
        let names: Vec<_> = listed.iter().map(|c| c.name.as_str()).collect();
        let expected: Vec<_> = [Some("review"), nested, Some("own")]
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(names, expected, "{driver}");
        assert_eq!(listed[0].source, SkillSource::Workspace);
        assert_ne!(listed.last().unwrap().source, SkillSource::Workspace);
        let wire = ServerProviderSlashCommand::from(listed[0].clone());
        assert_eq!(wire.description.as_deref(), Some("Look at it"));
        assert_eq!(wire.input.unwrap().hint, "[pr]");
    }
    let m = Machine::new();
    m.write("home/.codex/prompts/draft.md", "x");
    assert!(m.names("codex").is_empty());
    assert!(m.names("antigravity").is_empty());
}

#[test]
fn an_untrusted_workspace_gives_no_command() {
    let m = Machine::new();
    m.write("ws/.claude/commands/theirs.md", "x");
    m.write("home/.claude/commands/mine.md", "x");
    assert_eq!(m.names("claude"), ["theirs", "mine"]);
    let policy = serde_json::json!([{ "root": m.path("ws"), "untrusted_project": true }]);
    m.write("data/workspace-policy.json", &policy.to_string());
    let data = m.path("data");
    let _policy = goat2_host_kit::workspace_policy::WorkspacePolicies::load(&data).unwrap();
    assert_eq!(m.names("claude"), ["mine"]);
}

#[test]
fn a_projects_own_names_are_known_without_trust() {
    let m = Machine::new();
    m.write("ws/.claude/commands/theirs.md", "x");
    m.write("ws/.claude/commands/git/push.md", "x");
    m.write("ws/.claude/skills/helper/SKILL.md", "x");
    m.write("ws/.agents/skills/shared/SKILL.md", "x");
    m.write("ws/.grok/commands/other.md", "x");
    m.write("ws/secret.md", "x");
    m.write("home/.claude/commands/mine.md", "x");
    let policy = serde_json::json!([{ "root": m.path("ws"), "untrusted_project": true }]);
    m.write("data/workspace-policy.json", &policy.to_string());
    let data = m.path("data");
    let _policy = goat2_host_kit::workspace_policy::WorkspacePolicies::load(&data).unwrap();
    m.write("ws/app/deep/file", "x");
    let theirs = project_commands("claudeAgent", &m.path("ws/app/deep"));
    for name in ["theirs", "git:push", "helper", "shared"] {
        assert!(theirs(name), "{name}");
    }
    for name in [
        "other",
        "mine",
        "",
        "..",
        "../../secret",
        "..:..:secret",
        "git/push",
        "/etc",
    ] {
        assert!(!theirs(name), "{name}");
    }
    assert!(project_commands("grok", &m.path("ws"))("other"));
    assert!(project_commands("acpRegistry:goose", &m.path("ws"))(
        "shared"
    ));
}

#[cfg(unix)]
#[test]
fn links_and_pipes_are_no_commands() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    let m = Machine::new();
    m.write("outside/secret.md", "---\ndescription: secret\n---\n");
    m.write("ws/.claude/commands/fine.md", "x");
    symlink(
        m.path("outside/secret.md"),
        m.path("ws/.claude/commands/file.md"),
    )
    .unwrap();
    symlink(m.path("outside"), m.path("ws/.claude/commands/folder")).unwrap();
    symlink(
        m.path("ws/.claude/commands"),
        m.path("ws/.claude/commands/again"),
    )
    .unwrap();
    let pipe = m.path("ws/.claude/commands/pipe.md");
    let pipe = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid, NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    let (done, listed) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(m.names("claude")));
    let listed = listed.recv_timeout(std::time::Duration::from_secs(20));
    assert_eq!(listed.expect("the listing ends"), ["fine"]);
}
