//! GOAT 2 ACP driver: every ACP agent GOAT v1 supports (Grok, fx, Antigravity and the ACP
//! registry agents), on Zed's official `agent-client-protocol` crate, behind `goat2-engine-api`.

pub mod agents;
pub mod approval_identity;
pub mod capabilities;
pub mod client_terminals;
pub mod computer_use;
pub mod context_limits;
pub mod disposable;
pub mod elicitation;
pub mod engine;
pub mod flavor;
pub mod items;
pub mod mcp;
pub mod mcp_over_acp;
pub mod mcp_report;
pub mod mcp_tool;
pub mod normalize;
pub mod policy;
pub mod probe;
pub mod process;
pub mod registry;
mod send_gate;
pub mod sign_in;
pub mod stderr;
pub mod subagents;
mod terminal;
#[cfg(all(test, unix))]
#[path = "../tests/support/script.rs"]
pub(crate) mod test_script;
pub mod text_generation;
pub mod tool_redaction;
pub mod usage_antigravity;
pub mod usage_grok;
pub mod usage_limit;
mod wake;
use goat2_engine_api::windows_shim;
pub mod wire;

pub use engine::{
    AcpEngineFactory, AcpSession, AcpTimeouts, AttachmentResolver, GOAT_ACP_BRIDGE_CALL_HINT,
    GOAT_ACP_TOOL_FALLBACK, StartedAcp, UrlAuthHandler, WriteHook, prompt_id_of,
};
pub use flavor::{
    AcpFlavor, AgentEnv, AuthPolicy, ChildIdle, ClientCaps, FlavorEvent, IdleTurnSettlement,
    LaunchCommand, ModelWrite, NativeElicitationForm, PromptError, PromptOutcomeCheck,
    ResumeMethod, StdoutLine, SubagentIdleWatch, SubagentSessionEvent, SubagentUpdate,
    TranscriptSettlementPolicy,
};
pub use mcp::McpBridgeCommand;

/// ACP protocol facade: wire codecs, message/item normalization, capabilities, elicitation,
/// policy, MCP-over-ACP framing, and tool redaction.
///
/// Root module paths remain thin re-exports for backward compatibility while callers migrate to
/// explicit `protocol::*` vs `runtime::*` boundaries.
pub mod protocol {
    pub use crate::{
        approval_identity, capabilities, context_limits, elicitation, items, mcp, mcp_over_acp,
        mcp_tool, normalize, policy, tool_redaction, wire,
    };
}

/// ACP runtime facade: session engine lifecycle, child process management, client terminals,
/// sign-in flows, probing, registry management, subagents, text generation, and agent flavors.
pub mod runtime {
    pub use crate::{
        agents, client_terminals, engine, flavor, probe, process, registry, sign_in, stderr,
        subagents, text_generation, usage_antigravity, usage_grok,
    };
}
