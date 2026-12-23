//! Payload-free timing for one decoded WebSocket send_input. Times share one monotonic clock.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use crate::diagnostics::{HostDiagnostics, HostLogLevel};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct SendTrace(Arc<Trace>);

struct Trace {
    request_digest: String,
    started: Instant,
    stages: Mutex<Vec<(&'static str, u64)>>,
    lock_holder: Mutex<Option<&'static str>>,
    slow_lock_holder: Mutex<Option<(&'static str, u64)>>,
    queued_reason: Mutex<Option<&'static str>>,
}

tokio::task_local! { pub static ACTIVE: SendTrace; }

impl SendTrace {
    pub fn new(id: String) -> Option<Self> {
        // IDs can be supplied by any authenticated caller, so never retain or log them as text.
        if id.is_empty() || id.encode_utf16().count() > 256 {
            return None;
        }
        Some(Self(Arc::new(Trace {
            request_digest: format!("{:x}", Sha256::digest(id.as_bytes())),
            started: Instant::now(),
            stages: Mutex::new(Vec::new()),
            lock_holder: Mutex::new(None),
            slow_lock_holder: Mutex::new(None),
            queued_reason: Mutex::new(None),
        })))
    }

    pub fn mark(&self, stage: &'static str) {
        let elapsed = self.0.started.elapsed().as_micros().min(u64::MAX as u128) as u64;
        self.0
            .stages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((stage, elapsed));
    }

    fn finish(
        &self,
        diagnostics: Option<&HostDiagnostics>,
        error: Option<&goat2_contracts::CommandError>,
    ) {
        if error.is_some() {
            self.mark("command_rejected");
        }
        self.mark("command_done");
        if let Some(diagnostics) = diagnostics {
            let elapsed = self.0.started.elapsed();
            let level = if elapsed > std::time::Duration::from_millis(500) {
                HostLogLevel::Info
            } else {
                HostLogLevel::Debug
            };
            let mut fields = serde_json::json!({
                "requestDigest": &self.0.request_digest,
                "elapsedUs": elapsed.as_micros().min(u64::MAX as u128) as u64,
                "stages": *self.0.stages.lock().unwrap_or_else(PoisonError::into_inner),
                "commandLockHolderAtWait": *self.0.lock_holder.lock().unwrap_or_else(PoisonError::into_inner),
                "commandLockHolderAt500ms": *self.0.slow_lock_holder.lock().unwrap_or_else(PoisonError::into_inner),
            });
            if let Some(reason) = *self
                .0
                .queued_reason
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
            {
                fields["queuedReason"] = reason.into();
            }
            if let Some(error) = error {
                fields["rejectCode"] = serde_json::json!(error.code);
                // Peers may return free-form reasons. Keep only known send failures.
                fields["rejectReason"] = match error.reason.as_str() {
                    "brain_fenced"
                    | "not_available"
                    | "unknown_outcome"
                    | "not_allowed"
                    | "not_queued"
                    | "steer_refused"
                    | "invalid_request"
                    | "invalid_params"
                    | "payload_too_large"
                    | "idempotency_conflict"
                    | "thread_not_found"
                    | "bot_not_found"
                    | "thread_running"
                    | "resend_held"
                    | "internal"
                    | "attachment_not_uploaded"
                    | "model_unavailable"
                    | "provider_not_found"
                    | "driver_unavailable"
                    | "runtime_mode_escalation_denied"
                    | "capability_denied"
                    | "workspace_not_responding" => error.reason.as_str(),
                    _ => "unknown",
                }
                .into();
            }
            diagnostics
                .host_log()
                .record(level, "send_path", "send_input timing", Some(fields));
        }
    }
}

pub fn finish_command(diagnostics: Option<&HostDiagnostics>, reply: &goat2_host_api::CommandReply) {
    if let Some(trace) = current() {
        trace.finish(diagnostics, reply.as_ref().err());
    }
}

pub fn lock_holder_at_wait(holder: Option<&'static str>) {
    if let Some(trace) = current() {
        *trace
            .0
            .lock_holder
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = holder;
    }
}

pub fn slow_lock_holder(holder: Option<(&'static str, u64)>) {
    if let Some(trace) = current() {
        *trace
            .0
            .slow_lock_holder
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = holder;
    }
}

/// The first known reason wins; unrecognized labels never enter the log.
pub fn queued(reason: &'static str) {
    if matches!(
        reason,
        "not_person_source"
            | "collect"
            | "held"
            | "fork_hold"
            | "fenced"
            | "collect_window"
            | "disk_retry"
            | "resend_held"
            | "usage_limit_retry"
            | "usage_limit_open"
            | "preparation_failed"
            | "older_queued"
            | "run_active"
            | "scheduler_full"
            | "start_slot_busy"
            | "permit_not_admitted"
            | "starting"
            | "permit_wait"
            | "workspace_restore"
    ) && let Some(trace) = current()
    {
        trace
            .0
            .queued_reason
            .lock()
            .unwrap_or_else(|_| panic!("send trace queued reason"))
            .get_or_insert(reason);
    }
}

pub fn current() -> Option<SendTrace> {
    ACTIVE.try_with(Clone::clone).ok()
}
pub fn mark(stage: &'static str) {
    if let Some(trace) = current() {
        trace.mark(stage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn queued_reason_is_allowlisted_and_first_known_reason_wins() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "test".into()).unwrap();
        let trace = SendTrace::new("request".into()).unwrap();
        ACTIVE
            .scope(trace.clone(), async {
                queued("private payload");
                queued("held");
                queued("run_active");
            })
            .await;
        trace.finish(Some(&diagnostics), None);
        let entries = diagnostics.host_log().recent(1, None, Some("send_path"));
        let fields = entries[0].fields.as_ref().unwrap();
        assert_eq!(fields["queuedReason"], "held");
        assert!(!fields.to_string().contains("private payload"));
    }

    #[test]
    fn records_bounded_metadata_and_promotes_slow_commands() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "test".into()).unwrap();
        assert!(SendTrace::new(String::new()).is_none());
        let fast = SendTrace::new("abcdefgh-1-abc123".into()).unwrap();
        fast.mark("frame_decoded");
        fast.mark("mailbox_enqueue_attempt");
        fast.finish(Some(&diagnostics), None);
        let slow = SendTrace(Arc::new(Trace {
            request_digest: "digest".into(),
            started: Instant::now() - Duration::from_millis(600),
            stages: Mutex::new(Vec::new()),
            lock_holder: Mutex::new(None),
            slow_lock_holder: Mutex::new(None),
            queued_reason: Mutex::new(None),
        }));
        slow.mark("frame_decoded");
        slow.finish(Some(&diagnostics), None);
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
        assert_eq!(fields.as_object().unwrap().len(), 5);
    }

    #[test]
    fn rejected_trace_records_sanitized_reason() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "test".into()).unwrap();
        let trace = SendTrace::new("request".into()).unwrap();
        let error =
            goat2_host_api::command_error(goat2_host_api::Reason::BrainFenced, "private reason");
        trace.finish(Some(&diagnostics), Some(&error));
        let entries = diagnostics.host_log().recent(1, None, Some("send_path"));
        let fields = entries[0].fields.as_ref().unwrap();
        assert_eq!(fields["rejectCode"], "failed_precondition");
        assert_eq!(fields["rejectReason"], "brain_fenced");
        assert_eq!(fields["stages"][0][0], "command_rejected");
    }

    #[test]
    fn command_rejection_uses_wire_code_and_never_logs_message() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "test".into()).unwrap();
        let trace = SendTrace::new("request".into()).unwrap();
        let error = goat2_contracts::CommandError {
            code: goat2_contracts::AgentSurfaceErrorCode::UnknownOutcome,
            reason: "private_key_123".into(),
            message: "private-message".into(),
            retryable: false,
            details: None,
        };
        trace.finish(Some(&diagnostics), Some(&error));
        let entries = diagnostics.host_log().recent(1, None, Some("send_path"));
        let fields = entries[0].fields.as_ref().unwrap();
        assert_eq!(fields["rejectCode"], "unknown_outcome");
        assert_eq!(fields["rejectReason"], "unknown");
        assert!(!fields.to_string().contains("private_key_123"));
        assert!(!fields.to_string().contains("private-message"));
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

    #[tokio::test]
    async fn records_only_the_observed_static_holder_label() {
        let dir = tempfile::tempdir().unwrap();
        let diagnostics = HostDiagnostics::open(dir.path().to_path_buf(), "test".into()).unwrap();
        let trace = SendTrace::new("private-request-id".into()).unwrap();
        ACTIVE
            .scope(trace.clone(), async {
                lock_holder_at_wait(Some("StopThread"));
                slow_lock_holder(Some(("StopThread", 650)));
            })
            .await;
        trace.finish(Some(&diagnostics), None);
        let entries = diagnostics.host_log().recent(1, None, Some("send_path"));
        let fields = entries[0].fields.as_ref().unwrap();
        assert_eq!(fields["commandLockHolderAtWait"], "StopThread");
        assert_eq!(fields["commandLockHolderAt500ms"][0], "StopThread");
        assert_eq!(fields["commandLockHolderAt500ms"][1], 650);
        assert!(
            !serde_json::to_string(fields)
                .unwrap()
                .contains("private-request-id")
        );
    }
}
