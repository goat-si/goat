//! Payload-free timing for one decoded WebSocket send_input. Times share one monotonic clock.
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::diagnostics::{HostDiagnostics, HostLogLevel};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct SendTrace(Arc<Trace>);

struct Trace {
    request_digest: String,
    started: Instant,
    stages: Mutex<Vec<(&'static str, u64)>>,
}

tokio::task_local! { pub(crate) static ACTIVE: SendTrace; }

impl SendTrace {
    pub(crate) fn new(id: String) -> Option<Self> {
        // IDs can be supplied by any authenticated caller, so never retain or log them as text.
        if id.is_empty() || id.encode_utf16().count() > 256 {
            return None;
        }
        Some(Self(Arc::new(Trace {
            request_digest: format!("{:x}", Sha256::digest(id.as_bytes())),
            started: Instant::now(),
            stages: Mutex::new(Vec::new()),
        })))
    }

    pub(crate) fn mark(&self, stage: &'static str) {
        let elapsed = self.0.started.elapsed().as_micros().min(u64::MAX as u128) as u64;
        self.0
            .stages
            .lock()
            .expect("send trace")
            .push((stage, elapsed));
    }

    pub(crate) fn finish(&self, diagnostics: Option<&HostDiagnostics>) {
        self.mark("command_done");
        if let Some(diagnostics) = diagnostics {
            let elapsed = self.0.started.elapsed();
            let level = if elapsed > std::time::Duration::from_millis(500) {
                HostLogLevel::Info
            } else {
                HostLogLevel::Debug
            };
            diagnostics.host_log().record(
                level,
                "send_path",
                "send_input timing",
                Some(serde_json::json!({
                    "requestDigest": &self.0.request_digest,
                    "elapsedUs": elapsed.as_micros().min(u64::MAX as u128) as u64,
                    "stages": *self.0.stages.lock().expect("send trace"),
                })),
            );
        }
    }
}

pub(crate) fn current() -> Option<SendTrace> {
    ACTIVE.try_with(Clone::clone).ok()
}
pub(crate) fn mark(stage: &'static str) {
    if let Some(trace) = current() {
        trace.mark(stage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn records_bounded_metadata_and_promotes_slow_commands() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "test".into()).unwrap();
        assert!(SendTrace::new(String::new()).is_none());
        let fast = SendTrace::new("abcdefgh-1-abc123".into()).unwrap();
        fast.mark("frame_decoded");
        fast.mark("mailbox_enqueue_attempt");
        fast.finish(Some(&diagnostics));
        let slow = SendTrace(Arc::new(Trace {
            request_digest: "digest".into(),
            started: Instant::now() - Duration::from_millis(600),
            stages: Mutex::new(Vec::new()),
        }));
        slow.mark("frame_decoded");
        slow.finish(Some(&diagnostics));
        let entries = diagnostics.host_log().recent(10, None, Some("send_path"));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].level, HostLogLevel::Debug);
        assert_eq!(entries[1].level, HostLogLevel::Info);
        let fields = entries[0].fields.as_ref().unwrap();
        assert_eq!(
            fields["requestDigest"],
            "af262c61a41e01197913c797f08e8140010b3403dde43fd26aaf579112c5d4b0"
        );
        assert!(
            !serde_json::to_string(&entries)
                .unwrap()
                .contains("abcdefgh-1-abc123")
        );
        assert_eq!(fields["stages"][0][0], "frame_decoded");
        assert_eq!(fields["stages"][1][0], "mailbox_enqueue_attempt");
        assert_eq!(fields["stages"][2][0], "command_done");
        assert_eq!(fields.as_object().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn explicit_scope_carries_one_trace_across_a_spawned_task() {
        let trace = SendTrace::new("abcdefgh-1-abc123".into()).unwrap();
        let actor_trace = trace.clone();
        let task = tokio::spawn(async move {
            ACTIVE
                .scope(actor_trace, async {
                    mark("mailbox_dequeue");
                })
                .await;
        });
        task.await.unwrap();
        assert_eq!(trace.0.stages.lock().unwrap()[0].0, "mailbox_dequeue");
        assert!(current().is_none());
    }
}
