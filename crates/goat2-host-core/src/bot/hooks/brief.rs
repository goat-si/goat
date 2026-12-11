//! Host-core's side of `crate::bot::brief` (goat2-host-bot): the handoff record the actor passes to
//! [crate::bot::apply_brief], and the standing rules' fingerprint (pure).

use sha2::{Digest, Sha256};

/// Concise provider-handoff metadata consolidated into a bot's single session brief when a
/// bot switches providers (avoids double-wrapping with the generic 64 KiB thread handoff dump).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffContext {
    pub from_provider: String,
    pub from_model: String,
    pub to_provider: String,
    pub to_model: String,
    pub covered_runs: Option<goat2_contracts::CoveredRunOrdinals>,
}

/// SHA-256 of the standing rules a brief carries (the prompt core): new rules replace a live
/// session at once, like a changed identity.
pub fn rules_fingerprint() -> String {
    Sha256::digest(
        goat2_host_ports::bot::prompts::SESSION_RULES
            .join("\n")
            .as_bytes(),
    )
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect()
}

/// Forgets the brief the bot's session got, so its next message starts a fresh, briefed session
/// (`/clear` and a bot memory reset; the record lives in goat2-host-bot's bot services).
pub(crate) fn forget_record(
    host: &crate::core::Host,
    bot: &goat2_contracts::BotProfile,
) -> std::io::Result<()> {
    host.bot_runtime().forget_brief_record(host, bot)
}
