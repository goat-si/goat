//! What the page draws: its paint milestones and the frames of a running cast (ops_live/cast.rs), split from
//! `events.rs`.

use super::super::browser::Browser;
use super::{str_at, tab_of_session};
use serde_json::Value;
use std::sync::Arc;

pub(super) fn on_screencast(
    browser: &Browser,
    session: Option<&str>,
    method: &str,
    params: &Value,
) {
    let Some(tab) = tab_of_session(browser, session) else {
        return;
    };
    browser.with_tab(&tab, |entry| {
        if let Some(cast) = &entry.live.cast {
            cast.hear(method, params);
        }
    });
}

pub(super) fn on_lifecycle(
    browser: &Arc<Browser>,
    session: Option<&str>,
    method: &str,
    params: &Value,
) {
    let Some(tab) = tab_of_session(browser, session) else {
        return;
    };
    let frame = str_at(params, "/frameId");
    browser.with_tab(&tab, |entry| {
        if frame.is_some_and(|f| f != entry.main_frame_id) {
            return;
        }
        match (method, str_at(params, "/name")) {
            ("Page.frameStartedLoading", _) => {
                entry.nav_phase = "loading";
                entry.load_fired = false;
                entry.external_nav_verified = false;
                entry.paint_state.mark_unpainted();
            }
            ("Page.frameStoppedLoading", _)
            | ("Page.loadEventFired", _)
            | ("Page.lifecycleEvent", Some("load")) => {
                if super::super::tab::is_error_url(&entry.url) || entry.nav_phase == "failed" {
                    entry.nav_phase = "failed";
                    entry.load_fired = true;
                    entry.external_nav_verified = true;
                } else if !entry.awaiting_initial_commit() {
                    entry.nav_phase = "loaded";
                    entry.load_fired = true;
                    entry.external_nav_verified = true;
                }
            }
            (
                "Page.lifecycleEvent",
                Some("firstPaint" | "firstContentfulPaint" | "firstMeaningfulPaint"),
            ) => {
                entry.paint_state.mark_painted();
            }
            _ => return,
        }
        entry.changed.notify_waiters();
    });
}
