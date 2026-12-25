use goat2_contracts::{OriginClientKind, OriginClientTransport};

use super::origin::*;

#[test]
fn a_hint_is_one_short_line_without_tokens() {
    let token = format!("goat_mcp_{}", "b".repeat(43));
    let hint = agent_hint(&format!("  Agent\r\n{token} {}", "x".repeat(200))).unwrap();
    assert!(!hint.contains("goat_mcp_") && !hint.chars().any(char::is_control));
    assert!(hint.chars().count() <= 64);
    assert_eq!(agent_hint(" \u{7} "), None);
}

#[test]
fn a_remote_grant_label_never_shows_the_grant_id() {
    assert_eq!(client_label("remote-mcp:grant_123", true), "Remote MCP");
    assert_eq!(client_label("Work laptop", false), "Work laptop");
    assert_eq!(client_label("  ", false), "MCP client");
}

#[test]
fn the_kind_comes_from_the_hint_and_then_the_label() {
    assert_eq!(
        client_kind(Some("claude-code"), "Cursor"),
        OriginClientKind::ClaudeCode
    );
    assert_eq!(
        client_kind(Some("my bot"), "Cursor"),
        OriginClientKind::Cursor
    );
    assert_eq!(client_kind(None, "opencode"), OriginClientKind::OpenCode);
    assert_eq!(client_kind(None, "Laptop"), OriginClientKind::Other);
}

#[test]
fn headers_read_what_a_local_client_sends() {
    let read = CallerHeaders::read(|name| match name {
        CALLER_AGENT_HEADER => Some("Codex"),
        CALLER_SESSION_HEADER => Some(" s-1 "),
        CALLER_TRANSPORT_HEADER => Some("CLI"),
        _ => None,
    });
    assert_eq!(read.agent.as_deref(), Some("Codex"));
    assert_eq!(read.session.as_deref(), Some("s-1"));
    assert_eq!(read.transport(), OriginClientTransport::Cli);
    assert_eq!(CallerHeaders::read(|_| None), CallerHeaders::default());
}
