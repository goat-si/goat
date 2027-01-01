//! Host authentication helpers, short-lived single-use credential issuance, and MCP client tokens.

pub mod client_tokens;
pub mod remote_mcp;
pub mod ws_ticket;

pub use client_tokens::{
    ACTIVE_ASIDE_TOKEN, ACTIVE_OUTSIDE_CLIENT, AUTH_STANDARD_CLIENT_SCOPES,
    CLIENT_TOKEN_ENTROPY_BYTES, CLIENT_TOKEN_PREFIX, CLIENT_TOKENS_FILE, CLIENT_TOKENS_LOCK_FILE,
    ClientTokenError, ClientTokenGrant, ClientTokenMode, ClientTokenStore, ClientTokenSummary,
    CreateClientTokenRequest, CreatedClientToken, DEFAULT_CLIENT_SCOPES,
    DEFAULT_CLIENT_TOKEN_TTL_DAYS, MARK_USED_INTERVAL_MS, MAX_CLIENT_TOKENS, MAX_LABEL_CHARS,
    SCOPE_ACCESS_READ, SCOPE_ACCESS_WRITE, SCOPE_DIAGNOSTICS_READ, SCOPE_ENVIRONMENT_MAINTAIN,
    SCOPE_FILESYSTEM_READ, SCOPE_FILESYSTEM_WRITE, SCOPE_MEMORY_READ, SCOPE_MEMORY_WRITE,
    SCOPE_ORCHESTRATION_APPROVE, SCOPE_ORCHESTRATION_OPERATE, SCOPE_ORCHESTRATION_READ,
    SCOPE_PREVIEW_OPERATE, SCOPE_PROVIDERS_MANAGE, SCOPE_RELAY_READ, SCOPE_RELAY_WRITE,
    SCOPE_SETTINGS_WRITE, SCOPE_SOURCE_CONTROL_WRITE, SCOPE_TERMINAL_OPERATE, SCOPE_TERMINAL_READ,
    active_aside_token, active_outside_client, redact_client_tokens, redact_client_tokens_value,
    resolve_mode_and_scopes,
};
pub use remote_mcp::{
    ACTIVE_REMOTE_MCP, DEFAULT_REMOTE_MCP_AUTH_URL, DEFAULT_REMOTE_MCP_GATEWAY_URL,
    REMOTE_MCP_CONFIG_FILE, REMOTE_MCP_ENCRYPTION_NOTICE, REMOTE_MCP_TOKEN_PREFIX,
    RemoteExternalMcp, RemoteMcpScope, active_remote_mcp, redact_remote_mcp_tokens,
    validate_remote_mcp_base_url,
};
pub use ws_ticket::{
    DEFAULT_MAX_PENDING_TICKETS, DEFAULT_WS_TICKET_TTL, MAX_WS_TICKET_TTL, MintedWsTicket,
    WS_TICKET_ENTROPY_BYTES, WS_TICKET_PATH, WsTicketError, WsTicketPrincipal, WsTicketStore,
};
