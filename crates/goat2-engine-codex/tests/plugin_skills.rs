//! A workspace probe names the plugin that ships a skill.

mod support;

use std::time::Duration;

use goat2_contracts::{ServerProviderSkill, SkillSource};
use goat2_engine_api::ProviderTarget;
use goat2_engine_codex::CodexEngineOptions;
use goat2_engine_codex::probe::probe_workspace;
use goat2_engine_codex::protocol::{RpcId, request_frame};
use goat2_engine_codex::transcript::Entry;
use serde_json::{Value, json};
use support::fake::{load, transcript, write_temp};
use support::schema::SchemaBook;

const CWD_SKILL: &str = "/work/.agents/skills/beta/SKILL.md";

fn cwd() -> String {
    std::env::current_dir().unwrap().display().to_string()
}

fn skill(name: &str, path: &str, plugin: Value) -> Value {
    json!({"name": name, "description": name, "path": path, "scope": "user", "enabled": true, "pluginId": plugin})
}

fn skills(list: Value) -> Value {
    json!({"data": [{"cwd": cwd(), "errors": [], "skills": list}]})
}

/// `plugin/list` as codex 0.180.0 answered it for one installed plugin of a local marketplace.
fn plugins() -> Value {
    json!({"marketplaces": [{"name": "market", "path": "/m/.agents/plugins/marketplace.json", "interface": null, "plugins": [{
        "id": "tool-id@market", "name": "tool", "installed": true, "enabled": true,
        "installPolicy": "AVAILABLE", "authPolicy": "ON_INSTALL",
        "source": {"type": "local", "path": "/m/plugins/tool"},
        "interface": {"displayName": "Tool Shown", "capabilities": [], "screenshots": [], "screenshotUrls": []}
    }]}], "marketplaceLoadErrors": [], "featuredPluginIds": []})
}

fn plugin_request() -> Value {
    json!({"cwds": [cwd()], "marketplaceKinds": ["local"]})
}

async fn probe(rest: Vec<Value>) -> Vec<ServerProviderSkill> {
    let mut script = load("codex-0.167.0/basic.json");
    script.entries.truncate(3);
    script.scenario = "plugin-skills".into();
    script.entries.extend(
        transcript("rest", rest)
            .entries
            .into_iter()
            .collect::<Vec<Entry>>(),
    );
    let options = CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![(
            "GOAT2_FAKE_CODEX_TRANSCRIPT".into(),
            write_temp(&script).into_os_string(),
        )],
        kill_grace: Duration::from_millis(500),
        ..CodexEngineOptions::default()
    };
    let target = ProviderTarget {
        instance_id: "codex".into(),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let answer = probe_workspace(&options, &target, &cwd()).await;
    answer.unwrap().skills.unwrap()
}

fn expect(id: u32, method: &str, params: Value) -> Value {
    json!({"type": "expect_outbound", "frame": {"id": id, "method": method, "params": params}})
}

fn emit(frame: Value) -> Value {
    json!({"type": "emit_inbound", "frame": frame})
}

fn read_skills(list: Value) -> [Value; 2] {
    [
        expect(
            90,
            "skills/list",
            json!({"cwds": [cwd()], "forceReload": true}),
        ),
        emit(json!({"id": 90, "result": skills(list)})),
    ]
}

fn plugin_names(skills: &[ServerProviderSkill]) -> Vec<(&str, Option<&str>)> {
    skills
        .iter()
        .map(|skill| (skill.name.as_str(), skill.plugin_name.as_deref()))
        .collect()
}

#[test]
fn the_frames_of_these_tests_match_the_pinned_schema() {
    let mut book = SchemaBook::load();
    let request = request_frame(&RpcId::Int(1), "plugin/list", plugin_request());
    book.validate("ClientRequest", &request).unwrap();
    book.validate("v2/PluginListResponse", &plugins()).unwrap();
    let listed = skills(json!([skill("beta", CWD_SKILL, Value::Null)]));
    book.validate("v2/SkillsListResponse", &listed).unwrap();
}

#[tokio::test]
async fn a_plugins_skill_carries_the_name_the_plugin_list_gives() {
    let mut script = read_skills(json!([
        skill("tool:gamma", "/p/gamma/SKILL.md", json!("tool-id@market")),
        skill("other:delta", "/p/delta/SKILL.md", json!("other@elsewhere")),
        skill("beta", CWD_SKILL, Value::Null),
    ]))
    .to_vec();
    script.push(expect(91, "plugin/list", plugin_request()));
    script.push(emit(json!({"id": 91, "result": plugins()})));
    let skills = probe(script).await;
    assert_eq!(
        plugin_names(&skills),
        [
            ("tool:gamma", Some("tool")),
            // Not in the answer: the name part of its id.
            ("other:delta", Some("other")),
            ("beta", None),
        ]
    );
    assert!(skills.iter().all(|skill| {
        skill.source == Some(SkillSource::Codex) && skill.harness_id.as_deref() == Some("codex")
    }));
}

#[tokio::test]
async fn a_codex_that_refuses_the_plugin_list_keeps_its_skills() {
    let mut script = read_skills(json!([skill(
        "tool:gamma",
        "/p/gamma/SKILL.md",
        json!("tool-id@market")
    )]))
    .to_vec();
    script.push(expect(91, "plugin/list", plugin_request()));
    script.push(emit(
        json!({"id": 91, "error": {"code": -32601, "message": "unknown method"}}),
    ));
    assert_eq!(
        plugin_names(&probe(script).await),
        [("tool:gamma", Some("tool-id"))]
    );
}

#[tokio::test]
async fn an_unanswered_plugin_list_does_not_hold_the_skills_back() {
    let mut script = read_skills(json!([skill(
        "tool:gamma",
        "/p/gamma/SKILL.md",
        json!("tool-id@market")
    )]))
    .to_vec();
    script.push(expect(91, "plugin/list", plugin_request()));
    script.push(expect(92, "never/sent", json!({})));
    assert_eq!(
        plugin_names(&probe(script).await),
        [("tool:gamma", Some("tool-id"))]
    );
}
