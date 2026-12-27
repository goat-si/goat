//! Automatic approval reviews and what Codex says about its own operation, told as notices.

use goat2_contracts::{AutoReviewDecision, NoticeSeverity};

use super::*;
use crate::protocol::server::{AutoReview, McpStartupStatus, ModelRerouted, SafetyBuffering};

/// Longest name (a hook event, a model, a server) and longest detail a notice quotes.
pub(in crate::engine) const MAX_NAME_CHARS: usize = 64;
pub(in crate::engine) const MAX_DETAIL_CHARS: usize = 500;
/// Notices kept for the next turn, and keys remembered so one is told once per session.
const MAX_WAITING: usize = 16;
const MAX_TOLD: usize = 256;
/// Codex repeats each denial as a warning that starts so; the denial has its own notice.
const REPEATED_DENIAL: &str = "Automatic approval review denied (";

/// What the reviews of the running turn decided, by item, and the notices it already told.
#[derive(Default)]
pub(in crate::engine) struct TurnReviews {
    decisions: HashMap<String, AutoReviewDecision>,
    told: HashSet<String>,
}

struct Notice {
    key: String,
    title: String,
    message: String,
    severity: NoticeSeverity,
}

/// Notices that came with no turn to show them in: the next turn tells them.
#[derive(Default)]
pub(in crate::engine) struct SessionNotices {
    waiting: Vec<Notice>,
    told: HashSet<String>,
}

/// Text from Codex for a notice: secrets and the private home out, one line, at most `max`
/// characters.
pub(in crate::engine) fn notice_text(
    redact: &Redactor,
    output: &crate::output::OutputRedaction,
    raw: &str,
    max: usize,
) -> String {
    let scrubbed = output.scrub_output_text(&redact.diagnostic(raw.trim()));
    let line: String = scrubbed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.trim();
    if line.chars().count() <= max {
        return line.to_owned();
    }
    let mut cut: String = line.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

fn action_name(kind: Option<&str>) -> &'static str {
    match kind {
        Some("command" | "execve") => "a command",
        Some("writeStdin") => "input to a running command",
        Some("applyPatch") => "a file change",
        Some("networkAccess") => "network access",
        Some("mcpToolCall") => "a tool call",
        Some("requestPermissions") => "extra permissions",
        _ => "an action",
    }
}

impl Actor {
    fn notice_text(&self, raw: &str, max: usize) -> String {
        notice_text(&self.redact, &self.output_redaction, raw, max)
    }

    /// A finished automatic review: its decision goes on the reviewed item, and one that stopped
    /// the action is told.
    pub(in crate::engine) fn on_review_completed(&mut self, n: AutoReview) {
        let child = n.thread_id != self.codex_thread;
        let decision = crate::items::auto_review_decision(&n.review.status);
        if !child
            && let Some(decision) = decision
            && let Some(item) = &n.target_item_id
            && let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id)
        {
            // One item can have several reviews (each program a script starts): a denial stays.
            let kept = owned
                .reviews
                .decisions
                .entry(item.clone())
                .or_insert(decision);
            if decision == AutoReviewDecision::Denied {
                *kept = decision;
            }
        }
        let outcome = match n.review.status.as_str() {
            "denied" => "denied",
            "timedOut" => "timed out on",
            _ => return,
        };
        let action = action_name(n.action.get("type").and_then(Value::as_str));
        let whose = if child { " of a subagent" } else { "" };
        let risk = match n.review.risk_level.as_deref() {
            Some(risk @ ("low" | "medium" | "high" | "critical")) => format!(" ({risk} risk)"),
            _ => String::new(),
        };
        let mut message = format!("Codex's automatic review {outcome} {action}{whose}{risk}.");
        let why = self.notice_text(
            n.review.rationale.as_deref().unwrap_or_default(),
            MAX_DETAIL_CHARS,
        );
        if !why.is_empty() {
            message.push(' ');
            message.push_str(&why);
        }
        self.tell(Notice {
            key: format!("review:{}", n.review_id),
            title: "Automatic review".into(),
            message,
            severity: NoticeSeverity::Warning,
        });
    }

    /// The decision of the reviews of a completed item.
    pub(in crate::engine) fn take_review(&mut self, item_id: &str) -> Option<AutoReviewDecision> {
        self.owned.as_mut()?.reviews.decisions.remove(item_id)
    }

    pub(in crate::engine) fn on_strict_review(&mut self, turn_id: &str) {
        if self.owned.as_ref().is_some_and(|o| o.turn_id == turn_id) {
            self.tell(Notice {
                key: "strict-review".into(),
                title: "Automatic review".into(),
                message: "Codex now requires a strict review of the actions in this turn.".into(),
                severity: NoticeSeverity::Warning,
            });
        }
    }

    pub(in crate::engine) fn on_guardian_warning(&mut self, message: &str) {
        if message.trim_start().starts_with(REPEATED_DENIAL) {
            return;
        }
        let message = self.notice_text(message, MAX_DETAIL_CHARS);
        if !message.is_empty() {
            self.tell(Notice {
                key: format!("guardian:{message}"),
                title: "Automatic review".into(),
                message,
                severity: NoticeSeverity::Warning,
            });
        }
    }

    pub(in crate::engine) fn on_model_rerouted(&mut self, n: &ModelRerouted) {
        if self.owned.as_ref().is_none_or(|o| o.turn_id != n.turn_id) {
            return;
        }
        let from = self.notice_text(&n.from_model, MAX_NAME_CHARS);
        let to = self.notice_text(&n.to_model, MAX_NAME_CHARS);
        let why = match n.reason.as_str() {
            "highRiskCyberActivity" => {
                " because it found signs of high-risk cyber activity".to_owned()
            }
            other => match self.notice_text(other, MAX_NAME_CHARS) {
                reason if reason.is_empty() => reason,
                reason => format!(" ({reason})"),
            },
        };
        self.tell(Notice {
            key: format!("rerouted:{from}:{to}"),
            title: "Model changed".into(),
            message: format!("Codex switched this turn from {from} to {to}{why}."),
            severity: NoticeSeverity::Warning,
        });
    }

    pub(in crate::engine) fn on_safety_buffering(&mut self, n: &SafetyBuffering) {
        if !n.show_buffering_ui || self.owned.as_ref().is_none_or(|o| o.turn_id != n.turn_id) {
            return;
        }
        let model = self.notice_text(&n.model, MAX_NAME_CHARS);
        self.tell(Notice {
            key: "safety-buffering".into(),
            title: "Safety check".into(),
            message: format!(
                "{model} runs extra safety checks on this turn, so it can take longer."
            ),
            severity: NoticeSeverity::Info,
        });
    }

    /// An MCP server of this thread failed to start, usually before the first turn. One that comes
    /// up before the notice was told is not told.
    pub(in crate::engine) fn on_mcp_startup(&mut self, n: &McpStartupStatus) {
        let key = format!("mcp:{}", n.name);
        match n.status.as_str() {
            "ready" => self.session_notices.waiting.retain(|w| w.key != key),
            "failed" => {
                let name = self.notice_text(&n.name, MAX_NAME_CHARS);
                let mut message = format!("The MCP server \"{name}\" did not start.");
                if n.failure_reason.as_deref() == Some("reauthenticationRequired") {
                    message.push_str(" It needs you to sign in again.");
                }
                let error =
                    self.notice_text(n.error.as_deref().unwrap_or_default(), MAX_DETAIL_CHARS);
                if !error.is_empty() {
                    message.push(' ');
                    message.push_str(&error);
                }
                self.tell_once_per_session(Notice {
                    key,
                    title: "MCP server".into(),
                    message,
                    severity: NoticeSeverity::Warning,
                });
            }
            _ => {}
        }
    }

    /// In the running turn, once per turn; without one, in the next.
    fn tell(&mut self, notice: Notice) {
        match self.owned.as_mut().filter(|o| o.started) {
            Some(owned) => {
                if owned.reviews.told.insert(notice.key) {
                    self.emit_notice("notice", notice.title, notice.message, notice.severity);
                }
            }
            None => self.keep_for_next_turn(notice),
        }
    }

    fn tell_once_per_session(&mut self, notice: Notice) {
        if !self.session_notices.told.contains(&notice.key) {
            self.keep_for_next_turn(notice);
            self.tell_waiting_notices();
        }
    }

    fn keep_for_next_turn(&mut self, notice: Notice) {
        let waiting = &mut self.session_notices.waiting;
        waiting.retain(|w| w.key != notice.key);
        if waiting.len() < MAX_WAITING {
            waiting.push(notice);
        }
    }

    /// Tells what waited for a turn once one runs.
    pub(in crate::engine) fn tell_waiting_notices(&mut self) {
        if self.session_notices.waiting.is_empty() || self.owned.as_ref().is_none_or(|o| !o.started)
        {
            return;
        }
        for notice in std::mem::take(&mut self.session_notices.waiting) {
            if self.session_notices.told.len() >= MAX_TOLD {
                self.session_notices.told.clear();
            }
            if self.session_notices.told.insert(notice.key) {
                self.emit_notice("notice", notice.title, notice.message, notice.severity);
            }
        }
    }

    /// A stored notice in the running turn, at the next position. `kind` starts its item id.
    pub(in crate::engine) fn emit_notice(
        &mut self,
        kind: &str,
        title: String,
        message: String,
        severity: NoticeSeverity,
    ) {
        let Some(owned) = self.owned.as_mut() else {
            return;
        };
        let ordinal = owned.ordinal;
        owned.ordinal += 1;
        let turn_id = owned.turn_id.clone();
        let ts = items::rfc3339_ms(now_ms());
        let item = TurnItem {
            id: ItemId::new(format!("{kind}:{turn_id}:{ordinal}")),
            thread_id: self.spec_thread.clone(),
            run_id: owned.run_id.clone(),
            provider_thread_id: Some(self.codex_thread.clone()),
            provider_turn_id: Some(turn_id.clone()),
            native_item_ref: None,
            parent_item_id: None,
            ordinal,
            status: TurnItemStatus::Completed,
            title: Some(title),
            started_at: Some(ts.clone()),
            completed_at: Some(ts.clone()),
            updated_at: ts,
            body: TurnItemBody::SystemNotice {
                message,
                severity: Some(severity),
            },
        };
        self.emit(EngineEvent::ItemCompleted {
            turn_id,
            item: Box::new(item),
            locator: None,
        });
    }
}
