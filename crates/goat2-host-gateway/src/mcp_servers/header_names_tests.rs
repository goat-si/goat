use super::*;

#[test]
fn http_header_names_are_case_insensitive_and_stdio_keys_are_case_sensitive() {
    let http = McpServerInput::Http {
        enabled: true,
        url: "https://mcp.example.test/".into(),
        headers: BTreeMap::from([
            ("X-Probe".into(), McpSecretInput::Keep),
            ("x-probe".into(), McpSecretInput::Keep),
        ]),
    };
    assert_eq!(
        validate_server_input("test-server", &http).unwrap_err(),
        "HTTP header names must be unique (ignoring case)."
    );

    let stdio = McpServerInput::Stdio {
        enabled: true,
        command: "mcp-server".into(),
        args: vec![],
        env: BTreeMap::from([
            ("X_Probe".into(), McpSecretInput::Keep),
            ("x_probe".into(), McpSecretInput::Keep),
        ]),
    };
    assert!(validate_server_input("test-server", &stdio).is_ok());
}

#[tokio::test]
async fn forbidden_http_mcp_headers_are_rejected_at_save_and_resolve_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let store = McpServerStore::open(dir.path()).unwrap();
    let settings = SettingsStore::open(dir.path().join("settings.json"));
    let av = Arc::new(goat2_host_secrets::approval_values::ApprovalValues::new());
    let slot = McpSecretSlot {
        has_value: true,
        source: McpSecretSource::Stored,
        reference_provider: None,
    };
    for f in "Host HOST Content-Length Transfer-Encoding tRaNsFeR-EnCoDiNg Connection Keep-Alive TE Trailer Upgrade Proxy-Authorization proxy-connection Mcp-Session-Id MCP-PROTOCOL-VERSION".split(' ') {
        let input = McpServerInput::Http {
            enabled: true,
            url: "https://mcp.example.test/mcp".into(),
            headers: BTreeMap::from([(f.into(), McpSecretInput::Value { value: "x".into() })]),
        };
        assert!(validate_server_input("srv", &input).unwrap_err().contains("forbidden"));
        assert!(store.upsert(&settings, "srv", input).is_err());
        let mut raw = goat2_contracts::HostSettings::default();
        raw.mcp_servers.insert("srv".into(), McpServerConfig::Http {
            enabled: true,
            url: "https://mcp.example.test/mcp".into(),
            headers: BTreeMap::from([(f.into(), slot.clone())]),
        });
        let b = store.resolve_for_driver_kind("codex", &raw, None, &av).await;
        assert!(b.servers.is_empty() && b.skipped[0].reason == SkipReason::InvalidConfig, "{f}");
    }
}
