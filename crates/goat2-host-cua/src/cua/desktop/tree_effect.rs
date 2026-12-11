//! Port of v1 DesktopTreeEffect.ts @ 916b5ccc1b2.
use super::driver_replies::{DispatchCategory, DispatchResult};
use super::observe_read::DesktopRow;
use crate::cua::action_outcome::{
    ActionOutcomeInput, EffectKind, OutcomeStatus, classify_action_outcome,
};
use crate::cua::js::utf16_prefix;
use crate::cua::screen_error::ScreenRunError;
use std::collections::HashMap;
use std::future::Future;

#[derive(Debug, Clone)]
pub struct TreeBaseline {
    pub rows: Vec<DesktopRow>,
    pub window_id: u64,
    pub connection_generation: String,
}
fn bare_role(role: &str) -> String {
    let lower = role.to_lowercase();
    lower.strip_prefix("ax").unwrap_or(&lower).to_owned()
}
fn key_of(row: &DesktopRow) -> String {
    serde_json::json!([bare_role(&row.role), row.name, row.text, row.selected]).to_string()
}
fn unmatched<'a>(from: &'a [DesktopRow], against: &[DesktopRow]) -> Vec<&'a DesktopRow> {
    let mut counts = HashMap::new();
    for row in against {
        *counts.entry(key_of(row)).or_insert(0usize) += 1;
    }
    from.iter()
        .filter(|row| {
            let count = counts.entry(key_of(row)).or_insert(0);
            if *count == 0 {
                true
            } else {
                *count -= 1;
                false
            }
        })
        .collect()
}
pub fn tree_change(before: &[DesktopRow], after: &[DesktopRow]) -> Option<String> {
    let added = unmatched(after, before);
    let removed = unmatched(before, after);
    let first = added.first().or_else(|| removed.first())?;
    let name = if !first.name.is_empty() {
        &first.name
    } else {
        first.text.as_deref().unwrap_or("")
    };
    Some(format!(
        "observed:tree_changed:+{} -{} {}{} {}",
        added.len(),
        removed.len(),
        if added.is_empty() { "-" } else { "+" },
        bare_role(&first.role),
        serde_json::Value::from(utf16_prefix(name, 40))
    ))
}

/// Roles that take typed text: a value still sitting in one of them is typed, not committed.
const TEXT_ENTRY_ROLES: [&str; 10] = [
    "textfield",
    "textarea",
    "combobox",
    "searchfield",
    "securetextfield",
    "edit",
    "entry",
    "text",
    "passwordtext",
    "document",
];

fn is_text_entry(role: &str) -> bool {
    let bare: String = bare_role(role)
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect();
    TEXT_ENTRY_ROLES.contains(&bare.as_str())
}

fn holds(row: &DesktopRow, value: &str) -> bool {
    row.name.contains(value) || row.text.as_deref().is_some_and(|text| text.contains(value))
}

/// Rows of `from` that `against` lacks, compared without their selection (a row that only
/// became selected is not a new row).
fn unmatched_ignoring_selection<'a>(
    from: &'a [DesktopRow],
    against: &[DesktopRow],
) -> Vec<&'a DesktopRow> {
    let key = |row: &DesktopRow| {
        serde_json::json!([bare_role(&row.role), row.name, row.text]).to_string()
    };
    let mut counts = HashMap::new();
    for row in against {
        *counts.entry(key(row)).or_insert(0usize) += 1;
    }
    from.iter()
        .filter(|row| {
            let count = counts.entry(key(row)).or_insert(0);
            if *count == 0 {
                true
            } else {
                *count -= 1;
                false
            }
        })
        .collect()
}

/// The proof that a write was committed into something other than a text entry
/// (desktop/expected_change.rs: a tag token, the new name a rename field gives way to). `value` is
/// the written text without its committing line break. It must appear in no row of the earlier
/// read, and in a new row of the later read whose role does not take typed text: text still
/// sitting in a field is typed, not committed, and a row that only changed its selection is not
/// new. The evidence counts rows only; no name, text or value goes into it.
pub fn written_value_appeared(
    before: &[DesktopRow],
    after: &[DesktopRow],
    value: &str,
) -> Option<String> {
    if value.trim().is_empty() || before.iter().any(|row| holds(row, value)) {
        return None;
    }
    let added = unmatched_ignoring_selection(after, before);
    let removed = unmatched_ignoring_selection(before, after);
    added
        .iter()
        .any(|row| !is_text_entry(&row.role) && holds(row, value))
        .then(|| format!("observed:tree_changed:+{} -{}", added.len(), removed.len()))
}
/// Reads the window again after a write the driver reported as a likely no-op and, when its tree
/// changed, promotes the write. `written` is the value a typed or set-value write sent (None for
/// every other tool): such a write is confirmed only when a changed row holds that value. Any other
/// change says input went somewhere, possibly into another control, so the write becomes
/// unverifiable instead. The value is compared in memory and never written into evidence.
pub async fn confirm_by_tree<F, Fut>(
    mut result: DispatchResult,
    baseline: Option<&TreeBaseline>,
    read: F,
    deadline_millis: i64,
    now: i64,
    closing: bool,
    written: Option<&str>,
) -> Result<DispatchResult, ScreenRunError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Option<TreeBaseline>, ScreenRunError>>,
{
    let Some(baseline) = baseline else {
        return Ok(result);
    };
    if closing
        || result.category != DispatchCategory::SuspectedNoop
        || baseline.rows.is_empty()
        || deadline_millis - now - 1500 < 4000
    {
        return Ok(result);
    }
    let after = match read().await {
        Ok(after) => after,
        Err(mut error) if error.code == "stopped_by_person" || error.code == "screen_locked" => {
            error.effect_started = true;
            error.safety = Some(classify_action_outcome(
                ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Indeterminate)
                    .dispatched(true),
            ));
            return Err(error);
        }
        Err(_) => None,
    };
    let Some(after) = after.filter(|a| {
        a.window_id == baseline.window_id
            && a.connection_generation == baseline.connection_generation
    }) else {
        return Ok(result);
    };
    if let Some(change) = tree_change(&baseline.rows, &after.rows) {
        let value_seen = match written {
            None => true,
            Some(value) => {
                !value.is_empty()
                    && unmatched(&after.rows, &baseline.rows).iter().any(|row| {
                        row.text.as_deref().is_some_and(|text| text.contains(value))
                            || row.name.contains(value)
                    })
            }
        };
        let (category, status) = if value_seen {
            (DispatchCategory::Confirmed, OutcomeStatus::Completed)
        } else {
            (DispatchCategory::Unverifiable, OutcomeStatus::Indeterminate)
        };
        result.category = category;
        result.safety = classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Write, status).dispatched(true),
        );
        result.evidence.push(change);
        result.evidence.truncate(16);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cua::action_outcome::RetryClass;
    use crate::cua::desktop::driver_replies::driver_result;
    use crate::cua::screen_error::fail;
    use serde_json::json;

    // v1 DesktopObservedEffect.test.ts:15: terminal errors keep prior input uncertainty.
    #[tokio::test]
    async fn terminal_errors_preserve_input_uncertainty() {
        for reason in ["stopped_by_person", "screen_locked"] {
            let baseline = TreeBaseline {
                rows: vec![DesktopRow {
                    role: "button".into(),
                    name: "Apply".into(),
                    driver_token: "one".into(),
                    ..Default::default()
                }],
                window_id: 7,
                connection_generation: "driver".into(),
            };
            let result = driver_result(
                "click",
                &json!({"result":{"structuredContent":{"effect":"suspected_noop"}}}),
            );
            let error = confirm_by_tree(
                result,
                Some(&baseline),
                || async { Err(fail(reason, "")) },
                60000,
                0,
                false,
                None,
            )
            .await
            .unwrap_err();
            assert_eq!(error.code, reason);
            let safety = error.safety.unwrap();
            assert!(safety.possible_commit);
            assert_eq!(safety.retry_class, RetryClass::Never);
        }
    }

    fn row(role: &str, name: &str, text: Option<&str>, token: &str) -> DesktopRow {
        DesktopRow {
            role: role.into(),
            name: name.into(),
            text: text.map(str::to_owned),
            driver_token: token.into(),
            ..Default::default()
        }
    }

    fn tree(rows: Vec<DesktopRow>) -> TreeBaseline {
        TreeBaseline {
            rows,
            window_id: 7,
            connection_generation: "driver".into(),
        }
    }

    /// A typed or set value the driver read back as unchanged is promoted by the tree only when a
    /// changed row holds the value; an unrelated change (focus moved, another row changed) leaves it
    /// unverifiable, and a pointer action keeps the old promotion on any change.
    #[tokio::test]
    async fn a_value_write_is_confirmed_by_the_tree_only_when_a_changed_row_holds_the_value() {
        let before = tree(vec![
            row("AXTextArea", "Body", Some(""), "t1"),
            row("AXButton", "Send", None, "t2"),
        ]);
        let field_holds_it = tree(vec![
            row("AXTextArea", "Body", Some("hello draft"), "t1"),
            row("AXButton", "Send", None, "t2"),
        ]);
        let something_else = tree(vec![
            row("AXTextArea", "Body", Some(""), "t1"),
            row("AXButton", "Sending…", None, "t2"),
        ]);
        let noop = || {
            driver_result(
                "type_text",
                &json!({"result":{"structuredContent":{"effect":"suspected_noop"}}}),
            )
        };
        let run = |after: TreeBaseline, written: Option<&'static str>| {
            let before = before.clone();
            async move {
                confirm_by_tree(
                    noop(),
                    Some(&before),
                    || async move { Ok(Some(after)) },
                    60000,
                    0,
                    false,
                    written,
                )
                .await
                .unwrap()
            }
        };
        let seen = run(field_holds_it.clone(), Some("draft")).await;
        assert_eq!(seen.category, DispatchCategory::Confirmed);
        assert_eq!(seen.safety.code, "write_committed");

        let unrelated = run(something_else.clone(), Some("draft")).await;
        assert_eq!(unrelated.category, DispatchCategory::Unverifiable);
        assert_eq!(unrelated.safety.code, "write_indeterminate");
        assert!(unrelated.safety.possible_commit);
        assert!(
            unrelated
                .evidence
                .iter()
                .any(|e| e.starts_with("observed:tree_changed:"))
        );

        let empty_value = run(field_holds_it, Some("")).await;
        assert_eq!(empty_value.category, DispatchCategory::Unverifiable);

        let pointer = run(something_else, None).await;
        assert_eq!(pointer.category, DispatchCategory::Confirmed);
    }

    fn sel_row(role: &str, name: &str, text: Option<&str>, selected: Option<bool>) -> DesktopRow {
        DesktopRow {
            role: role.into(),
            name: name.into(),
            text: text.map(str::to_owned),
            selected,
            driver_token: format!("{role}-{name}"),
            ..Default::default()
        }
    }

    #[test]
    fn a_written_value_counts_only_once_committed_into_a_new_non_entry_row() {
        let field = sel_row("AXTextField", "Tags", None, None);
        let before = vec![field.clone(), sel_row("AXRow", "a.txt", None, Some(false))];
        // The tag became a token: proven, and the evidence names no row or value.
        let token = vec![
            field.clone(),
            before[1].clone(),
            sel_row("AXButton", "Work", None, None),
        ];
        let proof = written_value_appeared(&before, &token, "Work").expect("token proves it");
        assert_eq!(proof, "observed:tree_changed:+1 -0");
        assert!(!proof.contains("Work"));
        // Still typed in the field (Return never landed): not committed.
        let typed = vec![
            sel_row("AXTextField", "Tags", Some("Work"), None),
            before[1].clone(),
        ];
        assert_eq!(written_value_appeared(&before, &typed, "Work"), None);
        // A row that already held the value and only changed its selection proves nothing.
        let held = vec![field.clone(), sel_row("AXRow", "Work", None, Some(false))];
        let reselected = vec![field.clone(), sel_row("AXRow", "Work", None, Some(true))];
        assert_eq!(written_value_appeared(&held, &reselected, "Work"), None);
        // A value the earlier read already showed anywhere proves nothing either.
        let elsewhere = vec![
            field.clone(),
            sel_row("AXStaticText", "Work notes", None, None),
        ];
        let plus = vec![
            field,
            elsewhere[1].clone(),
            sel_row("AXButton", "Work", None, None),
        ];
        assert_eq!(written_value_appeared(&elsewhere, &plus, "Work"), None);
        // A partial write ("Wo") never matches the whole value.
        let partial = vec![
            before[0].clone(),
            before[1].clone(),
            sel_row("AXButton", "Wo", None, None),
        ];
        assert_eq!(written_value_appeared(&before, &partial, "Work"), None);
        assert_eq!(written_value_appeared(&before, &token, "  "), None);
    }
}
