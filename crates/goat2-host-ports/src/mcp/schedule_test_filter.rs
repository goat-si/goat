//! `schedule.test_filter` MCP arguments and their validation (B-06), a child of [super] split out
//! unchanged to keep `schedule.rs` under the file-size ratchet; re-exported there.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    MAX_ID_UTF16, MAX_WEBHOOK_FILTERS, SemanticFilterInput, WebhookDeliveryModeInput,
    WebhookFilterInput, validate_nonblank_bounded, validate_prompt, validate_semantic_filter,
    validate_webhook_filter,
};

/// A sample webhook request for `schedule.test_filter` (B-06).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookSampleInput {
    /// A JSON string is sent as the raw body; any other JSON value is sent serialized.
    #[serde(default)]
    pub body: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// `schedule.test_filter` (`goat_schedule_test_filter`) MCP arguments (B-06): dry-run a webhook
/// task's filters, semantic classifier and template against a sample. Fields given here override
/// the saved task's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleTestFilterArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<WebhookFilterInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_filter: Option<SemanticFilterInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<WebhookDeliveryModeInput>,
    pub sample: WebhookSampleInput,
    /// The signature header the gateway scrubs from the sample, as for a live delivery; default:
    /// the saved task's `signature.header`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_header: Option<String>,
    /// Call the semantic classifier (one model call). Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluate_semantic_filter: Option<bool>,
}

/// Maximum UTF-16 length of a sample header value or query string.
pub const MAX_SAMPLE_TEXT_UTF16: usize = 8_192;

/// Pure pre-reservation validation for `schedule.test_filter`.
pub fn validate_test_filter(args: &ScheduleTestFilterArgs) -> Result<(), String> {
    match args.scheduled_task_id.as_deref() {
        Some(id) => validate_nonblank_bounded("scheduledTaskId", id, MAX_ID_UTF16)?,
        None if args.prompt.is_none() => {
            return Err("scheduledTaskId or prompt is required".into());
        }
        None => {}
    }
    if let Some(prompt) = args.prompt.as_deref() {
        validate_prompt(prompt)?;
    }
    if let Some(filters) = args.filters.as_ref() {
        if filters.len() > MAX_WEBHOOK_FILTERS {
            return Err(format!(
                "filters must contain at most {MAX_WEBHOOK_FILTERS} filters"
            ));
        }
        for (index, filter) in filters.iter().enumerate() {
            validate_webhook_filter(index, filter)?;
        }
    }
    if let Some(filter) = args.semantic_filter.as_ref() {
        validate_semantic_filter("semanticFilter", filter)?;
    }
    if let Some(header) = args.signature_header.as_deref() {
        validate_nonblank_bounded("signatureHeader", header, MAX_ID_UTF16)?;
    }
    let body_bytes = match &args.sample.body {
        Value::String(raw) => raw.len(),
        other => other.to_string().len(),
    };
    let max_body = crate::scheduled_tasks::webhook_dry_run::MAX_SAMPLE_BODY_BYTES;
    if body_bytes > max_body {
        return Err(format!("sample.body must be at most {max_body} bytes"));
    }
    if let Some(headers) = args.sample.headers.as_ref() {
        let max_headers = crate::scheduled_tasks::webhook_dry_run::MAX_SAMPLE_HEADERS;
        if headers.len() > max_headers {
            return Err(format!(
                "sample.headers must have at most {max_headers} entries"
            ));
        }
        for (name, value) in headers {
            validate_nonblank_bounded("sample.headers name", name, MAX_ID_UTF16)?;
            if value.encode_utf16().count() > MAX_SAMPLE_TEXT_UTF16
                || value.chars().any(char::is_control)
            {
                return Err(format!(
                    "sample.headers[{name}] must be at most {MAX_SAMPLE_TEXT_UTF16} UTF-16 code units without control characters"
                ));
            }
        }
    }
    if let Some(query) = args.sample.query.as_deref()
        && (query.encode_utf16().count() > MAX_SAMPLE_TEXT_UTF16
            || query.chars().any(char::is_control))
    {
        return Err(format!(
            "sample.query must be at most {MAX_SAMPLE_TEXT_UTF16} UTF-16 code units without control characters"
        ));
    }
    Ok(())
}
