//! Providers connected in Aside by a subscription or a key have no model list in `models.json`.

use serde_json::{Map, Value, json};

use crate::catalog::AsideCatalog;
use crate::config::AsideAcpConfig;
use crate::local_models::{LocalAsideModels, load_local_models};

const SECRET: &str = "opaque-credential-55443322";
const NOW: u64 = 1_798_000_000_000;
const HOUR: u64 = 3_600_000;

struct Account(tempfile::TempDir);

impl Account {
    fn write(&self, file: &str, content: &Value) -> &Self {
        let path = self.0.path().join("u/1").join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content.to_string()).expect("write");
        self
    }

    fn config(&self) -> AsideAcpConfig {
        AsideAcpConfig {
            aside_home: Some(self.0.path().to_path_buf()),
            account: Some("u1".to_owned()),
            ..AsideAcpConfig::for_test()
        }
    }

    fn load(&self) -> LocalAsideModels {
        load_local_models(&self.config())
    }

    fn ids(&self) -> String {
        let local = self.load();
        assert!(!format!("{local:?}").contains(SECRET));
        let ids: Vec<String> = local.models.into_iter().map(|m| m.id).collect();
        ids.join(" ")
    }
}

/// An account whose cache has one entry per provider, as Aside writes it.
fn account(entries: &[(&str, u64, Value)]) -> Account {
    let entries = entries.iter().map(|(provider, updated_at, catalog)| {
        let key = json!(["models", "provider-catalog", provider]).to_string();
        (key, json!({"value": catalog, "updatedAt": updated_at}))
    });
    let mut file: Map<String, Value> = entries.collect();
    let own = json!(["models", "aside-catalog", "v2"]).to_string();
    file.insert(own, json!({"value": {}, "updatedAt": NOW + 1000 * HOUR}));
    let account = Account(tempfile::tempdir().expect("tempdir"));
    account.write("cache/models.json", &Value::Object(file));
    account
}

fn claude_catalog() -> Value {
    let levels = json!({"off": null, "minimal": null, "low": "low", "medium": "medium", "high": "high",
        "xhigh": "xhigh", "max": "max"});
    let model = |id: &str, name: &str| {
        json!({"id": id, "name": name, "reasoning": true, "supportsFastMode": true,
            "contextWindow": 1_000_000, "headers": {"x-secret": SECRET}, "thinkingLevelMap": levels})
    };
    json!({
        "models": [
            model("claude-mythos-5-2", "Claude Mythos 5.2"),
            model("claude-opus-5-5", "Claude Opus 5.5"),
            model("claude-opus-5-6", "Claude Opus 5.6")
        ],
        "visibleModelIds": ["claude-opus-5-6", "claude-sonnet-5-6", "claude-mythos-5-2"]
    })
}

fn plain_catalog(ids: &[&str]) -> Value {
    let levels = json!({"xhigh": "xhigh", "max": "max", "minimal": "low"});
    let model = |id: &&str| json!({"id": id, "reasoning": true, "thinkingLevelMap": levels});
    json!({"models": ids.iter().map(model).collect::<Vec<_>>(), "visibleModelIds": ids})
}

/// What Aside records beside a Claude subscription, with the models that need an extra access.
fn claude_code(ids: &[&str]) -> Value {
    json!({"accountModelCatalog": {"credentialFingerprint": SECRET,
        "scopes": {"s1": {"modelIds": ids, "refreshAfter": NOW}}}})
}

#[test]
fn a_claude_subscription_offers_the_models_of_asides_own_picker() {
    let account = account(&[("anthropic", NOW, claude_catalog())]);
    let connected = json!({"providers": {"claude-code": claude_code(&[])}});
    let default = json!({"provider": "claude-code", "modelId": "claude-opus-5-6"});
    account
        .write("models.json", &connected)
        .write("settings.json", &json!({"defaultModel": default}));

    // Mythos needs an access this subscription does not have, and Aside hides the older Opus.
    let usual = "claude-code/claude-opus-5-6 claude-code/claude-sonnet-5-6";
    assert_eq!(account.ids(), usual);
    let local = account.load();
    let opus = &local.models[0];
    assert_eq!(opus.name, "Claude Opus 5.6");
    assert_eq!(opus.source_label, "Claude Code");
    assert_eq!(opus.context_window_tokens, Some(1_000_000));
    let efforts = "low medium high xhigh max ultrabrowse";
    assert_eq!(opus.efforts.join(" "), efforts);
    assert_eq!(opus.speeds.join(" "), "standard fast");

    let catalog = AsideCatalog::fallback(None, None, local);
    let selected = catalog.default_selection().model;
    assert_eq!(selected, "claude-code/claude-opus-5-6");
    let mut sources = catalog.sources.iter();
    assert!(sources.any(|s| s.id == "claude-code" && s.available));

    // A token has its own account, which need not be one of this machine.
    account.write("../../accounts.json", &json!({"currentAccountId": 1}));
    let with_token = load_local_models(&AsideAcpConfig {
        api_token: Some("test-rc-token".to_owned()),
        ..account.config()
    });
    assert!(with_token.models.is_empty() && with_token.default_model.is_none());

    let mythos = json!({"providers": {"claude-code": claude_code(&["claude-mythos-5-2"])}});
    account.write("models.json", &mythos);
    let all = format!("{usual} claude-code/claude-mythos-5-2");
    assert_eq!(account.ids(), all);
}

#[test]
fn a_chatgpt_subscription_offers_only_what_its_account_has() {
    let visible = ["gpt-6.2-astra", "gpt-6-astra", "gpt-5.6-luna"];
    let account = account(&[
        ("openai-codex", NOW, plain_catalog(&visible)),
        // Aside fetches this one for a ChatGPT subscription too. It proves no API key.
        ("openai", NOW, plain_catalog(&["gpt-5.4-pro"])),
    ]);
    let has = json!({"credentialFingerprint": SECRET, "fastModelIds": ["gpt-6.2-astra"],
        "modelIds": ["gpt-6.2-astra", "gpt-5.6-luna", "gpt-internal"],
        "ultrafastModelIds": ["gpt-6.2-astra"]});
    account.write("cache/openai-codex-models.json", &json!({"catalog": has}));

    let ids = "openai-codex/gpt-6.2-astra openai-codex/gpt-5.6-luna";
    assert_eq!(account.ids(), ids);
    let local = account.load();
    assert_eq!(local.models[0].source_label, "ChatGPT");
    let speeds = [0, 1].map(|model: usize| local.models[model].speeds.join(" "));
    assert_eq!(speeds, ["standard fast ultrafast", "standard"]);
    // A level the map leaves out is there, except the two above high.
    let efforts = "off minimal low medium high xhigh max ultrabrowse";
    assert_eq!(local.models[1].efforts.join(" "), efforts);

    let none = json!({"catalog": {"modelIds": []}});
    account.write("cache/openai-codex-models.json", &none);
    assert_eq!(account.ids(), "");
    // A file without a list does not replace the list beside the connection.
    let recorded =
        json!({"providers": {"openai-codex": {"accountModelCatalog": {"modelIds": []}}}});
    account
        .write("cache/openai-codex-models.json", &json!({"catalog": {}}))
        .write("models.json", &recorded);
    assert_eq!(account.ids(), "");
}

/// GOAT shows 256 models at most, and Aside's own two come last.
#[test]
fn a_long_list_leaves_room_for_the_models_the_person_chose() {
    let ids: Vec<String> = (0..300).map(|n| format!("m{n:03}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let account = account(&[("openrouter", NOW, plain_catalog(&ids))]);
    let own =
        json!({"id": "m001", "provider": "openrouter", "name": "Mine", "supportsFastMode": true});
    let default = json!({"provider": "openrouter", "modelId": "m299"});
    account.write(
        "settings.json",
        &json!({"customModels": [own, "team/m2"], "defaultModel": default}),
    );

    let catalog = AsideCatalog::fallback(None, None, account.load());
    assert!(catalog.models.len() <= 256);
    let mine = catalog.find_model("openrouter/m001").expect("own model");
    assert_eq!((mine.name.as_str(), mine.speeds.len()), ("Mine", 2));
    for id in ["team/m2", "aside/normal", "aside/instant"] {
        assert!(catalog.find_model(id).is_some(), "{id}");
    }
    assert_eq!(catalog.default_selection().model, "openrouter/m299");
}

#[test]
fn a_provider_that_is_no_longer_connected_is_not_offered() {
    let account = account(&[
        ("anthropic", NOW, claude_catalog()),
        ("google", NOW, plain_catalog(&["gemini-3-pro"])),
        ("xai", NOW, plain_catalog(&["grok-4.7"])),
        // A provider nobody uses now may have an older entry than one in use.
        ("deepseek", NOW - 30 * HOUR, plain_catalog(&["v4"])),
        ("me@example.com", NOW, plain_catalog(&["own"])),
        ("mistral", NOW - 24 * 8 * HOUR, plain_catalog(&["large"])),
    ]);
    let mut claude = claude_code(&[]);
    claude["asideDisconnected"] = json!(true);
    let providers = json!({
        "claude-code": claude,
        "anthropic": {"apiKey": SECRET, "accountModelCatalog": null},
        "google": {"asideDisconnected": true},
        "deepseek": {"name": "me@example.com"},
        "team": {"asideDisconnected": true, "models": [{"id": "m1"}]},
        "xai-grok-oauth": {"models": [{"id": "grok-4.7", "name": "me@example.com"}]}
    });
    account
        .write("models.json", &json!({"providers": providers}))
        .write("settings.json", &json!({"customModels": ["team/m2"]}));
    assert_eq!(account.ids(), "xai-grok-oauth/grok-4.7 deepseek/v4");
    assert!(!format!("{:?}", account.load()).contains("example.com"));

    account.write("cache/models.json", &json!({"broken": [{"value": null}]}));
    assert_eq!(account.ids(), "xai-grok-oauth/grok-4.7");
}
