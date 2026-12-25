//! What a client says about itself, made safe to show. Nothing here is read by an access check.

use goat2_contracts::text::clamp_chars;
use goat2_contracts::{ORIGIN_AGENT_HINT_MAX_CHARS, OriginClientKind, OriginClientTransport};

/// Longest client label shown, in characters.
const LABEL_MAX_CHARS: usize = 64;

tokio::task_local! {
    /// The caller headers of the MCP request being served ([CallerHeaders]).
    pub static ACTIVE_CALLER_HEADERS: Option<CallerHeaders>;
}

/// Header a local client may name its agent in (display only).
pub const CALLER_AGENT_HEADER: &str = "x-goat-agent";
/// Header a local client may name its session in, so its launches share a job.
pub const CALLER_SESSION_HEADER: &str = "x-goat-session";
/// Header the `goat2` command line sets to `cli`.
pub const CALLER_TRANSPORT_HEADER: &str = "x-goat-transport";

/// The optional headers of one MCP request. They are the client's own words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallerHeaders {
    pub agent: Option<String>,
    pub session: Option<String>,
    pub cli: bool,
}

impl CallerHeaders {
    /// Reads the headers with `get`, which answers a header's text.
    pub fn read<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Self {
        Self {
            agent: get(CALLER_AGENT_HEADER).and_then(agent_hint),
            session: get(CALLER_SESSION_HEADER)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            cli: get(CALLER_TRANSPORT_HEADER).is_some_and(|v| v.trim().eq_ignore_ascii_case("cli")),
        }
    }

    pub fn transport(&self) -> OriginClientTransport {
        if self.cli {
            OriginClientTransport::Cli
        } else {
            OriginClientTransport::Mcp
        }
    }
}

/// The caller headers of the request this task serves.
pub fn active_caller_headers() -> Option<CallerHeaders> {
    ACTIVE_CALLER_HEADERS.try_with(Clone::clone).ok().flatten()
}

/// `text` without control characters and client tokens, trimmed, at most `max` characters. None when
/// nothing is left.
pub fn shown(text: &str, max: usize) -> Option<String> {
    let plain: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let safe = crate::auth::redact_remote_mcp_tokens(&crate::auth::redact_client_tokens(&plain));
    let safe = clamp_chars(safe.trim(), max).trim().to_owned();
    (!safe.is_empty()).then_some(safe)
}

/// A client's own name for its agent, as it is shown.
pub fn agent_hint(text: &str) -> Option<String> {
    shown(text, ORIGIN_AGENT_HINT_MAX_CHARS)
}

/// The label of a client: its token's name. A Remote MCP grant's label holds the grant id, so it gets a plain one.
pub fn client_label(token_label: &str, remote: bool) -> String {
    if remote {
        return "Remote MCP".to_owned();
    }
    shown(token_label, LABEL_MAX_CHARS).unwrap_or_else(|| "MCP client".to_owned())
}

/// The icon for a client, from its hint and then its label.
pub fn client_kind(hint: Option<&str>, label: &str) -> OriginClientKind {
    [hint, Some(label)]
        .into_iter()
        .flatten()
        .find_map(kind_of)
        .unwrap_or(OriginClientKind::Other)
}

fn kind_of(text: &str) -> Option<OriginClientKind> {
    let text = text.to_ascii_lowercase();
    // "opencode" before "codex": a name may hold both.
    [
        ("claude", OriginClientKind::ClaudeCode),
        ("opencode", OriginClientKind::OpenCode),
        ("codex", OriginClientKind::Codex),
        ("cursor", OriginClientKind::Cursor),
        ("gemini", OriginClientKind::Gemini),
    ]
    .into_iter()
    .find_map(|(name, kind)| text.contains(name).then_some(kind))
}
