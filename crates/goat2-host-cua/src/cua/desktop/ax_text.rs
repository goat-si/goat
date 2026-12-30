//! Never read, store, log or expose text from secure AX roles or subroles. Report
//! `ax_value_not_applied` (`NotSent`) only for a non-secure write differing from the old value
//! when complete, non-degraded readback proves both value and tree unchanged. Otherwise an
//! unverified write remains `Unknown` with possible commit.

use serde_json::{Map, Value, json};

use crate::cua::action_outcome::{
    ActionOutcomeInput, EffectKind, OutcomeStatus, classify_action_outcome,
};
use crate::cua::desktop::driver_replies::{DispatchCategory, DispatchResult};
use crate::cua::desktop::observe_read::DesktopRow;
use crate::cua::refusal_routing::RecoveryAction;
use crate::screen::app_port::{AppReply, Effect};

/// Maximum characters accepted in a structured AX text read payload (64 KiB cap).
pub const MAX_STRUCTURED_TEXT_CHARS: usize = 65_536;

/// Structured AX text read metadata produced by the macOS native helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredTextRead {
    pub text: String,
    pub character_count: usize,
    pub selected_text: Option<String>,
    pub selected_range: Option<(usize, usize)>,
    pub visible_range: Option<(usize, usize)>,
    pub insertion_point_line: Option<usize>,
    pub source: String,
    pub truncated: bool,
}

impl StructuredTextRead {
    /// Parses a helper `readStructuredText` result payload while enforcing the 64 KiB cap.
    pub fn from_helper_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let raw_text = obj.get("text").and_then(Value::as_str)?;
        let (text, cap_truncated) = if raw_text.chars().count() > MAX_STRUCTURED_TEXT_CHARS {
            (
                raw_text
                    .chars()
                    .take(MAX_STRUCTURED_TEXT_CHARS)
                    .collect::<String>(),
                true,
            )
        } else {
            (raw_text.to_owned(), false)
        };
        let range_of = |key: &str| -> Option<(usize, usize)> {
            let r = obj.get(key)?.as_object()?;
            let loc = usize::try_from(r.get("location")?.as_u64()?).ok()?;
            let len = usize::try_from(r.get("length")?.as_u64()?).ok()?;
            Some((loc, len))
        };
        let selected_text = obj
            .get("selectedText")
            .and_then(Value::as_str)
            .map(|s| s.chars().take(MAX_STRUCTURED_TEXT_CHARS).collect());
        Some(Self {
            character_count: obj
                .get("characterCount")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or_else(|| text.chars().count()),
            text,
            selected_text,
            selected_range: range_of("selectedRange"),
            visible_range: range_of("visibleRange"),
            insertion_point_line: obj
                .get("insertionPointLine")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok()),
            source: obj
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("ax_value")
                .to_owned(),
            truncated: cap_truncated || obj.get("truncated").and_then(Value::as_bool) == Some(true),
        })
    }
}

/// Verdict of comparing a post-write `AXValue` readback against the requested write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxValueReadbackVerdict {
    /// Post-write value matches requested value (after role-appropriate line-ending normalization).
    Matched,
    /// Pre-write value was already equal to requested value (idempotent no-op).
    IdempotentAlreadyEqual,
    /// Non-secure field stayed equal to a different pre-write value AND the full window tree
    /// showed zero mutations: safe to downgrade to Tier 2 `ax_value_not_applied` (`NotSent`).
    SilentDropUnchanged,
    /// Value changed partially/unexpectedly, was reformatted, or another row changed: cannot
    /// claim `NotSent` or `Confirmed`; stays `Unverifiable` (`Effect::Unknown`).
    TransformedOrDiverged,
    /// Field is secure (`AXSecureTextField` role/subrole) or the driver masked a part of its text:
    /// nothing is compared.
    SecureSkipped,
    /// Post-write value could not be read back.
    Unreadable,
}

/// True when `role` or `subrole` designates a macOS secure text field.
pub fn is_secure_ax_role_or_subrole(role: &str, subrole: Option<&str>) -> bool {
    let r = role.trim();
    if r.eq_ignore_ascii_case("AXSecureTextField") || r.eq_ignore_ascii_case("securetextfield") {
        return true;
    }
    subrole.is_some_and(|s| {
        let s = s.trim();
        s.eq_ignore_ascii_case("AXSecureTextField") || s.eq_ignore_ascii_case("securetextfield")
    })
}

fn normalize_for_role(value: &str, role: &str) -> String {
    let several_lines = ["AXTextArea", "textarea", "Edit", "Document"];
    if several_lines.iter().any(|r| role.eq_ignore_ascii_case(r)) {
        value.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        value.to_owned()
    }
}

/// Whether two values are the same text in a field of this role.
fn same_value(a: &str, b: &str, role: &str) -> bool {
    normalize_for_role(a, role) == normalize_for_role(b, role)
}

/// The driver writes this over secrets, also inside a longer text. Its modules differ in case.
fn is_masked(value: &str) -> bool {
    value.to_ascii_lowercase().contains("[redacted]")
}

/// Evaluates whether a `set_value` call actually applied to its target element.
/// Values are compared strictly in memory and never emitted in evidence or errors.
pub fn evaluate_ax_value_readback(
    before: Option<&str>,
    requested: &str,
    after: Option<&str>,
    role: &str,
    subrole: Option<&str>,
    full_window_tree_unchanged: bool,
) -> AxValueReadbackVerdict {
    if is_secure_ax_role_or_subrole(role, subrole) || before.into_iter().chain(after).any(is_masked)
    {
        return AxValueReadbackVerdict::SecureSkipped;
    }
    // Exact, so that a text that differs only in line ends is judged by the new read.
    if before == Some(requested) {
        return AxValueReadbackVerdict::IdempotentAlreadyEqual;
    }
    let Some(after_val) = after else {
        return AxValueReadbackVerdict::Unreadable;
    };
    if same_value(after_val, requested, role) {
        return AxValueReadbackVerdict::Matched;
    }
    if full_window_tree_unchanged
        && before.is_some_and(|before| same_value(before, after_val, role))
    {
        return AxValueReadbackVerdict::SilentDropUnchanged;
    }
    AxValueReadbackVerdict::TransformedOrDiverged
}

/// Applies a readback verdict to a `DispatchResult`, never leaking field values into evidence.
pub fn apply_readback_verdict(
    mut result: DispatchResult,
    verdict: AxValueReadbackVerdict,
) -> (DispatchResult, Option<AppReply>) {
    match verdict {
        AxValueReadbackVerdict::Matched | AxValueReadbackVerdict::IdempotentAlreadyEqual => {
            if matches!(
                result.category,
                DispatchCategory::Unverifiable
                    | DispatchCategory::Partial
                    | DispatchCategory::SuspectedNoop
            ) {
                result.category = DispatchCategory::Confirmed;
                result.safety = classify_action_outcome(
                    ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Completed)
                        .dispatched(true),
                );
            }
            let tag = "observed:ax_value_verified".to_owned();
            if !result.evidence.contains(&tag) {
                result.evidence.push(tag);
                result.evidence.truncate(16);
            }
            (result, None)
        }
        AxValueReadbackVerdict::SilentDropUnchanged => {
            let reply = ax_value_not_applied_reply(result.evidence.clone());
            (result, Some(reply))
        }
        AxValueReadbackVerdict::TransformedOrDiverged => {
            result.category = DispatchCategory::Unverifiable;
            result.safety = classify_action_outcome(
                ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Indeterminate)
                    .dispatched(true),
            );
            let tag = "observed:ax_value_diverged".to_owned();
            if !result.evidence.contains(&tag) {
                result.evidence.push(tag);
                result.evidence.truncate(16);
            }
            (result, None)
        }
        AxValueReadbackVerdict::SecureSkipped | AxValueReadbackVerdict::Unreadable => {
            (result, None)
        }
    }
}

/// Builds a PII-zero Tier 2 Pass-Through refusal for a proven silent `AXValue` drop.
pub fn ax_value_not_applied_reply(mut evidence: Vec<String>) -> AppReply {
    for tag in [
        "observed:ax_value_unchanged",
        "observed:tree_readback_unchanged",
    ] {
        let s = tag.to_owned();
        if !evidence.contains(&s) {
            evidence.push(s);
        }
    }
    evidence.truncate(16);
    let refusal = json!({
        "recoverable": true,
        "effectStarted": false,
        "nothingSent": true,
        "code": "ax_value_not_applied",
        "refusalCode": "ax_value_not_applied",
        "recoveryAction": RecoveryAction::UseDifferentTool.as_str(),
        "reason": "The app accepted AXValue silently without updating the control; post-write readback confirmed the window remained unchanged.",
        "nextStep": "Focus the control with click() and type the text via type_text() (or bringToFront() + click() + type_text()), then verify via observe().",
        "nextCall": "await app.click(ref)",
        "playbook": "ax-value-silent-drop",
    });
    let body = json!({
        "category": "refused",
        "result": Value::Null,
        "warnings": Vec::<String>::new(),
        "evidence": evidence,
        "recovery_action": RecoveryAction::UseDifferentTool.as_str(),
        "refusal": refusal,
    });
    AppReply {
        value: body,
        effect: Effect::NotSent,
        image: None,
    }
}

/// Whether a field without a value is empty in this read. The Windows driver leaves an empty value
/// out, and names a failed lookup only for the whole read.
pub fn shows_empty_values(state: &Map<String, Value>) -> bool {
    let reasons = state.get("observation_incomplete_reasons");
    match reasons.and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list.iter().all(|r| r["kind"] != "provider_failure"),
        _ => state.get("elements_complete") == Some(&Value::Bool(true)),
    }
}

/// Whether the row is an empty text field, in a read that shows empty values. Other Windows controls
/// can take a value they never show, such as a slider.
pub fn known_empty(row: &DesktopRow, shows_empty: bool) -> bool {
    shows_empty
        && matches!(row.role.as_str(), "Edit" | "Document")
        && row.text.is_none()
        && row.raw_actions.iter().flatten().any(|a| a == "set_value")
}

/// The same refusal after an answer that left open whether the driver wrote. The text can still
/// arrive, so the cell has to read the window again before it sends anything else.
pub fn unchanged_after_uncertain_write(mut reply: AppReply) -> AppReply {
    reply.effect = Effect::Unknown;
    if let Some(refusal) = reply.value["refusal"].as_object_mut() {
        refusal.remove("playbook");
        refusal.extend(json!({
            "effectStarted": true,
            "nothingSent": false,
            "reason": "The driver could not say whether it set the value. The field had not changed when it was read again.",
            "nextStep": "The text can still arrive late, so call observe() and look at the field first. Only if it is still unchanged, enter the text with app.type(text, target), which inserts at the cursor.",
            "nextCall": "await app.observe()",
        }).as_object().cloned().unwrap_or_default());
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cua::desktop::driver_replies::driver_result;

    #[test]
    fn silent_ax_value_drop_downgrades_false_confirmed_to_not_sent_refusal() {
        let verdict = evaluate_ax_value_readback(
            Some("before"),
            "after",
            Some("before"),
            "AXTextField",
            None,
            true,
        );
        assert_eq!(verdict, AxValueReadbackVerdict::SilentDropUnchanged);
        let confirmed = driver_result(
            "set_value",
            &json!({"result": {"structuredContent": {"effect": "confirmed"}}}),
        );
        let (_, refusal) = apply_readback_verdict(confirmed, verdict);
        let reply = refusal.expect("silent drop yields Tier 2 refusal");
        assert_eq!(reply.effect, Effect::NotSent);
        assert_eq!(reply.value["refusal"]["code"], "ax_value_not_applied");
        // Ensure zero field values leak into refusal JSON.
        let serialized = reply.value.to_string();
        assert!(!serialized.contains("before"));
        assert!(!serialized.contains("after"));
    }

    #[test]
    fn empty_clear_idempotent_formatting_and_secure_cases() {
        // Failed clear ("abc" -> "") with unchanged tree is silent drop.
        assert_eq!(
            evaluate_ax_value_readback(Some("abc"), "", Some("abc"), "AXTextField", None, true),
            AxValueReadbackVerdict::SilentDropUnchanged
        );
        // Idempotent "" -> "" is NOT a silent drop.
        assert_eq!(
            evaluate_ax_value_readback(Some(""), "", Some(""), "AXTextField", None, true),
            AxValueReadbackVerdict::IdempotentAlreadyEqual
        );
        // Formatted value ("1000" -> "1,000") is TransformedOrDiverged (Effect::Unknown), never NotSent.
        let fmt_verdict = evaluate_ax_value_readback(
            Some("0"),
            "1000",
            Some("1,000"),
            "AXTextField",
            None,
            false,
        );
        assert_eq!(fmt_verdict, AxValueReadbackVerdict::TransformedOrDiverged);
        let confirmed = driver_result(
            "set_value",
            &json!({"result": {"structuredContent": {"effect": "confirmed"}}}),
        );
        let (downgraded, refusal) = apply_readback_verdict(confirmed, fmt_verdict);
        assert!(refusal.is_none());
        assert_eq!(downgraded.category, DispatchCategory::Unverifiable);
        assert!(downgraded.safety.possible_commit);

        // CRLF -> LF matches cleanly, but only in the text read after the write.
        for role in ["AXTextArea", "Edit", "Document"] {
            let read = |after| {
                let before = Some("line1\nline2");
                evaluate_ax_value_readback(before, "line1\r\nline2", after, role, None, true)
            };
            assert_eq!(read(Some("line1\nline2")), AxValueReadbackVerdict::Matched);
            assert_eq!(
                read(Some("x")),
                AxValueReadbackVerdict::TransformedOrDiverged
            );
        }

        // A secure subrole or text the driver masked proves nothing.
        for (shown, subrole) in [
            ("old", Some("AXSecureTextField")),
            ("[REDACTED]", None),
            ("card [redacted], Kim", None),
        ] {
            let same = Some(shown);
            assert_eq!(
                evaluate_ax_value_readback(same, "new", same, "Edit", subrole, true),
                AxValueReadbackVerdict::SecureSkipped
            );
        }
    }

    #[test]
    fn structured_text_read_parses_and_clamps() {
        let parsed = StructuredTextRead::from_helper_json(&json!({
            "text": "hello world",
            "characterCount": 11,
            "selectedText": "world",
            "selectedRange": {"location": 6, "length": 5},
            "visibleRange": {"location": 0, "length": 11},
            "insertionPointLine": 0,
            "source": "ax_string_for_range",
            "truncated": false,
        }))
        .unwrap();
        assert_eq!(parsed.text, "hello world");
        assert_eq!(parsed.selected_range, Some((6, 5)));
        assert_eq!(parsed.source, "ax_string_for_range");
        assert!(!parsed.truncated);
    }
}
