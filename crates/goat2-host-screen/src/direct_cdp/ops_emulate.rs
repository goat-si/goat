//! emulate (parity with the retired Node helper's tabExtraActions.ts) and pdf (the desktop's printPdf
//! contract: refused when the page shows a secret or embeds a frame from another origin).

use super::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use super::ops::Screening;
use super::outcome::{dispatched_ok, lost_channel, ok_value, refused};
use super::scripts::PRINT_TEXT_FN;
use super::tab::{DEFAULT_VIEWPORT, OpError, TabHandle};
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const VIEWPORT_MIN: u64 = 100;
const VIEWPORT_MAX: u64 = 4096;
const LATENCY_MAX_MS: u64 = 10_000;
const TOUCH_POINTS: u64 = 5;
/// Text checked before printing; a larger page is refused (it cannot be checked).
const PRINT_TEXT_LIMIT: usize = 2 * 1024 * 1024;
const PDF_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Forces style and layout so emulated media and generated content are current.
const FORCE_LAYOUT_FN: &str = "(function () { void document.documentElement.getBoundingClientRect(); void getComputedStyle(document.documentElement).content; return true; })";

type State = Map<String, Value>;

/// The `Emulation.setEmulatedMedia` params for `emulation` (None: no emulate change in force).
/// Unset features take the Node helper's `DEFAULT_MEDIA` (tabExtraActions.ts), which are also
/// Playwright's page defaults: light and no reduced motion. Every agent tab starts with them, so a
/// page never follows the host desktop's theme (a dark Windows or macOS desktop otherwise serves
/// `prefers-color-scheme: dark` to every headless page).
pub(crate) fn media_params(emulation: Option<&State>) -> Value {
    let pick = |key: &str, default: &str| {
        emulation
            .and_then(|e| e.get(key))
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_owned()
    };
    json!({"media": "", "features": [
        {"name": "prefers-color-scheme", "value": pick("colorScheme", "light")},
        {"name": "prefers-reduced-motion", "value": pick("reducedMotion", "no-preference")},
    ]})
}

/// The checked emulate request: Ok(None) for a reset, Ok(Some(state)) for a change.
pub(crate) fn parse_emulation(raw: Option<&Value>) -> Result<Option<State>, ()> {
    let obj = raw.and_then(Value::as_object).ok_or(())?;
    const ALLOWED: [&str; 7] = [
        "viewport",
        "colorScheme",
        "reducedMotion",
        "javaScriptEnabled",
        "offline",
        "latencyMs",
        "reset",
    ];
    if obj.is_empty() || obj.keys().any(|k| !ALLOWED.contains(&k.as_str())) {
        return Err(());
    }
    if obj.contains_key("reset") {
        return if obj.get("reset") == Some(&Value::Bool(true)) && obj.len() == 1 {
            Ok(None)
        } else {
            Err(())
        };
    }
    let mut out = State::new();
    if let Some(v) = obj.get("viewport") {
        let vp = v.as_object().ok_or(())?;
        const KEYS: [&str; 5] = [
            "width",
            "height",
            "deviceScaleFactor",
            "isMobile",
            "hasTouch",
        ];
        if vp.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err(());
        }
        let edge = |k: &str| {
            vp.get(k)
                .and_then(Value::as_u64)
                .filter(|n| (VIEWPORT_MIN..=VIEWPORT_MAX).contains(n))
        };
        let (Some(w), Some(h)) = (edge("width"), edge("height")) else {
            return Err(());
        };
        let mut view = json!({"width": w, "height": h});
        if let Some(d) = vp.get("deviceScaleFactor") {
            let d = d
                .as_f64()
                .filter(|d| d.is_finite() && (0.5..=4.0).contains(d))
                .ok_or(())?;
            view["deviceScaleFactor"] = json!(d);
        }
        for k in ["isMobile", "hasTouch"] {
            if let Some(b) = vp.get(k) {
                view[k] = json!(b.as_bool().ok_or(())?);
            }
        }
        out.insert("viewport".into(), view);
    }
    if let Some(s) = obj.get("colorScheme") {
        let s = s
            .as_str()
            .filter(|s| matches!(*s, "light" | "dark" | "no-preference"))
            .ok_or(())?;
        out.insert("colorScheme".into(), json!(s));
    }
    if let Some(s) = obj.get("reducedMotion") {
        let s = s
            .as_str()
            .filter(|s| matches!(*s, "reduce" | "no-preference"))
            .ok_or(())?;
        out.insert("reducedMotion".into(), json!(s));
    }
    if let Some(b) = obj.get("javaScriptEnabled") {
        out.insert("javaScriptEnabled".into(), json!(b.as_bool().ok_or(())?));
    }
    if let Some(b) = obj.get("offline") {
        out.insert("offline".into(), json!(b.as_bool().ok_or(())?));
    }
    if let Some(l) = obj.get("latencyMs") {
        let l = l.as_u64().filter(|l| *l <= LATENCY_MAX_MS).ok_or(())?;
        out.insert("latencyMs".into(), json!(l));
    }
    Ok(Some(out))
}

/// The CDP calls that move the tab from one emulation to the next; only what changed is sent.
pub(crate) fn emulation_steps(
    previous: Option<&State>,
    next: Option<&State>,
) -> Vec<(&'static str, Value)> {
    let empty = State::new();
    let (before, after) = (previous.unwrap_or(&empty), next.unwrap_or(&empty));
    let mut steps = Vec::new();
    let (vb, va) = (before.get("viewport"), after.get("viewport"));
    if vb != va {
        let params = match va {
            Some(v) => json!({
                "width": v["width"], "height": v["height"],
                "deviceScaleFactor": v.get("deviceScaleFactor").cloned().unwrap_or(json!(0)),
                "mobile": v["isMobile"] == json!(true),
                "screenWidth": v["width"], "screenHeight": v["height"],
            }),
            None => json!({
                "width": DEFAULT_VIEWPORT.0, "height": DEFAULT_VIEWPORT.1, "deviceScaleFactor": 1, "mobile": false,
                "screenWidth": DEFAULT_VIEWPORT.0, "screenHeight": DEFAULT_VIEWPORT.1,
            }),
        };
        steps.push(("Emulation.setDeviceMetricsOverride", params));
    }
    let touch = |s: Option<&Value>| s.is_some_and(|v| v["hasTouch"] == json!(true));
    if touch(vb) != touch(va) {
        let params = if touch(va) {
            json!({"enabled": true, "maxTouchPoints": TOUCH_POINTS})
        } else {
            json!({"enabled": false})
        };
        steps.push(("Emulation.setTouchEmulationEnabled", params));
    }
    if before.get("colorScheme") != after.get("colorScheme")
        || before.get("reducedMotion") != after.get("reducedMotion")
    {
        steps.push(("Emulation.setEmulatedMedia", media_params(Some(after))));
    }
    let disabled = |s: &State| s.get("javaScriptEnabled") == Some(&Value::Bool(false));
    if disabled(before) != disabled(after) {
        steps.push((
            "Emulation.setScriptExecutionDisabled",
            json!({"value":disabled(after)}),
        ));
    }
    let offline = |s: &State| s.get("offline") == Some(&json!(true));
    let latency = |s: &State| s.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
    if offline(before) != offline(after) || latency(before) != latency(after) {
        steps.push((
            "Network.emulateNetworkConditions",
            json!({"offline": offline(after), "latency": latency(after), "downloadThroughput": -1, "uploadThroughput": -1}),
        ));
    }
    steps
}

async fn emulate(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Ok(parsed) = parse_emulation(request.get("emulation")) else {
        return refused("params_not_allowed");
    };
    let Some((previous, dialog)) = handle.with_tab(|t| (t.emulation.clone(), t.dialog.is_some()))
    else {
        return refused("tab_closed");
    };
    if parsed.is_some() && dialog {
        return refused("unavailable");
    }
    let next = parsed.map(|change| {
        let mut merged = previous.clone().unwrap_or_default();
        merged.extend(change);
        merged
    });
    let next = next.filter(|m| !m.is_empty());
    let steps = emulation_steps(previous.as_ref(), next.as_ref());
    if Instant::now() >= handle.deadline {
        return refused("expired");
    }
    // Recorded before sending, so a later reset clears whatever part of the plan landed.
    // Keep the previous state until a reset or script re-enable actually lands.
    if let Some(mut pending) = next.clone() {
        if previous.as_ref().and_then(|s| s.get("javaScriptEnabled")) == Some(&Value::Bool(false)) {
            pending.insert("javaScriptEnabled".into(), Value::Bool(false));
        }
        handle.with_tab(|t| t.emulation = Some(pending));
    }
    for (index, (method, params)) in steps.into_iter().enumerate() {
        if handle.cdp(method, params).await.is_err() {
            return if index == 0 && method != "Emulation.setScriptExecutionDisabled" {
                refused("unavailable")
            } else {
                lost_channel()
            };
        }
    }
    handle.with_tab(|t| t.emulation = next.clone());
    dispatched_ok(
        &handle.request_id,
        Some(json!({"emulation": next.map(Value::Object).unwrap_or(json!({}))})),
    )
}

fn paper_inches(paper: Option<&str>) -> Option<(f64, f64)> {
    Some(match paper.unwrap_or("letter") {
        "letter" => (8.5, 11.0),
        "legal" => (8.5, 14.0),
        "a4" => (8.27, 11.69),
        "a3" => (11.69, 16.54),
        "tabloid" => (11.0, 17.0),
        _ => return None,
    })
}

/// Whether a frame tree holds a frame from another origin than its top document.
fn has_foreign_frame(tree: &Value) -> bool {
    let origin = |f: &Value| f["frame"]["securityOrigin"].as_str().map(str::to_owned);
    let top = origin(tree);
    fn walk(node: &Value, top: &Option<String>, origin: &dyn Fn(&Value) -> Option<String>) -> bool {
        node["childFrames"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| {
                let o = origin(child);
                // about:blank and srcdoc children inherit the parent's origin.
                let inherits = child["frame"]["url"]
                    .as_str()
                    .is_some_and(|u| u == "about:blank" || u == "about:srcdoc");
                (!inherits && o != *top) || walk(child, top, origin)
            })
    }
    walk(tree, &top, &origin)
}

/// What the printed text is checked against. Field values under four characters are left out: they are
/// everyday words and digits, and one of them on a page would refuse every print.
struct PrintSecrets {
    values: zeroize::Zeroizing<Vec<String>>,
    redactor: Option<DynamicSecretRedactor>,
}

impl PrintSecrets {
    fn new(known: DynamicSecrets) -> Self {
        let mut known = known;
        known.sensitive_values.retain_mut(|value| {
            let kept = value.chars().count() >= 4;
            if !kept {
                zeroize::Zeroize::zeroize(value);
            }
            kept
        });
        Self {
            redactor: DynamicSecretRedactor::strict(&known),
            values: std::mem::take(&mut known.sensitive_values).into(),
        }
    }
}

fn holds_secret(text: &str, known: &PrintSecrets) -> bool {
    // Checked strings are joined by newlines; text rendered side by side from separate nodes is
    // checked joined with a space and with nothing between the parts too.
    [
        text.to_owned(),
        text.replace('\n', " "),
        text.replace('\n', ""),
    ]
    .iter()
    .any(|joined| holds_secret_in(joined, known))
}

fn holds_secret_in(text: &str, known: &PrintSecrets) -> bool {
    super::redact::redact_observed_text(text) != text
        || super::redact::contains_luhn_card_number(text)
        || known.values.iter().any(|k| text.contains(k.as_str()))
        || known.redactor.as_ref().is_some_and(|r| r.contains(text))
}

async fn pdf(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    use super::prepaint_blank::{
        BlankError, DEFAULT_LEASE_MS, MAX_NAV_RETRIES, PrePaintBlankGuard,
    };
    let options = request
        .get("pdf")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let Some((width, height)) = paper_inches(options.get("paper").and_then(Value::as_str)) else {
        return refused("params_not_allowed");
    };
    if handle.with_tab(|t| t.dialog.is_some()) != Some(false) {
        return refused("unavailable");
    }
    for attempt in 0..MAX_NAV_RETRIES {
        let pre_screening = Screening::of(handle).await;
        if pre_screening == Screening::Refused {
            return refused("redaction_refused");
        }
        let guard = if pre_screening != Screening::Off {
            let include_main = pre_screening == Screening::Full;
            match PrePaintBlankGuard::acquire(handle, include_main, DEFAULT_LEASE_MS).await {
                Ok(guard) => Some(guard),
                Err(BlankError::NavigationRace) if attempt + 1 < MAX_NAV_RETRIES => continue,
                Err(_) => return refused("redaction_refused"),
            }
        } else {
            None
        };
        // Page scripts and animations stay off from the check through the print: no beforeprint
        // handler, timer or animation can change what prints after it was checked.
        if super::ops::freeze(handle, true).await.is_err() {
            let _ = super::ops::freeze(handle, false).await;
            if let Some(guard) = guard {
                guard.release(handle).await;
            }
            return refused("redaction_refused");
        }
        let printed = checked_print(handle, &options, width, height, guard.as_ref()).await;
        let _ = restore_media(handle).await;
        let _ = super::ops::freeze(handle, false).await;
        if let Some(guard) = guard {
            guard.release(handle).await;
        }
        match printed {
            Ok(value) => return value,
            Err(PrintFailure::NavigationRace) if attempt + 1 < MAX_NAV_RETRIES => continue,
            Err(PrintFailure::NavigationRace) => return refused("redaction_refused"),
            Err(PrintFailure::Done(value)) => return value,
        }
    }
    refused("redaction_refused")
}

enum PrintFailure {
    NavigationRace,
    Done(Value),
}

/// Puts back the media the tab emulates (or the defaults) after the print-media check.
async fn restore_media(handle: &TabHandle) -> Result<(), OpError> {
    let emulation = handle.with_tab(|t| t.emulation.clone()).flatten();
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let target = handle.target();
    handle
        .browser
        .call_target(
            &target,
            "Emulation.setEmulatedMedia",
            media_params(emulation.as_ref()),
            deadline,
        )
        .await
        .map(|_| ())
        .map_err(OpError::from)
}

/// Shows the page as it prints; [restore_media] ends it.
async fn emulate_print(handle: &TabHandle) -> bool {
    handle
        .cdp("Emulation.setEmulatedMedia", json!({"media": "print"}))
        .await
        .is_ok()
        && handle.cdp("DOM.enable", json!({})).await.is_ok()
        // The print media applies at the next style recalculation: force it before reading pseudo-elements.
        && handle.call_world(FORCE_LAYOUT_FN, &[]).await == Ok(Value::Bool(true))
}

/// Refuses unless everything that can print holds no secret: DOM text and attributes of every root, closed shadow roots
/// and same-process frames included, form values, and the generated content of every pseudo-element under print media.
async fn check_printed_text(handle: &TabHandle) -> Result<(), Value> {
    let Ok(Value::Object(page_text)) = handle
        .call_world(PRINT_TEXT_FN, &[json!(PRINT_TEXT_LIMIT)])
        .await
    else {
        // Too large or unreadable: it cannot be checked, so it is not printed.
        return Err(refused("redaction_refused"));
    };
    let (Some(page_printed), Some(page_attrs)) = (
        page_text.get("text").and_then(Value::as_str),
        page_text.get("attrs").and_then(Value::as_str),
    ) else {
        return Err(refused("redaction_refused"));
    };
    let Ok(root) = super::pierce::document(handle).await else {
        return Err(refused("redaction_refused"));
    };
    let Some((dom_text, dom_attrs, pseudos)) =
        super::pierce::strings_and_pseudos(&root, PRINT_TEXT_LIMIT)
    else {
        return Err(refused("redaction_refused"));
    };
    let mut generated = String::new();
    if !super::pierce::generated_content(handle, &pseudos, &mut generated).await {
        return Err(refused("redaction_refused"));
    }
    let Some(known) = super::ops::known_secrets(handle).await else {
        return Err(refused("unavailable"));
    };
    let known = PrintSecrets::new(known);
    // Each stream on its own (printed text in document order, attribute text, generated content),
    // then everything together: an attribute or another stream never splits what prints.
    let all = [
        page_printed,
        page_attrs,
        dom_text.as_str(),
        dom_attrs.as_str(),
        generated.as_str(),
    ]
    .join("\n");
    let streams = [
        page_printed,
        page_attrs,
        &dom_text,
        &dom_attrs,
        &generated,
        &all,
    ];
    if streams.iter().any(|stream| holds_secret(stream, &known)) {
        return Err(refused("redaction_refused"));
    }
    Ok(())
}

/// With the page frozen: checks what the person's setting screens, prints, and refuses on any DOM mutation.
async fn checked_print(
    handle: &TabHandle,
    options: &Map<String, Value>,
    width: f64,
    height: f64,
    guard: Option<&super::prepaint_blank::PrePaintBlankGuard>,
) -> Result<Value, PrintFailure> {
    use super::prepaint_blank::BlankError;
    let origin_before = handle
        .with_tab(|t| t.url.clone())
        .and_then(|u| url::Url::parse(&u).ok())
        .map(|u| u.origin());
    let Ok(tree) = handle.cdp("Page.getFrameTree", json!({})).await else {
        return Err(PrintFailure::Done(refused("unavailable")));
    };
    // First, so that a secret only the print shows counts for the screening too.
    if !emulate_print(handle).await {
        return Err(PrintFailure::Done(refused("redaction_refused")));
    }
    let screening = Screening::of(handle).await;
    if screening == Screening::Refused
        || (screening != Screening::Off && has_foreign_frame(&tree["frameTree"]))
    {
        return Err(PrintFailure::Done(refused("redaction_refused")));
    }
    if screening == Screening::Full
        && let Err(refusal) = check_printed_text(handle).await
    {
        return Err(PrintFailure::Done(refusal));
    }
    if Instant::now() >= handle.deadline {
        return Err(PrintFailure::Done(refused("expired")));
    }
    if handle.call_world(super::ops::WATCH_START_FN, &[]).await != Ok(Value::Bool(true)) {
        return Err(PrintFailure::Done(refused("redaction_refused")));
    }
    let mut params = json!({
        "landscape": options.get("landscape") == Some(&json!(true)),
        "printBackground": options.get("printBackground") == Some(&json!(true)),
        "scale": options.get("scale").and_then(Value::as_f64).unwrap_or(1.0),
        "paperWidth": width, "paperHeight": height,
        "displayHeaderFooter": false, "generateTaggedPDF": false, "generateDocumentOutline": false,
        "preferCSSPageSize": false, "transferMode": "ReturnAsBase64",
    });
    if let Some(ranges) = options.get("pageRanges").and_then(Value::as_str) {
        params["pageRanges"] = json!(ranges);
    }
    let printed = handle.cdp("Page.printToPDF", params).await;
    let mutations = handle.call_world(super::ops::WATCH_STOP_FN, &[]).await;
    if let Some(guard) = guard {
        match guard.verify(handle).await {
            Ok(()) => {}
            Err(BlankError::NavigationRace) => return Err(PrintFailure::NavigationRace),
            Err(BlankError::Refused) => {
                return Err(PrintFailure::Done(refused("redaction_refused")));
            }
        }
    }
    let Ok(printed) = printed else {
        return Err(PrintFailure::Done(refused("unavailable")));
    };
    if (screening != Screening::Off && mutations != Ok(json!(0)))
        || Screening::of(handle).await != screening
    {
        return Err(PrintFailure::Done(refused("redaction_refused")));
    }
    let Some(data) = printed["data"].as_str() else {
        return Err(PrintFailure::Done(refused("unavailable")));
    };
    use base64::Engine as _;
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
        return Err(PrintFailure::Done(refused("unavailable")));
    };
    if bytes.len() > PDF_MAX_BYTES {
        return Err(PrintFailure::Done(refused("image_too_large")));
    }
    let origin_after = handle
        .with_tab(|t| t.url.clone())
        .and_then(|u| url::Url::parse(&u).ok())
        .map(|u| u.origin());
    if origin_after != origin_before {
        return Err(PrintFailure::NavigationRace);
    }
    let latin1: String = bytes.iter().map(|b| char::from(*b)).collect();
    let pages = latin1
        .match_indices("/Type")
        .filter(|(i, _)| {
            let rest = latin1[i + 5..].trim_start();
            rest.starts_with("/Page") && !rest[5..].starts_with(|c: char| c.is_ascii_alphabetic())
        })
        .count();
    Ok(ok_value(
        json!({"base64": data, "pages": pages, "bytes": bytes.len()}),
        false,
    ))
}

/// Runs emulate or pdf.
pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    match op {
        "emulate" => emulate(handle, request).await,
        "pdf" => pdf(handle, request).await,
        _ => refused("unsupported_op"),
    }
}

#[cfg(test)]
#[path = "ops_emulate_tests.rs"]
mod tests;
