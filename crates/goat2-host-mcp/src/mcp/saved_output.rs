//! Keeps an answer that is over the caller's byte cap in a file of its thread, so the agent can read
//! what the cut envelope leaves out ([super::outbound::tool_result_with_saved]).
//!
//! Only an agent of a thread on this machine gets a file: an outside client or a remote caller could
//! not open it and learns no path. Memory text never goes to a file, because forgetting a memory does
//! not look there. Screen cells answer what is on the person's screen, which GOAT never stores
//! ([goat2_contracts::TurnItem::redact_screen_tool]), so they get no file either.

use std::collections::HashSet;

use goat2_contracts::ThreadId;
use goat2_host_ports::untrusted::{ModelTrustTier, UntrustedPart, frame_untrusted_tool_output};

use super::outbound::SavedOutput;
use super::*;

/// The threads whose code cells may hold memory text. A cell's globals stay for the thread's later
/// cells, so a thread stays in here until the host stops, which ends the cells too.
#[derive(Clone, Default)]
pub(super) struct MemoryThreads(Arc<std::sync::Mutex<HashSet<ThreadId>>>);

impl MemoryThreads {
    pub(super) fn add(&self, thread: &ThreadId) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(thread.clone());
    }

    fn contains(&self, thread: &ThreadId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(thread)
    }
}

pub(super) fn is_memory_path(path: &str) -> bool {
    path.starts_with("memory.")
}

/// A journal step that may have put memory text into a cell. A stored value can come from any earlier
/// cell of the thread, one before a host restart included.
pub(super) fn step_may_hold_memory(path: &str) -> bool {
    is_memory_path(path) || path == "goat.load"
}

/// How an untrusted answer is framed, for its file to carry the same frame.
pub(super) struct Frame {
    pub(super) call_id: String,
    pub(super) tier: ModelTrustTier,
}

impl Service {
    /// The thread that gets a file for an over-cap answer of `path`, if one may be written.
    pub(super) fn saving_thread(&self, grant: &McpGrant, path: &str) -> Option<ThreadId> {
        let outside = grant.client.is_some();
        let memory = is_memory_path(path)
            || (path == "code.run" && self.memory_threads.contains(&grant.thread_id));
        let screen = path == "screen.run";
        (!outside && !memory && !screen).then(|| grant.thread_id.clone())
    }

    /// Writes the whole answer (indented JSON, or a plain text as it is) without secrets.
    pub(super) async fn save_output(
        &self,
        thread: ThreadId,
        path: &str,
        value: Value,
        frame: Option<Frame>,
    ) -> Option<SavedOutput> {
        let host = Arc::clone(&self.host);
        let path = path.to_owned();
        let untrusted = frame.is_some();
        // Redaction and the write take a while for megabytes of output.
        let written = tokio::task::spawn_blocking(move || {
            let mut value = value;
            host.redact_untrusted_value(&mut value);
            goat2_secret_redaction::redact_json_credentials(&mut value);
            let (mut text, extension) = match value {
                Value::String(text) => (text, "txt"),
                other => (serde_json::to_string_pretty(&other).ok()?, "json"),
            };
            if let Some(Frame { call_id, tier }) = frame {
                let part = [UntrustedPart::Json(&text)];
                text = frame_untrusted_tool_output(&call_id, &path, &part, tier);
            }
            let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
            let name = format!("{}-{}.{extension}", path.replace('.', "-"), &digest[..16]);
            host.write_tool_output(&thread, &name, &text)
        })
        .await;
        let file = written.ok().flatten()?;
        Some(SavedOutput {
            path: file.display().to_string(),
            untrusted,
        })
    }
}
