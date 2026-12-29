//! Local Aside models and mid-session option changes over the CLI transport.
#![cfg(unix)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

use goat2_aside_acp::catalog::AsideCatalog;
use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::local_models::load_local_models;
use goat2_aside_acp::server::run_server;
use goat2_aside_acp::usage::AsideUsageSummary;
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

#[tokio::test]
async fn provider_metadata_name_overrides_raw_slug_and_sanitizes_invalid_labels() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "gw-team": {
                "name": "  Team Opencodex  ",
                "models": [
                    {"id": "anthropic/claude-opus-5-6", "name": "Claude Opus 5.6", "reasoning": true}
                ]
            },
            "blank-name": {
                "name": "   ",
                "models": [{"id": "m1"}]
            },
            "ctrl-name": {
                "name": "Bad\nLabel",
                "models": [{"id": "m2"}]
            }
        }}),
    );

    let local = load_local_models(&fx.config);
    let by_id = |id: &str| {
        local
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing model {id}: {local:?}"))
    };
    assert_eq!(
        by_id("gw-team/anthropic/claude-opus-5-6").source_label,
        "Team Opencodex"
    );
    assert_eq!(by_id("blank-name/m1").source_label, "Blank-name");
    assert_eq!(by_id("ctrl-name/m2").source_label, "Ctrl-name");

    let model = fx.model_option().await;
    let sources = model["_meta"]["providerSources"]
        .as_array()
        .expect("providerSources");
    let gw_source = sources
        .iter()
        .find(|s| s["id"] == "gw-team")
        .expect("gw-team source");
    assert_eq!(gw_source["label"], "Team Opencodex");
    let gw_group = model["options"]
        .as_array()
        .expect("groups")
        .iter()
        .find(|g| g["name"] == "Team Opencodex");
    assert!(gw_group.is_some(), "expected Team Opencodex group: {model}");

    // models.toml still takes precedence over ProviderMetadata.name.
    std::fs::write(
        &fx.config.models_config_path,
        "[[sources]]\nid = \"gw-team\"\nlabel = \"TOML Override\"\n",
    )
    .expect("write toml");
    let model = fx.model_option().await;
    let sources = model["_meta"]["providerSources"]
        .as_array()
        .expect("providerSources");
    let gw_source = sources
        .iter()
        .find(|s| s["id"] == "gw-team")
        .expect("gw-team source");
    assert_eq!(gw_source["label"], "TOML Override");
}

#[tokio::test]
async fn model_speed_capabilities_expose_fast_and_ultrafast_options_locally() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "opencodex": {
                "name": "Opencodex",
                "models": [
                    {
                        "id": "standard-only",
                        "name": "Standard Only",
                        "reasoning": true,
                        "supportsFastMode": false,
                        "supportsUltrafastMode": false
                    },
                    {
                        "id": "fast-model",
                        "name": "Fast Model",
                        "reasoning": true,
                        "supportsFastMode": true
                    },
                    {
                        "id": "ultrafast-model",
                        "name": "Ultrafast Model",
                        "reasoning": true,
                        "supportsFastMode": true,
                        "supportsUltrafastMode": true
                    }
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "defaultModel": {
                "provider": "opencodex",
                "modelId": "ultrafast-model",
                "thinkingLevel": "high",
                "speed": "ultrafast"
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let speeds_for = |id: &str| {
        local
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .speeds
            .clone()
    };
    assert_eq!(speeds_for("opencodex/standard-only"), ["standard"]);
    assert_eq!(speeds_for("opencodex/fast-model"), ["standard", "fast"]);
    assert_eq!(
        speeds_for("opencodex/ultrafast-model"),
        ["standard", "fast", "ultrafast"]
    );

    let mut client = Client::start(&fx.config);
    let session = client.new_session().await;
    let session_id = session["sessionId"].as_str().expect("sessionId").to_owned();
    let speed = option(&session, "serviceTier");
    assert_eq!(speed["currentValue"], "ultrafast", "{session}");
    let tier_values: Vec<&str> = speed["options"]
        .as_array()
        .expect("speed options")
        .iter()
        .map(|o| o["value"].as_str().expect("value"))
        .collect();
    assert_eq!(tier_values, ["standard", "fast", "ultrafast"]);

    // Switching to fast-only model clamps speed from ultrafast -> fast.
    let switched = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session_id, "configId": "model", "value": "opencodex/fast-model"}),
        )
        .await["result"]
        .clone();
    let fast_speed = option(&switched, "serviceTier");
    assert_eq!(fast_speed["currentValue"], "fast", "{switched}");
    let fast_values: Vec<&str> = fast_speed["options"]
        .as_array()
        .expect("speed options")
        .iter()
        .map(|o| o["value"].as_str().expect("value"))
        .collect();
    assert_eq!(fast_values, ["standard", "fast"]);

    // Switching to standard-only model omits serviceTier option.
    let standard = client
        .call(
            "session/set_config_option",
            json!({"sessionId": session_id, "configId": "model", "value": "opencodex/standard-only"}),
        )
        .await["result"]
        .clone();
    assert_eq!(option(&standard, "serviceTier"), Value::Null, "{standard}");
}

#[tokio::test]
async fn settings_custom_models_and_aside_catalog_added_are_discovered_with_removed_filtering() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "gw-team": {
                "name": "Team Gateway",
                "models": [
                    {"id": "primary", "name": "Primary", "reasoning": true}
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "customModels": [
                {
                    "provider": "gw-team",
                    "modelId": "anthropic/claude-opus-5-6",
                    "name": "Claude Opus 5.6",
                    "reasoning": true,
                    "supportsFastMode": true,
                    "contextWindow": 400000
                },
                {
                    "id": "opencodex/anthropic/claude-opus-5-6",
                    "name": "Opencodex Opus",
                    "reasoning": true,
                    "supportsFastMode": true,
                    "supportsUltrafastMode": true
                },
                "openrouter/google/gemini-2.5-pro",
                "my-local-llm",
                {"provider": "gw-team", "id": "primary", "name": "Duplicate Ignored"},
                null,
                42,
                {}
            ],
            "asideModelCatalog": {
                "added": [
                    "pro",
                    "aside/opus-preview",
                    {
                        "id": "deep-fast",
                        "name": "Deep Fast",
                        "reasoning": true,
                        "supportsFastMode": true,
                        "supportsUltrafastMode": true,
                        "contextWindow": 300000
                    },
                    "hidden-added",
                    null
                ],
                "removed": ["normal", "hidden-added"]
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let by_id = |id: &str| {
        local
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing model {id}: {local:?}"))
    };
    // models.json wins on duplicate id.
    assert_eq!(by_id("gw-team/primary").name, "Primary");
    // customModels entry inherits ProviderMetadata.name from models.json.
    let gw_custom = by_id("gw-team/anthropic/claude-opus-5-6");
    assert_eq!(gw_custom.provider, "gw-team");
    assert_eq!(gw_custom.source_label, "Team Gateway");
    assert_eq!(gw_custom.speeds, ["standard", "fast"]);
    assert_eq!(gw_custom.context_window_tokens, Some(400_000));

    let oc_custom = by_id("opencodex/anthropic/claude-opus-5-6");
    assert_eq!(oc_custom.provider, "opencodex");
    assert_eq!(oc_custom.source_label, "Opencodex");
    assert_eq!(oc_custom.speeds, ["standard", "fast", "ultrafast"]);

    let or_custom = by_id("openrouter/google/gemini-2.5-pro");
    assert_eq!(or_custom.provider, "openrouter");
    assert_eq!(or_custom.source_label, "OpenRouter");

    let bare_custom = by_id("custom/my-local-llm");
    assert_eq!(bare_custom.provider, "custom");

    // asideModelCatalog.added entries become Aside managed models, minus removed.
    assert_eq!(by_id("aside/pro").provider, "aside");
    assert_eq!(by_id("aside/opus-preview").provider, "aside");
    assert_eq!(
        by_id("aside/opus-preview").short_name.as_deref(),
        Some("Aside opus-preview")
    );
    let deep_fast = by_id("aside/deep-fast");
    assert_eq!(deep_fast.provider, "aside");
    assert_eq!(deep_fast.speeds, ["standard", "fast", "ultrafast"]);
    assert_eq!(deep_fast.context_window_tokens, Some(300_000));
    assert!(
        local.models.iter().all(|m| m.id != "aside/hidden-added"),
        "removed added model should be hidden: {local:?}"
    );

    let model = fx.model_option().await;
    let offered = ids(&model);
    assert_eq!(
        offered,
        [
            "gw-team/primary",
            "gw-team/anthropic/claude-opus-5-6",
            "opencodex/anthropic/claude-opus-5-6",
            "openrouter/google/gemini-2.5-pro",
            "custom/my-local-llm",
            "aside/pro",
            "aside/opus-preview",
            "aside/deep-fast",
            "aside/instant",
        ]
    );
}

#[tokio::test]
async fn nested_slash_model_ids_preserve_provider_prefix_across_all_sources() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "opencodex": {
                "models": [
                    {"id": "anthropic/claude-opus-5-6", "reasoning": true},
                    {"id": "opencodex/anthropic/claude-sonnet-5-6", "reasoning": true},
                    {"id": "opencodex//empty-segment"},
                    {"id": "/leading-slash"},
                    {"id": "trailing-slash/"}
                ]
            },
            "openrouter": {
                "models": [
                    {"id": "org/family/model-v2", "reasoning": true}
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "customModels": [
                "opencodex/openai/gpt-5/mini",
                "-flag/bad-provider",
                "opencodex//bad-empty"
            ],
            "asideModelCatalog": {
                "added": [
                    "anthropic/claude-opus-5-6",
                    "aside/openai/o4-mini"
                ]
            },
            "defaultModel": {
                "modelId": "opencodex/anthropic/claude-opus-5-6",
                "thinkingLevel": "high"
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let pairs: Vec<(&str, &str)> = local
        .models
        .iter()
        .map(|m| (m.provider.as_str(), m.id.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("opencodex", "opencodex/anthropic/claude-opus-5-6"),
            ("opencodex", "opencodex/anthropic/claude-sonnet-5-6"),
            ("openrouter", "openrouter/org/family/model-v2"),
            ("opencodex", "opencodex/openai/gpt-5/mini"),
            ("aside", "aside/anthropic/claude-opus-5-6"),
            ("aside", "aside/openai/o4-mini"),
        ]
    );
    assert_eq!(
        local.default_model.as_ref().map(|d| d.id.as_str()),
        Some("opencodex/anthropic/claude-opus-5-6")
    );
}

#[tokio::test]
async fn canary_secrets_are_never_retained_and_settings_confinement_holds() {
    const API_KEY_CANARY: &str = "sk-canary-apikey-99887766";
    const HEADER_CANARY: &str = "Bearer-canary-header-11223344";
    const BASE_URL_CANARY: &str = "https://canary-baseurl-55667788.internal";
    const TOKEN_CANARY: &str = "tok-canary-account-77665544";
    const EMAIL_CANARY: &str = "canary-secret-user@private.invalid";
    const THINKING_CANARY: &str = "canary-thinking-val-33445566";
    let canaries = [
        API_KEY_CANARY,
        HEADER_CANARY,
        BASE_URL_CANARY,
        TOKEN_CANARY,
        EMAIL_CANARY,
        THINKING_CANARY,
    ];

    let fx = Fixture::new();
    fx.write(
        "accounts.json",
        &json!({
            "currentAccountId": 0,
            "accounts": [{
                "token": TOKEN_CANARY,
                "email": EMAIL_CANARY,
                "apiKey": API_KEY_CANARY
            }]
        }),
    );
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "opencodex": {
                "name": "Opencodex",
                "apiKey": API_KEY_CANARY,
                "baseUrl": BASE_URL_CANARY,
                "headers": {"Authorization": HEADER_CANARY, "x-api-key": API_KEY_CANARY},
                "models": [{
                    "id": "anthropic/claude-opus-5-6",
                    "name": "Claude Opus 5.6",
                    "reasoning": true,
                    "supportsFastMode": true,
                    "apiKey": API_KEY_CANARY,
                    "headers": {"x-secret": HEADER_CANARY},
                    "thinkingLevelMap": {"high": THINKING_CANARY, "low": "low"}
                }]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "apiKey": API_KEY_CANARY,
            "email": EMAIL_CANARY,
            "headers": {"Authorization": HEADER_CANARY},
            "customModels": [{
                "id": "opencodex/custom-fast",
                "name": "Custom Fast",
                "reasoning": true,
                "supportsFastMode": true,
                "apiKey": API_KEY_CANARY,
                "baseUrl": BASE_URL_CANARY,
                "headers": {"Authorization": HEADER_CANARY},
                "thinkingLevelMap": {"high": THINKING_CANARY}
            }],
            "asideModelCatalog": {
                "added": [{
                    "id": "pro-fast",
                    "name": "Pro Fast",
                    "reasoning": true,
                    "availableThinkingLevels": [THINKING_CANARY, "high"],
                    "supportsFastMode": true,
                    "apiKey": API_KEY_CANARY,
                    "headers": {"x-token": TOKEN_CANARY}
                }],
                "removed": null
            },
            "defaultModel": {
                "provider": "opencodex",
                "modelId": "anthropic/claude-opus-5-6",
                "thinkingLevel": THINKING_CANARY,
                "speed": HEADER_CANARY
            }
        }),
    );

    let local = load_local_models(&fx.config);
    assert_eq!(
        local.models.len(),
        3,
        "expected all 3 valid models: {local:?}"
    );
    let debug_repr = format!("{local:?}");
    let serialized = serde_json::to_string(&local.models).expect("serialize models");
    let session = Client::start(&fx.config).new_session().await;
    let session_json = session.to_string();
    for canary in canaries {
        assert!(
            !debug_repr.contains(canary),
            "canary leaked in Debug: {canary}"
        );
        assert!(
            !serialized.contains(canary),
            "canary leaked in serialized models: {canary}"
        );
        assert!(
            !session_json.contains(canary),
            "canary leaked in ACP session: {canary}"
        );
    }

    // Symlink confinement and 1 MiB cap apply to settings.json as well.
    let outside = tempfile::tempdir().expect("tempdir");
    let foreign_settings = outside.path().join("settings.json");
    std::fs::write(
        &foreign_settings,
        json!({"customModels": ["foreign/escaped"]}).to_string(),
    )
    .expect("write foreign settings");
    let settings_path = fx.dir.path().join("aside-home/u/0/settings.json");
    std::fs::remove_file(&settings_path).expect("remove settings");
    symlink(&foreign_settings, &settings_path).expect("symlink settings");
    let linked = load_local_models(&fx.config);
    assert!(
        linked.models.iter().all(|m| m.id != "foreign/escaped"),
        "symlinked settings.json must be refused: {linked:?}"
    );

    std::fs::remove_file(&settings_path).expect("unlink settings");
    fx.write(
        "u/0/settings.json",
        &json!({
            "customModels": ["oversized/model"],
            "padding": "x".repeat(1024 * 1024)
        }),
    );
    let oversized = load_local_models(&fx.config);
    assert!(
        oversized.models.iter().all(|m| m.id != "oversized/model"),
        "oversized settings.json must be refused: {oversized:?}"
    );
}

#[tokio::test]
async fn string_form_models_preserve_standard_efforts_while_explicit_non_reasoning_stays_off() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "opencodex": {
                "models": [
                    {"id": "plain-off", "reasoning": false},
                    {"id": "unknown-cap"}
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "customModels": [
                "openrouter/google/gemini-2.5-pro",
                "my-local-llm",
                {"id": "opencodex/explicit-off", "reasoning": false}
            ],
            "asideModelCatalog": {
                "added": ["pro"]
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let efforts_for = |id: &str| {
        local
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing {id}: {local:?}"))
            .efforts
            .clone()
    };
    let standard = ["low", "medium", "high", "ultrabrowse"];
    assert_eq!(efforts_for("openrouter/google/gemini-2.5-pro"), standard);
    assert_eq!(efforts_for("custom/my-local-llm"), standard);
    assert_eq!(efforts_for("aside/pro"), standard);
    assert_eq!(efforts_for("opencodex/unknown-cap"), standard);
    assert_eq!(efforts_for("opencodex/plain-off"), ["off"]);
    assert_eq!(efforts_for("opencodex/explicit-off"), ["off"]);

    // End-to-end ACP: selecting a string-form model does NOT clamp `high` down to `--effort off`.
    let mut client = Client::start(&fx.config);
    let session = client.new_session().await["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_owned();
    client
        .set(&session, "model", "openrouter/google/gemini-2.5-pro")
        .await;
    client.set(&session, "thought_level", "high").await;
    client.prompt(&session, "check custom string effort").await;
    let custom_run = fx.calls("exec").pop().expect("custom exec");
    assert!(
        custom_run.contains("--model openrouter/google/gemini-2.5-pro")
            && custom_run.contains("--effort high")
            && !custom_run.contains("--effort off"),
        "{custom_run}"
    );

    client.set(&session, "model", "aside/pro").await;
    client.set(&session, "thought_level", "high").await;
    client.prompt(&session, "check added string effort").await;
    let added_run = fx.calls("exec").pop().expect("added exec");
    assert!(
        added_run.contains("--model aside/pro")
            && added_run.contains("--effort high")
            && !added_run.contains("--effort off"),
        "{added_run}"
    );

    client
        .set(&session, "model", "opencodex/explicit-off")
        .await;
    client.prompt(&session, "check explicit off effort").await;
    let off_run = fx.calls("exec").pop().expect("off exec");
    assert!(
        off_run.contains("--model opencodex/explicit-off") && off_run.contains("--effort off"),
        "{off_run}"
    );
}

#[tokio::test]
async fn aside_catalog_added_builtin_ids_do_not_clobber_builtin_metadata() {
    let fx = Fixture::new();
    fx.write(
        "u/0/settings.json",
        &json!({
            "defaultModel": {
                "provider": "aside",
                "modelId": "normal",
                "thinkingLevel": "max",
                "speed": "fast"
            },
            "customModels": [
                "aside/normal",
                "aside/instant"
            ],
            "asideModelCatalog": {
                "added": [
                    "normal",
                    "aside/normal",
                    "instant",
                    "aside/instant",
                    {"id": "normal", "name": "Bare Stub"},
                    "pro"
                ]
            }
        }),
    );

    let local = load_local_models(&fx.config);
    assert!(
        local
            .models
            .iter()
            .all(|m| m.id != "aside/normal" && m.id != "aside/instant"),
        "built-in Aside IDs must not be emitted as stubs from settings: {local:?}"
    );
    assert!(local.models.iter().any(|m| m.id == "aside/pro"));

    // Plan-aware built-in metadata (efforts, Fast mode, 200k context) survives intact.
    let pro_usage = AsideUsageSummary {
        plan_slug: Some("pro".to_owned()),
        plan_name: Some("Pro".to_owned()),
        remaining_percent: Some(90),
        ..AsideUsageSummary::default()
    };
    let catalog = AsideCatalog::fallback(Some(pro_usage), None, local);
    let normal = catalog.find_model("aside/normal").expect("aside/normal");
    assert_eq!(normal.name, "Normal");
    assert_eq!(normal.short_name.as_deref(), Some("Aside Normal"));
    assert_eq!(normal.context_window_tokens, Some(200_000));
    assert_eq!(
        normal.efforts,
        ["low", "medium", "high", "max", "ultrabrowse"]
    );
    assert_eq!(normal.speeds, ["standard", "fast"]);

    let instant = catalog.find_model("aside/instant").expect("aside/instant");
    assert_eq!(instant.name, "Instant");
    assert_eq!(instant.context_window_tokens, Some(200_000));
    assert_eq!(instant.efforts, ["off", "low", "medium"]);
    assert!(!instant.supports_ultrabrowse);

    let sel = catalog.default_selection();
    assert_eq!(sel.model, "aside/normal");
    assert_eq!(sel.effort, "max");
    assert_eq!(sel.speed, "fast");

    // End-to-end ACP session preserves built-in metadata too.
    let model = fx.model_option().await;
    let normal_choice = choices(&model)
        .into_iter()
        .find(|c| c["value"] == "aside/normal")
        .expect("aside/normal choice");
    assert_eq!(normal_choice["name"], "Normal");
    assert_eq!(normal_choice["_meta"]["contextWindowTokens"], 200_000);
    assert_eq!(
        normal_choice["_meta"]["reasoningEfforts"],
        json!(["low", "medium", "high", "max", "ultrabrowse"])
    );

    // Explicitly removing `normal` still hides it even when also present in `added`.
    fx.write(
        "u/0/settings.json",
        &json!({
            "asideModelCatalog": {
                "added": ["normal", "pro"],
                "removed": ["normal"]
            }
        }),
    );
    let after_remove = fx.model_option().await;
    assert_eq!(ids(&after_remove), ["aside/pro", "aside/instant"]);
}

#[tokio::test]
async fn double_provider_prefix_is_stripped_at_most_once_and_never_after_split() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "openrouter": {
                "models": [
                    {"id": "openrouter/openrouter/auto", "reasoning": true}
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "customModels": [
                "openrouter/openrouter/auto-str",
                {"id": "openrouter/openrouter/auto-obj"},
                {"provider": "openrouter", "id": "openrouter/openrouter/auto-explicit"}
            ],
            "asideModelCatalog": {
                "added": [
                    "aside/aside/nested-tier"
                ]
            },
            "defaultModel": {
                "modelId": "openrouter/openrouter/auto-str",
                "thinkingLevel": "high"
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let found_ids: Vec<&str> = local.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        found_ids,
        [
            "openrouter/openrouter/auto",
            "openrouter/openrouter/auto-str",
            "openrouter/openrouter/auto-obj",
            "openrouter/openrouter/auto-explicit",
            "aside/aside/nested-tier",
        ]
    );
    assert_eq!(
        local.default_model.as_ref().map(|d| d.id.as_str()),
        Some("openrouter/openrouter/auto-str")
    );

    // Explicit provider + double-prefixed modelId in defaultModel also strips at most once.
    fx.write(
        "u/0/settings.json",
        &json!({
            "defaultModel": {
                "provider": "openrouter",
                "modelId": "openrouter/openrouter/auto",
                "thinkingLevel": "high"
            }
        }),
    );
    let explicit_default = load_local_models(&fx.config);
    assert_eq!(
        explicit_default
            .default_model
            .as_ref()
            .map(|d| d.id.as_str()),
        Some("openrouter/openrouter/auto")
    );
}

#[tokio::test]
async fn mistyped_optional_fields_do_not_discard_settings_or_models_and_never_retain_secrets() {
    let fx = Fixture::new();
    fx.write(
        "accounts.json",
        &json!({
            "currentAccountId": "not-a-number",
            "accounts": [{"token": SECRET}]
        }),
    );
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "scalar-provider": SECRET,
            "gw-resilient": {
                "name": 12345,
                "apiKey": SECRET,
                "models": [
                    {"id": 42, "apiKey": SECRET},
                    null,
                    "not-an-object",
                    {
                        "id": "surviving-model",
                        "name": "Surviving Model",
                        "contextWindow": "200k",
                        "supportsFastMode": "yes",
                        "supportsUltrafastMode": [true],
                        "thinkingLevelMap": ["bad", SECRET],
                        "availableThinkingLevels": "high"
                    }
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "defaultModel": {
                "provider": "gw-resilient",
                "modelId": "surviving-model",
                "thinkingLevel": 123,
                "speed": true
            },
            "customModels": {
                "unexpected": "object-valued",
                "apiKey": SECRET
            },
            "asideModelCatalog": {
                "added": [
                    {"id": 42, "apiKey": SECRET},
                    {
                        "id": "pro-resilient",
                        "name": 999,
                        "reasoning": "yes",
                        "contextWindow": "200k",
                        "supportsFastMode": "yes",
                        "supportsUltrafastMode": 1,
                        "thinkingLevelMap": "not-a-map",
                        "availableThinkingLevels": [123, "high", {"secret": SECRET}]
                    }
                ],
                "removed": ["normal", 42, null, {"secret": SECRET}]
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let by_id = |id: &str| {
        local
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing {id}: {local:?}"))
    };

    let surviving = by_id("gw-resilient/surviving-model");
    assert_eq!(surviving.source_label, "Gw-resilient");
    assert_eq!(surviving.context_window_tokens, None);
    assert_eq!(surviving.speeds, ["standard"]);
    assert_eq!(surviving.efforts, ["low", "medium", "high", "ultrabrowse"]);

    let pro = by_id("aside/pro-resilient");
    assert_eq!(pro.name, "pro-resilient");
    assert_eq!(pro.context_window_tokens, None);
    assert_eq!(pro.speeds, ["standard"]);
    assert_eq!(pro.efforts, ["high", "ultrabrowse"]);

    assert_eq!(
        local.default_model.as_ref().map(|d| d.id.as_str()),
        Some("gw-resilient/surviving-model")
    );
    assert_eq!(local.removed, ["normal"]);

    // Hidden built-in `aside/normal` must NOT be resurrected by mistyped settings fields.
    let session = Client::start(&fx.config).new_session().await;
    let model = option(&session, "model");
    assert!(
        !ids(&model).contains(&"aside/normal".to_owned()),
        "hidden normal model was resurrected: {model}"
    );
    assert_eq!(model["currentValue"], "gw-resilient/surviving-model");

    let debug_repr = format!("{local:?}");
    let session_json = session.to_string();
    assert!(!debug_repr.contains(SECRET), "secret leaked in Debug");
    assert!(!session_json.contains(SECRET), "secret leaked in ACP");

    // Mistyped `provider` field (e.g. number) must reject that item/default rather than
    // misattributing `modelId`'s leading slash segment as a provider, while preserving siblings.
    fx.write(
        "u/0/settings.json",
        &json!({
            "defaultModel": {
                "provider": 123,
                "modelId": "anthropic/claude-opus-5-6"
            },
            "customModels": [
                {"provider": 123, "id": "anthropic/claude-opus-5-6"},
                {"id": "opencodex/good-sibling", "contextWindow": "200k"}
            ],
            "asideModelCatalog": {
                "added": [
                    {"provider": 123, "id": "bad-prov"},
                    "good-added"
                ],
                "removed": ["normal"]
            }
        }),
    );
    let mistyped_provider = load_local_models(&fx.config);
    assert_eq!(mistyped_provider.default_model, None);
    assert!(
        mistyped_provider
            .models
            .iter()
            .all(|m| m.id != "anthropic/claude-opus-5-6" && m.id != "aside/bad-prov"),
        "mistyped provider must not misattribute models: {mistyped_provider:?}"
    );
    assert!(
        mistyped_provider
            .models
            .iter()
            .any(|m| m.id == "opencodex/good-sibling")
    );
    assert!(
        mistyped_provider
            .models
            .iter()
            .any(|m| m.id == "aside/good-added")
    );
    assert_eq!(mistyped_provider.removed, ["normal"]);
}

#[tokio::test]
async fn thinking_map_edge_cases_and_object_double_prefix_behave_consistently() {
    let fx = Fixture::new();
    fx.write(
        "u/0/models.json",
        &json!({"providers": {
            "opencodex": {
                "models": [
                    {"id": "all-null-map", "thinkingLevelMap": {"low": null, "high": null}},
                    {
                        "id": "empty-map-fallback",
                        "thinkingLevelMap": {},
                        "availableThinkingLevels": ["medium", "max"]
                    },
                    {
                        "id": "mistyped-available",
                        "availableThinkingLevels": [123, null, {"k": "v"}]
                    },
                    {
                        "id": "case-insensitive-map",
                        "thinkingLevelMap": {" HIGH ": "provider-hi", "Low": "provider-lo"}
                    }
                ]
            }
        }}),
    );
    fx.write(
        "u/0/settings.json",
        &json!({
            "asideModelCatalog": {
                "added": [
                    {"id": "aside/aside/nested-obj", "name": "Nested Obj"}
                ]
            }
        }),
    );

    let local = load_local_models(&fx.config);
    let efforts_for = |id: &str| {
        local
            .models
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("missing {id}: {local:?}"))
            .efforts
            .clone()
    };
    assert_eq!(efforts_for("opencodex/all-null-map"), ["off"]);
    assert_eq!(
        efforts_for("opencodex/empty-map-fallback"),
        ["medium", "max", "ultrabrowse"]
    );
    assert_eq!(
        efforts_for("opencodex/mistyped-available"),
        ["low", "medium", "high", "ultrabrowse"]
    );
    assert_eq!(
        efforts_for("opencodex/case-insensitive-map"),
        ["low", "high", "ultrabrowse"]
    );
    assert!(
        local
            .models
            .iter()
            .any(|m| m.id == "aside/aside/nested-obj" && m.name == "Nested Obj")
    );
}
