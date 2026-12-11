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

/// The proof that a write was committed by its own target (desktop/expected_change.rs): the field
/// the write aimed at (`target_token`, a row of the earlier read) turned the text into a row of its
/// own, as a token field does, or gave way to it, as a rename field does. `value` is the written
/// text without its committing line break. All of these must hold:
/// - the target is a text field (a combo box's completion list could show the value uncommitted);
/// - no row of the earlier read holds the value anywhere;
/// - exactly one new row (compared without selection) shows exactly the value, and it takes no
///   typed text (text still sitting in a field is typed, not committed);
/// - that row sits inside the target when the target is still there (one row with its role and
///   name), or, when the target is gone, under the target's own parent.
///
/// A suggestion, a search result or a change in another control never qualifies. The evidence
/// counts rows only; no name, text or value goes into it.
pub fn written_value_committed(
    before: &[DesktopRow],
    after: &[DesktopRow],
    target_token: &str,
    value: &str,
) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || before.iter().any(|row| holds(row, value)) {
        return None;
    }
    let target = before
        .iter()
        .find(|row| !row.driver_token.is_empty() && row.driver_token == target_token)?;
    if !is_text_entry(&target.role) || bare_role(&target.role) == "combobox" {
        return None;
    }
    let added = unmatched_ignoring_selection(after, before);
    let removed = unmatched_ignoring_selection(before, after);
    let exact = |row: &DesktopRow| {
        row.name.trim() == value || row.text.as_deref().map(str::trim) == Some(value)
    };
    let committed: Vec<&&DesktopRow> = added
        .iter()
        .filter(|row| !is_text_entry(&row.role) && exact(row))
        .collect();
    let [committed] = committed.as_slice() else {
        return None;
    };
    let same = |a: &DesktopRow, b: &DesktopRow| {
        bare_role(&a.role) == bare_role(&b.role) && a.name == b.name
    };
    let unique_after = |probe: &DesktopRow| {
        let mut found = after.iter().filter(|row| same(row, probe));
        match (found.next(), found.next()) {
            (Some(row), None) => Some(row),
            _ => None,
        }
    };
    let parents: HashMap<usize, Option<usize>> = after
        .iter()
        .filter_map(|row| Some((row.index?, row.parent)))
        .collect();
    let inside = |row: &DesktopRow, ancestor: usize| {
        let mut at = row.parent;
        for _ in 0..64 {
            match at {
                Some(index) if index == ancestor => return true,
                Some(index) => at = parents.get(&index).copied().flatten(),
                None => return false,
            }
        }
        false
    };
    let placed = match unique_after(target) {
        Some(still) => still.index.is_some_and(|index| inside(committed, index)),
        None if after.iter().any(|row| same(row, target)) => false,
        None => target
            .parent
            .and_then(|parent| before.iter().find(|row| row.index == Some(parent)))
            .and_then(|parent| unique_after(parent))
            .is_some_and(|parent| parent.index.is_some() && committed.parent == parent.index),
    };
    placed.then(|| format!("observed:tree_changed:+{} -{}", added.len(), removed.len()))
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

    fn placed(mut row: DesktopRow, index: usize, parent: Option<usize>) -> DesktopRow {
        row.index = Some(index);
        row.parent = parent;
        row
    }

    #[test]
    fn a_written_value_counts_only_once_its_own_field_committed_it() {
        let window = placed(sel_row("AXWindow", "Info", None, None), 0, None);
        let field = placed(sel_row("AXTextField", "Tags", None, None), 2, Some(0));
        let file = placed(sel_row("AXRow", "a.txt", None, Some(false)), 3, Some(0));
        let before = vec![window.clone(), field.clone(), file.clone()];
        let target = field.driver_token.clone();
        let token = |parent| placed(sel_row("AXButton", "Work", None, None), 9, Some(parent));
        // The field turned the tag into a token inside itself: proven, count-only evidence.
        let after = vec![window.clone(), field.clone(), file.clone(), token(2)];
        let proof = written_value_committed(&before, &after, &target, "Work").expect("token");
        assert_eq!(proof, "observed:tree_changed:+1 -0");
        assert!(!proof.contains("Work"));
        // The same row outside the field (a suggestion, another control's token): no proof.
        let elsewhere = vec![window.clone(), field.clone(), file.clone(), token(0)];
        assert_eq!(
            written_value_committed(&before, &elsewhere, &target, "Work"),
            None
        );
        // Still typed in the field, Return never landed, while live search adds a result row.
        let typed = placed(
            sel_row("AXTextField", "Tags", Some("Work"), None),
            2,
            Some(0),
        );
        let search = placed(
            sel_row("AXStaticText", "Work results", None, None),
            10,
            Some(2),
        );
        let pending = vec![window.clone(), typed, file.clone(), search];
        assert_eq!(
            written_value_committed(&before, &pending, &target, "Work"),
            None
        );
        // Two rows showing the value cannot say which one the field made.
        let two = vec![window.clone(), field.clone(), file.clone(), token(2), {
            let mut other = token(2);
            other.index = Some(11);
            other.role = "AXStaticText".into();
            other
        }];
        assert_eq!(
            written_value_committed(&before, &two, &target, "Work"),
            None
        );
        // A rename field that gave way to the new name under its own parent: proven.
        let name_field = placed(
            sel_row("AXTextField", "Name", Some("a.txt"), None),
            4,
            Some(0),
        );
        let renaming = vec![window.clone(), name_field.clone()];
        let renamed = vec![
            window.clone(),
            placed(sel_row("AXStaticText", "b.txt", None, None), 4, Some(0)),
        ];
        assert!(
            written_value_committed(&renaming, &renamed, &name_field.driver_token, "b.txt")
                .is_some()
        );
        // A row that already held the value and only changed its selection proves nothing.
        let held = vec![
            window.clone(),
            field.clone(),
            placed(sel_row("AXRow", "Work", None, Some(false)), 5, Some(2)),
        ];
        let reselected = vec![
            window.clone(),
            field.clone(),
            placed(sel_row("AXRow", "Work", None, Some(true)), 5, Some(2)),
        ];
        assert_eq!(
            written_value_committed(&held, &reselected, &target, "Work"),
            None
        );
        // A partial write, an unknown target, a combo box, an empty value: no proof.
        assert_eq!(
            written_value_committed(&before, &after, &target, "Workshop"),
            None
        );
        assert_eq!(
            written_value_committed(&before, &after, "gone", "Work"),
            None
        );
        assert_eq!(
            written_value_committed(&before, &after, &target, "  "),
            None
        );
        let combo = placed(sel_row("AXComboBox", "Tags", None, None), 2, Some(0));
        let combo_before = vec![window.clone(), combo.clone(), file.clone()];
        let combo_after = vec![window, combo.clone(), file, token(2)];
        assert_eq!(
            written_value_committed(&combo_before, &combo_after, &combo.driver_token, "Work"),
            None
        );
    }
}
