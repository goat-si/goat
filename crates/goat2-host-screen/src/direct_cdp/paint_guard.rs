//! Unpainted-tab guard for browser interactive input and visual capture.
//!
//! Tracks backend-reported paint, visibility, discard, and viewport readiness on each tab so
//! interactive input and screenshot/live-frame capture fail closed with a typed, actionable
//! `unpainted_tab` diagnostic instead of dispatching blind input or returning blank frames.

use super::lifecycle::ExternalTabSummary;
use super::outcome::refused;
use super::tab::{OpError, TabHandle};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

/// Wire refusal reason emitted when an unpainted, hidden, discarded, or zero-viewport tab is gated.
pub const UNPAINTED_TAB_CODE: &str = "unpainted_tab";

/// Isolated-world probe reading document visibility, paint entries, and viewport dimensions.
pub(crate) const PAINT_READINESS_FN: &str = "(function () { var paints = 0; try { if (typeof performance !== 'undefined' && typeof performance.getEntriesByType === 'function') { paints = performance.getEntriesByType('paint').length; } } catch (_) {} return { visibilityState: String(document.visibilityState || ''), readyState: String(document.readyState || ''), innerWidth: Number(window.innerWidth || 0), innerHeight: Number(window.innerHeight || 0), paintEntries: paints, hasBody: Boolean(document.body), isBlank: /^about:blank/i.test(String(location.href || 'about:blank')) }; })";

/// Paint lifecycle state reported by the browser backend for the current document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaintReadiness {
    /// Backend has not emitted a negative or positive paint signal yet (e.g., freshly attached legacy tab).
    #[default]
    Unknown,
    /// Document started loading/navigating or was explicitly reported unpainted; no paint confirmed yet.
    Unpainted,
    /// Browser confirmed a paint event (`firstPaint` / `firstContentfulPaint` / `firstMeaningfulPaint`)
    /// or a visibility/layout probe confirmed a painted visible document.
    Painted,
}

/// Per-tab paint, visibility, discard, and viewport state stored on [`super::tab::TabEntry`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TabPaintState {
    pub readiness: PaintReadiness,
    pub hidden: Option<bool>,
    pub window_minimized: bool,
    pub discarded: bool,
    pub viewport: Option<(u32, u32)>,
    /// Counts the reports of the browser, so an answer that was overtaken by one is not applied.
    external_reports: u64,
}

impl TabPaintState {
    /// Derives initial paint/visibility readiness from an external browser tab summary.
    ///
    /// Non-discarded, non-minimized background tabs (`active: false`) keep `hidden: None` so
    /// multi-tab extension flows are not falsely rejected solely for being non-foreground, while
    /// minimized windows and discarded tabs fail closed immediately.
    pub fn from_external_summary(summary: &ExternalTabSummary) -> Self {
        let window_minimized = summary.window_minimized.unwrap_or_default();
        let hidden = if window_minimized {
            Some(true)
        } else if summary.active {
            Some(false)
        } else {
            None
        };
        Self {
            readiness: PaintReadiness::Unknown,
            hidden,
            window_minimized,
            discarded: summary.discarded,
            viewport: None,
            external_reports: 0,
        }
    }

    /// Marks that the current document has painted.
    pub fn mark_painted(&mut self) {
        self.readiness = PaintReadiness::Painted;
    }

    /// Marks a loaded page in the background of its window as usable; whether it is visible stays
    /// unknown, as for a freshly registered background tab.
    fn mark_loaded_in_background(&mut self) {
        self.hidden = None;
        self.readiness = PaintReadiness::Painted;
    }

    /// Resets paint readiness (and clears stale document viewport/visibility probes) for a new
    /// navigation or crash recovery.
    pub fn mark_unpainted(&mut self) {
        self.readiness = PaintReadiness::Unpainted;
        self.viewport = None;
        if !self.window_minimized {
            self.hidden = None;
        }
    }

    /// Records explicit visibility state (`true` = hidden/minimized, `false` = visible).
    pub fn mark_hidden(&mut self, hidden: bool) {
        self.hidden = Some(hidden);
    }

    /// Records live discard and window-minimized flags from external tab update events. An unknown
    /// window state leaves the known one.
    pub fn update_external_flags(&mut self, discarded: bool, minimized: Option<bool>) {
        self.external_reports += 1;
        self.discarded = discarded;
        let Some(minimized) = minimized else {
            return;
        };
        self.window_minimized = minimized;
        if minimized {
            self.hidden = Some(true);
        } else if self.hidden == Some(true) {
            self.hidden = Some(false);
        }
    }

    /// Records reported CSS viewport dimensions (preserving 0 so collapsed viewports fail closed).
    pub fn record_viewport(&mut self, width: u32, height: u32) {
        self.viewport = Some((width, height));
    }

    /// Produces an immutable readiness snapshot paired with the tab's navigation phase.
    pub fn snapshot(&self, nav_phase: &str) -> TabPaintSnapshot {
        TabPaintSnapshot {
            readiness: self.readiness,
            hidden: self.hidden,
            discarded: self.discarded,
            viewport: self.viewport,
            nav_phase: nav_phase.to_owned(),
        }
    }
}

/// Immutable paint/visibility readiness snapshot evaluated by [`evaluate_paint_readiness`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabPaintSnapshot {
    pub readiness: PaintReadiness,
    pub hidden: Option<bool>,
    pub discarded: bool,
    pub viewport: Option<(u32, u32)>,
    pub nav_phase: String,
}

/// Structured cause explaining why a tab failed the unpainted-tab guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpaintedReason {
    /// Browser discarded/unloaded the tab to reclaim memory.
    TabDiscarded,
    /// Document visibility is hidden or the host browser window is minimized.
    TabHidden,
    /// Viewport has zero width or zero height.
    ZeroViewport,
    /// Document has not completed a paint yet.
    NotPainted,
}

/// Typed, actionable diagnostic returned when an unpainted tab is rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct UnpaintedTabError {
    pub code: &'static str,
    pub reason: UnpaintedReason,
    pub message: String,
}

impl UnpaintedTabError {
    pub fn new(reason: UnpaintedReason, message: impl Into<String>) -> Self {
        Self {
            code: UNPAINTED_TAB_CODE,
            reason,
            message: message.into(),
        }
    }
}

/// Evaluates whether a tab snapshot is visually painted and eligible for input or capture.
///
/// When `require_confirmed_paint` is `false` (default runtime mode), any explicit negative signal
/// (discarded, hidden, zero viewport, or `PaintReadiness::Unpainted`) fails closed while
/// `PaintReadiness::Unknown` passes through for backends that do not emit paint lifecycle events.
/// When `require_confirmed_paint` is `true`, the tab must positively prove painted state, visible
/// state (`hidden == Some(false)`), and a non-zero viewport.
pub fn evaluate_paint_readiness(
    snapshot: &TabPaintSnapshot,
    require_confirmed_paint: bool,
) -> Result<(), UnpaintedTabError> {
    if snapshot.discarded {
        return Err(UnpaintedTabError::new(
            UnpaintedReason::TabDiscarded,
            "tab is discarded/unloaded; reload or activate it before interacting or capturing",
        ));
    }
    if snapshot.hidden == Some(true) {
        return Err(UnpaintedTabError::new(
            UnpaintedReason::TabHidden,
            "tab is hidden or its window is minimized; make it visible before interacting or capturing",
        ));
    }
    if let Some((w, h)) = snapshot.viewport
        && (w == 0 || h == 0)
    {
        return Err(UnpaintedTabError::new(
            UnpaintedReason::ZeroViewport,
            format!(
                "tab viewport is collapsed ({w}x{h}); wait for layout before interacting or capturing"
            ),
        ));
    }
    if snapshot.readiness == PaintReadiness::Unpainted {
        return Err(UnpaintedTabError::new(
            UnpaintedReason::NotPainted,
            format!(
                "tab has not painted yet (nav_phase={}); wait for first paint before interacting or capturing",
                snapshot.nav_phase
            ),
        ));
    }
    if require_confirmed_paint {
        if snapshot.hidden != Some(false) {
            return Err(UnpaintedTabError::new(
                UnpaintedReason::TabHidden,
                "tab visibility is not confirmed visible",
            ));
        }
        if snapshot.viewport.is_none() {
            return Err(UnpaintedTabError::new(
                UnpaintedReason::ZeroViewport,
                "tab viewport dimensions are not confirmed non-zero",
            ));
        }
        if snapshot.readiness != PaintReadiness::Painted {
            return Err(UnpaintedTabError::new(
                UnpaintedReason::NotPainted,
                "tab has not confirmed a paint frame yet",
            ));
        }
    }
    Ok(())
}

/// Parses raw `Page.getLayoutMetrics` viewport dimensions WITHOUT filtering out `0.0`, so
/// collapsed `0x0` viewports are detected and rejected rather than masked by fallback defaults.
pub fn parse_layout_viewport_metrics(metrics: &Value) -> Option<(u32, u32)> {
    let pick = |ptr: &str| {
        metrics
            .pointer(ptr)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v.round().min(f64::from(u32::MAX)) as u32)
    };
    let w = pick("/cssLayoutViewport/clientWidth").or_else(|| pick("/layoutViewport/clientWidth"));
    let h =
        pick("/cssLayoutViewport/clientHeight").or_else(|| pick("/layoutViewport/clientHeight"));
    match (w, h) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => None,
    }
}

/// Parses the JSON returned by [`PAINT_READINESS_FN`] into a [`TabPaintSnapshot`].
pub fn parse_paint_probe_result(raw: &Value, nav_phase: &str) -> Option<TabPaintSnapshot> {
    let obj = raw.as_object()?;
    let visibility = obj.get("visibilityState").and_then(Value::as_str)?;
    let ready_state = obj
        .get("readyState")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let width = obj
        .get("innerWidth")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.round().min(f64::from(u32::MAX)) as u32)?;
    let height = obj
        .get("innerHeight")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.round().min(f64::from(u32::MAX)) as u32)?;
    let paint_entries = obj.get("paintEntries").and_then(Value::as_u64).unwrap_or(0);
    let has_body = obj.get("hasBody").and_then(Value::as_bool).unwrap_or(false);

    let hidden = match visibility {
        "hidden" => Some(true),
        "visible" => Some(false),
        _ => None,
    };
    let readiness = if paint_entries > 0 {
        PaintReadiness::Painted
    } else if ready_state == "loading" || !has_body {
        PaintReadiness::Unpainted
    } else if hidden == Some(false) && width > 0 && height > 0 {
        // Minimal pages (e.g. about:blank or empty body after load) may emit zero PerformancePaintTiming
        // entries even after layout/load completes; treat visible, laid-out, non-loading documents with a
        // body as painted.
        PaintReadiness::Painted
    } else {
        PaintReadiness::Unpainted
    };

    Some(TabPaintSnapshot {
        readiness,
        hidden,
        discarded: false,
        viewport: Some((width, height)),
        nav_phase: nav_phase.to_owned(),
    })
}

/// Whether the probe shows a loaded page whose only negative signal is that it is not the visible tab
/// of its window. Chrome lays such a tab out and answers input and capture for it, but it reports
/// `hidden` and records no paint entry for as long as it stays in the background.
fn is_loaded_in_background(raw: &Value) -> bool {
    let text = |key: &str| raw.get(key).and_then(Value::as_str);
    let size = |key: &str| raw.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    text("visibilityState") == Some("hidden")
        && matches!(text("readyState"), Some("interactive" | "complete"))
        && raw.get("hasBody") == Some(&Value::Bool(true))
        && raw.get("isBlank") != Some(&Value::Bool(true))
        && size("innerWidth") >= 1.0
        && size("innerHeight") >= 1.0
}

/// How long a headless page behind another tab may take to paint once it is in front.
const FIRST_PAINT_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// The readiness probe. The tabs of one thread can share a window of the full Chrome in headless mode,
/// where a page that loads behind another tab never paints and a capture of it never answers. Nobody
/// looks at that window, so such a page is brought to the front until it has painted once. After
/// that it can be captured from behind too. Another tab may be brought to the front meanwhile, so it is asked
/// again until the time is up.
async fn probe_when_visible(handle: &TabHandle) -> Result<Value, OpError> {
    let until = handle
        .deadline
        .min(tokio::time::Instant::now() + FIRST_PAINT_BUDGET);
    loop {
        let raw = handle.call_world(PAINT_READINESS_FN, &[]).await?;
        let painted = raw["paintEntries"].as_u64().unwrap_or(0) > 0;
        if handle.external_tab_id.is_some()
            || painted
            || !is_loaded_in_background(&raw)
            || tokio::time::Instant::now() >= until
        {
            return Ok(raw);
        }
        handle.cdp("Page.bringToFront", json!({})).await?;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// How long the agent's input waits for a page that is still loading to paint.
const INPUT_PAINT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Waits a moment for the first paint of the loading page, so that input sent right after a navigation is not
/// refused. Ends when the page paints, loads or opens a dialog. Answers the document that was waited for, which
/// the caller compares before it sends anything. Another one that took its place is refused: the input was not
/// meant for that.
pub(crate) async fn wait_first_paint(handle: &TabHandle) -> Result<u64, Value> {
    let until = handle
        .deadline
        .min(tokio::time::Instant::now() + INPUT_PAINT_WAIT);
    let mut document = None;
    loop {
        let Some(changed) = handle.with_tab(|t| t.changed.clone()) else {
            return Err(refused("tab_closed"));
        };
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let now = handle.with_tab(|t| {
            let paint = &t.paint_state;
            let may_paint = paint.readiness == PaintReadiness::Unpainted
                && !paint.discarded
                && paint.hidden != Some(true);
            let waits = may_paint && t.nav_phase == "loading" && t.dialog.is_none();
            (t.doc_generation, waits)
        });
        let Some((generation, waits)) = now else {
            return Err(refused("tab_closed"));
        };
        if *document.get_or_insert(generation) != generation {
            return Err(refused(UNPAINTED_TAB_CODE));
        }
        if !waits || tokio::time::timeout_at(until, notified).await.is_err() {
            return Ok(generation);
        }
    }
}

/// Longest wait for the browser to say whether a window is still minimized.
const WINDOW_STATE_WAIT: Duration = Duration::from_secs(2);

/// Reads the live window state of an external tab: an extension may not report that a minimized window
/// was restored. Without an answer the recorded state stands.
async fn refresh_window_state(handle: &TabHandle) {
    let Some(external_tab_id) = handle.external_tab_id else {
        return;
    };
    let asked_at = handle.with_tab(|t| t.paint_state.external_reports);
    let deadline = handle.deadline.min(Instant::now() + WINDOW_STATE_WAIT);
    let Ok(tabs) = handle.browser.lifecycle().list_tabs(deadline).await else {
        return;
    };
    let live = tabs.iter().find(|t| t.external_tab_id == external_tab_id);
    if let Some(live) = live {
        handle.with_tab(|t| {
            if asked_at == Some(t.paint_state.external_reports) {
                t.paint_state
                    .update_external_flags(live.discarded, live.window_minimized);
            }
        });
    }
}

/// Checks whether a tab is painted and visible before executing interactive input or capture.
///
/// Fails closed with `{"kind": "refused", "reason": "unpainted_tab"}` when discarded, hidden,
/// collapsed (`0x0`), or still unpainted. If a tab is marked `Unpainted` after navigation has
/// settled (`nav_phase != "loading"`) and no modal JS dialog is blocking the renderer, runs a
/// bounded isolated-world probe once so pages that finished loading before `firstPaint` arrived
/// can promote to `Painted` cleanly.
///
/// A tab in the background of its window passes that probe when its page is loaded and not blank: the
/// tab in front says nothing about this one. In a person's Chrome it stays there; a headless one is
/// brought to the front first ([probe_when_visible]). Minimized windows and discarded tabs are refused
/// before the probe, a minimized one only after the browser was asked once whether it still is.
pub(crate) async fn verify_tab_painted(handle: &TabHandle) -> Result<(), Value> {
    let read = || {
        handle.with_tab(|t| {
            (
                t.paint_state.snapshot(t.nav_phase),
                t.dialog.is_some(),
                t.doc_generation,
                t.paint_state.window_minimized,
            )
        })
    };
    let Some(mut seen) = read() else {
        return Err(refused("tab_closed"));
    };
    if seen.3 && !seen.0.discarded {
        refresh_window_state(handle).await;
        let Some(now) = read() else {
            return Err(refused("tab_closed"));
        };
        seen = now;
    }
    let (mut snapshot, has_dialog, doc_generation, window_minimized) = seen;

    let err = match evaluate_paint_readiness(&snapshot, false) {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };

    // Discarded tabs and externally minimized windows always fail closed immediately without
    // issuing renderer probes.
    if err.reason == UnpaintedReason::TabDiscarded
        || (err.reason == UnpaintedReason::TabHidden && window_minimized)
    {
        return Err(refused(err.code));
    }

    // Re-check collapsed viewports via Page.getLayoutMetrics so a transient 0x0 resize/restore
    // recovers cleanly once the window regains non-zero dimensions.
    if err.reason == UnpaintedReason::ZeroViewport {
        let metrics = match handle
            .cdp("Page.getLayoutMetrics", serde_json::json!({}))
            .await
        {
            Ok(m) => m,
            Err(OpError::Closed) => return Err(refused("tab_closed")),
            Err(OpError::Expired) => return Err(refused("expired")),
            Err(OpError::Failed) => return Err(refused(UNPAINTED_TAB_CODE)),
        };
        let Some((w, h)) = parse_layout_viewport_metrics(&metrics) else {
            return Err(refused(UNPAINTED_TAB_CODE));
        };
        let refreshed = handle.with_tab(|t| {
            if t.doc_generation == doc_generation && !t.paint_state.discarded {
                t.paint_state.record_viewport(w, h);
            }
            t.paint_state.snapshot(t.nav_phase)
        });
        let Some(fresh) = refreshed else {
            return Err(refused("tab_closed"));
        };
        if w == 0 || h == 0 {
            return Err(refused(UNPAINTED_TAB_CODE));
        }
        snapshot = fresh;
        match evaluate_paint_readiness(&snapshot, false) {
            Ok(()) => return Ok(()),
            Err(next)
                if next.reason == UnpaintedReason::TabDiscarded
                    || next.reason == UnpaintedReason::ZeroViewport =>
            {
                return Err(refused(next.code));
            }
            Err(_) => {}
        }
    }

    // While actively loading or blocked on a modal JS dialog (which pauses the renderer),
    // never stall waiting for an isolated-world script: fail closed immediately.
    if snapshot.nav_phase == "loading" || has_dialog {
        return Err(refused(UNPAINTED_TAB_CODE));
    }

    let mut in_background = false;
    let probed = match probe_when_visible(handle).await {
        Ok(raw) => {
            // A headless page that painted can be captured from behind another tab.
            let has_painted = raw["paintEntries"].as_u64().unwrap_or(0) > 0;
            in_background =
                (handle.external_tab_id.is_some() || has_painted) && is_loaded_in_background(&raw);
            parse_paint_probe_result(&raw, &snapshot.nav_phase)
        }
        Err(OpError::Closed) => return Err(refused("tab_closed")),
        Err(OpError::Expired) => return Err(refused("expired")),
        Err(OpError::Failed) => None,
    };
    let Some(probed) = probed else {
        return Err(refused(UNPAINTED_TAB_CODE));
    };

    // Guard against TOCTOU across `.await`: never let a stale probe overwrite a newer navigation,
    // discard, or external window-minimize transition.
    let updated_snapshot = handle.with_tab(|t| {
        if t.doc_generation == doc_generation
            && t.nav_phase != "loading"
            && !t.paint_state.discarded
            && !t.paint_state.window_minimized
        {
            if let Some((w, h)) = probed.viewport {
                t.paint_state.record_viewport(w, h);
            }
            let blank = t.url.is_empty() || t.url.starts_with("about:blank");
            if in_background && !blank {
                t.paint_state.mark_loaded_in_background();
            } else {
                if let Some(hidden) = probed.hidden {
                    t.paint_state.mark_hidden(hidden);
                }
                if probed.readiness == PaintReadiness::Painted {
                    t.paint_state.mark_painted();
                }
            }
        }
        t.paint_state.snapshot(t.nav_phase)
    });
    let Some(final_snapshot) = updated_snapshot else {
        return Err(refused("tab_closed"));
    };
    evaluate_paint_readiness(&final_snapshot, false).map_err(|e| refused(e.code))
}

/// Validates raw layout metrics and updates `TabEntry.paint_state`. Fails closed with
/// `unpainted_tab` when the backend reports a zero-width or zero-height viewport.
pub(crate) fn check_and_record_layout_viewport(
    handle: &TabHandle,
    metrics: Option<&Value>,
) -> Result<Option<(u32, u32)>, Value> {
    let Some(metrics) = metrics else {
        return Ok(None);
    };
    let Some((w, h)) = parse_layout_viewport_metrics(metrics) else {
        return Ok(None);
    };
    handle.with_tab(|t| t.paint_state.record_viewport(w, h));
    if w == 0 || h == 0 {
        return Err(refused(UNPAINTED_TAB_CODE));
    }
    Ok(Some((w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_is_ready_only_when_painted_visible_loaded_and_of_some_size() {
        use PaintReadiness::{Painted, Unknown, Unpainted};
        use UnpaintedReason::{NotPainted, TabDiscarded, TabHidden, ZeroViewport};
        let seen = Some(false);
        let size = Some((1280, 720));
        for (readiness, hidden, discarded, viewport, phase, wrong) in [
            (Painted, seen, true, size, "loaded", Some(TabDiscarded)),
            (Painted, Some(true), false, size, "loaded", Some(TabHidden)),
            (
                Painted,
                seen,
                false,
                Some((0, 720)),
                "loaded",
                Some(ZeroViewport),
            ),
            (
                Painted,
                seen,
                false,
                Some((1280, 0)),
                "loaded",
                Some(ZeroViewport),
            ),
            (Unpainted, seen, false, size, "loading", Some(NotPainted)),
            (Painted, seen, false, size, "loaded", None),
            (Unknown, None, false, None, "loaded", None),
        ] {
            let nav_phase = phase.to_owned();
            let tab = TabPaintSnapshot {
                readiness,
                hidden,
                discarded,
                viewport,
                nav_phase,
            };
            let refusal = evaluate_paint_readiness(&tab, false).err();
            assert!(
                refusal
                    .as_ref()
                    .is_none_or(|e| e.code == UNPAINTED_TAB_CODE)
            );
            assert_eq!(refusal.map(|e| e.reason), wrong, "{tab:?}");
            // Strict mode also wants a positive sign of a paint.
            let is_sure = wrong.is_none() && readiness == Painted;
            assert_eq!(
                evaluate_paint_readiness(&tab, true).is_ok(),
                is_sure,
                "{tab:?}"
            );
        }
    }

    #[test]
    fn layout_viewport_parser_preserves_zero_dimensions() {
        for (viewport, width, height) in [
            ("cssLayoutViewport", 0, 900),
            ("layoutViewport", 1280, 0),
            ("cssLayoutViewport", 1440, 900),
        ] {
            let metrics = json!({viewport: {"clientWidth": width, "clientHeight": height}});
            assert_eq!(
                parse_layout_viewport_metrics(&metrics),
                Some((width, height))
            );
        }
    }

    #[test]
    fn paint_probe_parser_distinguishes_hidden_unpainted_and_painted() {
        use UnpaintedReason::{NotPainted, TabHidden};
        for (visibility, ready, paints, has_body, phase, wrong) in [
            ("hidden", "complete", 2, true, "loaded", Some(TabHidden)),
            ("visible", "loading", 0, false, "loading", Some(NotPainted)),
            ("visible", "complete", 1, true, "loaded", None),
        ] {
            let raw = json!({
                "visibilityState": visibility, "readyState": ready, "innerWidth": 1280, "innerHeight": 720,
                "paintEntries": paints, "hasBody": has_body,
            });
            let tab = parse_paint_probe_result(&raw, phase).expect("a readable probe");
            let refusal = evaluate_paint_readiness(&tab, true).err();
            assert_eq!(refusal.map(|e| e.reason), wrong, "{raw}");
        }
    }

    #[test]
    fn external_summary_tracks_discarded_and_minimized_without_blocking_normal_background() {
        let base = ExternalTabSummary {
            external_tab_id: 7,
            window_id: 1,
            url: "https://example.com".into(),
            pending_url: None,
            status: Some("complete".into()),
            title: "Example".into(),
            active: false,
            pinned: false,
            incognito: false,
            discarded: false,
            window_minimized: Some(false),
            group_id: None,
            agent_owned: false,
        };
        let bg = TabPaintState::from_external_summary(&base);
        assert!(evaluate_paint_readiness(&bg.snapshot("loaded"), false).is_ok());

        let minimized = TabPaintState::from_external_summary(&ExternalTabSummary {
            window_minimized: Some(true),
            ..base.clone()
        });
        assert_eq!(
            evaluate_paint_readiness(&minimized.snapshot("loaded"), false)
                .expect_err("minimized")
                .reason,
            UnpaintedReason::TabHidden
        );

        let discarded = TabPaintState::from_external_summary(&ExternalTabSummary {
            discarded: true,
            ..base
        });
        assert_eq!(
            evaluate_paint_readiness(&discarded.snapshot("loaded"), false)
                .expect_err("discarded")
                .reason,
            UnpaintedReason::TabDiscarded
        );
    }
}
