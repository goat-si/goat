//! A run GOAT keeps refusing stops being pushed on.
//!
//! A permission refusal is final: the same call gets the same answer, and no other tool gets round
//! it. After [LIMIT] of them in one run the host sends no nudge to do the owed work
//! ([super::check_promise]) and writes one line that says why. The line asks nobody to answer now,
//! since a routine or webhook run has nobody watching. It stands in for the "ask me again" line of
//! a run that answered nobody; else it is a watchdog notice that names the run and no `stall`,
//! which no other line does. (The log refuses a source goat2-contracts does not name, so a
//! `policy_stop` source has to start there.)
//!
//! The count is read from the run's own log lines when it ends. Nothing is kept, so the runs of one
//! routine never add up.

use goat2_contracts::{ItemCompleted, TurnItemStatus};
use serde_json::Value;

use super::*;
use crate::api::{ErrorCode, SurfaceError};

/// Refusals in one run that stop it.
const LIMIT: usize = 3;
/// Log lines read at a time, newest first, back to the run's start.
const PAGE: usize = 200;
/// A refusal is short; a longer answer is none.
const ANSWER_MAX_BYTES: usize = 64 * 1024;
/// Paths that also refuse for a passing reason (a folder the system blocks, access that changed
/// mid-call, projects that could not be read). A code cell's row does not say which it was, so
/// inside a cell they do not count.
const PASSING_REFUSAL_PATHS: [&str; 8] = [
    "thread.start",
    "thread.launch",
    "task.create",
    "attachment.deliver",
    "device.list",
    "device.open",
    "device.screenshot",
    "device.close",
];
/// How deep an engine may wrap a tool's answer.
const WRAPPERS_MAX: usize = 6;

/// A run that reached [LIMIT]. Taken by whoever writes its line, so there is only one.
#[derive(Debug)]
pub(super) struct PolicyStop;

impl PolicyStop {
    pub(super) fn of_run(host: &Host, thread: &ThreadId, run: &RunId) -> Option<Self> {
        let mut before = host.store().last_seq(thread)? + 1;
        let mut refusals = 0;
        loop {
            let (lines, older) = match host.store().read_page(thread, before, PAGE) {
                Ok(page) => page,
                Err(err) => {
                    tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %err, "run's refusals not read");
                    return None;
                }
            };
            for line in lines.iter().rev() {
                match &line.event {
                    LogEvent::RunStarted(started) if &started.run_id == run => return None,
                    LogEvent::ItemCompleted(done) if &done.run_id == run => {
                        refusals += refusals_in(host, thread, done);
                        if refusals >= LIMIT {
                            return Some(Self);
                        }
                    }
                    _ => {}
                }
            }
            before = lines.first().filter(|_| older)?.seq;
        }
    }

    /// What the line says.
    pub(super) fn text(&self, lang: ReceiptLang) -> String {
        lang.policy_stop().to_owned()
    }

    /// The line beside an answer the run did give, or for a run that owes none.
    pub(super) fn notice(self, host: &Host, thread: &ThreadId, run: &RunId) {
        let lang = held_results::person_lang(host, thread).unwrap_or_default();
        let event = LogEvent::UserNotified(UserNotified {
            work: None,
            stall: None,
            webhook: None,
            run_id: Some(run.clone()),
            kind: NotifyKind::Notice,
            text: self.text(lang),
            source: Some(NotificationSource::Watchdog),
        });
        if let Err(err) = host.append(thread, vec![event.clone()]) {
            tracing::warn!(target: "goat2_host_core::bot::guards", %thread, %run, %err, "policy stop not written; retrying");
            write_later(host, thread, run, event, |_, _, _| {});
        }
    }
}

/// GOAT's final refusals in one tool item: those of the calls inside a code cell, else its own.
fn refusals_in(host: &Host, thread: &ThreadId, done: &ItemCompleted) -> usize {
    let TurnItemBody::DynamicTool {
        output,
        output_meta,
        ..
    } = &done.item.body
    else {
        return 0;
    };
    let meta = output_meta.as_deref();
    let inner = meta
        .and_then(|m| m.inner_calls.as_ref())
        .map_or(0, |calls| {
            calls
                .iter()
                .filter(|c| {
                    c.error_code.as_deref() == Some("permission_denied")
                        && !PASSING_REFUSAL_PATHS.contains(&c.path.as_str())
                })
                .count()
        });
    if inner > 0 {
        return inner;
    }
    let failed =
        meta.and_then(|m| m.is_error) == Some(true) || done.item.status == TurnItemStatus::Failed;
    if !failed {
        return 0;
    }
    // The log line leaves the answer to the item's blob.
    let answer = output.clone().or_else(|| {
        let blob = done.blob.as_ref()?;
        let bytes = host
            .store()
            .read_blob_bounded(thread, blob, ANSWER_MAX_BYTES)
            .ok()?;
        serde_json::from_slice(&bytes).ok()
    });
    usize::from(answer.is_some_and(|answer| is_refusal(&answer, WRAPPERS_MAX)))
}

/// Whether a tool's answer, as an engine kept it (the object, its JSON text, content blocks or
/// Claude's "Error: ..." text), is GOAT's own final permission refusal.
fn is_refusal(answer: &Value, wrappers: usize) -> bool {
    let Some(wrappers) = wrappers.checked_sub(1) else {
        return false;
    };
    match answer {
        Value::String(text) => {
            let text = text.trim();
            let text = text.strip_prefix("Error:").unwrap_or(text).trim_start();
            serde_json::from_str::<Value>(text).is_ok_and(|inner| {
                // A bare JSON scalar is no answer of GOAT's.
                (inner.is_object() || inner.is_array()) && is_refusal(&inner, wrappers)
            })
        }
        Value::Array(blocks) => blocks.iter().any(|block| is_refusal(block, wrappers)),
        Value::Object(map) => {
            if map.get("status").and_then(Value::as_str) == Some("ok") {
                return false;
            }
            if let Some(error) = map.get("error") {
                return serde_json::from_value::<SurfaceError>(error.clone())
                    .is_ok_and(|e| e.code == ErrorCode::PermissionDenied && !e.retryable);
            }
            ["structuredContent", "content", "text", "output"]
                .iter()
                .filter_map(|key| map.get(*key))
                .any(|inner| is_refusal(inner, wrappers))
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "policy_stop_tests.rs"]
mod tests;
