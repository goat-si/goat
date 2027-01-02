//! [SlackChannelManager]: replies into the durable outbox and its flush under the lease.

// discipline-allow: suppression-reason split out of slack/mod.rs, it shares that module's imports and private items
#[allow(clippy::wildcard_imports)]
use std::collections::VecDeque;

use super::*;
use crate::slack_native::format::{DEFAULT_SLACK_CHUNK_CHARS, chunk_slack_message, continued};
use goat2_contracts::ReplyAddress;

impl SlackChannelManager {
    /// Fence-checked idempotent enqueue of an outbound Slack reply into the durable outbox ledger,
    /// one row per message of at most [DEFAULT_SLACK_CHUNK_CHARS] UTF-16 units (keys `<key>`, `<key>#1`, ...):
    /// each has its own delivery state, so a failure after the first never resends what landed.
    #[allow(clippy::too_many_arguments)] // reason: one call's fields, as its callers hold them (moved unchanged)
    pub fn enqueue_reply(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        idempotency_key: impl Into<String>,
        reply_address: ReplyAddress,
        text: impl Into<String>,
        now_ms: u64,
    ) -> Result<Vec<OutboxEnqueueOutcome>, SlackManagerError> {
        self.ensure_exists(connection_id)?;
        self.leases
            .verify_fence(connection_id, holder_machine_id, lease_seq, now_ms)?;
        let key = idempotency_key.into();
        let text = text.into();
        let mut outcomes = Vec::new();
        if text.is_empty() {
            return Ok(outcomes);
        }
        if let Err(hold) =
            crate::unified_runtime::check_channel_egress("slack", connection_id, &key, &text)
        {
            return Err(SlackManagerError::EgressSecretHeld(
                hold.confirmation_prompt,
            ));
        }
        let cut = |text: &str| VecDeque::from(chunk_slack_message(text, DEFAULT_SLACK_CHUNK_CHARS));
        let mut chunks = cut(&text);
        let mut held = String::new();
        while let Some(chunk) = chunks.pop_front() {
            let idempotency_key = match outcomes.len() {
                0 => key.clone(),
                index => format!("{key}#{index}"),
            };
            let outcome = self.outbox.enqueue(
                OutboxEnqueueRequest {
                    connection_id: connection_id.to_owned(),
                    idempotency_key,
                    lease_seq,
                    reply_address: reply_address.clone(),
                    text: chunk.clone(),
                    max_attempts: None,
                },
                now_ms,
            )?;
            held.push_str(&outcome.entry.text);
            // A row queued before an update may be cut elsewhere (plain slices of the text then): the rest starts
            // where it ends, so nothing is posted twice.
            if outcome.entry.text != chunk && text.starts_with(&held) {
                let rest = continued(&text, held.len());
                chunks = if rest.is_empty() {
                    VecDeque::new()
                } else {
                    cut(&rest)
                };
            }
            outcomes.push(outcome);
        }
        Ok(outcomes)
    }

    /// Claims and flushes up to `limit` due outbox entries using `deliver`, enforcing lease fencing
    /// before claiming and before each delivery call and redacting any recorded failure.
    pub fn flush_outbox<F>(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
        limit: usize,
        deliver: F,
    ) -> Result<Vec<SlackOutboxEntry>, SlackManagerError>
    where
        F: FnMut(&SlackOutboxEntry) -> SlackDeliveryResult,
    {
        self.flush_outbox_with_clock(
            connection_id,
            holder_machine_id,
            lease_seq,
            limit,
            || now_ms,
            deliver,
        )
    }

    /// Claims and flushes up to `limit` due outbox entries using `deliver`, querying `clock` for
    /// fresh timestamps before claiming, before each delivery call, and when persisting outcomes so
    /// lease expiry mid-batch is detected immediately.
    pub fn flush_outbox_with_clock<C, F>(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        limit: usize,
        mut clock: C,
        mut deliver: F,
    ) -> Result<Vec<SlackOutboxEntry>, SlackManagerError>
    where
        C: FnMut() -> u64,
        F: FnMut(&SlackOutboxEntry) -> SlackDeliveryResult,
    {
        self.ensure_exists(connection_id)?;
        let secrets = self.connection_secret_values(connection_id);
        let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let mut results = Vec::new();
        let mut last_now: Option<u64> = None;

        // One row is claimed right before it is sent: a stop (lease loss, error, crash) between
        // sends leaves the rows not yet sent pending, and only the row in the sender's hands can
        // become ambiguous.
        for _ in 0..limit {
            let claim_now = clock();
            last_now = Some(claim_now);
            self.leases
                .verify_fence(connection_id, holder_machine_id, lease_seq, claim_now)?;
            let Some(entry) = self
                .outbox
                .claim_due(connection_id, lease_seq, claim_now, 1)?
                .pop()
            else {
                break;
            };
            // The fence was checked with a fresh timestamp just before this claim, so a lease
            // that expired during an earlier send stops the batch before this row is taken.
            let delivery = match crate::unified_runtime::check_channel_egress(
                "slack",
                connection_id,
                &entry.idempotency_key,
                &entry.text,
            ) {
                Ok(()) => deliver(&entry),
                Err(hold) => SlackDeliveryResult::PermanentError {
                    code: hold.code.to_owned(),
                    message: hold.confirmation_prompt,
                },
            };
            let outcome_now = clock();
            last_now = Some(outcome_now);
            let updated = match delivery {
                SlackDeliveryResult::Delivered { slack_message_ts } => self.outbox.mark_delivered(
                    &entry.outbox_id,
                    lease_seq,
                    &slack_message_ts,
                    outcome_now,
                )?,
                SlackDeliveryResult::RetryableError {
                    message,
                    retry_after_ms,
                } => {
                    // Preserve an explicit human approval across transient rate-limit / network retries.
                    if goat2_host_secrets::has_outbound_secret(entry.text.as_bytes()) {
                        goat2_host_secrets::grant_approved_egress_once(
                            "slack",
                            &format!("{connection_id}/{}", entry.idempotency_key),
                            entry.text.as_bytes(),
                        );
                    }
                    let updated = self.outbox.mark_retryable_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        retry_after_ms,
                        &secret_refs,
                        outcome_now,
                    )?;
                    self.record_delivery_error(
                        connection_id,
                        "retryable_delivery_error",
                        &secret_refs,
                        Some(entry.reply_address.channel_id.clone()),
                        outcome_now,
                    );
                    updated
                }
                SlackDeliveryResult::Ambiguous { message } => {
                    let updated = self.outbox.mark_ambiguous(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secret_refs,
                        outcome_now,
                    )?;
                    self.record_delivery_error(
                        connection_id,
                        "ambiguous",
                        &secret_refs,
                        Some(entry.reply_address.channel_id.clone()),
                        outcome_now,
                    );
                    updated
                }
                SlackDeliveryResult::PermanentError { code, message } => {
                    let updated = self.outbox.mark_permanent_failure(
                        &entry.outbox_id,
                        lease_seq,
                        &message,
                        &secret_refs,
                        outcome_now,
                    )?;
                    self.record_delivery_error(
                        connection_id,
                        &code,
                        &secret_refs,
                        Some(entry.reply_address.channel_id.clone()),
                        outcome_now,
                    );
                    updated
                }
            };
            results.push(updated);
        }
        if let Some(now_ms) = last_now {
            self.maybe_prune_periodic(now_ms);
        }
        Ok(results)
    }
}
