//! Host secrets and other providers' keys never reach the child, with either system's name rules.

use std::ffi::OsString;

use super::*;

#[test]
fn child_environment_scrubs_host_secrets_mcp_auth_and_unrelated_provider_keys_across_os() {
    let launch = Launch::new("agent")
        .without_host_identity()
        .without_unrelated_provider_credentials(&["XAI_API_KEY"]);
    let inherited = [
        ("GOAT2_GATEWAY_URL", "https://gw.internal"),
        ("goat2_gateway_key", "gw-secret"),
        ("GOAT2_CUSTOM_TOKEN", "tok-secret"),
        ("pen_invite_secret", "pen-secret"),
        ("MCP_LINEAR_TOKEN", "mcp-secret"),
        ("goat_mcp_token", "goat-mcp-secret"),
        ("ANTHROPIC_API_KEY", "sk-ant-secret"),
        ("OPENAI_API_KEY", "sk-openai-secret"),
        ("XAI_API_KEY", "xai-own-auth"),
        ("PATH", "/usr/bin"),
    ]
    .into_iter()
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));

    for windows in [false, true] {
        let env = launch.child_environment_from(inherited.clone(), windows);
        let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert!(!names.contains(&"GOAT2_GATEWAY_URL"), "windows={windows}");
        assert!(!names.contains(&"goat2_gateway_key"), "windows={windows}");
        assert!(!names.contains(&"GOAT2_CUSTOM_TOKEN"), "windows={windows}");
        assert!(!names.contains(&"pen_invite_secret"), "windows={windows}");
        assert!(!names.contains(&"MCP_LINEAR_TOKEN"), "windows={windows}");
        assert!(!names.contains(&"ANTHROPIC_API_KEY"), "windows={windows}");
        assert!(!names.contains(&"OPENAI_API_KEY"), "windows={windows}");
        assert!(!names.contains(&"goat_mcp_token"), "windows={windows}");
        assert!(names.contains(&"XAI_API_KEY"), "windows={windows}");
        assert!(names.contains(&"PATH"), "windows={windows}");
    }
}
