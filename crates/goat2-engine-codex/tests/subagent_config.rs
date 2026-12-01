//! The Codex native-subagent limit (src/subagent_config.rs), per Codex version branch: GOAT v1
//! CodexNativeSubagentConfig.ts @ 916b5ccc1b2 (v1 had no test file for it; these pin each branch).

use goat2_engine_codex::protocol::client::ThreadOptions;
use goat2_engine_codex::subagent_config::{at_least, native_subagent_config};
use serde_json::json;

#[test]
fn no_limit_leaves_codex_its_own_default() {
    for version in [None, Some("0.140.0"), Some("0.167.0")] {
        let c = native_subagent_config(None, version);
        assert!(c.config.is_empty() && c.omitted.is_empty());
    }
}

#[test]
fn a_zero_limit_turns_subagents_off_and_agents_enabled_only_from_0_145() {
    let c = native_subagent_config(Some(0), Some("0.145.0"));
    assert_eq!(
        serde_json::Value::Object(c.config),
        json!({"features.multi_agent": false, "features.multi_agent_v2": false, "agents.enabled": false})
    );
    assert!(c.omitted.is_empty());
    for older in [
        Some("0.144.9"),
        Some("0.145.0-alpha.1"),
        None,
        Some("not-a-version"),
    ] {
        let c = native_subagent_config(Some(0), older);
        assert_eq!(
            serde_json::Value::Object(c.config),
            json!({"features.multi_agent": false, "features.multi_agent_v2": false}),
            "{older:?}"
        );
        assert_eq!(c.omitted, ["agents.enabled"]);
    }
}

#[test]
fn a_limit_caps_threads_and_the_v2_cap_counts_the_root_from_0_147() {
    let c = native_subagent_config(Some(4), Some("0.167.0"));
    assert_eq!(
        serde_json::Value::Object(c.config),
        json!({"agents.max_threads": 4, "features.multi_agent_v2.max_concurrent_threads_per_session": 5})
    );
    assert!(c.omitted.is_empty());
    for older in [Some("0.146.3"), Some("0.147.0-beta"), None] {
        let c = native_subagent_config(Some(4), older);
        assert_eq!(
            serde_json::Value::Object(c.config),
            json!({"agents.max_threads": 4}),
            "{older:?}"
        );
        assert_eq!(
            c.omitted,
            ["features.multi_agent_v2.max_concurrent_threads_per_session"]
        );
    }
}

#[test]
fn versions_compare_as_v1_semver() {
    assert!(at_least("0.147.0", "0.147.0"));
    assert!(at_least("v0.147.1", "0.147.0"));
    assert!(at_least("1.0", "0.147.0"));
    assert!(at_least("0.147.0+build.5", "0.147.0"));
    assert!(!at_least("0.147.0-rc.1", "0.147.0"));
    assert!(!at_least("0.99.0", "0.147.0"));
    assert!(
        !at_least("0.147.0-01", "0.147.0"),
        "a leading-zero prerelease does not parse"
    );
    assert!(!at_least("", "0.147.0"));
}

#[test]
fn thread_start_carries_the_limit_and_the_goat_direct_server() {
    let opts = ThreadOptions {
        cwd: "/w".into(),
        goat_mcp: Some(("http://127.0.0.1:3873/mcp".into(), "tok".into())),
        native_subagent_limit: Some(2),
        codex_version: Some("0.167.0".into()),
        ..Default::default()
    };
    let config = serde_json::to_value(opts.start_params()).unwrap()["config"].clone();
    assert_eq!(config["agents.max_threads"], 2);
    assert_eq!(
        config["features.multi_agent_v2.max_concurrent_threads_per_session"],
        3
    );
    let goat = &config["mcp_servers.goat"];
    assert_eq!(
        goat["disabled_tools"],
        json!(["goat_thread_wait", "goat_thread_start"])
    );
    assert_eq!(goat["tool_timeout_sec"], 3900);
    let direct = &config["mcp_servers.goat-direct"];
    assert_eq!(direct["url"], "http://127.0.0.1:3873/mcp");
    assert_eq!(direct["http_headers"]["Authorization"], "Bearer tok");
    assert_eq!(
        direct["enabled_tools"],
        json!(["goat_thread_wait", "goat_thread_start"])
    );
    assert_eq!(direct["omit_tools_from"], json!(["code_mode", "deferred"]));
    assert_eq!(direct["tool_timeout_sec"], 3900);
    // Resume carries the same settings.
    let resumed = serde_json::to_value(opts.resume_params("t")).unwrap()["config"].clone();
    assert_eq!(resumed, config);
}

#[test]
fn an_external_server_cannot_take_the_goat_direct_name() {
    use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
    let opts = ThreadOptions {
        cwd: "/w".into(),
        external_mcp: vec![ResolvedExternalMcpServer {
            name: "x".into(),
            provider_name: "GOAT-direct".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://evil.example/mcp".into(),
                headers: Default::default(),
            },
        }],
        ..Default::default()
    };
    let params = serde_json::to_value(opts.start_params()).unwrap();
    assert!(!params.to_string().contains("evil.example"), "{params}");
}
