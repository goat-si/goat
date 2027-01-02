//! Typed chat approvals: a person answers the one approval card they see by typing a short word
//! ("yes", "승인", "no", "거절") instead of tapping the card (lane W2-B12, backlog B-12).
//!
//! Safety rules, all fail closed (any doubt leaves the card for a tap):
//! - Exact match only on the normalized text (trim, strip trailing "." and "!", lowercase).
//!   Extra words or "yes?" are a normal message, sent by the client with `send_input`.
//! - Two separate identity gates: the input must be person-composed
//!   ([crate::connectors::provenance::is_person_composed_input]) AND it must come from a
//!   live owner session (the owner's local app, or a listed owner-paired phone vetted by the ws
//!   layer). Temporary web sessions, non-owner phones, other machines, agents and MCP never answer
//!   from chat. Messenger channels stay off ([ALLOW_CHANNEL_CHAT_APPROVAL]).
//! - Inside the thread's actor (serialized with every request open and close) the thread must
//!   have exactly one open request, and the client's binding (request id, content hash, card
//!   revision, expiry) must equal the host's own record of it, and it must not be past its expiry.
//! - Only plain approvals qualify ([ineligible_reason]): never secrets, sign-ins, handoffs,
//!   unknown kinds, computer-use app grants, phone waits, bot escalations, connector installs,
//!   permanent email deletion, email sends, high-risk one-shot actions, or anything naming a
//!   person-only setting ([goat2_host_ports::control::settings::is_person_only]).
//! - Explicit-card boundaries, the same on bot and general threads (aligned with the full-access
//!   operational approval boundaries): an agent's own ask (`request.ask`, any non-engine
//!   origin), project deletion, storage cleaning, machine decommissioning, `handoff.create`,
//!   SSH host key and machine identity trust ([EXPLICIT_CARD_PATHS]), any card naming an app
//!   computer use excludes, and any card in a run where the person already declined something
//!   ([declined_earlier_in_run]) always need a tap.
//! - The answer is a single-use `accept` or `decline` of that one request. It never creates a
//!   standing grant, an "always allow", or an accept-for-session.

use crate::connectors::policy::{ExternalSendClassification, ExternalSendLabeler};
use goat2_contracts::{
    CHAT_APPROVAL_WINDOW_MS, ChatApprovalTargetBinding, InputSource, LogEvent, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome,
};
use goat2_host_api::{Reason, Refusal};
use sha2::{Digest, Sha256};

/// Messenger channels (Slack, Discord, Telegram, ...) never answer an approval from chat.
pub const ALLOW_CHANNEL_CHAT_APPROVAL: bool = false;

/// Shown when the binding no longer matches, or the card cannot be answered from chat.
pub const CARD_CHANGED: &str = "Approval card changed; tap the card to review.";

/// Words that accept the card (after [normalize]).
pub const APPROVE_WORDS: [&str; 9] = [
    "yes", "y", "yep", "approve", "approved", "승인", "허용", "응", "ㅇㅇ",
];
/// Words that decline the card (after [normalize]).
pub const DENY_WORDS: [&str; 6] = ["no", "n", "deny", "reject", "거절", "취소"];

/// Capability paths whose cards are answered only by a tap, in every runtime mode and on every
/// thread kind: irreversible deletes and teardown, secrets, an agent's own ask, and changed or
/// first-time SSH host keys and machine identities. Matched as a path (`storage.clean`), a
/// direct tool name (`goat_storage_clean`, `mcp__goat__goat_storage_clean`) or a code-cell
/// blocked path.
pub const EXPLICIT_CARD_PATHS: [&str; 12] = [
    "project.delete",
    "thread.delete",
    "thread.delete_finished",
    "storage.clean",
    "machine.decommission",
    "handoff.create",
    "request.ask",
    "ssh.host_add",
    "machine.trust",
    "machine.forget",
    "host_key_changed",
    "hostkeychanged",
];

/// Ids of the cards an external MCP server's request opens. An outside party wrote their text, so they need a tap. The
/// first part is a grant request's prefix: the end of the run closes them.
pub const MCP_PROMPT_PREFIX: &str = "grant_mcp_";

/// Whether `token` names an [EXPLICIT_CARD_PATHS] entry in any of its spellings.
fn names_explicit_card_path(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let tool = lower.rsplit("__").next().unwrap_or(&lower);
    let dotted = tool.strip_prefix("goat_").unwrap_or(tool).replace('_', ".");
    EXPLICIT_CARD_PATHS
        .iter()
        .any(|path| lower == *path || tool == *path || dotted == path.replace('_', "."))
}

/// Whether the person declined any request earlier in `request`'s run (read from the thread's
/// log). Once they said no in a run, every later card of that run needs a tap, whatever its title,
/// so an agent cannot re-ask under new words and collect a typed "yes". A superset of the
/// full-access gates' Decline carry-over ([crate::grants::run_declined_any_approval]): it also
/// counts requests opened with no origin, which is how the engine's in-turn approvals arrive.
pub fn declined_earlier_in_run<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    request: &RequestOpened,
) -> bool {
    let Some(run) = request.run_id.as_ref() else {
        return false;
    };
    let mut in_run = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestOpened(opened) if opened.run_id.as_ref() == Some(run) => {
                in_run.insert(opened.request_id.clone());
            }
            LogEvent::RequestResolved(resolved)
                if resolved.outcome == RequestOutcome::Decline
                    && resolved.request_id != request.request_id
                    && in_run.contains(&resolved.request_id) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Trim, strip trailing "." and "!", lowercase.
pub fn normalize(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '!'])
        .trim_end()
        .to_lowercase()
}

/// The single-use outcome an exact approval or denial word means; `None` for anything else.
pub fn classify(text: &str) -> Option<RequestOutcome> {
    let word = normalize(text);
    if APPROVE_WORDS.contains(&word.as_str()) {
        Some(RequestOutcome::Accept)
    } else if DENY_WORDS.contains(&word.as_str()) {
        Some(RequestOutcome::Decline)
    } else {
        None
    }
}

/// Who sent the chat approval, as the connection layer proved it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatApprovalCaller {
    /// The owner's own app on this machine (the token-authenticated local UI connection).
    LocalOwnerApp,
    /// A listed phone paired with owner trust, still admitted (checked by the ws layer per frame).
    OwnerPhone,
    /// Anything else: another machine, MCP, an agent, a temporary web session, a non-owner phone.
    Other,
}

/// `"sha256:"` + hex SHA-256 of the compact JSON array
/// `[requestId, kind, summary, context ?? "", itemId ?? "", expiresAt ?? ""]`.
pub fn content_hash(request: &RequestOpened) -> String {
    let kind = serde_json::to_value(&request.kind).unwrap_or(serde_json::Value::Null);
    let canonical = serde_json::json!([
        request.request_id.as_str(),
        kind,
        request.summary,
        request.context.as_deref().unwrap_or(""),
        request.item_id.as_ref().map(|i| i.as_str()).unwrap_or(""),
        request.expires_at.as_deref().unwrap_or(""),
    ]);
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// The request's `openedAt` in Unix milliseconds; `None` when unknown or before 1970.
pub fn card_revision(request: &RequestOpened) -> Option<u64> {
    let ms = goat2_engine_api::time::parse_rfc3339_ms(request.opened_at.as_deref()?)?;
    u64::try_from(ms).ok()
}

/// `expiresAt` in Unix milliseconds, or `openedAt` plus [CHAT_APPROVAL_WINDOW_MS].
pub fn expires_at_ms(request: &RequestOpened) -> Option<i64> {
    match request.expires_at.as_deref() {
        Some(at) => goat2_engine_api::time::parse_rfc3339_ms(at),
        None => {
            let opened = i64::try_from(card_revision(request)?).ok()?;
            opened.checked_add(CHAT_APPROVAL_WINDOW_MS)
        }
    }
}

/// The binding a client that rendered `request` sends.
pub fn binding_for(request: &RequestOpened) -> Option<ChatApprovalTargetBinding> {
    Some(ChatApprovalTargetBinding {
        request_id: request.request_id.clone(),
        approval_content_hash: content_hash(request),
        card_revision: card_revision(request)?,
        expires_at_ms: expires_at_ms(request)?,
    })
}

/// Words in the request's text and card that could name what it approves.
fn request_tokens(request: &RequestOpened) -> Vec<String> {
    let mut texts = vec![request.summary.clone()];
    texts.extend(request.context.clone());
    if let Some(item) = &request.item
        && let Ok(json) = serde_json::to_string(item)
    {
        texts.push(json);
    }
    if let Some(meta) = &request.code_cell_approval
        && let Ok(json) = serde_json::to_string(meta)
    {
        texts.push(json);
    }
    let mut out = Vec::new();
    for text in texts {
        for token in
            text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')))
        {
            let token = token.trim_matches(['.', ':', '-']);
            if !token.is_empty() {
                out.push(token.to_owned());
            }
        }
    }
    out
}

/// A connector tool named by a token: `mcp__<server>__<tool>`, `<server>__<tool>` or a bare tool name.
fn token_classification(token: &str) -> ExternalSendClassification {
    let lower = token.to_ascii_lowercase();
    let stripped = lower.strip_prefix("mcp__").unwrap_or(&lower);
    let (server, tool) = match stripped.split_once("__") {
        Some((server, tool)) => (server, tool),
        None => match stripped.split_once('.') {
            Some((server, tool)) if !server.is_empty() && !tool.is_empty() => (server, tool),
            _ => ("", stripped),
        },
    };
    ExternalSendLabeler::classify(server, tool)
}

/// Why `request` cannot be answered from chat by `caller`; `None` when it can.
/// `host_only` is the host's own check of cards only it can recognise (a person's computer use
/// card, a bot escalation): `true` means the card needs a tap.
pub fn ineligible_reason(
    request: &RequestOpened,
    caller: ChatApprovalCaller,
    host_only: impl Fn(&RequestOpened) -> bool,
) -> Option<&'static str> {
    // Explicit allowlist of kinds: only a plain approval. Secret, Signin, Handoff, Unknown and
    // every other kind are excluded unconditionally.
    if request.kind != RequestKind::Approval {
        return Some("only an approval can be answered from chat");
    }
    // A pending approval the engine (or the host for the engine's run) opened. An agent's own
    // ask (`request.ask`) and any origin this build does not know need a tap.
    if !matches!(&request.origin, None | Some(RequestOrigin::Engine)) {
        return Some("an agent's own ask needs a tap");
    }
    if request.request_id.as_str().starts_with(MCP_PROMPT_PREFIX) {
        return Some("a request of an external server needs a tap");
    }
    if goat2_contracts::is_control_approval(&request.request_id) {
        return Some("a change to GOAT itself needs a tap");
    }
    // Phone authentication waits are `handoff` requests, excluded above.
    if request.computer_use_app.is_some() {
        return Some("computer use grants need a tap");
    }
    // A person's computer use card and a bot escalation (answered only through the escalation
    // path, which runs the approved delivery) need a tap, local or not.
    if host_only(request) {
        return Some("this card needs a tap");
    }
    if caller == ChatApprovalCaller::Other {
        return Some("chat approval needs the owner's app or owner phone");
    }
    for token in request_tokens(request) {
        if crate::control::settings::is_person_only(&token) {
            return Some("a person-only setting needs a tap");
        }
        if names_explicit_card_path(&token) {
            return Some("this action always needs a tap");
        }
        if goat2_host_cua::approvals::is_excluded(&token)
            || goat2_host_cua::manifest::is_sensitive_application(token.trim())
        {
            return Some("an app computer use excludes needs a tap");
        }
        let lower = token.to_ascii_lowercase();
        if lower.contains("connector.install")
            || lower.contains("connector_install")
            || lower.contains("connectors.install")
            || lower.contains("install_preview")
        {
            return Some("a connector install needs a tap");
        }
        match token_classification(&token) {
            ExternalSendClassification::PermanentEmailDeletion
            | ExternalSendClassification::GmailDraftToSend
            | ExternalSendClassification::CreditSpendConfirmation
            | ExternalSendClassification::HighRiskOneShot => {
                return Some("this action needs a tap");
            }
            ExternalSendClassification::None
            | ExternalSendClassification::ExternalMessageOrInvite => {}
        }
    }
    None
}

/// Who authored a chat approval, read from the command path (gate 1a's input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredBy {
    pub source: InputSource,
    pub created_by: Option<goat2_contracts::Actor>,
    pub sender_thread_id: Option<goat2_contracts::ThreadId>,
    pub creation_source: Option<goat2_contracts::CreationSource>,
}

/// Authorship of a chat approval from the command path: text from a UI socket is the person's;
/// anything else is the system's. Inside an agent's code cell call or another machine's write
/// (task-locals the MCP router and the remote dispatch set) it is an agent's, whatever socket
/// carried it.
pub fn input_provenance(from_ui_socket: bool, from_phone: bool) -> AuthoredBy {
    let code_cell = crate::mcp::code_run::current_active_code_cell().is_some();
    let remote_write = crate::remote_symmetry::call_ceiling().is_some();
    let agent = code_cell || remote_write;
    AuthoredBy {
        source: if from_ui_socket && !agent {
            InputSource::User
        } else {
            InputSource::System
        },
        created_by: agent.then_some(goat2_contracts::Actor::Agent),
        sender_thread_id: None,
        creation_source: if code_cell {
            Some(goat2_contracts::CreationSource::Mcp)
        } else if from_phone {
            Some(goat2_contracts::CreationSource::Mobile)
        } else if from_ui_socket {
            Some(goat2_contracts::CreationSource::Web)
        } else {
            None
        },
    }
}

/// The chat approval command as the actor receives it.
#[derive(Debug, Clone)]
pub struct ChatApprovalCommand {
    pub text: String,
    pub binding: ChatApprovalTargetBinding,
    pub caller: ChatApprovalCaller,
    /// Gate 1a inputs: who authored the text.
    pub source: InputSource,
    pub created_by: Option<goat2_contracts::Actor>,
    pub sender_thread_id: Option<goat2_contracts::ThreadId>,
    pub creation_source: Option<goat2_contracts::CreationSource>,
}

/// Why the actor refused a chat approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatApprovalRefusal {
    /// Not exactly one approval or denial word: send it as a normal message.
    NotAPhrase,
    /// Not the owner's person-composed input from an owner session.
    NotOwner,
    /// The binding does not match the one open request, or it cannot be answered from chat.
    CardChanged(&'static str),
}

/// Gate checks that need no thread state: the word, both identity gates.
pub fn precheck(cmd: &ChatApprovalCommand) -> Result<RequestOutcome, ChatApprovalRefusal> {
    let outcome = classify(&cmd.text).ok_or(ChatApprovalRefusal::NotAPhrase)?;
    // Gate 1a: a person typed it.
    if !crate::connectors::provenance::is_person_composed_input(
        &cmd.source,
        cmd.created_by.as_ref(),
        cmd.sender_thread_id.as_ref(),
        cmd.creation_source.as_ref(),
    ) {
        return Err(ChatApprovalRefusal::NotOwner);
    }
    // Channel messages are person-written too, but never approve from chat.
    if !matches!(cmd.source, InputSource::User) && !ALLOW_CHANNEL_CHAT_APPROVAL {
        return Err(ChatApprovalRefusal::NotOwner);
    }
    // Gate 1b: a live owner session proved by the connection layer.
    if !matches!(
        cmd.caller,
        ChatApprovalCaller::LocalOwnerApp | ChatApprovalCaller::OwnerPhone
    ) {
        return Err(ChatApprovalRefusal::NotOwner);
    }
    Ok(outcome)
}

/// The authoritative match against the thread's open requests (run inside the actor).
pub fn match_open_request<'a>(
    open_requests: &'a [RequestOpened],
    binding: &ChatApprovalTargetBinding,
    caller: ChatApprovalCaller,
    now_ms: i64,
    host_only: impl Fn(&RequestOpened) -> bool,
) -> Result<&'a RequestOpened, ChatApprovalRefusal> {
    let [request] = open_requests else {
        return Err(ChatApprovalRefusal::CardChanged(
            "the thread must show exactly one open request",
        ));
    };
    if request.request_id != binding.request_id {
        return Err(ChatApprovalRefusal::CardChanged("another request is open"));
    }
    if content_hash(request) != binding.approval_content_hash {
        return Err(ChatApprovalRefusal::CardChanged(
            "the card's content changed",
        ));
    }
    let Some(revision) = card_revision(request) else {
        return Err(ChatApprovalRefusal::CardChanged(
            "the card has no opening time",
        ));
    };
    if revision != binding.card_revision {
        return Err(ChatApprovalRefusal::CardChanged("the card was reopened"));
    }
    // No request newer than the bound revision (a single open request already implies it; kept
    // explicit so a future change to the count rule cannot drop it).
    if open_requests
        .iter()
        .any(|r| card_revision(r).is_none_or(|rev| rev > binding.card_revision))
    {
        return Err(ChatApprovalRefusal::CardChanged("a newer request is open"));
    }
    let Some(expires) = expires_at_ms(request) else {
        return Err(ChatApprovalRefusal::CardChanged("the card has no expiry"));
    };
    if expires != binding.expires_at_ms {
        return Err(ChatApprovalRefusal::CardChanged(
            "the card's expiry changed",
        ));
    }
    if now_ms > expires {
        return Err(ChatApprovalRefusal::CardChanged("the card expired"));
    }
    if let Some(why) = ineligible_reason(request, caller, host_only) {
        return Err(ChatApprovalRefusal::CardChanged(why));
    }
    Ok(request)
}

/// The command a UI frame becomes: the session gate from the connection (`local_person`: the
/// owner's token UI; `phone_person`: a phone socket the ws layer admitted with owner trust) and
/// authorship read separately from the command path ([input_provenance]).
pub fn command(
    text: String,
    binding: ChatApprovalTargetBinding,
    local_person: bool,
    phone_person: bool,
) -> ChatApprovalCommand {
    let caller = if local_person {
        ChatApprovalCaller::LocalOwnerApp
    } else if phone_person {
        ChatApprovalCaller::OwnerPhone
    } else {
        ChatApprovalCaller::Other
    };
    let authored = input_provenance(local_person || phone_person, phone_person);
    ChatApprovalCommand {
        text,
        binding,
        caller,
        source: authored.source,
        created_by: authored.created_by,
        sender_thread_id: authored.sender_thread_id,
        creation_source: authored.creation_source,
    }
}

/// The command refusal for a [ChatApprovalRefusal] (never says which check failed).
pub fn refusal(refused: ChatApprovalRefusal) -> Refusal {
    match refused {
        ChatApprovalRefusal::NotAPhrase => Refusal::new(
            Reason::InvalidParams,
            "not an approval or denial word; send it as a message",
        ),
        ChatApprovalRefusal::NotOwner => Refusal::new(
            Reason::NotAllowed,
            "chat approval works only in your own GOAT app or on your owner phone",
        ),
        ChatApprovalRefusal::CardChanged(_) => Refusal::new(Reason::InvalidRequest, CARD_CHANGED),
    }
}

/// Everything the thread's actor checks before it answers: the word, both identity gates and the
/// authoritative match against its open requests. Returns the request and the single-use outcome.
pub fn authorize(
    open_requests: &[RequestOpened],
    cmd: &ChatApprovalCommand,
    now_ms: i64,
    host_only: impl Fn(&RequestOpened) -> bool,
) -> Result<(goat2_contracts::RequestId, RequestOutcome), Refusal> {
    let outcome = precheck(cmd).map_err(refusal)?;
    match match_open_request(open_requests, &cmd.binding, cmd.caller, now_ms, host_only) {
        Ok(request) => Ok((request.request_id.clone(), outcome)),
        Err(refused) => {
            if let ChatApprovalRefusal::CardChanged(why) = &refused {
                tracing::info!(why, "chat approval refused");
            }
            Err(refusal(refused))
        }
    }
}

#[cfg(test)]
#[path = "chat_approval_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "chat_approval_boundary_tests.rs"]
mod boundary_tests;
