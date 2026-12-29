//! Media callers and restrictions on which providers may receive their data.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{RuntimeMode, ThreadId};

use crate::byos::antigravity_cli::ANTIGRAVITY_CLI_PROVIDER;
use crate::byos::codex_cli::CODEX_CLI_PROVIDER;
use crate::byos::grok_cli::GROK_CLI_PROVIDER;
use crate::error::MediaGenError;

/// Agents must check the recipient before sending media. Direct Studio requests omit this check.
#[derive(Clone)]
pub struct MediaReceiverCheck(pub Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl std::fmt::Debug for MediaReceiverCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MediaReceiverCheck")
    }
}

#[derive(Debug, Clone)]
pub struct MediaExecutionContext {
    pub thread_id: Option<ThreadId>,
    pub workspace_root: Option<PathBuf>,
    pub runtime_mode: RuntimeMode,
    pub is_plan_mode: bool,
    pub is_phone_caller: bool,
    /// The caller, when it is an agent behind the Vault fence. Its paths then go through the fence's guard.
    pub fenced: Option<goat2_host_kit::fenced_files::FencedCaller>,
    pub may_receive: Option<MediaReceiverCheck>,
}

impl MediaExecutionContext {
    /// Called right before the prompt and pictures go out.
    pub(crate) fn check_receiver(&self, provider: &str) -> Result<(), MediaGenError> {
        let receiver = match provider {
            "openai" => "media-gen:openai",
            "google" => "media-gen:gemini",
            "xai" => "media-gen:xai",
            CODEX_CLI_PROVIDER => "codex",
            ANTIGRAVITY_CLI_PROVIDER => "antigravity",
            GROK_CLI_PROVIDER => "grok",
            // A route without a known sign-in (Vertex): refused for such a chat.
            other => other,
        };
        match &self.may_receive {
            Some(check) if !(check.0)(receiver) => Err(MediaGenError::WorkspaceData),
            _ => Ok(()),
        }
    }
}
