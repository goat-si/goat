//! Tool output kept in a thread's scratch folder, for the agent to read what the cut answer left out
//! ([goat2_engine_api::output_cap]).

use std::path::PathBuf;

use goat2_engine_api::output_cap::{ToolOutputSink, write_spill};

use super::*;

impl Host {
    /// Writes `text` as the file `name` of the thread's tool output folder under the store's write gate.
    /// The caller removed secrets first: only file work runs while the thread's lock is held. Blocking.
    pub fn write_tool_output(&self, thread: &ThreadId, name: &str, text: &str) -> Option<PathBuf> {
        let mut written = None;
        let gate = self.store().with_thread_write_gate(thread, &mut |folder| {
            written = Some(write_spill(folder, name, text.as_bytes()));
        });
        let error = match (gate, written) {
            (Ok(()), Some(Ok(path))) => return Some(path),
            (_, Some(Err(error))) => error.to_string(),
            (Err(error), None) => error.to_string(),
            (_, _) => return None,
        };
        tracing::debug!(%thread, name, %error, "tool output not kept in a file");
        None
    }

    /// [Self::write_tool_output] for the engines, with every secret this host knows removed first.
    pub fn tool_output_sink(&self) -> ToolOutputSink {
        let host = self.downgrade();
        Arc::new(move |thread, name, text| {
            let host = host.upgrade()?;
            let text = crate::control::redact_host_text(&host, &text);
            host.write_tool_output(thread, name, &text)
        })
    }
}

#[cfg(test)]
#[path = "tool_output_files_tests.rs"]
mod tests;
