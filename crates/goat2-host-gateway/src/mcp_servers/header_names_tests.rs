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
