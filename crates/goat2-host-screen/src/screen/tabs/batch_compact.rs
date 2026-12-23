//! Deterministic compaction, RAII site-note delivery rollback, and PII-free summary helpers
//! for `tab_batch` results and `Effect::Unknown` error frames.

use serde_json::{Map, Value, json};

use super::super::{CallDelivery, TabCallCtx, json_byte_len, possibly_landed, refused};
use super::{BROWSER_BATCH_MAX_STEPS, BatchEffect, parse_allowed_step_method};

/// Strictly PII-free summary attached to `Effect::Unknown` errors (only step index, closed
/// method name, verdict, effect, and refusal code — never page text, labels, or URLs).
pub(super) fn build_pii_free_batch_summary(
    halted_at: usize,
    total_steps: usize,
    receipts: &[Value],
) -> Value {
    let sanitized_steps: Vec<Value> = receipts
        .iter()
        .take(BROWSER_BATCH_MAX_STEPS)
        .map(|step| {
            let step_index = step.get("stepIndex").and_then(Value::as_u64).unwrap_or(0);
            let method = step
                .get("method")
                .and_then(Value::as_str)
                .filter(|m| parse_allowed_step_method(m).is_some())
                .unwrap_or("unknown");
            let verdict = match step.get("verdict").and_then(Value::as_str) {
                Some("confirmed") => "confirmed",
                Some("delivered") => "delivered",
                Some("suspected_noop") => "suspected_noop",
                Some("refused") => "refused",
                _ => "unverifiable",
            };
            let effect = match step.get("effect").and_then(Value::as_str) {
                Some("not_sent") => "not_sent",
                Some("started") => "started",
                _ => "unknown",
            };
            let mut obj = Map::new();
            obj.insert("stepIndex".into(), json!(step_index));
            obj.insert("method".into(), json!(method));
            obj.insert("verdict".into(), json!(verdict));
            obj.insert("effect".into(), json!(effect));
            if let Some(code) = step.get("code").and_then(Value::as_str)
                && code.len() <= 64
                && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                obj.insert("code".into(), json!(code));
            }
            Value::Object(obj)
        })
        .collect();
    json!({
        "halted": true,
        "haltedAtStep": halted_at,
        "completedSteps": halted_at,
        "totalSteps": total_steps,
        "effect": "unknown",
        "steps": sanitized_steps,
    })
}

/// RAII guard for per-step reserved `SiteNotesStore` origins inside a batch.
/// Dropping mid-batch (cancellation or emergency stop) automatically releases every
/// undelivered origin so future visits still receive the site's note.
pub(super) struct BatchSiteNotesGuard<'a> {
    store: Option<&'a super::super::super::site_notes::SiteNotesStore>,
    thread: &'a str,
    origins: Vec<(usize, String)>,
}

impl<'a> BatchSiteNotesGuard<'a> {
    pub(super) fn new(ctx: &TabCallCtx<'a>) -> Self {
        Self {
            store: ctx.site_notes,
            thread: ctx.thread,
            origins: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, step_idx: usize, origin: String) {
        self.origins.push((step_idx, origin));
    }

    pub(super) fn release_step(&mut self, step_idx: usize) {
        if let Some(store) = self.store {
            let thread = self.thread;
            self.origins.retain(|(idx, origin)| {
                if *idx == step_idx {
                    store.release_delivery(thread, origin);
                    false
                } else {
                    true
                }
            });
        } else {
            self.origins.retain(|(idx, _)| *idx != step_idx);
        }
    }

    pub(super) fn release_all(&mut self) {
        if let Some(store) = self.store {
            for (_, origin) in self.origins.drain(..) {
                store.release_delivery(self.thread, &origin);
            }
        } else {
            self.origins.clear();
        }
    }

    pub(super) fn commit_into(&mut self, delivery: &mut CallDelivery<'_>) {
        delivery
            .delivered_site_note_origins
            .extend(self.origins.drain(..).map(|(_, origin)| origin));
    }
}

impl Drop for BatchSiteNotesGuard<'_> {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Deterministically compacts a batch result payload to fit within `max_bytes`, releasing any
/// stripped advisory `siteNote` reservations and preserving the latest `observe` value intact.
pub(super) fn compact_batch_payload(
    payload: &mut Value,
    reserved_origins: &mut BatchSiteNotesGuard<'_>,
    max_bytes: usize,
) {
    let fits = |val: &Value| json_byte_len(&json!({"v": val})) <= max_bytes;
    if fits(payload) {
        return;
    }

    // Pass 1: strip advisory `siteNote` and `authWall` from step values, rolling back stripped site notes.
    if let Some(steps) = payload.get_mut("steps").and_then(Value::as_array_mut) {
        for (i, step) in steps.iter_mut().enumerate() {
            if let Some(val_obj) = step.get_mut("value").and_then(Value::as_object_mut) {
                if val_obj.remove("siteNote").is_some() {
                    reserved_origins.release_step(i);
                }
                val_obj.remove("authWall");
            }
        }
    }
    if fits(payload) {
        return;
    }

    // Pass 2: compact earlier `observe` step values (keeping the latest `observe` intact).
    if let Some(steps) = payload.get_mut("steps").and_then(Value::as_array_mut) {
        let last_observe_idx = steps
            .iter()
            .enumerate()
            .rev()
            .find(|(_, s)| s.get("method").and_then(Value::as_str) == Some("observe"))
            .map(|(i, _)| i);
        for (i, step) in steps.iter_mut().enumerate() {
            if step.get("method").and_then(Value::as_str) == Some("observe")
                && Some(i) != last_observe_idx
                && let Some(val) = step.get("value")
            {
                let obs_id = val.get("observationId").cloned().unwrap_or(Value::Null);
                let truncated = val.get("truncated").cloned().unwrap_or(json!(false));
                let total_chars = val.get("totalChars").cloned().unwrap_or(json!(0));
                let omitted_nodes = val.get("omittedNodes").cloned().unwrap_or(json!(0));
                step["value"] = json!({
                    "observationId": obs_id,
                    "truncated": truncated,
                    "totalChars": total_chars,
                    "omittedNodes": omitted_nodes,
                    "compacted": true,
                });
            }
        }
    }
    if fits(payload) {
        return;
    }

    // Pass 3: compact verbose non-observe step payloads, then shrink latest observe if still over.
    if let Some(steps) = payload.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps.iter_mut() {
            let method = step.get("method").and_then(Value::as_str);
            // A settle step answers in a few numbers, and "ok" would hide that the page never settled.
            if method != Some("observe")
                && method != Some("dom_settle")
                && step.get("value").is_some()
            {
                step["value"] = json!({ "ok": true, "compacted": true });
            }
        }
    }
    if fits(payload) {
        return;
    }

    if let Some(steps) = payload.get_mut("steps").and_then(Value::as_array_mut) {
        for step in steps.iter_mut() {
            if step.get("method").and_then(Value::as_str) == Some("observe")
                && let Some(val) = step.get("value")
            {
                let obs_id = val.get("observationId").cloned().unwrap_or(Value::Null);
                let total_chars = val.get("totalChars").cloned().unwrap_or(json!(0));
                let omitted_nodes = val.get("omittedNodes").cloned().unwrap_or(json!(0));
                step["value"] = json!({
                    "observationId": obs_id,
                    "truncated": true,
                    "totalChars": total_chars,
                    "omittedNodes": omitted_nodes,
                    "compacted": true,
                });
            }
        }
    }
}

/// Compacts `payload` and enforces a hard `ctx.return_bytes` backstop so a small cell return limit
/// never sends an oversized reply frame or commits undelivered site notes.
pub(super) fn finalize_batch_result(
    ctx: &TabCallCtx<'_>,
    mut payload: Value,
    overall_effect: BatchEffect,
    reserved_origins: &mut BatchSiteNotesGuard<'_>,
    delivery: &mut CallDelivery<'_>,
) -> (Value, bool) {
    compact_batch_payload(&mut payload, reserved_origins, ctx.return_bytes);
    let result_val = json!({"v": payload});
    if json_byte_len(&result_val) > ctx.return_bytes {
        reserved_origins.release_all();
        return if overall_effect.may_have_landed() {
            (
                possibly_landed(
                    "reply_too_large",
                    "The browser batch reply exceeded the cell's return limit after compaction; earlier steps may have taken effect.",
                    "Raise returnBytes or split the batch, then observe() before retrying.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "reply_too_large",
                    "The browser batch reply exceeded the cell's return limit; nothing was sent.",
                    "Raise returnBytes or split the batch.",
                ),
                false,
            )
        };
    }
    reserved_origins.commit_into(delivery);
    (
        json!({"result": result_val}),
        overall_effect.may_have_landed(),
    )
}
