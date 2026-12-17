//! Relay delivery for sleep ingress v2: the relay wire types and signed messages, batch
//! acceptance with per-digest leases, and the single-use ACK ticket (Go
//! `pen/mobile/sleep_ingress.go` `PullFromRelay` and `pen/mobile/sleep_ingress_ack.go`).

use super::*;

/// Who a relay delivery was leased to: an ACK must come from the same binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayBinding {
    /// The relay base URL (already validated by the HTTP layer).
    pub base: String,
    pub account: String,
    pub device: String,
    /// The phone identity's Ed25519 key, base64url.
    pub identity: String,
}

/// One envelope of a relay pull response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayEnvelope {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub envelope: String,
    #[serde(rename = "receivedAtMs", default)]
    pub received_at_ms: i64,
}

/// A relay pull response (`GET /v1/sleep-ingress/{deviceId}`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PullResponse {
    #[serde(default, deserialize_with = "super::super::objects_max_256")]
    pub envelopes: Vec<RelayEnvelope>,
    #[serde(rename = "nextCursor", default)]
    pub next_cursor: String,
    #[serde(rename = "hasMore", default)]
    pub has_more: bool,
}

/// A delivered relay item.
#[derive(Debug)]
pub struct RelayItem {
    pub id: String,
    pub payload: Zeroizing<Vec<u8>>,
    pub sender: VerifiedSender,
    /// SHA-256 of the raw envelope, base64url: the stable id to apply by and to ACK with.
    pub digest: String,
}

/// The outcome of [SleepIngressQueue::accept_relay_batch].
#[derive(Debug, Default)]
pub struct RelayBatch {
    pub items: Vec<RelayItem>,
    pub rejected_ids: Vec<String>,
    pub rejected: usize,
    /// Items skipped because a live or in-flight lease already holds them.
    pub leased: usize,
    pub last_error: Option<String>,
    /// This delivery's id: [SleepIngressQueue::release_delivery] releases exactly the leases it made.
    pub delivery: u64,
}

#[derive(Debug, Clone)]
pub(super) struct Lease {
    binding: RelayBinding,
    relay_id: String,
    until_ms: i64,
    acking: Option<u64>,
    delivery: u64,
}

fn canonical(op: &str, fields: &[&str]) -> Vec<u8> {
    let mut out = format!("pen-sleep-ingress/1 {op}").into_bytes();
    for f in fields {
        out.push(0);
        out.extend_from_slice(f.as_bytes());
    }
    out
}

/// The bytes the phone signs for `POST /v1/sleep-ingress/{deviceId}` (Go `SleepIngressPostMessage`).
pub fn post_message(
    device_id: &str,
    account_id: &str,
    envelope_sha256_b64: &str,
    ts_ms: i64,
) -> Vec<u8> {
    canonical(
        "post",
        &[
            device_id,
            account_id,
            envelope_sha256_b64,
            &ts_ms.to_string(),
        ],
    )
}

/// The bytes the phone signs for `GET /v1/sleep-ingress/{deviceId}` (Go `SleepIngressPullMessage`).
pub fn pull_message(
    device_id: &str,
    account_id: &str,
    cursor: &str,
    limit: usize,
    ts_ms: i64,
) -> Vec<u8> {
    canonical(
        "pull",
        &[
            device_id,
            account_id,
            cursor,
            &limit.to_string(),
            &ts_ms.to_string(),
        ],
    )
}

/// The bytes the phone signs for `POST /v1/sleep-ingress/{deviceId}/ack` (Go `SleepIngressAckMessage`).
pub fn ack_message(device_id: &str, account_id: &str, ack_ids_csv: &str, ts_ms: i64) -> Vec<u8> {
    canonical(
        "ack",
        &[device_id, account_id, ack_ids_csv, &ts_ms.to_string()],
    )
}

/// A relay envelope id: 1..=128 of `[A-Za-z0-9_.:-]`, never containing `..`.
pub fn valid_envelope_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ENVELOPE_ID_LEN
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

/// A relay cursor: at most 256 printable ASCII characters without spaces.
pub fn valid_cursor(cursor: &str) -> bool {
    cursor.len() <= MAX_CURSOR_LEN && cursor.bytes().all(|c| (0x21..=0x7e).contains(&c))
}

/// Splits an ACK list: trimmed, valid ids, duplicates dropped, at most 256 entries.
pub fn parse_ack_ids(csv: &str) -> Result<Vec<String>> {
    if csv.trim().is_empty() {
        return Err(SleepError::Argument(
            "at least one envelope id is required to ack",
        ));
    }
    let parts: Vec<&str> = csv.split(',').collect();
    if parts.len() > HARD_QUEUE_MAX_DEPTH {
        return Err(SleepError::Argument("ack batch exceeds 256 ids"));
    }
    let mut seen = HashSet::with_capacity(parts.len());
    let mut ids = Vec::with_capacity(parts.len());
    for part in parts {
        let id = part.trim();
        if !valid_envelope_id(id) {
            return Err(SleepError::Argument("invalid sleep envelope id"));
        }
        if seen.insert(id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

/// Parses a relay pull response body: at most 4 MiB, exact member names, no trailing data, at most
/// `limit` envelopes.
pub fn parse_pull_response(body: &[u8], limit: usize) -> Result<PullResponse> {
    if body.len() > MAX_RELAY_RESPONSE_BYTES {
        return Err(SleepError::Invalid("relay response exceeds its size bound"));
    }
    let parsed: PullResponse = serde_json::from_slice::<super::super::MapOnly<PullResponse>>(body)
        .map(|m| m.0)
        .map_err(|_| SleepError::Invalid("malformed relay pull response"))?;
    if parsed.envelopes.len() > limit {
        return Err(SleepError::Invalid(
            "relay returned more envelopes than requested",
        ));
    }
    Ok(parsed)
}

impl Inner {
    /// Clears acking on this ticket's leases and expires them (redeliverable at once).
    fn roll_back(&mut self, ticket: u64, digests: &[[u8; 32]]) {
        for d in digests {
            if let Some(lease) = self.leases.get_mut(d)
                && lease.acking == Some(ticket)
            {
                lease.acking = None;
                lease.until_ms = i64::MIN;
            }
        }
        if self.ack_in_flight == Some(ticket) {
            self.ack_in_flight = None;
        }
    }
}

impl SleepIngressQueue {
    /// The batch size to request from the relay for a caller's `limit` (0 or too large = the queue
    /// depth, never above 256).
    pub fn effective_pull_limit(&self, limit: usize) -> usize {
        let depth = self.lock().max_depth;
        if limit == 0 || limit > depth {
            depth
        } else {
            limit
        }
        .min(HARD_QUEUE_MAX_DEPTH)
    }

    /// Whether a relay pull may run: the queue is live and at least one sender is pinned (Go refuses a pull before any
    /// request otherwise). Read-only.
    pub fn check_relay_ready(&self) -> Result<()> {
        let inner = self.lock();
        inner.active()?;
        if inner.pins.is_empty() {
            return Err(SleepError::AuthNotConfigured);
        }
        Ok(())
    }

    /// Verifies, opens and leases a relay batch for `binding`. Refuses to run unless a sender is
    /// pinned. Per item: a bad id, a duplicate id, an oversized or undecodable envelope, a consumed
    /// digest (replay), a lease of another binding and an envelope that fails to open are rejected;
    /// an item under a live or in-flight lease is skipped; anything else is delivered and leased
    /// until `now_ms` + the lease duration (an expired lease of the same binding is renewed).
    pub fn accept_relay_batch(
        &self,
        binding: &RelayBinding,
        envelopes: &[RelayEnvelope],
        now_ms: i64,
    ) -> Result<RelayBatch> {
        if binding.base.is_empty()
            || binding.account.is_empty()
            || binding.device.is_empty()
            || binding.identity.is_empty()
        {
            return Err(SleepError::Argument("relay binding"));
        }
        if envelopes.len() > HARD_QUEUE_MAX_DEPTH {
            return Err(SleepError::Invalid("relay batch exceeds 256 envelopes"));
        }
        let mut inner = self.lock();
        inner.active()?;
        if inner.pins.is_empty() {
            return Err(SleepError::AuthNotConfigured);
        }
        let max_encoded = b64url_len(SIGNED_OVERHEAD + inner.max_payload);
        let lease_ms = if inner.lease_ms == 0 {
            DEFAULT_LEASE_MS
        } else {
            inner.lease_ms
        };
        let delivery = inner.next_delivery;
        inner.next_delivery = inner.next_delivery.wrapping_add(1);
        let mut out = RelayBatch {
            delivery,
            ..RelayBatch::default()
        };
        let mut seen_ids = HashSet::with_capacity(envelopes.len());
        let reject = |out: &mut RelayBatch, id: Option<&str>, err: String| {
            out.rejected += 1;
            if let Some(id) = id {
                out.rejected_ids.push(id.to_owned());
            }
            out.last_error = Some(err);
        };
        for wire in envelopes {
            if !valid_envelope_id(&wire.id) {
                reject(&mut out, None, "invalid relay envelope id".into());
                continue;
            }
            if !seen_ids.insert(wire.id.as_str()) {
                reject(
                    &mut out,
                    Some(&wire.id),
                    "duplicate relay envelope id".into(),
                );
                continue;
            }
            if wire.envelope.is_empty() || wire.envelope.len() > max_encoded {
                reject(
                    &mut out,
                    Some(&wire.id),
                    SleepError::Invalid("encoded envelope size out of bounds").to_string(),
                );
                continue;
            }
            let Ok(raw) = URL_SAFE_NO_PAD
                .decode(wire.envelope.as_bytes())
                .map(Zeroizing::new)
            else {
                reject(
                    &mut out,
                    Some(&wire.id),
                    SleepError::Invalid("invalid base64url encoding").to_string(),
                );
                continue;
            };
            let digest = envelope_digest(&raw);
            inner.prune_consumed(now_ms);
            if inner.consumed.contains_key(&digest) {
                reject(&mut out, Some(&wire.id), SleepError::Replay.to_string());
                continue;
            }
            if let Some(lease) = inner.leases.get(&digest) {
                if lease.binding != *binding {
                    reject(
                        &mut out,
                        Some(&wire.id),
                        SleepError::LeaseConflict.to_string(),
                    );
                    continue;
                }
                if lease.acking.is_some() || now_ms < lease.until_ms {
                    out.leased += 1;
                    continue;
                }
            }
            if inner.leases.len() >= MAX_SEEN_DIGESTS {
                inner
                    .leases
                    .retain(|_, l| l.acking.is_some() || now_ms < l.until_ms);
            }
            if inner.leases.len() >= MAX_SEEN_DIGESTS && !inner.leases.contains_key(&digest) {
                reject(&mut out, Some(&wire.id), SleepError::LeaseLimit.to_string());
                continue;
            }
            match inner.open(&raw) {
                Ok(opened) => {
                    let Some(sender) = opened.sender else {
                        reject(
                            &mut out,
                            Some(&wire.id),
                            SleepError::Untrusted("unsigned v1 envelope rejected").to_string(),
                        );
                        continue;
                    };
                    inner.leases.insert(
                        digest,
                        Lease {
                            binding: binding.clone(),
                            relay_id: wire.id.clone(),
                            until_ms: now_ms.saturating_add(lease_ms),
                            acking: None,
                            delivery,
                        },
                    );
                    out.items.push(RelayItem {
                        id: wire.id.clone(),
                        payload: opened.payload,
                        sender,
                        digest: b64url(&digest),
                    });
                }
                Err(e) => reject(&mut out, Some(&wire.id), e.to_string()),
            }
        }
        Ok(out)
    }

    /// Starts acknowledging delivered digests (comma-separated, base64url) for `binding`. The whole
    /// batch is checked before anything changes: an unknown lease, a lease of another binding or a
    /// lease that ran out (`now_ms >= until`) refuses it. Consumed digests are skipped; `None` when
    /// nothing is left. One ticket at a time per queue.
    pub fn begin_ack(
        &self,
        binding: &RelayBinding,
        digest_csv: &str,
        now_ms: i64,
    ) -> Result<Option<AckTicket>> {
        let ids = parse_ack_ids(digest_csv)?;
        let mut digests = Vec::with_capacity(ids.len());
        for id in &ids {
            digests.push(
                decode_digest(id).ok_or(SleepError::Argument("invalid sleep ingress digest"))?,
            );
        }
        let mut inner = self.lock();
        inner.active()?;
        if inner.ack_in_flight.is_some() {
            return Err(SleepError::AckInFlight);
        }
        let mut pending = Vec::with_capacity(digests.len());
        let mut relay_ids = Vec::with_capacity(digests.len());
        for d in digests {
            if inner.consumed.contains_key(&d) || pending.contains(&d) {
                continue;
            }
            let lease = inner.leases.get(&d).ok_or(SleepError::LeaseUnknown)?;
            if lease.binding != *binding {
                return Err(SleepError::LeaseConflict);
            }
            if lease.acking.is_some() {
                return Err(SleepError::AckInFlight);
            }
            if now_ms >= lease.until_ms {
                return Err(SleepError::LeaseExpired);
            }
            relay_ids.push(lease.relay_id.clone());
            pending.push(d);
        }
        if pending.is_empty() {
            return Ok(None);
        }
        let id = inner.next_ticket;
        inner.next_ticket = inner.next_ticket.wrapping_add(1);
        for d in &pending {
            if let Some(lease) = inner.leases.get_mut(d) {
                lease.acking = Some(id);
            }
        }
        inner.ack_in_flight = Some(id);
        Ok(Some(AckTicket {
            inner: Arc::clone(&self.inner),
            id,
            digests: pending,
            relay_ids,
            done: false,
        }))
    }

    /// Makes a delivered, unacknowledged digest redeliverable at once.
    pub fn release_lease(&self, digest_b64: &str) -> Result<()> {
        let digest = decode_digest(digest_b64)
            .ok_or(SleepError::Argument("invalid sleep ingress digest"))?;
        let mut inner = self.lock();
        inner.active()?;
        match inner.leases.get_mut(&digest) {
            Some(lease) if lease.acking.is_none() => {
                lease.until_ms = i64::MIN;
                Ok(())
            }
            _ => Err(SleepError::LeaseUnavailable),
        }
    }

    /// Makes every unacknowledged lease of one delivery redeliverable at once (undoes a pull whose result was retired).
    /// A digest leased again by a later delivery, or under acknowledgement, is left alone. Returns how many leases it
    /// released.
    pub fn release_delivery(&self, delivery: u64) -> Result<usize> {
        let mut inner = self.lock();
        inner.active()?;
        let mut released = 0;
        for lease in inner.leases.values_mut() {
            if lease.delivery == delivery && lease.acking.is_none() && lease.until_ms != i64::MIN {
                lease.until_ms = i64::MIN;
                released += 1;
            }
        }
        Ok(released)
    }
}

/// An acknowledgement in flight: send [Self::relay_ids_csv] to the relay's ACK endpoint, then call
/// [Self::finish]. Dropping it unfinished (a cancelled future, an early return) rolls the leases
/// back exactly like `finish(false)`.
#[must_use = "finish the ticket after the relay answers; dropping it rolls the ACK back"]
pub struct AckTicket {
    inner: Arc<Mutex<Inner>>,
    id: u64,
    digests: Vec<[u8; 32]>,
    relay_ids: Vec<String>,
    done: bool,
}

impl std::fmt::Debug for AckTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AckTicket")
            .field("relay_ids", &self.relay_ids)
            .finish_non_exhaustive()
    }
}

impl AckTicket {
    /// The relay envelope ids to acknowledge, in batch order.
    pub fn relay_ids(&self) -> &[String] {
        &self.relay_ids
    }

    /// The relay ids joined with commas: the list the ACK request signs (see [ack_message]).
    pub fn relay_ids_csv(&self) -> String {
        self.relay_ids.join(",")
    }

    /// The digests this ticket covers, base64url.
    pub fn digests(&self) -> Vec<String> {
        self.digests.iter().map(|d| b64url(d)).collect()
    }

    /// Completes the ACK. `delivered`: the relay accepted it, so the digests are recorded as
    /// consumed at `now_ms` (even if the lease ran out meanwhile) and their leases dropped.
    /// Otherwise the leases are expired so the next pull delivers them again. After the queue
    /// stopped this changes nothing and returns [SleepError::Stopped].
    pub fn finish(mut self, delivered: bool, now_ms: i64) -> Result<()> {
        self.done = true;
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.active()?;
        if !delivered {
            inner.roll_back(self.id, &self.digests);
            return Ok(());
        }
        for d in &self.digests {
            if inner
                .leases
                .get(d)
                .is_some_and(|l| l.acking == Some(self.id))
            {
                inner.leases.remove(d);
                inner.record_consumed(*d, now_ms);
            }
        }
        if inner.ack_in_flight == Some(self.id) {
            inner.ack_in_flight = None;
        }
        Ok(())
    }
}

impl Drop for AckTicket {
    fn drop(&mut self) {
        if !self.done {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if !inner.stopped {
                inner.roll_back(self.id, &self.digests);
            }
        }
    }
}
