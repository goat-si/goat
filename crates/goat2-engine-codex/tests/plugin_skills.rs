//! A workspace probe names the plugin that ships a skill.

mod support;

use goat2_contracts::{ServerProviderSkill, SkillSource};
use goat2_engine_codex::probe::probe_workspace;
use goat2_engine_codex::protocol::{RpcId, request_frame};
use goat2_engine_codex::transcript::Entry;
use serde_json::{Value, json};
use support::fake::{basic_handshake, default_target, emit, expect, fake_options, rpc, synthetic};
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

async fn probe(rest: Vec<Entry>) -> Vec<ServerProviderSkill> {
    let mut entries = basic_handshake();
    entries.extend(rest);
    let opts = fake_options(&synthetic("plugin-skills", entries));
    probe_workspace(&opts, &default_target("codex"), &cwd())
        .await
        .unwrap()
        .skills
        .unwrap()
}

fn read_skills(list: Value) -> [Entry; 2] {
    rpc(
        90,
        "skills/list",
        json!({"cwds": [cwd()], "forceReload": true}),
        skills(list),
    )
}

fn plugin_names(skills: &[ServerProviderSkill]) -> Vec<(&str, Option<&str>)> {
    skills
        .iter()
        .map(|s| (s.name.as_str(), s.plugin_name.as_deref()))
        .collect()
}

#[test]
fn the_frames_of_these_tests_match_the_pinned_schema() {
    let mut book = SchemaBook::load();
    book.validate(
        "ClientRequest",
        &request_frame(&RpcId::Int(1), "plugin/list", plugin_request()),
    )
    .unwrap();
    book.validate("v2/PluginListResponse", &plugins()).unwrap();
    book.validate(
        "v2/SkillsListResponse",
        &skills(json!([skill("beta", CWD_SKILL, Value::Null)])),
    )
    .unwrap();
}

#[tokio::test]
async fn plugin_list_enriches_skills_and_degrades_gracefully_on_refusal_or_stall() {
    let mut ok = read_skills(json!([
        skill("tool:gamma", "/p/gamma/SKILL.md", json!("tool-id@market")),
        skill("other:delta", "/p/delta/SKILL.md", json!("other@elsewhere")),
        skill("beta", CWD_SKILL, Value::Null),
    ]))
    .to_vec();
    ok.extend(rpc(91, "plugin/list", plugin_request(), plugins()));
    let got = probe(ok).await;
    assert_eq!(
        plugin_names(&got),
        [
            ("tool:gamma", Some("tool")),
            ("other:delta", Some("other")),
            ("beta", None)
        ]
    );
    assert!(
        got.iter()
            .all(|s| s.source == Some(SkillSource::Codex)
                && s.harness_id.as_deref() == Some("codex"))
    );

    let one = || {
        read_skills(json!([skill(
            "tool:gamma",
            "/p/gamma/SKILL.md",
            json!("tool-id@market")
        )]))
        .to_vec()
    };
    let mut refused = one();
    refused.push(expect(
        json!({"id": 91, "method": "plugin/list", "params": plugin_request()}),
    ));
    refused.push(emit(
        json!({"id": 91, "error": {"code": -32601, "message": "unknown method"}}),
    ));
    assert_eq!(
        plugin_names(&probe(refused).await),
        [("tool:gamma", Some("tool-id"))]
    );

    let mut stalled = one();
    stalled.push(expect(
        json!({"id": 91, "method": "plugin/list", "params": plugin_request()}),
    ));
    stalled.push(expect(
        json!({"id": 92, "method": "never/sent", "params": {}}),
    ));
    assert_eq!(
        plugin_names(&probe(stalled).await),
        [("tool:gamma", Some("tool-id"))]
    );
}
