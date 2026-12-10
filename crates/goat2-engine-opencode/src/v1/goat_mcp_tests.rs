use std::collections::BTreeMap;

use super::*;

#[test]
fn rejects_reserved_and_unsafe_names() {
    for name in [
        "",
        "   ",
        "\t\n",
        " linear",
        "linear ",
        "my server",
        "goat",
        "GOAT",
        "Goat",
        "goat-direct",
        "GOAT-thread-1",
        "goat_internal",
        "GOAT_ADMIN",
        "cua-driver",
        "CUA-DRIVER",
        "cua_driver",
        "CUA_DRIVER",
        "cua-driver-1234",
        "CUA-Driver-abcd",
        "cua_driver_1234",
        "CUA_DRIVER_XYZ",
        "cua-driver_mixed",
        "cua_driver-mixed",
        "mcp*",
        "mcp?",
        "mcp[0]",
        "mcp{a,b}",
        "../escape",
        "dir/server",
        "dir\\server",
        "bad\0name",
    ] {
        assert!(reserved_name(name), "{name:?}");
    }
}

#[test]
fn accepts_valid_names() {
    for name in [
        "fs_goat",
        "linear_goat",
        "github",
        "postgres-prod",
        "goatkeeper",
        "cua-helper",
        "my.server",
        "context7",
        "mcp_123",
    ] {
        assert!(!reserved_name(name), "{name:?}");
    }
}

#[test]
fn translates_mcp_transports() {
    assert_eq!(
        goat_remote_config("http://localhost", "Bearer token"),
        json!({"type":"remote", "url":"http://localhost", "headers":{"Authorization":"Bearer token"}, "oauth":false})
    );
    let mut server = ResolvedExternalMcpServer {
        name: "x".into(),
        provider_name: "x".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "tool".into(),
            args: vec!["arg".into()],
            env: BTreeMap::from([("KEY".into(), "value".into())]),
        },
    };
    assert_eq!(
        external_config(&server),
        json!({"type":"local", "command":["tool","arg"], "environment":{"KEY":"value"}})
    );
    server.transport = ExternalMcpTransport::Http {
        url: "https://example.test".into(),
        headers: BTreeMap::from([("Authorization".into(), "secret".into())]),
    };
    assert_eq!(
        external_config(&server),
        json!({"type":"remote", "url":"https://example.test", "headers":{"Authorization":"secret"}, "oauth":false})
    );
}
