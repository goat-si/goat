//! Durable, person-approved inter-thread message escalations.
use std::collections::HashMap;
use std::io::Write;
use std::sync::{LazyLock, Mutex};

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, BotSessionCapabilities, BotTools, InputMode, ItemId,
    LogEvent, ProviderRequestKind, RequestId, RequestKind, RequestOpened, RequestOrigin, RunId,
    RuntimeMode, ThreadId, ThreadKind, TurnItem, TurnItemBody, TurnItemStatus,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::{Caller, Handoff, HandoffApproval, SurfaceResult};
use crate::core::Host;

const PREFIX: &str = goat2_contracts::ESCALATION_REQUEST_PREFIX;
const TTL_MS: i64 = 24 * 60 * 60 * 1000;
const LIMIT: usize = 32;
static STORE_LOCK: Mutex<()> = Mutex::new(());
static TRANSACTION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static GRANTS: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A transient grant is minted only by the local-person resolution path and consumed by the
/// recipient actor. Dropping an undelivered grant withdraws it.
pub struct Grant {
    nonce: String,
}

pub fn grant(digest: &str) -> Grant {
    let nonce = uuid::Uuid::new_v4().to_string();
    GRANTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(nonce.clone(), digest.to_owned());
    Grant { nonce }
}

pub fn consume_grant(grant: &Grant, digest: &str) -> bool {
    GRANTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&grant.nonce)
        .as_deref()
        == Some(digest)
}

impl Drop for Grant {
    fn drop(&mut self) {
        GRANTS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.nonce);
    }
}

pub async fn transaction() -> tokio::sync::MutexGuard<'static, ()> {
    TRANSACTION.lock().await
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    sender_creation: String,
    recipient_creation: String,
    sender_caps: BotSessionCapabilities,
    recipient_caps: BotSessionCapabilities,
    sender_mode: RuntimeMode,
    recipient_mode: RuntimeMode,
    sender_tools: Option<BotTools>,
    recipient_tools: Option<BotTools>,
    sender_connectors: Option<goat2_contracts::BotConnectorBindings>,
    recipient_connectors: Option<goat2_contracts::BotConnectorBindings>,
    sender_kind: ThreadKind,
    sender_parent: Option<ThreadId>,
    sender_plan: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub sender: ThreadId,
    pub run: RunId,
    pub recipient: ThreadId,
    pub text: String,
    pub mode: Option<InputMode>,
    pub axes: Vec<String>,
    pub digest: String,
    #[serde(default)]
    pub request_id: Option<RequestId>,
    pub expires_ms: i64,
    /// What the message is for between two bots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<goat2_contracts::BotMessagePurposeKnown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub policy: Policy,
}

/// The message a person is asked about.
pub struct Message<'a> {
    pub text: &'a str,
    pub mode: Option<InputMode>,
    pub purpose: Option<goat2_contracts::BotMessagePurposeKnown>,
    pub subject: Option<&'a str>,
}

impl Pending {
    pub(crate) fn recipient_mode(&self) -> RuntimeMode {
        self.policy.recipient_mode.clone()
    }

    fn request_id(&self) -> RequestId {
        self.request_id
            .clone()
            .unwrap_or_else(|| RequestId::new(format!("{PREFIX}{}", self.digest)))
    }
}

pub(crate) fn approval_matches(
    host: &Host,
    pending: &Pending,
    sender: &ThreadId,
    recipient: &ThreadId,
    text: &str,
    verdict: &super::capabilities::EscalationVerdict,
) -> bool {
    let request = pending.request_id();
    pending.sender == *sender
        && pending.recipient == *recipient
        && pending.text == text
        && valid_now(host, pending)
        && load(host, &request).ok().as_ref() == Some(pending)
        && matches!(verdict, super::capabilities::EscalationVerdict::NeedsHumanApproval(request)
            if request.approval_digest == pending.digest && request.escalated_axes == pending.axes)
}

pub(crate) fn is_request(id: &RequestId) -> bool {
    request_parts(id).is_some()
}

fn request_parts(id: &RequestId) -> Option<(&str, u32)> {
    let value = id.as_str().strip_prefix(PREFIX)?;
    let digest = value.get(..64)?;
    if !valid_digest(digest) {
        return None;
    }
    let suffix = value.get(64..)?;
    let attempt = if suffix.is_empty() {
        0
    } else {
        let digits = suffix.strip_prefix('_')?;
        let parsed = digits.parse::<u32>().ok()?;
        if parsed == 0 || parsed.to_string() != digits {
            return None;
        }
        parsed
    };
    Some((digest, attempt))
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(crate) fn digest(run: &RunId, recipient: &ThreadId, message: &str) -> String {
    let message_hash = Sha256::digest(message.as_bytes());
    let mut hash = Sha256::new();
    for part in [
        run.as_str().as_bytes(),
        recipient.as_str().as_bytes(),
        message_hash.as_slice(),
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn path(host: &Host, digest: &str) -> std::io::Result<std::path::PathBuf> {
    if !valid_digest(digest) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid digest",
        ));
    }
    let data = &host.options().data_dir;
    Ok(data.join(format!("bot/pending_escalations/{digest}.json")))
}

pub(crate) fn snapshot(host: &Host, sender: &ThreadId, recipient: &ThreadId) -> Option<Policy> {
    let s = host.inner.store.card(sender)?;
    let r = host.inner.store.card(recipient)?;
    let sb = crate::core::actor::resolve_owning_bot(host, &s);
    let rb = crate::core::actor::resolve_owning_bot(host, &r);
    Some(Policy {
        sender_creation: creation_digest(host, sender)?,
        recipient_creation: creation_digest(host, recipient)?,
        sender_caps: super::capabilities::effective_thread_capabilities(host, sender),
        recipient_caps: super::capabilities::effective_thread_capabilities(host, recipient),
        sender_mode: s.engine.runtime_mode.clone(),
        recipient_mode: r.engine.runtime_mode.clone(),
        sender_tools: sb.as_ref().and_then(|b| b.tools.clone()),
        recipient_tools: rb.as_ref().and_then(|b| b.tools.clone()),
        sender_connectors: sb.and_then(|b| b.connectors),
        recipient_connectors: rb.and_then(|b| b.connectors),
        sender_kind: s.kind.clone(),
        sender_parent: s.parent.as_ref().map(|p| p.thread_id.clone()),
        sender_plan: host.supplied_card_in_plan_mode(&s),
    })
}

fn creation_digest(host: &Host, thread: &ThreadId) -> Option<String> {
    let (lines, _) = host.inner.store.read_page(thread, 2, 1).ok()?;
    let line = lines.first()?;
    if !matches!(line.event, LogEvent::ThreadCreated(_)) {
        return None;
    }
    let bytes = serde_json::to_vec(line).ok()?;
    Some(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

pub fn valid_now(host: &Host, pending: &Pending) -> bool {
    pending.expires_ms > crate::thread_actions::now_ms()
        && pending.digest == digest(&pending.run, &pending.recipient, &pending.text)
        && snapshot(host, &pending.sender, &pending.recipient).as_ref() == Some(&pending.policy)
}

fn current_verdict(
    host: &Host,
    pending: &Pending,
) -> Option<super::capabilities::EscalationVerdict> {
    let sender = host.inner.store.card(&pending.sender)?;
    let recipient = host.inner.store.card(&pending.recipient)?;
    Some(super::capabilities::evaluate_message_escalation(
        &sender,
        &recipient,
        &pending.run,
        &pending.text,
        super::capabilities::effective_thread_capabilities(host, &pending.sender),
        super::capabilities::effective_thread_capabilities(host, &pending.recipient),
        crate::core::actor::resolve_owning_bot(host, &sender).as_ref(),
        crate::core::actor::resolve_owning_bot(host, &recipient).as_ref(),
        host.supplied_card_in_plan_mode(&sender),
        true,
    ))
}

pub fn load(host: &Host, request: &RequestId) -> std::io::Result<Pending> {
    let (digest, _) = request_parts(request).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid request id")
    })?;
    let pending: Pending = serde_json::from_slice(&std::fs::read(path(host, digest)?)?)?;
    if pending.digest != digest || pending.request_id() != *request {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "digest mismatch",
        ));
    }
    Ok(pending)
}

pub(crate) fn remove(host: &Host, request: &RequestId) -> std::io::Result<()> {
    let (digest, _) = request_parts(request).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid request id")
    })?;
    match load(host, request) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    match std::fs::remove_file(path(host, digest)?) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn open(
    host: &Host,
    caller: &Caller,
    recipient: &ThreadId,
    message: Message<'_>,
    axes: Vec<String>,
    approval_digest: String,
) -> Result<SurfaceResult, String> {
    let Message {
        text,
        mode,
        purpose,
        subject,
    } = message;
    if matches!(mode, Some(InputMode::Unknown(_))) {
        return Ok(crate::core::peer_exec::thread_send_refusal(
            crate::core::actor::unknown_send_mode(),
        ));
    }
    let _guard = STORE_LOCK
        .lock()
        .map_err(|_| "approval store unavailable")?;
    let path = path(host, &approval_digest).map_err(|_| "invalid approval digest")?;
    let dir = path.parent().ok_or("invalid approval path")?;
    std::fs::create_dir_all(dir).map_err(|_| "approval store unavailable")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| "approval store unavailable")?;
    }
    let delivery_key = format!("approved-escalation:{approval_digest}");
    if host.inner.store.read_after(recipient, 0).map_err(|_| "cannot read recipient history")?.iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == delivery_key)) {
        return Err("this approved message was already delivered".into());
    }
    let existing_pending = if path.exists() {
        let existing: Pending = serde_json::from_slice(
            &std::fs::read(&path).map_err(|_| "pending approval is unavailable")?,
        )
        .map_err(|_| "pending approval is unavailable")?;
        if existing.sender != caller.thread_id
            || existing.run != caller.run_id
            || existing.recipient != *recipient
            || existing.text != text
            || existing.mode != mode
            || existing.digest != approval_digest
            || request_parts(&existing.request_id())
                .is_none_or(|(digest, _)| digest != approval_digest)
        {
            return Err("approval digest is already bound to another message".into());
        }
        Some(existing)
    } else {
        None
    };
    let mut count = 0;
    for entry in std::fs::read_dir(dir).map_err(|_| "approval store unavailable")? {
        let entry = entry.map_err(|_| "approval store unavailable")?;
        if entry.path().extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(existing) = serde_json::from_slice::<Pending>(&bytes) else {
            continue;
        };
        if existing.expires_ms > crate::thread_actions::now_ms()
            && existing.sender == caller.thread_id
        {
            count += 1;
        }
    }
    let lines = host
        .inner
        .store
        .read_after(&caller.thread_id, 0)
        .map_err(|_| "cannot read approval history")?;
    let mut opened: Option<RequestId> = None;
    let mut max_attempt: Option<u32> = None;
    for line in &lines {
        match &line.event {
            LogEvent::RequestOpened(r)
                if request_parts(&r.request_id)
                    .is_some_and(|(digest, _)| digest == approval_digest) =>
            {
                let (_, attempt) = request_parts(&r.request_id).expect("checked");
                max_attempt = Some(max_attempt.map_or(attempt, |previous| previous.max(attempt)));
                opened = Some(r.request_id.clone());
            }
            LogEvent::RequestResolved(r)
                if request_parts(&r.request_id)
                    .is_some_and(|(digest, _)| digest == approval_digest) =>
            {
                if r.outcome != goat2_contracts::RequestOutcome::Cancel {
                    return Err("this approval was already resolved".into());
                }
                if opened.as_ref() == Some(&r.request_id) {
                    opened = None;
                }
            }
            _ => {}
        }
    }
    let request_id = if let Some(id) = &opened {
        if existing_pending
            .as_ref()
            .is_none_or(|pending| pending.request_id() != *id)
        {
            return Err("pending approval is unavailable".into());
        }
        id.clone()
    } else {
        let attempt = match max_attempt {
            Some(value) => value.checked_add(1).ok_or("too many approval attempts")?,
            None => 0,
        };
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("_{attempt}")
        };
        RequestId::new(format!("{PREFIX}{approval_digest}{suffix}"))
    };
    if opened.is_none() {
        if count >= LIMIT && existing_pending.is_none() {
            return Err("too many pending escalations".into());
        }
        let policy =
            snapshot(host, &caller.thread_id, recipient).ok_or("thread no longer exists")?;
        let pending = Pending {
            sender: caller.thread_id.clone(),
            run: caller.run_id.clone(),
            recipient: recipient.clone(),
            text: text.into(),
            mode,
            axes: axes.clone(),
            digest: approval_digest.clone(),
            request_id: Some(request_id.clone()),
            expires_ms: crate::thread_actions::now_ms() + TTL_MS,
            purpose,
            subject: subject.map(str::to_owned),
            policy,
        };
        if pending.digest != digest(&pending.run, recipient, text) {
            return Err("approval digest mismatch".into());
        }
        if !matches!(current_verdict(host, &pending), Some(super::capabilities::EscalationVerdict::NeedsHumanApproval(ref request)) if request.approval_digest == pending.digest && request.escalated_axes == pending.axes)
        {
            return Err("approval policy changed before the request opened".into());
        }
        let bytes = serde_json::to_vec(&pending).map_err(|_| "cannot encode approval")?;
        let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&temp).map_err(|_| "cannot write approval")?;
        if file
            .write_all(&bytes)
            .and_then(|()| file.sync_all())
            .is_err()
        {
            let _ = std::fs::remove_file(&temp);
            return Err("cannot write approval".into());
        }
        if std::fs::rename(&temp, &path).is_err() {
            let _ = std::fs::remove_file(&temp);
            return Err("cannot save approval".into());
        }
        host.inner.bot.state().expiry.wake(); // the expiry tick sweeps while a body waits
        #[cfg(unix)]
        if std::fs::File::open(dir).and_then(|d| d.sync_all()).is_err() {
            let _ = std::fs::remove_file(&path);
            return Err("cannot sync approval store".into());
        }
        let message_hash: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let reason = format!(
            "Recipient: {recipient}\nEscalated: {}\nMessage SHA-256: {message_hash}\nMessage length: {} bytes",
            axes.join(", "),
            text.len()
        );
        let summary = "Allow this message to cross a capability boundary?".to_owned();
        let now = crate::util::now_rfc3339();
        let item = TurnItem {
            id: ItemId::new(request_id.to_string()),
            thread_id: caller.thread_id.clone(),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: TurnItemStatus::Waiting,
            title: Some(summary.clone()),
            started_at: Some(now.clone()),
            completed_at: None,
            updated_at: now,
            body: TurnItemBody::ApprovalRequest {
                request_id: request_id.clone(),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(summary.clone()),
                reason: Some(reason.clone()),
                options: Some(vec![
                    ApprovalOption {
                        decision: ApprovalDecision::Accept,
                        label: "Approve".into(),
                        warning: None,
                    },
                    ApprovalOption {
                        decision: ApprovalDecision::Decline,
                        label: "Decline".into(),
                        warning: None,
                    },
                ]),
                exact: false,
            },
        };
        let request = RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Approval,
            summary,
            context: Some(reason),
            options: None,
            recommended: None,
            item: Some(Box::new(item)),
            origin: Some(RequestOrigin::Engine),
            expires_at: Some(crate::thread_actions::format_ms(pending.expires_ms)),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        if host
            .append(&caller.thread_id, vec![LogEvent::RequestOpened(request)])
            .is_err()
        {
            let _ = std::fs::remove_file(&path);
            return Err("cannot open approval".into());
        }
    } else {
        let pending = load(host, &request_id).map_err(|_| "pending approval is unavailable")?;
        if pending.sender != caller.thread_id
            || pending.run != caller.run_id
            || pending.mode != mode
            || !valid_now(host, &pending)
        {
            return Err("approval policy has changed".into());
        }
    }
    let expires_at = load(host, &request_id)
        .map(|pending| crate::thread_actions::format_ms(pending.expires_ms))
        .map_err(|_| "pending approval is unavailable")?;
    Ok(SurfaceResult::NeedsHuman {
        handoff: Handoff {
            handoff_id: request_id.to_string(),
            approval: Some(Box::new(HandoffApproval {
                request_id: request_id.to_string(),
                approval_digest,
            })),
            kind: "approval".into(),
            title: "A person must approve this message before delivery.".into(),
            state: "pending".into(),
            expires_at: Some(expires_at),
            target_path: "thread.send".into(),
        },
        next: None,
        cell_abort: None,
    })
}

/// Close expired approvals and remove their durable bodies, including after a host restart.
pub async fn sweep(host: &Host) {
    let _transaction = transaction().await;
    let dir = host.options().data_dir.join("bot/pending_escalations");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(pending) = serde_json::from_slice::<Pending>(&bytes) else {
            continue;
        };
        if pending.expires_ms > crate::thread_actions::now_ms() || !valid_digest(&pending.digest) {
            continue;
        }
        let request_id = pending.request_id();
        if request_parts(&request_id).is_none_or(|(digest, _)| digest != pending.digest) {
            continue;
        }
        let resolution = crate::core::actor::Resolution {
            request_id: request_id.clone(),
            outcome: goat2_contracts::RequestOutcome::Expired,
            option_id: None,
            text: None,
            answers: None,
            answered_by: None,
        };
        let result = crate::core::commands::ask(host, &pending.sender, |tx| {
            crate::core::actor::Msg::ResolveEscalation(resolution, tx)
        })
        .await;
        if result.is_ok()
            || host.inner.store.fold(&pending.sender).is_none_or(|fold| {
                !fold
                    .open_requests
                    .iter()
                    .any(|r| r.request_id == request_id)
            })
        {
            host.bot_runtime().approval_refused(host, &pending.digest);
            let _ = remove(host, &request_id);
        }
    }
}
