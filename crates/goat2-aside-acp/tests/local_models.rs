//! Local Aside models and mid-session option changes over the CLI transport.
#![cfg(unix)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::server::run_server;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

const SECRET: &str = "opaque-credential-55443322";

struct Fixture {
    dir: tempfile::TempDir,
    config: AsideAcpConfig,
}

impl Fixture {
    /// A signed-in CLI that logs its arguments and names every new session differently.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let cli = dir.path().join("fake-aside");
        std::fs::write(
            &cli,
            format!(
                r#"#!/bin/sh
root="{}"
# One write per call: the bridge runs some calls at the same time.
call=$(printf '%s' "$*" | tr '\n' ' ')
printf '%s \n' "$call" >> "$root/argv.log"
case "$1" in
  usage) echo '{{"plan":{{"slug":"free","name":"Free"}},"weekly":{{"remainingPercent":92}}}}' ;;
  exec)
    case "$*" in *HANG_PLEASE) : > "$root/hanging"; while :; do sleep 0.02; done ;; esac
    echo x >> "$root/execs"
    echo "created new session: ses_$(wc -l < "$root/execs" | tr -d ' ')" >&2
    case "$*" in *FAIL_PLEASE*) echo "Error: provider failed" >&2; exit 1 ;; esac
    printf done ;;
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
            account: None,
            profile: None,
            host: None,
            caller_agent: "other".to_owned(),
            state_dir: dir.path().join("state"),
            models_config_path: dir.path().join("models.toml"),
            aside_home: Some(dir.path().join("aside-home")),
        };
        Self { dir, config }
    }

    fn write(&self, file: &str, content: &Value) -> PathBuf {
        let path = self.dir.path().join("aside-home").join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, content.to_string()).expect("write");
        path
    }

    fn calls(&self, prefix: &str) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("argv.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with(prefix))
            .map(str::to_owned)
            .collect()
    }

    /// The model option of a new session.
    async fn model_option(&self) -> Value {
        option(&Client::start(&self.config).new_session().await, "model")
    }
}

fn models(slug: &str, ids: &[&str]) -> Value {
    let list: Vec<Value> = ids
        .iter()
        .map(|id| json!({"id": id, "reasoning": true}))
        .collect();
    json!({"providers": {slug: {"models": list}}})
}

fn option(result: &Value, id: &str) -> Value {
    result["configOptions"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["id"] == id))
        .cloned()
        .unwrap_or(Value::Null)
}

fn choices(model_option: &Value) -> Vec<Value> {
    model_option["options"]
        .as_array()
        .expect("groups")
        .iter()
        .flat_map(|group| group["options"].as_array().expect("options").clone())
        .collect()
}

fn ids(model_option: &Value) -> Vec<String> {
    choices(model_option)
        .iter()
        .map(|choice| choice["value"].as_str().expect("id").to_owned())
        .collect()
}

struct Client {
    writer: DuplexStream,
    lines: Lines<BufReader<DuplexStream>>,
    server: tokio::task::JoinHandle<std::io::Result<()>>,
    next_id: u64,
}

impl Client {
    fn start(config: &AsideAcpConfig) -> Self {
        let (writer, server_in) = tokio::io::duplex(64 * 1024);
        let (server_out, reader) = tokio::io::duplex(64 * 1024);
        let config = config.clone();
        let server = tokio::spawn(run_server(config, BufReader::new(server_in), server_out));
        Self {
            writer,
            lines: BufReader::new(reader).lines(),
            server,
            next_id: 0,
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params).await;
        self.answer(id).await
    }

    async fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.writer
            .write_all(format!("{request}\n").as_bytes())
            .await
            .expect("write");
        id
    }

    async fn answer(&mut self, id: u64) -> Value {
        loop {
            let line =
                tokio::time::timeout(std::time::Duration::from_secs(15), self.lines.next_line())
                    .await
                    .expect("an answer")
                    .expect("read")
                    .expect("a line");
            let message: Value = serde_json::from_str(&line).expect("json");
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    async fn new_session(&mut self) -> Value {
        self.call("session/new", json!({"cwd": ""})).await["result"].clone()
    }

    async fn set(&mut self, session: &str, option: &str, value: &str) {
        let answer = self
            .call(
                "session/set_config_option",
                json!({"sessionId": session, "configId": option, "value": value}),
            )
            .await;
        assert!(answer.get("error").is_none(), "{answer}");
    }

    async fn prompt(&mut self, session: &str, text: &str) -> Value {
        self.call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        )
        .await
    }

    async fn stop(self) {
        drop(self.writer);
        self.server.await.expect("join").expect("server");
    }
}

#[tokio::test]
async fn local_providers_and_the_default_model_of_the_current_account_are_offered() {
    let fx = Fixture::new();
    fx.write(
        "accounts.json",
        &json!({"currentAccountId": 1, "accounts": [{"token": SECRET}]}),
    );
    fx.write("u/0/models.json", &models("other", &["wrong-account"]));
    fx.write(
        "u/1/models.json",
        &json!({"providers": {"opencodex": {
            "apiKey": SECRET,
            "baseUrl": format!("https://{SECRET}.example"),
            "headers": {"x-key": SECRET},
            "models": [
                {
                    "id": "anthropic/claude-opus-5-6", "name": "Claude Opus 5.6", "reasoning": true,
                    "thinkingLevelMap": {"max": "max", "high": "high", "low": "low", "minimal": null},
                    "contextWindow": 400000, "headers": {"x-key": SECRET}
                },
                {"id": "gpt-6.1-terra", "reasoning": true},
                {"id": "plain", "reasoning": false}
            ]
        }}}),
    );
    fx.write(
        "u/1/settings.json",
        &json!({
            "privateNote": SECRET,
            "defaultModel": {
                "provider": "opencodex", "modelId": "anthropic/claude-opus-5-6",
                "thinkingLevel": "max", "speed": "default"
            }
        }),
    );

    let session = Client::start(&fx.config).new_session().await;
    let model = option(&session, "model");
    let sources = &model["_meta"]["providerSources"];
    assert_eq!(sources[0]["label"], "Opencodex", "{model}");
    assert_eq!(sources[0]["available"], true);
    assert_eq!(sources[1]["label"], "Aside Free");
    assert_eq!(model["_meta"]["catalogVerified"], true);
    assert_eq!(
        ids(&model),
        [
            "opencodex/anthropic/claude-opus-5-6",
            "opencodex/gpt-6.1-terra",
            "opencodex/plain",
            "aside/normal",
            "aside/instant"
        ]
    );
    let choices = choices(&model);
    assert_eq!(choices[0]["name"], "Claude Opus 5.6");
    assert_eq!(choices[0]["_meta"]["contextWindowTokens"], 400_000);
    let efforts = |index: usize| choices[index]["_meta"]["reasoningEfforts"].clone();
    assert_eq!(efforts(0), json!(["low", "high", "max", "ultrabrowse"]));
    assert_eq!(efforts(1), json!(["low", "medium", "high", "ultrabrowse"]));
    assert_eq!(efforts(2), json!(["off"]));
    assert_eq!(model["currentValue"], "opencodex/anthropic/claude-opus-5-6");
    assert_eq!(option(&session, "thought_level")["currentValue"], "max");
    assert!(!session.to_string().contains(SECRET), "{session}");
}

#[tokio::test]
async fn an_account_selector_wins_over_the_current_account() {
    let mut fx = Fixture::new();
    fx.write("accounts.json", &json!({"currentAccountId": 1}));
    fx.write("u/0/models.json", &models("zero", &["m"]));
    fx.write("u/1/models.json", &models("one", &["m"]));
    fx.write("u/2/models.json", &models("two", &["m"]));
    for (account, first) in [
        (None, "one/m"),
        (Some("default"), "one/m"),
        (Some("u0"), "zero/m"),
        (Some("u2:Profile 1"), "two/m"),
        // Never a folder name taken from the selector.
        (Some("u../1"), "aside/normal"),
        (Some("u+1"), "aside/normal"),
    ] {
        fx.config.account = account.map(str::to_owned);
        assert_eq!(ids(&fx.model_option().await)[0], first, "{account:?}");
    }
    fx.config.account = None;
    std::fs::remove_file(fx.dir.path().join("aside-home/accounts.json")).expect("remove");
    assert_eq!(
        ids(&fx.model_option().await)[0],
        "zero/m",
        "no accounts file"
    );
}

#[tokio::test]
async fn another_host_does_not_get_the_models_of_this_machine() {
    let mut fx = Fixture::new();
    fx.write("u/0/models.json", &models("opencodex", &["m"]));
    for (host, offered) in [("local", true), ("other-machine", false)] {
        fx.config.host = Some(host.to_owned());
        let offers = ids(&fx.model_option().await).contains(&"opencodex/m".to_owned());
        assert_eq!(offers, offered, "{host}");
    }
}

#[tokio::test]
async fn linked_oversized_and_malformed_files_are_not_used() {
    let outside = tempfile::tempdir().expect("tempdir");
    let foreign = outside.path().join("models.json");
    std::fs::write(&foreign, models("foreign", &["m"]).to_string()).expect("write");
    let builtin = ["aside/normal", "aside/instant"];

    let fx = Fixture::new();
    let file = fx.write("u/0/models.json", &json!({}));
    std::fs::remove_file(&file).expect("remove");
    symlink(&foreign, &file).expect("link");
    assert_eq!(ids(&fx.model_option().await), builtin, "linked file");

    let account = file.parent().expect("account folder");
    std::fs::remove_dir_all(account).expect("remove");
    symlink(outside.path(), account).expect("link");
    assert_eq!(ids(&fx.model_option().await), builtin, "linked folder");

    std::fs::remove_file(account).expect("unlink");
    let mut large = models("opencodex", &["m"]);
    large["padding"] = json!("x".repeat(1024 * 1024));
    fx.write("u/0/models.json", &large);
    assert_eq!(ids(&fx.model_option().await), builtin, "oversized");

    std::fs::write(&file, format!(r#"{{"providers": "{SECRET}"}}"#)).expect("write");
    let model = fx.model_option().await;
    assert_eq!(ids(&model), builtin, "malformed");
    assert!(!model.to_string().contains(SECRET), "{model}");
}

#[tokio::test]
async fn comments_and_trailing_commas_are_accepted_and_strings_are_kept() {
    let fx = Fixture::new();
    let file = fx.write("u/0/models.json", &json!({}));
    std::fs::write(
        &file,
        r#"// my gateway
{ "providers": { /* one, */ "opencodex": { "baseUrl": "https://gateway.example", // local
  "models": [
    { "id": "a", "name": "A // \"b\" /* c */ ,]", "reasoning": true, },
    { "id": "opencodex/b" }, /* last */
  ],
}, }, }"#,
    )
    .expect("write");
    let model = fx.model_option().await;
    assert_eq!(ids(&model)[..2], ["opencodex/a", "opencodex/b"]);
    assert_eq!(choices(&model)[0]["name"], "A // \"b\" /* c */ ,]");
}

#[tokio::test]
async fn removed_models_hide_only_models_aside_manages() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "aside": {"models": [{"id": "normal"}]},
            "opencodex": {"models": [{"id": "normal"}]}
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({"asideModelCatalog": {"removed": ["normal", "opencodex/normal"]}}),
    );
    assert_eq!(
        ids(&fx.model_option().await),
        ["opencodex/normal", "aside/instant"]
    );

    std::fs::remove_file(fx.dir.path().join("aside-home/u/0/models.json")).expect("remove");
    fx.write(
        "u/0/settings.json",
        &json!({"asideModelCatalog": {"removed": ["aside/normal", "aside/instant"]}}),
    );
    assert_eq!(
        ids(&fx.model_option().await),
        ["aside/normal", "aside/instant"],
        "a catalog is never left empty"
    );
}

#[tokio::test]
async fn models_toml_wins_and_an_unset_default_does_not_pick_a_discovered_model() {
    let fx = Fixture::new();
    fx.write("u/0/models.json", &models("opencodex", &["a", "b"]));
    assert_eq!(fx.model_option().await["currentValue"], "aside/normal");

    std::fs::write(
        &fx.config.models_config_path,
        "[[sources]]\nid = \"opencodex\"\nlabel = \"My gateway\"\n\
         [[models]]\nid = \"opencodex/b\"\nname = \"Mine\"\nspeeds = [\"standard\", \"fast\"]\n",
    )
    .expect("write toml");
    let model = fx.model_option().await;
    assert_eq!(
        ids(&model),
        [
            "opencodex/b",
            "opencodex/a",
            "aside/normal",
            "aside/instant"
        ]
    );
    assert_eq!(choices(&model)[0]["name"], "Mine");
    assert_eq!(model["options"][0]["name"], "My gateway");
    assert_eq!(
        model["options"].as_array().map(Vec::len),
        Some(2),
        "{model}"
    );
    assert_eq!(model["currentValue"], "opencodex/b");
}

#[tokio::test]
async fn a_running_bridge_offers_a_model_added_later_without_asking_for_usage_again() {
    let fx = Fixture::new();
    let mut client = Client::start(&fx.config);
    let before = option(&client.new_session().await, "model");
    assert!(!ids(&before).contains(&"opencodex/new".to_owned()));
    fx.write("u/0/models.json", &models("opencodex", &["new"]));
    let after = option(&client.new_session().await, "model");
    assert!(ids(&after).contains(&"opencodex/new".to_owned()), "{after}");
    assert_eq!(after["_meta"]["usage"], before["_meta"]["usage"]);
    assert_eq!(fx.calls("usage").len(), 1);
}

#[tokio::test]
async fn every_option_change_starts_a_new_run_with_the_conversation() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &models("opencodex", &["anthropic/claude-opus-5-6"]),
    );
    std::fs::write(
        &fx.config.models_config_path,
        "[[models]]\nid = \"custom/quick\"\nspeeds = [\"standard\", \"fast\"]\n",
    )
    .expect("write toml");
    let mut client = Client::start(&fx.config);
    let session = client.new_session().await["sessionId"]
        .as_str()
        .expect("id")
        .to_owned();
    client.prompt(&session, "remember the blue door").await;
    for (option, value, flag) in [
        ("serviceTier", "fast", "--speed fast"),
        ("thought_level", "low", "--effort low"),
        (
            "model",
            "opencodex/anthropic/claude-opus-5-6",
            "--model opencodex/anthropic/claude-opus-5-6",
        ),
    ] {
        client.set(&session, option, value).await;
        client.prompt(&session, "go on").await;
        let run = fx.calls("exec").pop().expect("run");
        assert!(run.contains(flag) && run.contains("blue door"), "{run}");
        assert!(!run.contains("--provider"), "{run}");
    }
    let mode = json!({"sessionId": session, "modeId": "guard"});
    assert!(
        client
            .call("session/set_mode", mode)
            .await
            .get("error")
            .is_none()
    );
    client.prompt(&session, "go on").await;
    let run = fx.calls("exec").pop().expect("run");
    assert!(
        run.contains("--permission guard") && run.contains("blue door"),
        "{run}"
    );

    client.prompt(&session, "same options").await;
    assert_eq!(fx.calls("exec").len(), 5);
    assert_eq!(fx.calls("session resume").len(), 1);
}

#[tokio::test]
async fn a_change_made_before_a_restart_still_takes_effect() {
    let fx = Fixture::new();
    let mut client = Client::start(&fx.config);
    let session = client.new_session().await["sessionId"]
        .as_str()
        .expect("id")
        .to_owned();
    client.prompt(&session, "remember the blue door").await;
    client.set(&session, "model", "aside/instant").await;
    client.stop().await;

    let mut client = Client::start(&fx.config);
    client
        .call("session/resume", json!({"sessionId": session}))
        .await;
    client.prompt(&session, "go on").await;
    let run = fx.calls("exec").pop().expect("run");
    assert!(
        run.contains("--model aside/instant") && run.contains("blue door"),
        "{run}"
    );
    assert!(fx.calls("session resume").is_empty());
}

#[tokio::test]
async fn a_change_after_a_failed_first_run_does_not_resume_the_old_model() {
    let fx = Fixture::new();
    let mut client = Client::start(&fx.config);
    let session = client.new_session().await["sessionId"]
        .as_str()
        .expect("id")
        .to_owned();
    let failed = client.prompt(&session, "FAIL_PLEASE").await;
    assert!(failed.get("error").is_some(), "{failed}");
    client.set(&session, "model", "aside/instant").await;
    client.prompt(&session, "go on").await;
    let run = fx.calls("exec").pop().expect("run");
    assert!(run.contains("--model aside/instant"), "{run}");
    assert!(fx.calls("session resume").is_empty());
}

#[tokio::test]
async fn a_change_whose_first_run_is_cancelled_early_does_not_resume_the_old_permission() {
    let fx = Fixture::new();
    let mut client = Client::start(&fx.config);
    let session = client.new_session().await["sessionId"]
        .as_str()
        .expect("id")
        .to_owned();
    client.prompt(&session, "remember the blue door").await;
    client
        .call(
            "session/set_mode",
            json!({"sessionId": session, "modeId": "guard"}),
        )
        .await;
    let run = client
        .send(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "HANG_PLEASE"}]}),
        )
        .await;
    let hanging = fx.dir.path().join("hanging");
    let started = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !hanging.exists() {
            // discipline-allow: test-fixed-sleep bounded readiness poll for the fake child's start marker
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    started.await.expect("the run starts");
    client
        .send("session/cancel", json!({"sessionId": session}))
        .await;
    assert_eq!(
        client.answer(run).await["result"]["stopReason"],
        "cancelled"
    );

    client.prompt(&session, "go on").await;
    let last = fx.calls("exec").pop().expect("run");
    assert!(
        last.contains("--permission guard") && last.contains("go on"),
        "{last}"
    );
    assert!(fx.calls("session resume").is_empty());
}
