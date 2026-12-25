//! `ConnectorService` Draft->Send: pending draft dispatches, the verified effective email payload, and
//! single-use approved draft-send receipts.

use goat2_contracts::{ApprovalOrigin, ConnectorApprovalPreview};
use serde_json::Value;

use crate::policy::EffectiveEmailPayload;
use crate::provenance::APPROVAL_TTL_MS;

use super::{
    ConnectorService, DraftEmailBuildError, DraftSendReceiptKey, PendingDraftSendDispatch,
    decode_base64_attachment_bytes,
};

impl ConnectorService {
    /// Stores the immutable pending Draft->Send request envelope so human approval can dispatch
    /// the exact approved payload once without manual re-submission.
    pub fn store_pending_draft_dispatch(
        &self,
        approval_id: &str,
        dispatch: PendingDraftSendDispatch,
    ) {
        let now = Self::now_ms();
        let mut map = self
            .pending_draft_dispatches
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.retain(|_, v| v.expires_at_ms > now);
        map.insert(approval_id.to_owned(), dispatch);
    }

    /// Takes (removing atomically) the pending Draft->Send dispatch envelope for `approval_id` if
    /// unexpired.
    pub fn take_pending_draft_dispatch(
        &self,
        approval_id: &str,
        now_ms: i64,
    ) -> Option<PendingDraftSendDispatch> {
        let mut map = self
            .pending_draft_dispatches
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let item = map.remove(approval_id)?;
        (item.expires_at_ms > now_ms).then_some(item)
    }

    /// Builds a verified canonical `EffectiveEmailPayload` from Gmail/mail tool arguments plus an
    /// optional host-fetched draft object (`resolved_draft`).
    ///
    /// Security invariants (P1-2):
    /// - Reads official Gmail MCP `htmlBody` as well as `bodyHtml` and `html`.
    /// - Computes SHA-256 directly over actual attachment content bytes (never trusting a caller's
    ///   self-asserted digest over raw bytes); refuses fail-closed when an attachment has no
    ///   verifiable content bytes.
    /// - If `draftId`/`draft_id` is specified, refuses fail-closed unless `resolved_draft` was
    ///   fetched by the host itself (never trusting caller-supplied `resolvedDraftCanonicalDigest`).
    pub fn build_effective_email_payload_verified(
        connector_id: &str,
        account_id: &str,
        action: &str,
        args: &Value,
        resolved_draft: Option<&Value>,
        policy_version: u64,
    ) -> Result<EffectiveEmailPayload, DraftEmailBuildError> {
        use sha2::{Digest, Sha256};

        let sha256_hex = |bytes: &[u8]| -> String {
            let mut h = Sha256::new();
            h.update(bytes);
            let digest: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            format!("sha256:{digest}")
        };

        let draft_id = args
            .get("draftId")
            .or_else(|| args.get("draft_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let (effective_src, resolved_draft_digest) = if let Some(ref did) = draft_id {
            let Some(draft_obj) = resolved_draft else {
                return Err(DraftEmailBuildError::UnverifiableDraft(format!(
                    "Draft '{did}' could not be resolved by the host; refusing unverified send."
                )));
            };
            // P1-2: Validate resolved_draft contains recognizable official Gmail MCP or inline
            // email/draft fields (reject arbitrary empty or non-draft JSON results fail-closed).
            let has_email_field = [
                "toRecipients",
                "ccRecipients",
                "bccRecipients",
                "sender",
                "plaintextBody",
                "to",
                "cc",
                "bcc",
                "subject",
                "body",
                "bodyText",
                "textBody",
                "text",
                "htmlBody",
                "bodyHtml",
                "html",
            ]
            .iter()
            .any(|k| {
                draft_obj
                    .get(*k)
                    .or_else(|| draft_obj.get("message").and_then(|m| m.get(*k)))
                    .is_some_and(|v| match v {
                        Value::String(s) => !s.trim().is_empty(),
                        Value::Array(a) => !a.is_empty(),
                        Value::Object(o) => !o.is_empty(),
                        _ => false,
                    })
            });
            if !has_email_field {
                return Err(DraftEmailBuildError::UnverifiableDraft(format!(
                    "Draft '{did}' returned no verifiable email fields; refusing unverified send."
                )));
            }
            if draft_obj.get("isDraft") == Some(&Value::Bool(false)) {
                return Err(DraftEmailBuildError::UnverifiableDraft(format!(
                    "'{did}' is not a draft; refusing to send it."
                )));
            }
            let canonical_bytes = serde_json::to_vec(draft_obj).unwrap_or_default();
            (draft_obj, Some(sha256_hex(&canonical_bytes)))
        } else {
            (args, None)
        };

        // P1-2: When a `draftId` is present, read strictly from the authoritative host-fetched
        // `resolved_draft` so caller-supplied args can NEVER shadow or alter the preview/hash.
        let lookup = |key: &str| -> Option<&Value> {
            if draft_id.is_some() {
                effective_src
                    .get(key)
                    .or_else(|| effective_src.get("message").and_then(|m| m.get(key)))
            } else {
                args.get(key)
            }
        };

        let extract_address = |val: &Value| -> Option<String> {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                return (!t.is_empty()).then(|| t.to_owned());
            }
            if let Some(obj) = val.as_object() {
                for field in ["email", "emailAddress", "address", "value"] {
                    if let Some(s) = obj.get(field).and_then(Value::as_str) {
                        let t = s.trim();
                        if !t.is_empty() {
                            return Some(t.to_owned());
                        }
                    }
                }
            }
            None
        };

        let recipient_list = |keys: &[&str]| -> Vec<String> {
            let mut out = Vec::new();
            for key in keys {
                match lookup(key) {
                    Some(Value::Array(arr)) => {
                        for item in arr {
                            if let Some(addr) = extract_address(item) {
                                out.push(addr);
                            }
                        }
                    }
                    Some(Value::String(s)) => {
                        for part in s.split(',') {
                            let t = part.trim();
                            if !t.is_empty() {
                                out.push(t.to_owned());
                            }
                        }
                    }
                    Some(other) => {
                        if let Some(addr) = extract_address(other) {
                            out.push(addr);
                        }
                    }
                    None => {}
                }
                if !out.is_empty() {
                    break;
                }
            }
            out
        };

        let mut attachments: Vec<(String, String, String)> = Vec::new();
        if let Some(arr) = lookup("attachments").and_then(Value::as_array) {
            for item in arr {
                let name = item
                    .get("name")
                    .or_else(|| item.get("filename"))
                    .and_then(Value::as_str)
                    .unwrap_or("attachment")
                    .to_owned();
                let ct = item
                    .get("contentType")
                    .or_else(|| item.get("mimeType"))
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                let raw_b64 = item
                    .get("data")
                    .or_else(|| item.get("base64"))
                    .or_else(|| item.get("contentBytes"))
                    .and_then(Value::as_str);
                let raw_plain = item
                    .get("content")
                    .or_else(|| item.get("bytes"))
                    .and_then(Value::as_str);
                let decoded_bytes = if let Some(b64) = raw_b64 {
                    decode_base64_attachment_bytes(b64).ok_or_else(|| {
                        DraftEmailBuildError::UnverifiableAttachment(format!(
                            "Attachment '{name}' contains invalid base64 content; refusing unverified send."
                        ))
                    })?
                } else if let Some(s) = raw_plain {
                    decode_base64_attachment_bytes(s).unwrap_or_else(|| s.as_bytes().to_vec())
                } else {
                    return Err(DraftEmailBuildError::UnverifiableAttachment(format!(
                        "Attachment '{name}' has no verifiable content bytes; refusing unverified send."
                    )));
                };
                attachments.push((name, ct, sha256_hex(&decoded_bytes)));
            }
        }

        // A provider that says there are attachments, or that always lists them, must have handed them over: an approval
        // may not cover files nobody was shown.
        let outlook_draft =
            draft_id.is_some() && connector_id == crate::declarative::builtin::OUTLOOK;
        let unread = lookup("hasAttachments") == Some(&Value::Bool(true)) && attachments.is_empty();
        if unread || (outlook_draft && lookup("attachments").and_then(Value::as_array).is_none()) {
            return Err(DraftEmailBuildError::UnverifiableAttachment(
                "The attachments of this draft could not be read; refusing unverified send."
                    .to_owned(),
            ));
        }

        // Outlook changes this value with every edit. Without it an edit that is taken back later would go unnoticed.
        if outlook_draft
            && lookup("changeKey")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return Err(DraftEmailBuildError::UnverifiableDraft(
                "The version of this draft could not be read; refusing unverified send.".to_owned(),
            ));
        }

        let body_text_full = lookup("plaintextBody")
            .or_else(|| lookup("body"))
            .or_else(|| lookup("bodyText"))
            .or_else(|| lookup("textBody"))
            .or_else(|| lookup("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        let body_html_full = lookup("htmlBody")
            .or_else(|| lookup("bodyHtml"))
            .or_else(|| lookup("html"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        let from_label = lookup("sender")
            .or_else(|| lookup("from"))
            .or_else(|| lookup("fromLabel"))
            .and_then(extract_address)
            .unwrap_or_else(|| account_id.to_owned());
        // The mailbox decides whose draft is sent, so it is part of what is approved.
        let outlook = crate::policy::is_outlook_source(connector_id, None, None);
        let from_label = match args.get("mailbox").and_then(Value::as_str) {
            Some(mailbox) if outlook => format!("{from_label} (shared mailbox {mailbox})"),
            _ => from_label,
        };
        let is_html = lookup("bodyType")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("html"));
        let (body_text_full, body_html_full) = if is_html && body_html_full.is_empty() {
            (String::new(), body_text_full)
        } else {
            (body_text_full, body_html_full)
        };

        Ok(EffectiveEmailPayload {
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            from_label,
            to: recipient_list(&["toRecipients", "to"]),
            cc: recipient_list(&["ccRecipients", "cc"]),
            bcc: recipient_list(&["bccRecipients", "bcc"]),
            subject: lookup("subject")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            body_text_full,
            body_html_full,
            attachments,
            draft_id,
            resolved_draft_canonical_digest: resolved_draft_digest,
            policy_version,
        })
    }

    /// Convenience wrapper for inline email arguments (no `draftId` resolution).
    pub fn build_effective_email_payload(
        connector_id: &str,
        account_id: &str,
        action: &str,
        args: &Value,
        policy_version: u64,
    ) -> EffectiveEmailPayload {
        Self::build_effective_email_payload_verified(
            connector_id,
            account_id,
            action,
            args,
            None,
            policy_version,
        )
        .unwrap_or_else(|_| EffectiveEmailPayload {
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            from_label: account_id.to_owned(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: String::new(),
            body_text_full: String::new(),
            body_html_full: String::new(),
            attachments: Vec::new(),
            draft_id: None,
            resolved_draft_canonical_digest: None,
            policy_version,
        })
    }

    /// Registers a fresh distinct pending human-only `DraftToSend` approval card bound to the
    /// complete effective email payload hash. Always allocates a unique `approval_id` per send
    /// request so identical sends across a batch or across distinct threads never collide or
    /// overwrite each other's dispatch envelope (P1-1).
    /// Registers a Draft->Send human approval AND stores its immutable `PendingDraftSendDispatch`
    /// atomically BEFORE publishing the approval preview so no concurrent decision can ever observe
    /// the approval before its dispatch envelope is registered.
    pub fn register_draft_to_send_with_dispatch(
        &self,
        payload: &EffectiveEmailPayload,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
        make_dispatch: impl FnOnce(&str, &str, i64) -> PendingDraftSendDispatch,
    ) -> ConnectorApprovalPreview {
        let effective_hash = payload.effective_payload_hash();
        let body_preview = crate::card_text::body_preview(payload);
        let approval_id = format!("cap_{}", uuid::Uuid::new_v4().simple());
        let expires_at_ms = now_ms.saturating_add(APPROVAL_TTL_MS);
        let dispatch = make_dispatch(&approval_id, &effective_hash, expires_at_ms);
        self.store_pending_draft_dispatch(&approval_id, dispatch);
        let preview = ConnectorApprovalPreview::DraftToSend {
            approval_id,
            approval_hash: effective_hash.clone(),
            connector_id: payload.connector_id.clone(),
            account_id: payload.account_id.clone(),
            from_label: payload.from_label.clone(),
            to: payload.to.clone(),
            cc: payload.cc.clone(),
            bcc: payload.bcc.clone(),
            subject: payload.subject.clone(),
            body_preview,
            attachment_names: payload
                .attachments
                .iter()
                .map(|(n, _, _)| n.clone())
                .collect(),
            draft_id: payload.draft_id.clone(),
            effective_payload_hash: effective_hash,
            policy_version: payload.policy_version,
            enforced_even_at_full_access: true,
            origin,
            expires_at_ms,
        };
        self.approvals.register_pending(preview.clone());
        preview
    }

    /// Registers a Draft->Send human approval without a stored gateway dispatch envelope.
    pub fn register_or_get_draft_to_send_approval(
        &self,
        payload: &EffectiveEmailPayload,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
    ) -> ConnectorApprovalPreview {
        let effective_hash = payload.effective_payload_hash();
        let body_preview = crate::card_text::body_preview(payload);
        let preview = ConnectorApprovalPreview::DraftToSend {
            approval_id: format!("cap_{}", uuid::Uuid::new_v4().simple()),
            approval_hash: effective_hash.clone(),
            connector_id: payload.connector_id.clone(),
            account_id: payload.account_id.clone(),
            from_label: payload.from_label.clone(),
            to: payload.to.clone(),
            cc: payload.cc.clone(),
            bcc: payload.bcc.clone(),
            subject: payload.subject.clone(),
            body_preview,
            attachment_names: payload
                .attachments
                .iter()
                .map(|(n, _, _)| n.clone())
                .collect(),
            draft_id: payload.draft_id.clone(),
            effective_payload_hash: effective_hash,
            policy_version: payload.policy_version,
            enforced_even_at_full_access: true,
            origin,
            expires_at_ms: now_ms.saturating_add(APPROVAL_TTL_MS),
        };
        self.approvals.register_pending(preview.clone());
        preview
    }

    /// Atomically verifies that EVERY item in `items` has a distinct, valid, unconsumed
    /// human-approved Draft->Send receipt, and ONLY THEN consumes them all together.
    /// If any item at index `idx` lacks a valid receipt, ZERO receipts are consumed and `Err(idx)`
    /// is returned.
    pub fn consume_approved_draft_sends_batch_atomic(
        &self,
        items: &[(&str, &str, &str, u64)],
        now_ms: i64,
    ) -> Result<(), usize> {
        let mut queue = self
            .draft_send_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut chosen: Vec<(DraftSendReceiptKey, String)> = Vec::with_capacity(items.len());
        let mut claimed_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (idx, &(account_id, connector_id, effective_payload_hash, policy_version)) in
            items.iter().enumerate()
        {
            let key = (
                connector_id.to_owned(),
                account_id.to_owned(),
                effective_payload_hash.to_owned(),
                policy_version,
            );
            let Some(ids) = queue.get(&key) else {
                return Err(idx);
            };
            let found = ids.iter().rev().find(|rid| {
                !claimed_ids.contains(*rid)
                    && self.standing_grants.has_valid_unconsumed_receipt(
                        rid,
                        account_id,
                        connector_id,
                        "draft_send",
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
            });
            let Some(rid) = found else {
                return Err(idx);
            };
            claimed_ids.insert(rid.clone());
            chosen.push((key, rid.clone()));
        }
        let batch_items: Vec<(&str, &str, &str, &str, &str, u64)> = chosen
            .iter()
            .enumerate()
            .map(|(idx, (_, rid))| {
                let (account_id, connector_id, effective_payload_hash, policy_version) = items[idx];
                (
                    rid.as_str(),
                    account_id,
                    connector_id,
                    "draft_send",
                    effective_payload_hash,
                    policy_version,
                )
            })
            .collect();
        if !self
            .standing_grants
            .consume_batch_receipts_atomic(&batch_items, now_ms)
        {
            return Err(0);
        }
        for (key, rid) in chosen {
            if let Some(ids) = queue.get_mut(&key) {
                ids.retain(|id| id != &rid);
                if ids.is_empty() {
                    queue.remove(&key);
                }
            }
        }
        Ok(())
    }

    /// Atomically verifies and consumes ONE single-use human-approved Draft->Send receipt matching
    /// `(account_id, connector_id, effective_payload_hash, policy_version)`.
    pub fn consume_approved_draft_send_atomic(
        &self,
        account_id: &str,
        connector_id: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> bool {
        self.consume_approved_draft_sends_batch_atomic(
            &[(
                account_id,
                connector_id,
                effective_payload_hash,
                policy_version,
            )],
            now_ms,
        )
        .is_ok()
    }
}
