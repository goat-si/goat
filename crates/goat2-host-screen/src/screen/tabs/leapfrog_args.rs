//! Arguments, guards and replies for the Browser 4.1 tab calls: openTab with a profile,
//! tab.waitForFunction, waitFor({ download }), tab.pdf, tab.exportHar, tab.route / tab.unroute, plus
//! the end-of-cell route clear and the PDF file the cell gets back.
//!
//! Options parse straight into the checked contract types, so a value outside their bounds is
//! refused here and nothing is sent. Routes are cell-scoped like emulation: every tab a cell
//! routed gets `unroute {}` once the cell ends, whatever way it ends, so a person never inherits
//! an agent's interception (the desktop also clears them on takeover, guest replacement, close,
//! DevTools, debugger detach, port dispose and at the cell's deadline).

use super::*;
use goat2_contracts::screen_relay::{
    SCREEN_TAB_DOM_CEILING_DEFAULT_MS, SCREEN_TAB_DOM_QUIET_DEFAULT_MS,
    SCREEN_TAB_DOM_SETTLE_DEFAULT_MS, ScreenTabDomCeilingMs, ScreenTabDomQuietMs,
    ScreenTabDomSettleMs, ScreenTabDownloadWaitMs, ScreenTabFunctionWaitMs, ScreenTabHarQuery,
    ScreenTabPdfOptions, ScreenTabPollingMs, ScreenTabProfile, ScreenTabRoutePattern,
    ScreenTabRouteSpec, ScreenTabStorageKinds,
};

/// How long the end-of-cell route clear waits for each tab's answer (tried twice).
const ROUTE_CLEAR_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);
/// Largest PDF the host accepts from the desktop.
pub(super) const PDF_MAX_BYTES: usize = 4 * 1024 * 1024;
/// PDFs kept per thread in the host's temp folder (the oldest go first).
const PDF_KEEP_PER_THREAD: usize = 16;
/// Default and largest wait for a download.
const DOWNLOAD_WAIT_DEFAULT_MS: u32 = 30_000;

fn options(args: &Value) -> Value {
    let mut object = args.as_object().cloned().unwrap_or_default();
    object.remove("targetRef");
    Value::Object(object)
}

/// The profile an openTab call asks for, or None for the default open.
pub(super) fn open_profile(args: &Value) -> Result<Option<ScreenTabProfile>, Value> {
    let profile_id = args.get("profileId");
    let incognito = args.get("incognito");
    if profile_id.is_none() && incognito.is_none() {
        return Ok(None);
    }
    let mut choice = serde_json::Map::new();
    if let Some(id) = profile_id {
        choice.insert("profileId".into(), id.clone());
    }
    if let Some(flag) = incognito {
        choice.insert("incognito".into(), flag.clone());
    }
    serde_json::from_value::<ScreenTabProfile>(Value::Object(choice))
        .map(Some)
        .map_err(|_| {
            invalid_arg(
                "openTab takes profileId (1..64 of letters, digits, _ and -) or incognito: true, not both; nothing was sent.",
                "Pass screen.openTab({ url, profileId }) with a profile the person set up, or screen.openTab({ url, incognito: true }).",
            )
        })
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WaitForFunctionArgs {
    expression: ScreenRelayText,
    #[serde(default)]
    timeout_ms: Option<ScreenTabFunctionWaitMs>,
    #[serde(default)]
    polling_ms: Option<ScreenTabPollingMs>,
}

/// waitForFunction: the same cookie guard as evaluate, then the checked bounds.
pub(super) fn wait_for_function_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    let parsed = serde_json::from_value::<WaitForFunctionArgs>(options(args))
        .ok()
        .filter(|a| !a.expression.as_str().trim().is_empty())
        .ok_or_else(|| {
            invalid_arg(
                "waitForFunction takes a non-empty expression, timeoutMs (0..30000) and pollingMs (50..2000); nothing was sent.",
                "Pass a read-only expression, for example tab.waitForFunction('window.appReady === true', { timeoutMs: 5000 }).",
            )
        })?;
    if is_blocked_cookie_evaluate_expression(parsed.expression.as_str()) {
        return Err(refused(
            "redaction_refused",
            "waitForFunction cannot read or modify browser cookies, storage, or credential APIs (document.cookie / cookieStore / localStorage / sessionStorage), open connections (fetch / XMLHttpRequest / WebSocket: use tab.fetch(url) to read one), list a window's or document's properties, run text as code, or create script elements or elements with a computed tag name; nothing was sent.",
            refusal_step("redaction_refused"),
        ));
    }
    Ok(ScreenTabRequest::WaitForFunction {
        tab_ref: tab_ref.clone(),
        expression: parsed.expression,
        timeout_ms: parsed.timeout_ms,
        polling_ms: parsed.polling_ms,
    })
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DomSettleArgs {
    #[serde(default)]
    quiet_ms: Option<ScreenTabDomQuietMs>,
    #[serde(default)]
    noisy_ceiling_ms: Option<ScreenTabDomCeilingMs>,
    #[serde(default)]
    timeout_ms: Option<ScreenTabDomSettleMs>,
}

/// Standalone `tab.domSettle()` and the `dom_settle` batch step. A quiet time the page could never reach before the wait ends is refused.
pub(super) fn dom_settle_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    let parsed = serde_json::from_value::<DomSettleArgs>(options(args))
        .ok()
        .filter(|a| {
            let quiet = a.quiet_ms.map_or(SCREEN_TAB_DOM_QUIET_DEFAULT_MS, |n| n.get());
            let ceiling = a
                .noisy_ceiling_ms
                .map_or(SCREEN_TAB_DOM_CEILING_DEFAULT_MS, |n| n.get());
            let timeout = a
                .timeout_ms
                .map_or(SCREEN_TAB_DOM_SETTLE_DEFAULT_MS, |n| n.get());
            quiet <= ceiling.min(timeout)
        })
        .ok_or_else(|| {
            invalid_arg(
                "domSettle takes quietMs (20..1000, default 80), noisyCeilingMs (50..5000, default 600) and timeoutMs (50..10000, default 1500), with quietMs at most the other two; nothing was sent.",
                "Call tab.domSettle() or pass { method: 'dom_settle' } for the defaults.",
            )
        })?;
    Ok(ScreenTabRequest::DomSettle {
        tab_ref: tab_ref.clone(),
        quiet_ms: parsed.quiet_ms,
        noisy_ceiling_ms: parsed.noisy_ceiling_ms,
        timeout_ms: parsed.timeout_ms,
    })
}

fn condition_source(args: &Value) -> &Value {
    args.get("condition")
        .filter(|v| v.is_object())
        .unwrap_or(args)
}

/// Whether a waitFor names a download.
pub(super) fn is_download_wait(args: &Value) -> bool {
    condition_source(args).get("download").is_some()
}

/// waitFor({ download: true | { filename?, url? } }, timeoutMs?). A download wait takes no other
/// condition key.
pub(super) fn download_wait_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    let src = condition_source(args);
    let bad = || {
        invalid_arg(
            "waitFor({ download }) takes download: true or { filename?, url? } (substrings) alone, and timeoutMs up to 120000; nothing was sent.",
            "Click what starts the download, then await tab.waitFor({ download: { filename: '.csv' } }, { timeoutMs: 30000 }).",
        )
    };
    let others = src.as_object().is_some_and(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "download" | "timeoutMs" | "targetRef"))
    });
    let Some(wanted) = src.get("download").filter(|_| !others) else {
        return Err(bad());
    };
    let text = |v: Option<&Value>| -> Result<Option<ScreenRelayShortText>, ()> {
        match v {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .and_then(ScreenRelayShortText::new)
                .map(Some)
                .ok_or(()),
        }
    };
    let (filename, url_includes) = match wanted {
        Value::Bool(true) => (None, None),
        Value::Object(o) if o.keys().all(|k| matches!(k.as_str(), "filename" | "url")) => {
            match (text(o.get("filename")), text(o.get("url"))) {
                (Ok(f), Ok(u)) => (f, u),
                _ => return Err(bad()),
            }
        }
        _ => return Err(bad()),
    };
    let timeout = match args.get("timeoutMs").or_else(|| src.get("timeoutMs")) {
        None => ScreenTabDownloadWaitMs::new(DOWNLOAD_WAIT_DEFAULT_MS),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .and_then(ScreenTabDownloadWaitMs::new),
    };
    let Some(timeout_ms) = timeout else {
        return Err(bad());
    };
    Ok(ScreenTabRequest::WaitForDownload {
        tab_ref: tab_ref.clone(),
        filename,
        url_includes,
        timeout_ms: Some(timeout_ms),
    })
}

pub(super) fn pdf_request(args: &Value, tab_ref: &ScreenTabRef) -> Result<ScreenTabRequest, Value> {
    serde_json::from_value::<ScreenTabPdfOptions>(options(args))
        .map(|pdf| ScreenTabRequest::Pdf {
            tab_ref: tab_ref.clone(),
            pdf,
        })
        .map_err(|_| {
            invalid_arg(
                "pdf takes landscape, printBackground, scale (0.1..2), paper (letter | legal | a4 | a3 | tabloid) and pageRanges (\"1-3, 5\"); nothing was sent.",
                "Pass only those options, for example tab.pdf({ paper: \"a4\" }).",
            )
        })
}

pub(super) fn export_har_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    serde_json::from_value::<ScreenTabHarQuery>(options(args))
        .map(|query| ScreenTabRequest::ExportHar {
            tab_ref: tab_ref.clone(),
            query,
        })
        .map_err(|_| {
            invalid_arg(
                "exportHar takes url (substring) and limit (1..200); nothing was sent.",
                "Pass only those filters, for example tab.exportHar({ url: \"/api/\" }).",
            )
        })
}

/// The literal host of a route pattern (scheme://host/...), or None when the host has a wildcard
/// or the pattern names no scheme (the desktop then checks every paused request's host).
pub(super) fn route_pattern_host(pattern: &str) -> Option<String> {
    let (_, rest) = pattern.split_once("://")?;
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    if host.is_empty() || host.contains(['*', '?', '[', '\\']) {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// A route on a literal IdP or payment host (or any parent domain of one) is never installed.
pub(crate) fn route_host_blocked(pattern: &str) -> bool {
    route_pattern_host(pattern).is_some_and(|host| {
        goat2_host_secrets::blocked_hosts::evaluate_passkey_rp_id(&host).is_blocked()
    })
}

pub(super) fn route_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
    tabs: &Mutex<super::super::child::Bindings>,
) -> Result<ScreenTabRequest, Value> {
    let route = serde_json::from_value::<ScreenTabRouteSpec>(options(args)).map_err(|_| {
        invalid_arg(
            "route takes pattern (a url glob, 1..512 chars), action { kind: abort | fulfill | continue | delay, ... } and times (1..1000); headers never name cookies, credentials or transport headers; nothing was sent.",
            "For example tab.route('*/api/user', { fulfill: { status: 200, json: { name: 'Ada' } } }).",
        )
    })?;
    if route_host_blocked(route.pattern.as_str()) {
        return Err(refused(
            "blocked_host",
            "Routes never touch identity-provider sign-in or payment hosts; nothing was sent.",
            "Route only the app's own hosts; sign-in and payment pages stay with the person.",
        ));
    }
    note_routed(tabs, tab_ref);
    Ok(ScreenTabRequest::Route {
        tab_ref: tab_ref.clone(),
        route,
    })
}

/// clearStorage: the tab's current origin only; absent storages clears every kind.
pub(super) fn clear_storage_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    let options = options(args);
    if let Some(key) = options
        .as_object()
        .and_then(|o| o.keys().find(|k| k.as_str() != "storages"))
    {
        return Err(invalid_arg(
            &format!("clearStorage does not take {key}; it takes storages; nothing was sent."),
            "Call tab.clearStorage() or tab.clearStorage({ storages: [\"cookies\", \"local_storage\"] }).",
        ));
    }
    let storages = match options.get("storages") {
        None => None,
        Some(v) => Some(
            serde_json::from_value::<ScreenTabStorageKinds>(v.clone()).map_err(|_| {
                invalid_arg(
                    "clearStorage storages is an array of distinct cookies, local_storage, session_storage, indexed_db, cache_storage or service_workers; nothing was sent.",
                    "Omit storages to clear every kind for the tab's current origin, or name the kinds to clear.",
                )
            })?,
        ),
    };
    Ok(ScreenTabRequest::ClearStorage {
        tab_ref: tab_ref.clone(),
        storages,
    })
}

pub(super) fn unroute_request(
    args: &Value,
    tab_ref: &ScreenTabRef,
) -> Result<ScreenTabRequest, Value> {
    let pattern = match options(args).get("pattern") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenTabRoutePattern::new)
                .ok_or_else(|| {
                    invalid_arg(
                        "unroute takes the pattern of a route, or nothing to remove every route; nothing was sent.",
                        "Call tab.unroute() or tab.unroute('*/api/user').",
                    )
                })?,
        ),
    };
    Ok(ScreenTabRequest::Unroute {
        tab_ref: tab_ref.clone(),
        pattern,
    })
}

/// Remembers that this cell routed the tab (the latest ref wins), so the cell end clears it.
fn note_routed(tabs: &Mutex<super::super::child::Bindings>, tab_ref: &ScreenTabRef) {
    let mut table = tabs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    table
        .routed_tabs
        .retain(|known| known.tab_id != tab_ref.tab_id);
    table.routed_tabs.push(tab_ref.clone());
}

/// Clears every route on every tab the cell routed. The supervisor calls it after every cell,
/// stopped cells included, before the emulation reset. A send that fails is tried once more; the
/// desktop also drops the routes at the cell's deadline, so a lost clear never outlives the cell.
pub(in crate::screen) async fn reset_cell_routes(
    port: Option<&dyn TabPort>,
    thread: &str,
    bindings: &Mutex<super::super::child::Bindings>,
) -> usize {
    let tabs = std::mem::take(
        &mut bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .routed_tabs,
    );
    let Some(port) = port else {
        return 0;
    };
    let thread = goat2_contracts::ThreadId::new(thread);
    let mut sent = 0;
    for tab_ref in tabs {
        for _attempt in 0..2 {
            let request = ScreenTabRequest::Unroute {
                tab_ref: tab_ref.clone(),
                pattern: None,
            };
            let answered = port
                .send(&thread, request, Instant::now() + ROUTE_CLEAR_BUDGET)
                .await;
            sent += 1;
            // Answered (cleared, or refused because the tab is gone or a person holds it: the
            // desktop then owns the clear) needs no retry; an unsent or unanswered clear does.
            if matches!(answered, super::super::relay::TabSend::Answered(_)) {
                break;
            }
        }
    }
    sent
}

fn safe_name(raw: &str, max: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(max)
        .collect();
    if cleaned.is_empty() {
        "x".into()
    } else {
        cleaned
    }
}

/// Writes the desktop's PDF to the host's per-thread temp folder (owner-only, newest 16 kept) and
/// answers its path, size and page count. A reply that is not a bounded PDF is refused.
pub(super) fn store_pdf(
    value: &Value,
    thread: &str,
    cell_id: &str,
    call_id: u64,
) -> Result<Value, Value> {
    let invalid = || {
        refused(
            "invalid_reply",
            "The desktop answered tab.pdf() without a bounded PDF.",
            "Print the page again.",
        )
    };
    let encoded = value
        .get("base64")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    if encoded.len() > PDF_MAX_BYTES.div_ceil(3) * 4 + 4 {
        return Err(refused(
            "image_too_large",
            "The PDF is larger than 4 MiB.",
            "Print fewer pages with pageRanges, or a smaller scale.",
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| invalid())?;
    if bytes.len() > PDF_MAX_BYTES || !bytes.starts_with(b"%PDF-") {
        return Err(invalid());
    }
    let dir = std::env::temp_dir()
        .join("goat2-screen-pdf")
        .join(safe_name(thread, 64));
    let path = dir.join(format!("{}-{call_id}.pdf", safe_name(cell_id, 64)));
    write_private(&dir, &path, &bytes).map_err(|_| {
        refused(
            "unavailable",
            "The host could not save the PDF.",
            "Try tab.pdf() again.",
        )
    })?;
    prune_pdfs(&dir, &path);
    let mut reply = json!({
        "path": path.to_string_lossy(),
        "bytes": bytes.len(),
        "mimeType": "application/pdf",
    });
    if let Some(pages) = value.get("pages").and_then(Value::as_u64) {
        reply["pages"] = json!(pages);
    }
    Ok(reply)
}

fn write_private(
    dir: &std::path::Path,
    path: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn prune_pdfs(dir: &std::path::Path, keep: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pdf"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= PDF_KEEP_PER_THREAD {
        return;
    }
    files.sort();
    let extra = files.len() - PDF_KEEP_PER_THREAD;
    for (_, path) in files.into_iter().take(extra) {
        if path != keep {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// An exported HAR cut to the cell's return budget: the oldest entries go first and
/// truncated says so.
pub(super) fn fit_har(mut value: Value, truncated: bool, max_bytes: usize) -> Value {
    if !value.is_object() {
        value = json!({});
    }
    let mut cut = truncated || value["truncated"] == true;
    while serde_json::to_vec(&value).map_or(0, |b| b.len()) > max_bytes {
        let Some(entries) = value
            .get_mut("har")
            .and_then(|h| h.get_mut("log"))
            .and_then(|l| l.get_mut("entries"))
            .and_then(Value::as_array_mut)
        else {
            break;
        };
        if entries.is_empty() {
            break;
        }
        let drop = entries.len().div_ceil(8);
        entries.drain(..drop);
        cut = true;
    }
    value["truncated"] = json!(cut);
    value
}
