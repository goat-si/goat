//! Bounded, secret- and email-safe quota window projection shared by MCP `provider.list` and
//! `scheduler.status`.

use goat2_contracts::{
    ProviderUsageStatus, ProviderUsageWindow, ProviderWireUsage, UsageWindowKind,
};
use serde_json::{Map, Value, json};

use super::MIN_SECRET_CHARS;
use super::mcp_list::{mask_emails, redact_provider_text};

/// Cap serialized quota windows per provider instance to keep MCP payloads bounded.
pub const MAX_QUOTA_WINDOWS_PER_PROVIDER: usize = 16;

/// Cap serialized model ids per quota window to keep MCP payloads bounded.
pub const MAX_QUOTA_MODEL_IDS_PER_WINDOW: usize = 16;

/// Cap single-line usage metadata strings (`id`, `label`, `resetsAt`, `modelId`) after redaction.
pub const MAX_USAGE_TEXT_CHARS: usize = 128;

/// Partition stored provider secret needles into substring needles (`>= MIN_SECRET_CHARS`) and
/// exact-match short needles (`< MIN_SECRET_CHARS`).
pub fn partition_usage_secrets(values: &[String]) -> (Vec<String>, Vec<String>) {
    values
        .iter()
        .cloned()
        .partition(|value| value.chars().count() >= MIN_SECRET_CHARS)
}

/// Redact stored secrets and credential patterns BEFORE whitespace collapsing and length bounding,
/// then mask emails and cap to [`MAX_USAGE_TEXT_CHARS`].
pub fn sanitize_usage_text_with(text: &str, secrets: &[String], short: &[String]) -> String {
    let trimmed = text.trim();
    if short.iter().any(|s| s == text || s == trimmed) {
        return goat2_secret_redaction::replacement().to_owned();
    }
    let with_stored = redact_provider_text(text, secrets);
    let clean = mask_emails(&goat2_secret_redaction::redact_text(&with_stored));
    let mut out = String::with_capacity(clean.len().min(MAX_USAGE_TEXT_CHARS));
    let mut pending_space = false;
    for c in clean.chars() {
        if c.is_control() || c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(c);
        }
    }
    if out.chars().count() > MAX_USAGE_TEXT_CHARS {
        let mut truncated: String = out.chars().take(MAX_USAGE_TEXT_CHARS - 1).collect();
        truncated.truncate(truncated.trim_end().len());
        truncated.push('…');
        return truncated;
    }
    out
}

fn known_window_kind(kind: &UsageWindowKind) -> UsageWindowKind {
    match kind {
        UsageWindowKind::Session
        | UsageWindowKind::Weekly
        | UsageWindowKind::Monthly
        | UsageWindowKind::Other => kind.clone(),
        UsageWindowKind::Unknown(_) => UsageWindowKind::Other,
    }
}

/// Project bounded, secret- and email-safe quota windows for `scheduler.status`.
/// When capped, prioritizes exhausted and highest-usage windows while preserving original order,
/// returning `(windows, windows_omitted)`.
pub fn project_usage_windows(
    windows: &[ProviderUsageWindow],
    secrets: &[String],
    short: &[String],
) -> (Vec<Value>, usize) {
    project_usage_windows_with(windows, secrets, short, &|_| true)
}

pub(crate) fn project_usage_windows_with(
    windows: &[ProviderUsageWindow],
    secrets: &[String],
    short: &[String],
    is_safe: &impl Fn(&str) -> bool,
) -> (Vec<Value>, usize) {
    let mut indices: Vec<usize> = (0..windows.len()).collect();
    let windows_omitted = windows.len().saturating_sub(MAX_QUOTA_WINDOWS_PER_PROVIDER);
    if windows_omitted > 0 {
        indices.sort_by(|&a, &b| {
            let wa = &windows[a];
            let wb = &windows[b];
            let ea = wa.exhausted.unwrap_or(wa.used_percent >= 100.0);
            let eb = wb.exhausted.unwrap_or(wb.used_percent >= 100.0);
            eb.cmp(&ea)
                .then_with(|| wb.used_percent.total_cmp(&wa.used_percent))
                .then_with(|| a.cmp(&b))
        });
        indices.truncate(MAX_QUOTA_WINDOWS_PER_PROVIDER);
        indices.sort_unstable();
    }
    let scrub = |raw: &str| {
        if !is_safe(raw) {
            goat2_secret_redaction::replacement().to_owned()
        } else {
            sanitize_usage_text_with(raw, secrets, short)
        }
    };
    let safe_model_id = |id: &str| {
        is_safe(id)
            && !short.iter().any(|s| s == id)
            && redact_provider_text(id, secrets) == id
            && goat2_secret_redaction::redact_text(id) == id
    };
    let projected = indices
        .into_iter()
        .map(|i| {
            let w = &windows[i];
            let exhausted = w.exhausted.unwrap_or(w.used_percent >= 100.0);
            let mut out = Map::new();
            out.insert("id".into(), json!(scrub(&w.id)));
            out.insert("kind".into(), json!(known_window_kind(&w.kind)));
            out.insert("label".into(), json!(scrub(&w.label)));
            out.insert("usedPercent".into(), json!(w.used_percent));
            out.insert("exhausted".into(), json!(exhausted));
            if let Some(resets_at) = w
                .resets_at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty() && is_safe(s) && !short.iter().any(|sh| sh == s))
            {
                out.insert(
                    "resetsAt".into(),
                    json!(sanitize_usage_text_with(resets_at, secrets, short)),
                );
            }
            if let Some(model_ids) = w.model_ids.as_ref() {
                let non_empty: Vec<&str> = model_ids
                    .iter()
                    .map(|id| id.trim())
                    .filter(|id| !id.is_empty())
                    .collect();
                let ids: Vec<String> = non_empty
                    .iter()
                    .copied()
                    .filter(|id| safe_model_id(id))
                    .take(MAX_QUOTA_MODEL_IDS_PER_WINDOW)
                    .map(|id| sanitize_usage_text_with(id, secrets, short))
                    .collect();
                let omitted_models = non_empty.len().saturating_sub(ids.len());
                if !ids.is_empty() {
                    out.insert("modelIds".into(), json!(ids));
                }
                if omitted_models > 0 {
                    out.insert("modelIdsOmitted".into(), json!(omitted_models));
                }
            }
            Value::Object(out)
        })
        .collect();
    (projected, windows_omitted)
}

pub(crate) fn project_provider_usage(
    usage: &ProviderWireUsage,
    secrets: &[String],
    short: &[String],
    is_safe: &impl Fn(&str) -> bool,
) -> Value {
    let mut out = Map::new();
    let checked_at = if is_safe(&usage.checked_at) {
        sanitize_usage_text_with(&usage.checked_at, secrets, short)
    } else {
        goat2_secret_redaction::replacement().to_owned()
    };
    out.insert("checkedAt".into(), json!(checked_at));
    if let Some(status @ (ProviderUsageStatus::Stale | ProviderUsageStatus::Unavailable)) =
        usage.status.as_ref()
    {
        out.insert("status".into(), json!(status));
    }
    let (windows, windows_omitted) =
        project_usage_windows_with(&usage.windows, secrets, short, is_safe);
    out.insert("windows".into(), Value::Array(windows));
    if windows_omitted > 0 {
        out.insert("windowsOmitted".into(), json!(windows_omitted));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: &str, kind: UsageWindowKind, label: &str, pct: f64) -> ProviderUsageWindow {
        ProviderUsageWindow {
            id: id.into(),
            kind,
            label: label.into(),
            model_ids: None,
            used_percent: pct,
            resets_at: None,
            window_duration_mins: None,
            exhausted: None,
            observed_at: None,
        }
    }

    #[test]
    fn projects_prioritized_bounded_and_secret_safe_windows() {
        let secret = "opaque-stored-secret-boundary-token";
        let (secrets, short) = partition_usage_secrets(&[secret.into(), "pin1".into()]);
        let mut credit = win("pin1", UsageWindowKind::Monthly, "Credit", 100.0);
        credit.exhausted = Some(false);
        let boundary_label = format!(
            "{}{} alice@example.com sk-ant-api03-secret1234567890abcd",
            "a".repeat(118),
            secret
        );
        let mut dirty = win(
            "3p-5h",
            UsageWindowKind::Unknown("leak@example.com".into()),
            &boundary_label,
            100.0,
        );
        dirty.model_ids = Some(vec!["pin1".into(), format!("bad-{secret}")]);
        let (ws, omitted) = project_usage_windows(&[credit, dirty], &secrets, &short);
        assert_eq!(omitted, 0);
        assert_eq!(
            (
                &ws[0]["id"],
                &ws[0]["exhausted"],
                &ws[1]["kind"],
                &ws[1]["exhausted"]
            ),
            (
                &json!("[REDACTED]"),
                &json!(false),
                &json!("other"),
                &json!(true)
            )
        );
        let lbl = ws[1]["label"].as_str().unwrap();
        assert!(
            lbl.chars().count() <= MAX_USAGE_TEXT_CHARS
                && !lbl.contains("opaque")
                && !lbl.contains("alice@example.com")
                && !lbl.contains("sk-ant-api03-secret1234567890abcd"),
            "{lbl}"
        );
        assert!(ws[1].get("modelIds").is_none());
        assert_eq!(ws[1]["modelIdsOmitted"], 2);

        let mut many: Vec<ProviderUsageWindow> = (0..20)
            .map(|i| {
                let mut w = win(
                    &format!("w{i}"),
                    UsageWindowKind::Other,
                    &format!("W{i}"),
                    i as f64,
                );
                w.model_ids = Some((0..20).map(|m| format!("m{m}")).collect());
                w
            })
            .collect();
        many[19].used_percent = 100.0;
        let (bounded, windows_omitted) = project_usage_windows(&many, &[], &[]);
        assert_eq!(
            (
                bounded.len(),
                windows_omitted,
                bounded[0]["modelIds"].as_array().unwrap().len(),
                &bounded[0]["modelIdsOmitted"]
            ),
            (
                MAX_QUOTA_WINDOWS_PER_PROVIDER,
                4,
                MAX_QUOTA_MODEL_IDS_PER_WINDOW,
                &json!(4)
            )
        );
        assert_eq!(bounded.last().unwrap()["id"], "w19");

        let unknown_status = ProviderWireUsage {
            provider_instance_id: "codex".into(),
            checked_at: "2026-12-01T12:00:00Z".into(),
            windows: vec![],
            status: Some(ProviderUsageStatus::Unknown("secret@example.com".into())),
            status_detail: None,
            account_key: None,
            account_label: None,
            route: None,
            credits: None,
            reset_credits: None,
        };
        assert!(
            project_provider_usage(&unknown_status, &[], &[], &|_| true)
                .get("status")
                .is_none()
        );
    }
}
