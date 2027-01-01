//! Providers connected in Aside by a subscription or a key have no model list in `models.json`.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::catalog::AsideCatalog;
use crate::config::AsideAcpConfig;
use crate::local_models::{LocalAsideModels, load_local_models};

const SECRET: &str = "opaque-credential-55443322";
const NOW: u64 = 1_798_000_000_000;
const HOUR: u64 = 3_600_000;

struct Account {
    dir: tempfile::TempDir,
    config: AsideAcpConfig,
}

impl Account {
    fn new(selector: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = AsideAcpConfig {
            aside_home: Some(dir.path().to_path_buf()),
            account: Some(selector.to_owned()),
            ..AsideAcpConfig::for_test()
        };
        Self { dir, config }
    }

    fn write(&self, file: &str, content: &Value) -> &Self {
        write(&self.dir.path().join(file), content);
        self
    }

    fn load(&self) -> LocalAsideModels {
        load_local_models(&self.config)
    }

    fn ids(&self) -> Vec<String> {
        self.load().models.into_iter().map(|m| m.id).collect()
    }
}

fn write(path: &Path, content: &Value) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, content.to_string()).expect("write");
}

/// The cache file Aside writes: one entry per provider, under a JSON array as its key.
fn cache(entries: &[(&str, u64, Value)]) -> Value {
    let entries = entries.iter().map(|(provider, updated_at, catalog)| {
        let key = json!(["models", "provider-catalog", provider]).to_string();
        (key, json!({"value": catalog, "updatedAt": updated_at}))
    });
    let mut file: Map<String, Value> = entries.collect();
    let other = json!(["models", "aside-catalog", "v1"]).to_string();
    file.insert(
        other,
        json!({"value": {"etag": "x"}, "updatedAt": NOW + 1000 * HOUR}),
    );
    Value::Object(file)
}

fn claude_catalog() -> Value {
    let model = |id: &str, name: &str| {
        json!({
            "id": id, "name": name, "reasoning": true, "supportsFastMode": true, "contextWindow": 1_000_000,
            "headers": {"x-secret": SECRET},
            "thinkingLevelMap": {"off": null, "minimal": null, "low": "low", "medium": "medium",
                "high": "high", "xhigh": "xhigh", "max": "max"}
        })
    };
    json!({
        "models": [
            model("claude-mythos-5-2", "Claude Mythos 5.2"),
            model("claude-opus-5-5", "Claude Opus 5.5"),
            model("claude-opus-5-6", "Claude Opus 5.6"),
            model("claude-sonnet-5-6", "Claude Sonnet 5.6")
        ],
        "visibleModelIds": ["claude-opus-5-6", "claude-sonnet-5-6", "claude-mythos-5-2"]
    })
}

fn plain_catalog(ids: &[&str]) -> Value {
    let models: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({"id": id, "name": id.to_uppercase(), "reasoning": true,
            "thinkingLevelMap": {"xhigh": "xhigh", "max": "max", "minimal": "low"}})
        })
        .collect();
    json!({"models": models, "visibleModelIds": ids})
}

fn claude_access(ids: &[&str]) -> Value {
    json!({"credentialFingerprint": SECRET, "scopes": {"s1": {"modelIds": ids, "refreshAfter": NOW}}})
}

#[test]
fn a_claude_subscription_offers_the_models_of_asides_own_picker() {
    let account = Account::new("u1");
    account
        .write(
            "u/1/models.json",
            &json!({"providers": {"claude-code": {"accountModelCatalog": claude_access(&[])}}}),
        )
        .write(
            "u/1/settings.json",
            &json!({"defaultModel": {"provider": "claude-code", "modelId": "claude-opus-5-6"}}),
        )
        .write(
            "u/1/cache/models.json",
            &cache(&[("anthropic", NOW, claude_catalog())]),
        );

    let local = account.load();
    assert!(!format!("{local:?}").contains(SECRET));
    // Mythos needs an access this subscription does not have, and Aside hides the older Opus.
    assert_eq!(
        account.ids(),
        [
            "claude-code/claude-opus-5-6",
            "claude-code/claude-sonnet-5-6"
        ]
    );
    let opus = &local.models[0];
    assert_eq!(opus.name, "Claude Opus 5.6");
    assert_eq!(opus.source_label, "Claude Code");
    assert_eq!(opus.context_window_tokens, Some(1_000_000));
    assert_eq!(
        opus.efforts,
        ["low", "medium", "high", "xhigh", "max", "ultrabrowse"]
    );
    assert_eq!(opus.speeds, ["standard", "fast"]);

    let catalog = AsideCatalog::fallback(None, None, local);
    assert_eq!(
        catalog.default_selection().model,
        "claude-code/claude-opus-5-6"
    );
    assert!(
        catalog
            .sources
            .iter()
            .any(|s| s.id == "claude-code" && s.available)
    );

    account.write(
        "u/1/models.json",
        &json!({"providers": {"claude-code": {"accountModelCatalog": claude_access(&["claude-mythos-5-2"])}}}),
    );
    assert!(
        account
            .ids()
            .contains(&"claude-code/claude-mythos-5-2".to_owned())
    );
}

#[test]
fn a_chatgpt_subscription_offers_only_what_its_account_has() {
    let account = Account::new("u0");
    let visible = ["gpt-6.2-astra", "gpt-6-astra", "gpt-5.6-luna"];
    account
        .write(
            "u/0/cache/models.json",
            &cache(&[
                ("openai-codex", NOW, plain_catalog(&visible)),
                // Aside fetches this one for a ChatGPT subscription too. It proves no API key.
                ("openai", NOW, plain_catalog(&["gpt-5.4-pro"])),
            ]),
        )
        .write(
            "u/0/cache/openai-codex-models.json",
            &json!({"catalog": {"credentialFingerprint": SECRET, "refreshAfter": NOW,
                "modelIds": ["gpt-6.2-astra", "gpt-5.6-luna", "gpt-internal"],
                "fastModelIds": ["gpt-6.2-astra"], "ultrafastModelIds": ["gpt-6.2-astra"]}}),
        );

    let local = account.load();
    assert!(!format!("{local:?}").contains(SECRET));
    assert_eq!(
        account.ids(),
        ["openai-codex/gpt-6.2-astra", "openai-codex/gpt-5.6-luna"]
    );
    assert_eq!(local.models[0].source_label, "ChatGPT");
    assert_eq!(local.models[0].speeds, ["standard", "fast", "ultrafast"]);
    assert_eq!(local.models[1].speeds, ["standard"]);
    // A level the map leaves out is there, except the two above high.
    assert_eq!(
        local.models[1].efforts,
        [
            "off",
            "minimal",
            "low",
            "medium",
            "high",
            "xhigh",
            "max",
            "ultrabrowse"
        ]
    );
}

#[test]
fn a_provider_that_is_no_longer_connected_is_not_offered() {
    let account = Account::new("u0");
    account
        .write(
            "u/0/models.json",
            &json!({"providers": {
                "claude-code": {"asideDisconnected": true, "accountModelCatalog": claude_access(&[])},
                "anthropic": {"apiKey": SECRET, "accountModelCatalog": null},
                "google": {"asideDisconnected": true},
                "deepseek": {"name": "me@example.com"},
                "team-gateway": {"asideDisconnected": true, "models": [{"id": "m1"}]},
                "xai-grok-oauth": {"name": "Grok Subscription", "models": [{"id": "grok-4.7"}]}
            }}),
        )
        .write(
            "u/0/cache/models.json",
            &cache(&[
                ("anthropic", NOW, claude_catalog()),
                ("google", NOW, plain_catalog(&["gemini-3-pro"])),
                ("xai", NOW, plain_catalog(&["grok-4.7"])),
                ("deepseek", NOW - 30 * HOUR, plain_catalog(&["deepseek-v4"])),
                ("mistral", NOW - 24 * 8 * HOUR, plain_catalog(&["mistral-large"])),
            ]),
        );
    // An entry of an idle provider may be hours older than that of one in use.
    assert_eq!(
        account.ids(),
        ["xai-grok-oauth/grok-4.7", "deepseek/deepseek-v4"]
    );
    assert!(!format!("{:?}", account.load()).contains("example.com"));

    account
        .write(
            "u/0/cache/models.json",
            &json!({"broken": [1, {"value": null}]}),
        )
        .write(
            "u/0/settings.json",
            &json!({"customModels": ["team-gateway/m2", "other-gateway/m3"]}),
        );
    assert_eq!(
        account.ids(),
        ["xai-grok-oauth/grok-4.7", "other-gateway/m3"]
    );
}
