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
        serde_json::to_string(utf16_prefix(name, 40)).expect("string serialization")
    ))
}
pub async fn confirm_by_tree<F, Fut>(
    mut result: DispatchResult,
    baseline: Option<&TreeBaseline>,
    read: F,
    deadline_millis: i64,
    now: i64,
    closing: bool,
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
    let change = after
        .filter(|a| {
            a.window_id == baseline.window_id
                && a.connection_generation == baseline.connection_generation
        })
        .and_then(|a| tree_change(&baseline.rows, &a.rows));
    if let Some(change) = change {
        result.category = DispatchCategory::Confirmed;
        result.safety = classify_action_outcome(
            ActionOutcomeInput::new(EffectKind::Write, OutcomeStatus::Completed).dispatched(true),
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
            )
            .await
            .unwrap_err();
            assert_eq!(error.code, reason);
            let safety = error.safety.unwrap();
            assert!(safety.possible_commit);
            assert_eq!(safety.retry_class, RetryClass::Never);
        }
    }
}
