//! fetch (the retired Node helper's tabFetch.ts): a same-context GET from the tab, rendered as markdown
//! or text and redacted.
//!
//! The request is made by the page's renderer from the isolated world (page scripts cannot replace
//! `fetch` there; the helper runs it in the main world), so it passes the tab's Fetch egress guard
//! and its context's SOCKS policy proxy like any page request, with the page's own cookies. The
//! answer passes the static rules and every value the masking knows for the tab (cookies and
//! sensitive field values); a fetch whose values cannot be learned is refused.

use super::dynamic_secrets::DynamicSecretRedactor;
use super::outcome::{fits_value_budget, ok_value, refused};
use super::tab::{OpError, TabHandle};
use base64::Engine as _;
use goat2_host_kit::pdf_text;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

const MAX_FETCH_BODY_BYTES: u64 = 262_144;
/// A PDF is read whole up to the tab.pdf() size cap; its text is extracted on the host.
pub(super) const MAX_FETCH_PDF_BYTES: usize = 4 * 1024 * 1024;
const MAX_FETCH_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_MAX_CHARS: u64 = 16_384;
const MAX_FETCH_CHARS: u64 = 131_072;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
const TAB_FETCH_FN: &str = include_str!("js/tab_fetch.js");

/// Why a fetch that never got a response failed (tabFetch.ts classifyFetchError).
fn classify(message: &str, cross_origin: bool) -> &'static str {
    let lower = message.to_lowercase();
    if lower.contains("content security policy") || lower.contains("csp") {
        "csp"
    } else if lower.contains("err_name_not_resolved")
        || lower.contains("dns")
        || lower.contains("enotfound")
    {
        "dns"
    } else if lower.contains("cors") || (cross_origin && lower.contains("failed to fetch")) {
        "cors"
    } else {
        "network"
    }
}

fn utf16_prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

/// Serves fetch.
pub(crate) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(raw_url) = request.get("url").and_then(Value::as_str) else {
        return refused("params_not_allowed");
    };
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return refused("params_not_allowed");
    };
    if !matches!(parsed.scheme(), "http" | "https")
        || !super::egress::is_allowed_navigation_url(raw_url, handle.browser.egress)
    {
        return refused("params_not_allowed");
    }
    let format = match request.get("format") {
        None => "markdown",
        Some(Value::String(f)) if f == "markdown" || f == "text" => f.as_str(),
        Some(_) => return refused("params_not_allowed"),
    };
    let max_chars = match request.get("maxChars") {
        None => DEFAULT_MAX_CHARS,
        Some(v) => match v.as_u64().filter(|n| (1..=MAX_SAFE_INTEGER).contains(n)) {
            Some(n) => n.min(MAX_FETCH_CHARS),
            None => return refused("params_not_allowed"),
        },
    };
    match fetch_value(handle, &parsed, format, max_chars as usize).await {
        Ok(value) if fits_value_budget(&value) => ok_value(value, false),
        Ok(_) => refused("unavailable"),
        Err(outcome) => outcome,
    }
}

/// A same-context GET of `parsed` (already checked against the egress policy) from the tab, rendered as
/// `format`, cut at `max_chars` UTF-16 units and redacted: Ok(the fetch value) or Err(the refusal). A PDF
/// answers its extracted text (never its bytes) and a `pdf` object with its status.
pub(crate) async fn fetch_value(
    handle: &TabHandle,
    parsed: &url::Url,
    format: &str,
    max_chars: usize,
) -> Result<Value, Value> {
    // The person's blocked hosts and the agent access switch are checked before the page is asked, as
    // for a navigation; the request guard still judges the request and every redirect.
    if (handle.browser.policy)().refusal(parsed.as_str()).is_some() {
        return Err(refused("blocked_host"));
    }
    let Some((thread, tab_url)) = handle.with_tab(|t| (t.thread_key.clone(), t.url.clone())) else {
        return Err(refused("tab_closed"));
    };
    let grant_session = handle.browser.grant_session_for(&thread);
    if let Err(err) = handle
        .browser
        .origin_grants
        .check_origin(grant_session, parsed.as_str())
    {
        return Err(refused(err.wire_code()));
    }
    if let Err(err) = handle
        .browser
        .origin_grants
        .check_origin(grant_session, &tab_url)
    {
        return Err(refused(err.wire_code()));
    }
    let mut target_watcher = handle
        .browser
        .origin_grants
        .watch_origin(grant_session, parsed.as_str());
    let mut tab_watcher = handle
        .browser
        .origin_grants
        .watch_origin(grant_session, &tab_url);
    let left = handle.deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(refused("expired"));
    }
    let timeout = left
        .min(Duration::from_millis(MAX_FETCH_TIMEOUT_MS))
        .max(Duration::from_millis(100));
    let fetch_args = [
        json!(parsed.as_str()),
        json!(MAX_FETCH_BODY_BYTES),
        json!(timeout.as_millis() as u64),
        json!(format),
        json!(MAX_FETCH_PDF_BYTES),
    ];
    let fetched = tokio::select! {
        biased;
        () = target_watcher.wait_revoked() => {
            return Err(refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE));
        }
        () = tab_watcher.wait_revoked() => {
            return Err(refused(super::origin_grants::ORIGIN_GRANT_REVOKED_CODE));
        }
        res = handle.call_world(TAB_FETCH_FN, &fetch_args) => res,
    };
    let fetched = match fetched {
        Ok(Value::Object(fetched)) => fetched,
        Ok(_) | Err(OpError::Failed) => return Err(refused("unavailable")),
        Err(OpError::Expired) => return Err(refused("expired")),
        Err(OpError::Closed) => return Err(refused("tab_closed")),
    };
    let Some(secrets) = super::ops::known_and_seen_secrets(handle).await else {
        return Err(refused("redaction_refused"));
    };
    let redactor = DynamicSecretRedactor::new(&secrets);
    let scrub_text = |s: &str| super::redact::redact_observed_with(s, redactor.as_ref());
    let scrub_url = |s: &str| super::redact::redact_url_with(s, redactor.as_ref());
    if fetched.get("kind").and_then(Value::as_str) == Some("err") {
        let message = fetched.get("message").and_then(Value::as_str).unwrap_or("");
        let cross_origin = fetched.get("crossOrigin") == Some(&Value::Bool(true));
        return Ok(json!({
                "url": scrub_url(parsed.as_str()),
                "status": 0,
                "ok": false,
                "contentType": "",
                "format": format,
                "text": "",
                "truncated": false,
                "detail": classify(message, cross_origin),
        }));
    }
    let final_url = fetched
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .unwrap_or(parsed.as_str());
    let content_type = fetched
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut truncated = fetched.get("truncated") == Some(&Value::Bool(true));
    // PDF bytes come as base64 and leave as extracted text, redacted like any page text.
    let mut pdf_info = None;
    let raw_text = match fetched.get("bodyBase64").and_then(Value::as_str) {
        Some(encoded) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap_or_default();
            let pdf = pdf_text::extract(&bytes, truncated, MAX_FETCH_PDF_BYTES);
            truncated |= pdf.truncated;
            pdf_info = Some(pdf.info());
            pdf.text
        }
        None => fetched
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    };
    let mut text = scrub_text(&raw_text);
    if text.encode_utf16().count() > max_chars {
        text = utf16_prefix(&text, max_chars).to_owned();
        truncated = true;
    }
    let mut value = json!({
        "url": scrub_url(final_url),
        "status": fetched.get("status").and_then(Value::as_u64).unwrap_or(0),
        "ok": fetched.get("ok") == Some(&Value::Bool(true)),
        "contentType": utf16_prefix(&scrub_text(content_type), 256),
        "format": format,
        "text": text,
        "truncated": truncated,
    });
    if let Some(bytes) = fetched
        .get("byteLength")
        .and_then(Value::as_f64)
        .filter(|b| b.is_finite())
    {
        value["byteLength"] = json!(bytes as u64);
    }
    if let Some(info) = pdf_info {
        value["pdf"] = info;
    }
    Ok(value)
}

/// Whether a path ends in .pdf or in a document's id behind a /pdf/ segment (/pdf/2401.01234v2), as the desktop asks.
fn is_pdf_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    if path.ends_with(".pdf") {
        return true;
    }
    let mut segments = path.strip_suffix('/').unwrap_or(&path).rsplit('/');
    segments.next().is_some_and(|id| !id.is_empty()) && segments.next() == Some("pdf")
}

/// Whether a content type is a PDF's.
pub(crate) fn is_pdf_type(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or("").trim();
    ["application/pdf", "application/x-pdf"]
        .iter()
        .any(|pdf| kind.eq_ignore_ascii_case(pdf))
}

/// tab.read() of a PDF tab (a headful browser's viewer shows stub chrome, not the text) or of a PDF's URL whose page
/// shows no words: the document's text from a fetch of the tab's URL, else the PDF fallback. Some(refusal) when the
/// fetch refused for redaction (the read refuses too); None otherwise, with the page updated in place.
pub(crate) async fn read_pdf_into(
    handle: &TabHandle,
    observation: &Value,
    page: &mut Value,
    offset: usize,
    max_chars: Option<u32>,
) -> Option<Value> {
    let obs_is_pdf =
        observation.get("contentType").and_then(Value::as_str) == Some("application/pdf");
    let raw_url = handle.with_tab(|t| t.url.clone()).unwrap_or_default();
    let parsed = url::Url::parse(&raw_url).ok();
    let pdf_url = parsed.as_ref().is_some_and(|u| is_pdf_path(u.path()));
    let wordless_pdf_url = pdf_url && !has_words(page);
    if !(obs_is_pdf || wordless_pdf_url) {
        return None;
    }
    let fetched = match parsed {
        Some(parsed)
            if matches!(parsed.scheme(), "http" | "https")
                && super::egress::is_allowed_navigation_url(&raw_url, handle.browser.egress) =>
        {
            match fetch_value(handle, &parsed, "text", pdf_text::MAX_TEXT_CHARS).await {
                Ok(value) => Some(value),
                Err(refusal)
                    if refusal.get("reason").and_then(Value::as_str)
                        == Some("redaction_refused") =>
                {
                    return Some(refusal);
                }
                Err(_) => None,
            }
        }
        _ => None,
    };
    apply_pdf_read(page, obs_is_pdf, fetched.as_ref(), offset, max_chars);
    None
}

fn has_words(page: &Value) -> bool {
    page.get("text")
        .and_then(Value::as_str)
        .is_some_and(|t| t.chars().any(char::is_alphanumeric))
}

/// The read decision, as the desktop's: a fetch that answered a PDF gives its text (or the fallback with its note);
/// a fetch that answered another type means the page only embeds a PDF, so it keeps its own text; without an answer
/// a PDF tab whose page shows no words gets the fallback.
pub(crate) fn apply_pdf_read(
    page: &mut Value,
    obs_is_pdf: bool,
    fetched: Option<&Value>,
    offset: usize,
    max_chars: Option<u32>,
) {
    let (confirmed, pdf) = match fetched {
        Some(f) if f.get("pdf").is_some() => (true, Some(f)),
        Some(f)
            if f.get("ok") == Some(&Value::Bool(true))
                && f.get("contentType")
                    .and_then(Value::as_str)
                    .is_some_and(|c| !c.trim().is_empty()) =>
        {
            (false, None)
        }
        _ => (obs_is_pdf, None),
    };
    if !confirmed || (pdf.is_none() && has_words(page)) {
        return;
    }
    let mut truncated = page.get("truncated") == Some(&Value::Bool(true));
    let extracted = pdf.and_then(|f| {
        let text = f.get("text").and_then(Value::as_str)?;
        (f.pointer("/pdf/status").and_then(Value::as_str) == Some("text")
            && !text.trim().is_empty())
        .then(|| {
            truncated |= f.get("truncated") == Some(&Value::Bool(true));
            text.to_owned()
        })
    });
    let text = extracted.unwrap_or_else(|| {
        let title = page.get("title").and_then(Value::as_str).unwrap_or("").trim();
        let url = page.get("url").and_then(Value::as_str).unwrap_or("");
        let size = pdf
            .and_then(|f| f.get("byteLength").and_then(Value::as_u64))
            .filter(|n| *n > 0)
            .map_or_else(|| "unknown size".to_owned(), |n| format!("{n} bytes"));
        let reason = pdf
            .and_then(|f| f.pointer("/pdf/note").and_then(Value::as_str))
            .unwrap_or("Chromium renders inline PDFs inside an embedded viewer whose text layer is not exposed in DOM/AX.");
        let mut lines = vec![
            format!("Inline PDF document: {}", if title.is_empty() { "Inline PDF Document" } else { title }),
            "Content-Type: application/pdf".to_owned(),
            format!("Size: {size}"),
        ];
        if !url.is_empty() {
            lines.push(format!("URL: {url}"));
        }
        lines.push(format!(
            "{reason} tab.fetch({}) reads the same PDF response; tab.screenshot() shows its pages.",
            serde_json::to_string(url).unwrap_or_default()
        ));
        lines.join("\n")
    });
    let total_chars = text.chars().count();
    let max = max_chars.map_or(usize::MAX, |n| n as usize);
    let sliced: String = text.chars().skip(offset).take(max).collect();
    let sliced_len = sliced.chars().count();
    let next_offset = offset.saturating_add(sliced_len);
    let has_more = next_offset < total_chars;
    page["text"] = json!(sliced);
    page["truncated"] = json!(truncated || has_more);
    page["contentType"] = json!("application/pdf");
    if let Value::Object(map) = page {
        if offset > 0 || has_more {
            map.insert("offset".into(), json!(offset));
            map.insert("hasMore".into(), json!(has_more));
            if has_more {
                map.insert("nextOffset".into(), json!(next_offset));
            } else {
                map.remove("nextOffset");
            }
        } else {
            map.remove("offset");
            map.remove("hasMore");
            map.remove("nextOffset");
        }
    }
}
