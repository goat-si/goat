//! The commands Aside sessions advertise, and what `/proactive` does over the CLI.
#![cfg(unix)]

mod support;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use goat2_aside_acp::config::AsideAcpConfig;
use serde_json::{Value, json};
use support::TestClient;

struct Fixture {
    dir: tempfile::TempDir,
    config: AsideAcpConfig,
}

impl Fixture {
    /// A signed-in CLI. `aside skills list` prints `skills.json` beside it and fails without that file.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let cli = dir.path().join("fake-aside");
        std::fs::write(
            &cli,
            format!(
                r#"#!/bin/sh
root="{}"
# One write per call: the bridge asks for usage and skills at the same time.
call=$(printf '%s' "$*" | tr '\n' ' ')
printf '%s \n' "$call" >> "$root/argv.log"
case "$1" in
  usage) echo '{{"plan":{{"slug":"free","name":"Free"}},"weekly":{{"remainingPercent":92}}}}' ;;
  skills) if [ -f "$root/skills.json" ]; then cat "$root/skills.json"; else echo "unknown command" >&2; exit 1; fi ;;
  exec) echo "created new session: ses_1" >&2; printf done ;;
  session) printf resumed ;;
esac
"#,
                dir.path().display()
            ),
        )
        .expect("write cli");
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let config = AsideAcpConfig {
            aside_bin: cli,
            api_token: None,
            api_url: "https://api.aside.com".to_owned(),
            account: Some("u3".to_owned()),
            profile: None,
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: dir.path().join("state"),
            models_config_path: dir.path().join("models.toml"),
            aside_home: Some(dir.path().join("aside-home")),
        };
        Self { dir, config }
    }

    fn listed(&self, skills: &Value) {
        std::fs::write(self.dir.path().join("skills.json"), skills.to_string()).expect("write");
    }

    fn builtin(&self) -> PathBuf {
        self.dir.path().join("aside-home/u/3/skills/builtin")
    }

    fn builtin_skill(&self, folder: &str, text: &str) {
        write(&self.builtin().join(folder).join("SKILL.md"), text);
    }

    fn calls(&self, prefix: &str) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("argv.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with(prefix))
            .map(str::to_owned)
            .collect()
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

async fn new_session(client: &mut TestClient) -> (String, Value) {
    let (answer, _) = client.call("session/new", json!({ "cwd": "" })).await;
    let id = answer["result"]["sessionId"].as_str().expect("session id");
    (id.to_owned(), answer["result"].clone())
}

/// The next command list the session sends.
async fn commands(client: &mut TestClient) -> Vec<Value> {
    loop {
        let message = client.read_msg().await;
        let update = &message["params"]["update"];
        if update["sessionUpdate"] == "available_commands_update" {
            return update["availableCommands"]
                .as_array()
                .expect("list")
                .clone();
        }
    }
}

fn names(commands: &[Value]) -> Vec<&str> {
    commands
        .iter()
        .map(|command| command["name"].as_str().expect("name"))
        .collect()
}

async fn prompt(client: &mut TestClient, session: &str, text: &str) -> (Value, Vec<Value>) {
    let blocks = json!([{ "type": "text", "text": text }]);
    let params = json!({ "sessionId": session, "prompt": blocks });
    client.call("session/prompt", params).await
}

/// The effort the last config update shows.
fn shown_effort(updates: &[Value]) -> Option<&str> {
    updates.iter().rev().find_map(|message| {
        let update = &message["params"]["update"];
        (update["sessionUpdate"] == "config_option_update").then_some(())?;
        update["configOptions"]
            .as_array()?
            .iter()
            .find(|option| option["id"] == "thought_level")?["currentValue"]
            .as_str()
    })
}

#[tokio::test]
async fn new_and_resumed_sessions_list_proactive_and_the_skills_aside_reports() {
    let fixture = Fixture::new();
    fixture.listed(&json!({ "skills": [
        { "name": "deep-research", "description": "Research a topic", "source": "builtin" },
        { "name": "off", "description": "x", "disabled": true },
        { "name": "one-site", "description": "x", "siteSpecific": true },
        { "name": "plumbing", "description": "x", "metadata": { "internal": true } },
        { "name": "aside-browser", "description": "The CLI wrapper" },
        { "name": "not a name", "description": "x" },
        { "name": "Deep-Research", "description": "again" },
        { "name": "slides" }
    ]}));
    let mut client = TestClient::start(fixture.config.clone());
    let (session, _) = new_session(&mut client).await;
    let listed = commands(&mut client).await;
    assert_eq!(names(&listed), ["proactive", "$deep-research", "$slides"]);
    assert_eq!(listed[1]["description"], "Research a topic");
    assert!(listed[0]["input"]["hint"].is_string());

    let (resumed, _) = client
        .call("session/resume", json!({ "sessionId": session }))
        .await;
    assert!(resumed.get("error").is_none(), "{resumed}");
    assert_eq!(commands(&mut client).await, listed);
    client.shutdown().await;
    assert_eq!(
        fixture.calls("skills"),
        ["skills list --json --account u3 "],
        "asked once"
    );
}

#[tokio::test]
async fn without_the_cli_list_the_built_in_folder_of_the_account_is_read() {
    let fixture = Fixture::new();
    fixture.builtin_skill(
        "research",
        "---\nname: deep-research\ndescription: >\n  Research\n  a topic\n---\nbody\n",
    );
    fixture.builtin_skill("slides", "---\r\ndescription: \"Make: slides\"\r\n---\r\n");
    fixture.builtin_skill("off", "---\nname: off\ndisabled: true\n---\n");
    fixture.builtin_skill(
        "site",
        "---\nname: site\nsiteSpecific: true # one host\n---\n",
    );
    fixture.builtin_skill(
        "inner",
        "---\nname: inner\nmetadata:\n  internal: true\n---\n",
    );
    fixture.builtin_skill(
        "flow",
        "---\nname: flow\nmetadata: { internal: true }\n---\n",
    );
    fixture.builtin_skill("wrapper", "---\nname: aside-browser\n---\n");
    fixture.builtin_skill("open", "---\nname: open\nno closing line\n");
    // Nothing behind a link is read, and a pipe does not hold the session up.
    let outside = fixture.dir.path().join("outside");
    write(&outside.join("SKILL.md"), "---\nname: outside\n---\n");
    symlink(&outside, fixture.builtin().join("linked-folder")).expect("link");
    std::fs::create_dir_all(fixture.builtin().join("linked-file")).expect("mkdir");
    symlink(
        outside.join("SKILL.md"),
        fixture.builtin().join("linked-file/SKILL.md"),
    )
    .expect("link");
    std::fs::create_dir_all(fixture.builtin().join("pipe")).expect("mkdir");
    let made = std::process::Command::new("mkfifo")
        .arg(fixture.builtin().join("pipe/SKILL.md"))
        .status()
        .expect("mkfifo");
    assert!(made.success());

    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    let listed = commands(&mut client).await;
    assert_eq!(names(&listed), ["proactive", "$deep-research", "$slides"]);
    assert_eq!(listed[1]["description"], "Research a topic");
    assert_eq!(listed[2]["description"], "Make: slides");
    client.shutdown().await;
}

#[tokio::test]
async fn cli_skills_merge_with_visible_disk_builtins_and_never_resurrect_disabled_or_escape_links()
{
    let mut fixture = Fixture::new();
    fixture.listed(&json!({ "skills": [
        { "name": "deep-research", "description": "CLI research description", "source": "builtin" },
        { "name": "slides", "description": "Disabled in Aside", "disabled": true },
        { "name": "custom-user", "description": "User skill", "source": "user" }
    ]}));
    fixture.builtin_skill(
        "deep-research",
        "---\nname: deep-research\ndescription: Disk description should lose to CLI\n---\n",
    );
    fixture.builtin_skill(
        "slides",
        "---\nname: slides\ndescription: Enabled on disk but disabled in CLI\n---\n",
    );
    fixture.builtin_skill(
        "spreadsheet",
        "---\nname: spreadsheet\ndescription: Build and analyze spreadsheets\n---\n",
    );
    fixture.builtin_skill("hidden-top", "---\nname: hidden-top\nhidden: true\n---\n");
    fixture.builtin_skill(
        "hidden-meta",
        "---\nname: hidden-meta\nmetadata:\n  hidden: true\n---\n",
    );
    fixture.builtin_skill(
        "internal-meta",
        "---\nname: internal-meta\nmetadata:\n  internal: true\n---\n",
    );
    fixture.builtin_skill(
        "site-only",
        "---\nname: site-only\nsiteSpecific: true\n---\n",
    );
    fixture.builtin_skill(
        "disabled-disk",
        "---\nname: disabled-disk\ndisabled: true\n---\n",
    );
    fixture.builtin_skill(
        "inline-comment-hidden",
        "---\nname: inline-comment-hidden\nmetadata: { hidden: true } # trailing comment\n---\n",
    );
    fixture.builtin_skill(
        "quoted-disabled",
        "---\nname: quoted-disabled\n\"disabled\": true\n---\n",
    );
    // Symlink escapes inside builtin/ must be ignored.
    let outside = fixture.dir.path().join("outside-merge");
    write(&outside.join("SKILL.md"), "---\nname: escaped\n---\n");
    symlink(&outside, fixture.builtin().join("linked-dir")).expect("link");
    std::fs::create_dir_all(fixture.builtin().join("linked-md")).expect("mkdir");
    symlink(
        outside.join("SKILL.md"),
        fixture.builtin().join("linked-md/SKILL.md"),
    )
    .expect("link");

    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    let listed = commands(&mut client).await;
    assert_eq!(
        names(&listed),
        [
            "proactive",
            "$deep-research",
            "$custom-user",
            "$spreadsheet"
        ]
    );
    assert_eq!(listed[1]["description"], "CLI research description");
    assert_eq!(listed[2]["_meta"]["scope"], "user");
    assert_eq!(listed[3]["description"], "Build and analyze spreadsheets");
    assert_eq!(listed[3]["_meta"]["scope"], "builtin");
    client.shutdown().await;

    // Remote host must not merge local machine builtins into the CLI response.
    fixture.config.host = Some("other-machine".to_owned());
    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    let remote = commands(&mut client).await;
    assert_eq!(
        names(&remote),
        ["proactive", "$deep-research", "$custom-user"]
    );
    client.shutdown().await;

    // Remote Control API token mode must not merge local machine builtins either.
    fixture.config.host = None;
    fixture.config.api_token = Some("aside_test_token_12345".to_owned());
    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    let token_mode = commands(&mut client).await;
    assert_eq!(
        names(&token_mode),
        ["proactive", "$deep-research", "$custom-user"]
    );
    client.shutdown().await;
}

#[tokio::test]
async fn symlinked_builtin_directory_is_rejected() {
    let fixture = Fixture::new();
    let outside_builtins = fixture.dir.path().join("outside-builtins");
    write(
        &outside_builtins.join("leaked/SKILL.md"),
        "---\nname: leaked\ndescription: should not escape\n---\n",
    );
    let skills_dir = fixture.builtin().parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&skills_dir).expect("mkdir");
    symlink(&outside_builtins, fixture.builtin()).expect("symlink builtin dir");

    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    let listed = commands(&mut client).await;
    assert_eq!(names(&listed), ["proactive"]);
    client.shutdown().await;
}

#[tokio::test]
async fn an_aside_on_another_machine_or_without_skills_lists_proactive_alone() {
    let mut fixture = Fixture::new();
    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    assert_eq!(names(&commands(&mut client).await), ["proactive"]);
    client.shutdown().await;

    fixture.builtin_skill("local", "---\nname: local\n---\n");
    fixture.config.host = Some("other-machine".to_owned());
    let mut client = TestClient::start(fixture.config.clone());
    new_session(&mut client).await;
    assert_eq!(names(&commands(&mut client).await), ["proactive"]);
    client.shutdown().await;
}

#[tokio::test]
async fn proactive_switches_the_session_without_a_turn_and_back_to_its_effort() {
    let fixture = Fixture::new();
    let mut client = TestClient::start(fixture.config.clone());
    let (session, _) = new_session(&mut client).await;
    client
        .call(
            "session/set_config_option",
            json!({ "sessionId": session, "configId": "thought_level", "value": "low" }),
        )
        .await;

    let (on, updates) = prompt(&mut client, &session, "/proactive").await;
    assert_eq!(on["result"]["stopReason"], "end_turn", "{on}");
    assert_eq!(shown_effort(&updates), Some("ultrabrowse"));
    assert!(updates.iter().any(|message| {
        let update = &message["params"]["update"];
        update["sessionUpdate"] == "agent_message_chunk"
            && update["content"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("on"))
    }));
    assert!(fixture.calls("exec").is_empty(), "no turn ran");

    // The effort to go back to outlives the bridge process.
    client.shutdown().await;
    let mut client = TestClient::start(fixture.config.clone());
    client
        .call("session/resume", json!({ "sessionId": session }))
        .await;
    let (_, updates) = prompt(&mut client, &session, "/proactive on").await;
    assert_eq!(shown_effort(&updates), Some("ultrabrowse"));
    let (off, updates) = prompt(&mut client, &session, "/proactive").await;
    assert_eq!(off["result"]["stopReason"], "end_turn");
    assert_eq!(shown_effort(&updates), Some("low"));
    prompt(&mut client, &session, "/proactive off").await;
    assert!(fixture.calls("exec").is_empty(), "no turn ran");
    client.shutdown().await;
}

#[tokio::test]
async fn proactive_with_a_task_runs_the_task_in_that_mode() {
    let fixture = Fixture::new();
    let mut client = TestClient::start(fixture.config.clone());
    let (session, _) = new_session(&mut client).await;
    let (answer, _) = prompt(&mut client, &session, "/proactive on my desk: tidy up").await;
    assert_eq!(answer["result"]["stopReason"], "end_turn", "{answer}");
    let calls = fixture.calls("exec");
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].contains("--effort ultrabrowse"), "{calls:?}");
    assert!(calls[0].contains("on my desk: tidy up"), "{calls:?}");
    assert!(!calls[0].contains("/proactive"), "{calls:?}");

    // Another word that only starts the same way is a message.
    prompt(&mut client, &session, "/proactively look").await;
    let calls = fixture.calls("session resume");
    assert!(calls[0].contains("/proactively look"), "{calls:?}");
    client.shutdown().await;
}

#[tokio::test]
async fn a_model_without_the_mode_refuses_proactive_and_runs_nothing() {
    let fixture = Fixture::new();
    let mut client = TestClient::start(fixture.config.clone());
    let (session, _) = new_session(&mut client).await;
    client
        .call(
            "session/set_config_option",
            json!({ "sessionId": session, "configId": "model", "value": "aside/instant" }),
        )
        .await;
    let (answer, _) = prompt(&mut client, &session, "/proactive buy milk").await;
    let message = answer["error"]["message"].as_str().expect("refused");
    assert!(message.contains("proactive"), "{message}");
    assert!(fixture.calls("exec").is_empty());
    client.shutdown().await;
}
