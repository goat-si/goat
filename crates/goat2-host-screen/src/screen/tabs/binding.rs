//! Minting tab bindings (target refs) and attaching the site note for the bound origin.

use super::*;

pub(super) struct ReservedSiteNote<'a> {
    pub(super) store: &'a crate::screen::site_notes::SiteNotesStore,
    pub(super) thread: &'a str,
    pub(super) origin: String,
    pub(super) committed: bool,
}

impl ReservedSiteNote<'_> {
    pub(super) fn disarm(&mut self) -> String {
        self.committed = true;
        std::mem::take(&mut self.origin)
    }
}

impl Drop for ReservedSiteNote<'_> {
    fn drop(&mut self) {
        if !self.committed && !self.origin.is_empty() {
            self.store.release_delivery(self.thread, &self.origin);
        }
    }
}

/// The tab a call names: the one it claims by id, or the one behind its target.
pub(in crate::screen) fn named_tab(
    frame: &Value,
    thread: &str,
    tabs: &Mutex<crate::screen::child::Bindings>,
) -> Option<TabLane> {
    if frame["method"] == "claim_external_tab" {
        return match first_arg(frame).get("tabId")? {
            Value::String(id) => Some(TabLane::in_thread(id, thread)),
            Value::Number(id) => Some(TabLane::of(&id.to_string())),
            _ => None,
        };
    }
    let table = tabs.lock().unwrap_or_else(|e| e.into_inner());
    let stored = table
        .tabs
        .get(frame.get("targetRef")?.get("id")?.as_str()?)?;
    Some(TabLane::in_thread(stored.tab.tab_id.as_str(), thread))
}

/// Returns `true` when `args` targets a raw `(x, y)` coordinate point (CSS or screenshot space)
/// rather than a DOM element `ref` or CSS selector. Scroll-only human input invalidates raw
/// coordinates while preserving valid DOM refs.
pub(super) fn has_raw_point_target(args: &Value) -> bool {
    let has_xy = |v: &Value| v.get("x").is_some() && v.get("y").is_some();
    if args.get("ref").is_some() {
        return false;
    }
    if has_xy(args)
        || args.get("point").is_some_and(has_xy)
        || args.get("sourcePoint").is_some_and(has_xy)
        || args.get("destinationPoint").is_some_and(has_xy)
        || args.get("from").is_some_and(has_xy)
        || args.get("to").is_some_and(has_xy)
    {
        return true;
    }
    args.get("path")
        .and_then(Value::as_array)
        .is_some_and(|pts| pts.iter().any(has_xy))
}

pub(super) fn verified_url_of(value: &Value) -> Option<&str> {
    value
        .get("url")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .get("tab")
                .and_then(|t| t.get("url"))
                .and_then(Value::as_str)
        })
        .filter(|s| !s.is_empty() && *s != crate::secrets::redact::replacement())
}

pub(super) fn attach_site_note<'a>(
    ctx: &TabCallCtx<'a>,
    target: &mut Value,
    reply_site_note: Option<&Value>,
    verified_url: Option<&str>,
) -> Option<ReservedSiteNote<'a>> {
    if let (Some(store), Some(url)) = (ctx.site_notes, verified_url) {
        store.record_visit(ctx.thread, url);
    }
    if let Some(site_note) = reply_site_note.filter(|s| s.is_string()) {
        target["siteNote"] = site_note.clone();
        return None;
    }
    if target.get("siteNote").is_some_and(Value::is_string) {
        return None;
    }
    if let (Some(store), Some(url)) = (ctx.site_notes, verified_url)
        && let Some((origin, note)) = store.reserve_delivery(ctx.thread, url)
    {
        target["siteNote"] = json!(note);
        return Some(ReservedSiteNote {
            store,
            thread: ctx.thread,
            origin,
            committed: false,
        });
    }
    None
}

/// Mint a host-owned targetRef for a tab owned by this thread and record it in `bindings.tabs`.
// discipline-allow: suppression-reason moved unchanged from screen/tabs.rs (PART_HOT W3 slice 6); the arguments are the call inputs.
#[allow(clippy::too_many_arguments)]
pub(super) fn mint_tab_binding<'a>(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    ctx: &TabCallCtx<'a>,
    tab_ref: Option<ScreenTabRef>,
    reply_value: &Value,
    tabs: &Mutex<crate::screen::child::Bindings>,
    effecting: bool,
) -> Result<(Value, ScreenTabRef, Option<ReservedSiteNote<'a>>), (Value, bool)> {
    let thread_key = port.thread_key(thread);
    let Some(tab_ref) = tab_ref.filter(|t| {
        thread_key
            .as_ref()
            .is_some_and(|k| t.thread_id.as_str() == k.as_str())
    }) else {
        return Err(if effecting {
            (
                possibly_landed(
                    "invalid_reply",
                    "The desktop answered the open without a tab of this thread; a tab may have opened.",
                    "List the thread's tabs in the desktop before opening another.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "invalid_reply",
                    "The desktop answered select_tab without a tab of this thread.",
                    "Call screen.listTabs() to inspect open tabs.",
                ),
                false,
            )
        });
    };
    let id = crate::util::new_id("target");
    let reference = json!({
        "kind": "tab",
        "environmentId": ctx.thread,
        "runId": ctx.run_id,
        "turnId": ctx.turn_id,
        "id": id,
        "generation": tab_ref.generation,
    });
    let mut tab_info = reply_value
        .get("tab")
        .and_then(Value::as_object)
        .or_else(|| reply_value.as_object())
        .cloned()
        .unwrap_or_default();
    tab_info.insert("tabId".into(), json!(tab_ref.tab_id));
    let mut out = json!({"targetRef": reference, "tab": Value::Object(tab_info)});
    let tab_url = out["tab"]
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let pending_site_note = attach_site_note(
        ctx,
        &mut out,
        reply_value.get("siteNote"),
        tab_url.as_deref(),
    );
    let mut table = tabs.lock().unwrap();
    if table.turn == ctx.turn_id {
        table.tabs.insert(
            id,
            StoredTab {
                minted: reference,
                tab: tab_ref.clone(),
                url_stale: tab_url.is_none(),
                last_url: tab_url,
                viewport: None,
                screenshot_viewport: None,
                shots: std::collections::VecDeque::new(),
                element_centers: HashMap::new(),
                element_bounds: HashMap::new(),
                last_point: None,
                last_observation: None,
                staged_uploads: Vec::new(),
            },
        );
    }
    Ok((out, tab_ref, pending_site_note))
}

#[cfg(test)]
pub(in crate::screen) fn seed_tab_for_child_test(
    tabs: &Mutex<crate::screen::child::Bindings>,
    thread: &str,
    run_id: &str,
    turn_id: &str,
    target_id: &str,
    tab_ref: ScreenTabRef,
    last_url: Option<&str>,
) -> Value {
    let reference = json!({
        "kind": "tab",
        "environmentId": thread,
        "runId": run_id,
        "turnId": turn_id,
        "id": target_id,
        "generation": tab_ref.generation,
    });
    let mut table = tabs.lock().unwrap();
    table.turn = turn_id.to_owned();
    table.tabs.insert(
        target_id.to_owned(),
        StoredTab {
            minted: reference.clone(),
            tab: tab_ref,
            last_url: last_url.map(str::to_owned),
            url_stale: false,
            viewport: None,
            screenshot_viewport: None,
            shots: std::collections::VecDeque::new(),
            element_centers: HashMap::new(),
            element_bounds: HashMap::new(),
            last_point: None,
            last_observation: None,
            staged_uploads: Vec::new(),
        },
    );
    reference
}
