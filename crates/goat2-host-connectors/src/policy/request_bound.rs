//! Request-bound receipts (lane W2-B12): single-use receipts issued from an external-action card,
//! bound to its request id and the thread whose held call it approved, found and spent only by
//! that thread, all-or-nothing in a batch.

use super::*;

impl StandingGrantStore {
    /// Finds one unconsumed receipt for the exact tuple.
    /// When expected_request_id is Some, the stored request id must equal it.
    /// When None, any stored request id matches.
    #[allow(clippy::too_many_arguments)] // -- receipt id + 4-tuple + payload hash + policy version + request id + clock
    pub fn find_request_bound_receipt(
        &self,
        account_id: &str,
        connector_id: &str,
        action: &str,
        effective_payload_hash: &str,
        expected_policy_version: u64,
        expected_request_id: Option<&goat2_contracts::RequestId>,
        now_ms: i64,
    ) -> Option<ValueBoundReceipt> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .receipts
            .values()
            .find(|r| {
                receipt_tuple_ok(
                    r,
                    account_id,
                    connector_id,
                    action,
                    effective_payload_hash,
                    expected_policy_version,
                    now_ms,
                ) && match expected_request_id {
                    Some(expected) => r.request_id.as_ref() == Some(expected),
                    None => true,
                }
            })
            .cloned()
    }

    /// Every valid, unconsumed receipt issued from an external-action card (request id set) for
    /// exactly this call from `thread_id`, oldest expiry first.
    #[allow(clippy::too_many_arguments)] // -- thread + 4-tuple binding + payload hash + policy version + clock
    pub fn find_request_bound_receipts(
        &self,
        thread_id: &str,
        account_id: &str,
        connector_id: &str,
        action: &str,
        effective_payload_hash: &str,
        expected_policy_version: u64,
        now_ms: i64,
    ) -> Vec<ValueBoundReceipt> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut found: Vec<ValueBoundReceipt> = guard
            .receipts
            .values()
            .filter(|r| {
                r.request_id.is_some()
                    && r.thread_id.as_deref() == Some(thread_id)
                    && receipt_tuple_ok(
                        r,
                        account_id,
                        connector_id,
                        action,
                        effective_payload_hash,
                        expected_policy_version,
                        now_ms,
                    )
            })
            .cloned()
            .collect();
        found.sort_by_key(|r| r.expires_at_ms);
        found
    }

    /// Issues a single-use receipt bound to a card request id (1-hour TTL), written in one persist
    /// so a receipt never exists on disk without its request id.
    #[allow(clippy::too_many_arguments)] // -- request id + 4-tuple + payload hash + policy version + clock
    pub fn issue_request_bound_receipt(
        &self,
        request_id: goat2_contracts::RequestId,
        account_id: &str,
        connector_id: &str,
        action: &str,
        recipient_or_target: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> Result<ValueBoundReceipt, PolicyStoreError> {
        self.issue_request_bound_receipt_in_thread(
            None,
            request_id,
            account_id,
            connector_id,
            action,
            recipient_or_target,
            effective_payload_hash,
            policy_version,
            now_ms,
        )
    }

    /// [Self::issue_request_bound_receipt] that only calls from `thread_id` may spend.
    #[allow(clippy::too_many_arguments)] // -- thread + request id + 4-tuple + payload hash + policy version + clock
    pub fn issue_request_bound_receipt_in_thread(
        &self,
        thread_id: Option<&str>,
        request_id: goat2_contracts::RequestId,
        account_id: &str,
        connector_id: &str,
        action: &str,
        recipient_or_target: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> Result<ValueBoundReceipt, PolicyStoreError> {
        let receipt = ValueBoundReceipt {
            receipt_id: format!("rcpt_{}", uuid::Uuid::new_v4().simple()),
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            recipient_or_target: recipient_or_target.trim().to_ascii_lowercase(),
            effective_payload_hash: effective_payload_hash.to_owned(),
            policy_version,
            expires_at_ms: now_ms.saturating_add(ONE_TIME_RECEIPT_TTL_MS),
            request_id: Some(request_id),
            thread_id: thread_id.map(str::to_owned),
        };
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .receipts
            .insert(receipt.receipt_id.clone(), receipt.clone());
        if let Err(e) = self.persist_locked(&guard) {
            guard.receipts.remove(&receipt.receipt_id);
            return Err(e);
        }
        Ok(receipt)
    }

    /// Removes one receipt (rolls back a receipt whose companion effect failed to persist).
    pub fn remove_receipt(&self, receipt_id: &str) -> Result<bool, PolicyStoreError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(prev) = guard.receipts.remove(receipt_id) else {
            return Ok(false);
        };
        if let Err(e) = self.persist_locked(&guard) {
            guard.receipts.insert(receipt_id.to_owned(), prev);
            return Err(e);
        }
        Ok(true)
    }

    /// Adds an exact 4-tuple standing grant AND a request-bound receipt in one persist: both land
    /// or neither does (memory is rolled back when the write fails).
    #[allow(clippy::too_many_arguments)] // -- 4-tuple + request id + payload hash + policy version + clock
    pub fn add_grant_with_request_bound_receipt(
        &self,
        (request_id, thread_id): (goat2_contracts::RequestId, Option<&str>),
        account_id: &str,
        connector_id: &str,
        action: &str,
        recipient_or_target: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> Result<(StandingGrantRecord, ValueBoundReceipt), PolicyStoreError> {
        let rec = Self::validated_grant(
            account_id,
            connector_id,
            action,
            recipient_or_target,
            None,
            now_ms,
        )?;
        let receipt = ValueBoundReceipt {
            receipt_id: format!("rcpt_{}", uuid::Uuid::new_v4().simple()),
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            recipient_or_target: recipient_or_target.trim().to_ascii_lowercase(),
            effective_payload_hash: effective_payload_hash.to_owned(),
            policy_version,
            expires_at_ms: now_ms.saturating_add(ONE_TIME_RECEIPT_TTL_MS),
            request_id: Some(request_id),
            thread_id: thread_id.map(str::to_owned),
        };
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.grants.push(rec.clone());
        guard
            .receipts
            .insert(receipt.receipt_id.clone(), receipt.clone());
        if let Err(e) = self.persist_locked(&guard) {
            guard.grants.retain(|g| g.grant_id != rec.grant_id);
            guard.receipts.remove(&receipt.receipt_id);
            return Err(e);
        }
        Ok((rec, receipt))
    }

    /// Consumes one receipt only when its request id equals expected_request_id.
    /// A mismatch leaves the receipt in the store.
    #[allow(clippy::too_many_arguments)] // -- receipt id + 4-tuple + payload hash + policy version + request id + clock
    pub fn consume_request_bound_receipt_atomic(
        &self,
        receipt_id: &str,
        account_id: &str,
        connector_id: &str,
        action: &str,
        effective_payload_hash: &str,
        expected_policy_version: u64,
        expected_request_id: Option<&goat2_contracts::RequestId>,
        now_ms: i64,
    ) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let valid = guard.receipts.get(receipt_id).is_some_and(|r| {
            receipt_tuple_ok(
                r,
                account_id,
                connector_id,
                action,
                effective_payload_hash,
                expected_policy_version,
                now_ms,
            ) && request_id_eq(r, expected_request_id)
        });
        if !valid {
            return false;
        }
        let removed = guard.receipts.remove(receipt_id);
        if self.persist_locked(&guard).is_err() {
            if let Some(prev) = removed {
                guard.receipts.insert(receipt_id.to_owned(), prev);
            }
            return false;
        }
        true
    }

    /// All-or-nothing batch consume that also checks each receipt request id.
    pub fn consume_batch_request_bound_receipts_atomic(
        &self,
        items: &[RequestBoundConsume<'_>],
        now_ms: i64,
    ) -> bool {
        let mut seen = HashSet::with_capacity(items.len());
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for item in items {
            if !seen.insert(item.receipt_id) {
                return false;
            }
            let ok = guard.receipts.get(item.receipt_id).is_some_and(|r| {
                receipt_tuple_ok(
                    r,
                    item.account_id,
                    item.connector_id,
                    item.action,
                    item.effective_payload_hash,
                    item.policy_version,
                    now_ms,
                ) && request_id_eq(r, item.request_id)
            });
            if !ok {
                return false;
            }
        }
        let mut removed = Vec::with_capacity(items.len());
        for item in items {
            if let Some(prev) = guard.receipts.remove(item.receipt_id) {
                removed.push((item.receipt_id.to_owned(), prev));
            }
        }
        if self.persist_locked(&guard).is_err() {
            for (rid, prev) in removed {
                guard.receipts.insert(rid, prev);
            }
            return false;
        }
        true
    }
}
