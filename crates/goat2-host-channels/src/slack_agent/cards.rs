//! Request cards in Slack: the Block Kit card for an open request and the request resolution a
//! button click asks for. Moved out of goat2-host-core (`channels::slack_runtime::agent`, host-core
//! Wave C); the host posts, updates and resolves.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2, `apps/server/src/channels/slack/`)
//! `slackMessageFormatting.ts:114-184` slackChoiceBlocks: one section with the text and one
//! `actions` block of plain-text buttons (label cut to 75 characters with an ellipsis, section to
//! 3000, value at most 2000, `emoji: false`). Adapted: the action ids are this host's
//! `goat_request_*` and the value names the request, so a click answers the request itself.

use std::borrow::Borrow;
use std::time::Duration;

use goat2_contracts::{
    ApprovalDecision, ItemId, RequestId, RequestKind, RequestOpened, RequestOutcome, TurnItem,
    TurnItemBody, UserInputQuestion,
};
use goat2_host_kit::inline_marks::strip_inline_marks;
use serde_json::{Value, json};

use super::{
    ACTION_APPROVE, ACTION_APPROVE_SESSION, ACTION_DENY, ACTION_OPTION, BUTTON_TEXT_LIMIT,
    BUTTON_VALUE_LIMIT, MAX_BUTTONS, SECTION_TEXT_LIMIT,
};
use crate::slack::conversations::SlackPostedCard;
use crate::slack_transport::SlackTransportError;

/// Minimal non-sensitive status notice posted in a shared public or multi-user Slack channel
/// when an execution/tool approval is routed to the authorized approver's DM.
pub const SHARED_CHANNEL_APPROVAL_DM_NOTICE: &str = "Waiting for approver confirmation in DM.";

/// Minimal non-sensitive fallback notice posted in a shared channel when no authorized Slack
/// approver DM can be opened (fails closed without leaking command arguments, paths, or secrets).
pub const SHARED_CHANNEL_APPROVAL_GOAT_NOTICE: &str =
    "Approval required. Open GOAT to review and confirm.";

/// A request card this host posted (until it is settled).
#[derive(Debug, Clone)]
pub struct Card {
    pub channel_id: String,
    pub ts: String,
    pub text: String,
    /// A question card's question (its buttons are this question's options).
    pub question: Option<UserInputQuestion>,
    /// Authorized Slack approver user ID when an execution approval card was routed to DM.
    pub approver_user_id: Option<String>,
    /// Originating shared channel holding the minimal "Waiting for approver confirmation in DM" notice.
    pub notice_channel_id: Option<String>,
    /// Message timestamp of the minimal shared-channel notice.
    pub notice_ts: Option<String>,
}

impl From<SlackPostedCard> for Card {
    fn from(card: SlackPostedCard) -> Self {
        Self {
            channel_id: card.channel_id,
            ts: card.ts,
            text: card.text,
            question: card.question,
            approver_user_id: card.approver_user_id,
            notice_channel_id: card.notice_channel_id,
            notice_ts: card.notice_ts,
        }
    }
}

impl From<&Card> for SlackPostedCard {
    fn from(card: &Card) -> Self {
        Self {
            channel_id: card.channel_id.clone(),
            ts: card.ts.clone(),
            text: card.text.clone(),
            question: card.question.clone(),
            approver_user_id: card.approver_user_id.clone(),
            notice_channel_id: card.notice_channel_id.clone(),
            notice_ts: card.notice_ts.clone(),
        }
    }
}

/// True when `channel_id` is a shared public or multi-user Slack channel (not a 1:1 DM `D...`).
pub fn is_shared_channel(channel_id: &str) -> bool {
    !channel_id.is_empty() && !channel_id.starts_with('D')
}

/// True when an execution/tool approval triggered in `channel_id` must be delivered strictly to
/// the authorized approver's DM instead of the shared channel.
pub fn requires_approver_dm(request: &RequestOpened, channel_id: &str) -> bool {
    request.kind == RequestKind::Approval && !is_goat_only(request) && is_shared_channel(channel_id)
}

/// Minimal non-sensitive status notice posted in the originating shared channel: zero raw command
/// arguments, paths, secrets, or interactive buttons.
pub fn shared_channel_approval_notice() -> (Value, String) {
    let text = SHARED_CHANNEL_APPROVAL_DM_NOTICE.to_owned();
    (json!([section(&text)]), text)
}

/// Minimal non-sensitive fallback notice posted when a shared-channel approval cannot open a DM
/// with an authorized approver: fails closed with zero raw command details.
pub fn shared_channel_approval_goat_notice() -> (Value, String) {
    let text = SHARED_CHANNEL_APPROVAL_GOAT_NOTICE.to_owned();
    (json!([section(&text)]), text)
}

/// Prefixes a DM-routed approval card with the originating shared channel reference so the
/// approver knows which channel requested confirmation.
pub fn with_origin_channel_header(text: &str, origin_channel_id: &str) -> String {
    if let Some(rest) = text.strip_prefix("*Approval needed*\n") {
        format!("*Approval needed* (from <#{origin_channel_id}>)\n{rest}")
    } else {
        format!("*Approval needed* (from <#{origin_channel_id}>)\n{text}")
    }
}

/// A card that surely never reached Slack is tried again on its own while its request is open
/// (and the bridge runs): 1 s doubling to at most a minute apart, or when Slack's retry-after says.
pub const CARD_RETRY_BASE: Duration = Duration::from_secs(1);
pub const CARD_RETRY_MAX: Duration = Duration::from_secs(60);
/// A safety bound on Slack's retry-after only.
pub const RETRY_AFTER_MAX: Duration = Duration::from_secs(60 * 60);

/// How long the `attempt`th failed post of a card waits before the next ([CARD_RETRY_BASE]).
pub fn card_retry_delay(attempt: u32, retry_after_ms: Option<u64>) -> Duration {
    let backoff = CARD_RETRY_BASE
        .saturating_mul(1 << attempt.saturating_sub(1).min(6))
        .min(CARD_RETRY_MAX);
    retry_after_ms
        .map(Duration::from_millis)
        .map_or(backoff, |after| after.min(RETRY_AFTER_MAX))
}

/// The text of a request's card without inline mark syntax. An approval keeps its text: it shows a command, exactly as
/// it would run.
pub fn card_text(request: &RequestOpened, text: &str) -> String {
    match request.kind {
        RequestKind::Approval => text.to_owned(),
        _ => strip_inline_marks(text).into_owned(),
    }
}

/// A card's Block Kit blocks (its text, and its buttons if any) and the post's plain `text`.
pub fn card_message(request: &RequestOpened, text: &str, buttons: &[Value]) -> (Value, String) {
    let blocks = if buttons.is_empty() {
        json!([section(text)])
    } else {
        json!([
            section(text),
            { "type": "actions", "block_id": "goat_request", "elements": buttons },
        ])
    };
    let lead =
        if is_goat_only(request) || (request.kind == RequestKind::Question && buttons.is_empty()) {
            "Needs you in GOAT:"
        } else if request.kind == RequestKind::Approval {
            "Approval needed:"
        } else {
            "Question:"
        };
    let fallback = if request.kind == RequestKind::Secret {
        "Needs you in GOAT: Open GOAT to enter the requested secret securely.".to_owned()
    } else {
        format!("{lead} {}", card_text(request, request.summary.trim()))
    };
    (blocks, clamp(&fallback, SECTION_TEXT_LIMIT))
}

/// Slack refused the bot's name (no `chat:write.customize`): nothing was posted.
pub fn refused_scope(answer: &Result<Value, SlackTransportError>) -> bool {
    answer.as_ref().is_ok_and(|a| {
        a.get("outcome").and_then(Value::as_str) == Some("permanent")
            && a.get("code").and_then(Value::as_str) == Some("missing_scope")
    })
}

pub fn clamp(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Slack mrkdwn control characters (`&`, `<`, `>`).
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn button(action_id: &str, label: &str, value: &Value, style: Option<&str>) -> Option<Value> {
    let value = value.to_string();
    if label.trim().is_empty() || value.len() > BUTTON_VALUE_LIMIT {
        return None;
    }
    let mut button = json!({
        "type": "button",
        "action_id": action_id,
        "value": value,
        "text": { "type": "plain_text", "text": clamp(label.trim(), BUTTON_TEXT_LIMIT), "emoji": false },
    });
    if let Some(style) = style {
        button["style"] = json!(style);
    }
    Some(button)
}

pub fn section(text: &str) -> Value {
    json!({ "type": "section", "text": { "type": "mrkdwn", "text": clamp(text, SECTION_TEXT_LIMIT) } })
}

pub fn questions_in(item: &TurnItem) -> Option<Vec<UserInputQuestion>> {
    match &item.body {
        TurnItemBody::UserInputRequest { questions, .. } => Some(questions.clone()),
        _ => None,
    }
}

/// All questions a request asks, from the request itself, the waiting item filed just before it
/// (`filed`, an `item.completed` line the scan read), a running item (`running`: the host's live
/// copy of the item the request names), or its restart copy.
pub fn questions_of<I: Borrow<TurnItem>>(
    request: &RequestOpened,
    filed: Option<&TurnItem>,
    running: impl FnOnce(&ItemId) -> Option<I>,
) -> Option<Vec<UserInputQuestion>> {
    request
        .item
        .as_deref()
        .and_then(questions_in)
        .or_else(|| filed.and_then(questions_in))
        .or_else(|| {
            request
                .item_id
                .as_ref()
                .and_then(running)
                .and_then(|item| questions_in(item.borrow()))
        })
        .or_else(|| request.restart_questions.clone())
}

/// The single-choice question a request asks, when it can be answered with one row of Slack
/// buttons; multi-question, multi-select, and free-text questions return `None` here and post a
/// safe `"Needs you in GOAT"` fallback card instead.
pub fn question_of<I: Borrow<TurnItem>>(
    request: &RequestOpened,
    filed: Option<&TurnItem>,
    running: impl FnOnce(&ItemId) -> Option<I>,
) -> Option<UserInputQuestion> {
    single_choice(questions_of(request, filed, running)?)
}

pub fn single_choice(questions: Vec<UserInputQuestion>) -> Option<UserInputQuestion> {
    // One single-choice question maps to one row of buttons; anything else is answered in GOAT.
    match questions.as_slice() {
        [only] if !only.options.is_empty() && only.multi_select != Some(true) => Some(only.clone()),
        _ => None,
    }
}

/// Safe button-less `"Needs you in GOAT"` fallback copy for `RequestKind::Question` requests that
/// cannot be rendered as one row of Slack buttons (multi-question, multi-select, or free-text).
pub fn question_fallback_text(
    summary: &str,
    context: &str,
    questions: Option<&[UserInputQuestion]>,
) -> String {
    let detail = match questions {
        Some([only]) => {
            let prompt = escape(only.question.trim());
            if !prompt.is_empty() && prompt != summary {
                if summary.is_empty() {
                    prompt
                } else {
                    format!("{summary}\n{prompt}")
                }
            } else {
                summary.to_owned()
            }
        }
        Some(many) if many.len() > 1 => {
            let count = many.len();
            let first = many
                .first()
                .map(|q| escape(q.question.trim()))
                .unwrap_or_default();
            if summary.is_empty() {
                if first.is_empty() {
                    format!("{count} questions need your input.")
                } else {
                    format!("{first} (+{} more)", count - 1)
                }
            } else {
                format!("{summary} ({count} questions)")
            }
        }
        _ => summary.to_owned(),
    };
    let body = if detail.is_empty() {
        if context.is_empty() {
            "A question needs your input.".to_owned()
        } else {
            context.trim_start_matches('\n').to_owned()
        }
    } else {
        format!("{detail}{context}")
    };
    format!("*Needs you in GOAT*\n{body}\nOpen GOAT to answer and continue.")
}

/// Whether a request is posted to Slack as a safe button-less "Needs you in GOAT" notice
/// rather than interactive Slack buttons (secrets/credentials/handoffs/sign-ins and changes to GOAT itself must stay in GOAT).
pub fn is_goat_only(request: &RequestOpened) -> bool {
    matches!(
        request.kind,
        RequestKind::Secret | RequestKind::Handoff | RequestKind::Signin | RequestKind::Resend
    ) || goat2_contracts::is_control_approval(&request.request_id)
}

/// Whether the approval request allows a session-scoped grant (`AcceptForSession`). Fails closed
/// (`false`) for code-cell approvals (`goat_call`/`goat_run`) and whenever `item` or `options` is
/// absent (e.g., CUA sensitive actions, human-pause resumes, or TCC permission asks) — only
/// exposing `AcceptForSession` when explicitly offered in the request's options.
pub fn approval_allows_session(request: &RequestOpened, filed: Option<&TurnItem>) -> bool {
    if request.code_cell_approval.is_some() {
        return false;
    }
    let item = request.item.as_deref().or(filed);
    match item.map(|item| &item.body) {
        Some(TurnItemBody::ApprovalRequest {
            options: Some(options),
            ..
        }) => options
            .iter()
            .any(|opt| opt.decision == ApprovalDecision::AcceptForSession),
        _ => false,
    }
}

/// The card for an open request: its text, buttons and (a question card) question. None = Slack
/// cannot post a card for it. `running` is asked for the request's live item only when a question
/// request carries no copy of its questions.
pub fn card_of<I: Borrow<TurnItem>>(
    request: &RequestOpened,
    filed: Option<&TurnItem>,
    running: impl FnOnce(&ItemId) -> Option<I>,
) -> Option<(String, Vec<Value>, Option<UserInputQuestion>)> {
    let id = request.request_id.as_str();
    let context = request
        .context
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .map(|c| format!("\n{}", escape(c.trim())))
        .unwrap_or_default();
    let summary = escape(request.summary.trim());
    let mut asked = None;
    let (text, buttons): (String, Vec<Option<Value>>) = match &request.kind {
        // The click is the person's signature on a change to GOAT, so it is made in GOAT. The plan stays there too.
        RequestKind::Approval if is_goat_only(request) => (
            format!("*Needs you in GOAT*\n{summary}\nOpen GOAT to see the changes and to approve them."),
            Vec::new(),
        ),
        RequestKind::Approval => {
            let mut btns = vec![button(
                ACTION_APPROVE,
                "Approve",
                &json!({ "r": id }),
                Some("primary"),
            )];
            if approval_allows_session(request, filed) {
                btns.push(button(
                    ACTION_APPROVE_SESSION,
                    "Allow for session",
                    &json!({ "r": id }),
                    None,
                ));
            }
            btns.push(button(
                ACTION_DENY,
                "Deny",
                &json!({ "r": id }),
                Some("danger"),
            ));
            (format!("*Approval needed*\n{summary}{context}"), btns)
        }
        RequestKind::Decision => (
            format!("*{summary}*{context}"),
            request
                .options
                .iter()
                .flatten()
                .enumerate()
                .map(|(n, option)| {
                    button(
                        &format!("{ACTION_OPTION}_{}", n + 1),
                        &option.label,
                        &json!({ "r": id, "c": option.id }),
                        None,
                    )
                })
                .collect(),
        ),
        RequestKind::Question => {
            let questions = questions_of(request, filed, running);
            let interactive = questions
                .as_deref()
                .and_then(|qs| single_choice(qs.to_vec()))
                .and_then(|question| {
                    let btns: Vec<Value> = question
                        .options
                        .iter()
                        .enumerate()
                        .filter_map(|(n, option)| {
                            button(
                                &format!("{ACTION_OPTION}_{}", n + 1),
                                &option.label,
                                &json!({ "r": id, "q": question.id, "c": n }),
                                None,
                            )
                        })
                        .take(MAX_BUTTONS)
                        .collect();
                    if btns.is_empty() {
                        None
                    } else {
                        let heading = if question.header.trim().is_empty() {
                            summary.clone()
                        } else {
                            escape(question.header.trim())
                        };
                        let text = format!("*{heading}*\n{}", escape(question.question.trim()));
                        Some((text, btns, question))
                    }
                });
            match interactive {
                Some((text, btns, question)) => {
                    asked = Some(question);
                    (text, btns.into_iter().map(Some).collect())
                }
                None => (
                    question_fallback_text(&summary, &context, questions.as_deref()),
                    Vec::new(),
                ),
            }
        }
        // Safe fallback notices for requests that must be answered directly in GOAT (never solicit
        // passwords, 2FA codes, or credentials in Slack).
        RequestKind::Secret => (
            "*Needs you in GOAT*\nA secret or credential is needed to continue. Open GOAT to enter it securely — never share passwords, 2FA codes, or secrets in Slack.".to_owned(),
            Vec::new(),
        ),
        RequestKind::Handoff => (
            format!("*Needs you in GOAT*\n{summary}{context}\nOpen GOAT to take over and continue."),
            Vec::new(),
        ),
        RequestKind::Signin => (
            format!("*Needs you in GOAT*\nSign-in is required to continue: {summary}\nOpen GOAT to complete sign-in."),
            Vec::new(),
        ),
        RequestKind::Resend => (
            format!("*Needs you in GOAT*\n{summary}{context}\nOpen GOAT to review and confirm."),
            Vec::new(),
        ),
        _ => return None,
    };
    let buttons: Vec<Value> = buttons.into_iter().flatten().take(MAX_BUTTONS).collect();
    if buttons.is_empty() && !is_goat_only(request) && request.kind != RequestKind::Question {
        return None;
    }
    Some((text, buttons, asked))
}

/// A click's answer to an open request, field for field the host's request resolution
/// (goat2-host-core `core::actor::Resolution`), which the host builds from it.
#[derive(Debug, Clone)]
pub struct ClickResolution {
    pub request_id: RequestId,
    pub outcome: RequestOutcome,
    pub option_id: Option<String>,
    pub text: Option<String>,
    pub answers: Option<serde_json::Map<String, Value>>,
    /// Who answered: the Slack user who clicked.
    pub answered_by: Option<String>,
}

pub fn is_option_action(action_id: &str) -> bool {
    action_id.strip_prefix(ACTION_OPTION).is_some_and(|rest| {
        rest.strip_prefix('_')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

pub fn resolution(request: &RequestOpened, outcome: RequestOutcome, user: &str) -> ClickResolution {
    ClickResolution {
        request_id: request.request_id.clone(),
        outcome,
        option_id: None,
        text: None,
        answers: None,
        answered_by: Some(format!("Slack user <@{user}>")),
    }
}

/// What a click asks for, checked against the request it names. None = the click does not fit
/// the request (an approve on a question, an option the request does not offer).
pub fn resolution_of(
    request: &RequestOpened,
    question: Option<&UserInputQuestion>,
    action_id: &str,
    value: &Value,
    user: &str,
) -> Option<(ClickResolution, String)> {
    if is_goat_only(request) {
        return None;
    }
    match &request.kind {
        RequestKind::Approval if action_id == ACTION_APPROVE => Some((
            resolution(request, RequestOutcome::Accept, user),
            format!("✅ Approved by <@{user}>."),
        )),
        RequestKind::Approval if action_id == ACTION_APPROVE_SESSION => Some((
            resolution(request, RequestOutcome::AcceptForSession, user),
            format!("✅ Approved for this session by <@{user}>."),
        )),
        RequestKind::Approval if action_id == ACTION_DENY => Some((
            resolution(request, RequestOutcome::Decline, user),
            format!("❌ Denied by <@{user}>."),
        )),
        RequestKind::Decision if is_option_action(action_id) => {
            let chosen = value.get("c").and_then(Value::as_str)?;
            let option = request.options.iter().flatten().find(|o| o.id == chosen)?;
            let mut decided = resolution(request, RequestOutcome::Decided, user);
            decided.option_id = Some(option.id.clone());
            Some((
                decided,
                format!("☑️ <@{user}> chose *{}*.", escape(&option.label)),
            ))
        }
        RequestKind::Question if is_option_action(action_id) => {
            let question = question?;
            if value.get("q").and_then(Value::as_str) != Some(question.id.as_str()) {
                return None;
            }
            let index = usize::try_from(value.get("c").and_then(Value::as_u64)?).ok()?;
            let option = question.options.get(index)?;
            let mut answers = serde_json::Map::new();
            answers.insert(question.id.clone(), json!(option.label));
            let mut answered = resolution(request, RequestOutcome::Answered, user);
            answered.answers = Some(answers);
            Some((
                answered,
                format!("☑️ <@{user}> answered *{}*.", escape(&option.label)),
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::ThreadId;

    use super::*;

    #[test]
    fn button_labels_and_values_are_bounded_like_v1() {
        let long = "x".repeat(200);
        let b = button(ACTION_APPROVE, &long, &json!({ "r": "req" }), None).unwrap();
        let label = b["text"]["text"].as_str().unwrap();
        assert_eq!(label.chars().count(), BUTTON_TEXT_LIMIT);
        assert!(label.ends_with('…'));
        assert_eq!(b["text"]["emoji"], false);
        assert!(
            button(
                ACTION_APPROVE,
                "ok",
                &json!({ "r": "x".repeat(2100) }),
                None
            )
            .is_none()
        );
        assert_eq!(escape("a <b> & c"), "a &lt;b&gt; &amp; c");
        assert!(is_option_action("goat_request_option_3"));
        assert!(!is_option_action("goat_request_option"));
        assert!(!is_option_action("goat_request_option_x"));
    }
    #[test]
    fn slack_fallback_cards_and_accept_for_session_resolution() {
        let make_req = |kind: &str, summary: &str| -> RequestOpened {
            serde_json::from_value(json!({
                "requestId": "req-1",
                "runId": "run-1",
                "itemId": null,
                "kind": kind,
                "summary": summary,
                "context": "ctx details",
            }))
            .unwrap()
        };
        let approval = make_req("approval", "Run cargo test");
        let (res, msg) =
            resolution_of(&approval, None, ACTION_APPROVE_SESSION, &json!({}), "U1").unwrap();
        assert_eq!(res.outcome, RequestOutcome::AcceptForSession);
        assert!(msg.contains("session"), "{msg}");

        for (kind_str, kind) in [
            ("secret", RequestKind::Secret),
            ("handoff", RequestKind::Handoff),
            ("signin", RequestKind::Signin),
            ("resend", RequestKind::Resend),
        ] {
            assert!(is_goat_only(&make_req(kind_str, "Sensitive")), "{kind:?}");
            assert!(
                resolution_of(
                    &make_req(kind_str, "Sensitive"),
                    None,
                    ACTION_APPROVE,
                    &json!({}),
                    "U1"
                )
                .is_none(),
                "fallback kinds must never accept Slack approve clicks"
            );
        }

        // A change to GOAT itself is approved in GOAT: no button here, no plan here, and no click counts.
        let mut control = make_req("approval", "Let this agent make 1 change to GOAT?");
        control.request_id = goat2_contracts::RequestId::new("grant_control_1");
        let (text, buttons, _) = card_of(&control, None, |_| None::<TurnItem>).unwrap();
        assert!(
            buttons.is_empty() && text.contains("Needs you in GOAT"),
            "{text}"
        );
        assert!(!text.contains("ctx details"), "{text}");
        let (_, fallback) = card_message(&control, &text, &buttons);
        assert!(fallback.starts_with("Needs you in GOAT:"), "{fallback}");
        for action in [ACTION_APPROVE, ACTION_APPROVE_SESSION, ACTION_DENY] {
            assert!(resolution_of(&control, None, action, &json!({}), "U1").is_none());
        }

        let suppressed_item = TurnItem {
            id: goat2_contracts::ItemId::new("it-1"),
            thread_id: ThreadId::new("t-1"),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Waiting,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-06T00:00:00Z".into(),
            body: TurnItemBody::ApprovalRequest {
                request_id: goat2_contracts::RequestId::new("req-1"),
                request_kind: goat2_contracts::ProviderRequestKind::Command,
                prompt: Some("goat_call".into()),
                reason: None,
                options: Some(vec![
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Accept,
                        label: "Approve".into(),
                        warning: None,
                    },
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Decline,
                        label: "Decline".into(),
                        warning: None,
                    },
                ]),
                exact: false,
            },
        };
        assert!(!approval_allows_session(&approval, Some(&suppressed_item)));
        // Fail closed when item or options is None (CUA sensitive actions, human-pause resumes,
        // TCC permission asks, or item-less approvals).
        assert!(!approval_allows_session(&approval, None));

        let mut no_options_item = suppressed_item.clone();
        no_options_item.body = TurnItemBody::ApprovalRequest {
            request_id: goat2_contracts::RequestId::new("req-1"),
            request_kind: goat2_contracts::ProviderRequestKind::Command,
            prompt: Some("cua_action".into()),
            reason: None,
            options: None,
            exact: false,
        };
        assert!(!approval_allows_session(&approval, Some(&no_options_item)));

        let mut session_allowed_item = suppressed_item.clone();
        session_allowed_item.body = TurnItemBody::ApprovalRequest {
            request_id: goat2_contracts::RequestId::new("req-1"),
            request_kind: goat2_contracts::ProviderRequestKind::Command,
            prompt: Some("Run cargo test".into()),
            reason: None,
            options: Some(vec![
                goat2_contracts::ApprovalOption {
                    decision: goat2_contracts::ApprovalDecision::Accept,
                    label: "Approve".into(),
                    warning: None,
                },
                goat2_contracts::ApprovalOption {
                    decision: goat2_contracts::ApprovalDecision::AcceptForSession,
                    label: "Allow for session".into(),
                    warning: None,
                },
                goat2_contracts::ApprovalOption {
                    decision: goat2_contracts::ApprovalDecision::Decline,
                    label: "Decline".into(),
                    warning: None,
                },
            ]),
            exact: false,
        };
        assert!(approval_allows_session(
            &approval,
            Some(&session_allowed_item)
        ));

        let mut code_cell_req = approval.clone();
        code_cell_req.code_cell_approval = Some(Box::new(goat2_contracts::CodeCellApprovalMeta {
            cell_id: "cell-1".into(),
            lineage_id: "lin-1".into(),
            blocked_step: 1,
            blocked_path: "goat_run".into(),
            blocked_line: None,
            blocked_args_summary: None,
            completed_steps: Vec::new(),
            script_blob_id: None,
        }));
        assert!(!approval_allows_session(&code_cell_req, None));
        assert!(!approval_allows_session(
            &code_cell_req,
            Some(&session_allowed_item)
        ));
    }

    #[test]
    fn shared_channel_approvals_require_approver_dm_and_emit_secret_free_notice() {
        let make_req = |kind: &str, id: &str| -> RequestOpened {
            serde_json::from_value(json!({
                "requestId": id,
                "runId": "run-1",
                "itemId": null,
                "kind": kind,
                "summary": "rm -rf /srv/prod --token=secret_abc123",
                "context": "/etc/secrets/key.pem",
            }))
            .unwrap()
        };
        let approval = make_req("approval", "req-exec-1");
        assert!(requires_approver_dm(&approval, "C0123456789"));
        assert!(requires_approver_dm(&approval, "G0123456789"));
        assert!(!requires_approver_dm(&approval, "D0123456789"));
        assert!(!requires_approver_dm(
            &make_req("question", "req-q"),
            "C0123456789"
        ));
        assert!(!requires_approver_dm(
            &make_req("approval", "grant_control_9"),
            "C0123456789"
        ));

        let (blocks, fallback) = shared_channel_approval_notice();
        assert_eq!(fallback, SHARED_CHANNEL_APPROVAL_DM_NOTICE);
        let rendered = blocks.to_string();
        assert!(rendered.contains("Waiting for approver confirmation in DM"));
        assert!(!rendered.contains("rm -rf"));
        assert!(!rendered.contains("secret_abc123"));
        assert!(!rendered.contains("/etc/secrets"));
        assert!(!rendered.contains("actions"));
    }
}
