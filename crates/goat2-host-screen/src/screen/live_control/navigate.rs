//! Paired-person interactive live-view browser open & navigate handling.
//!
//! Runs outside `LiveViewControlQueue` behind a bounded per-connection semaphore so slow page
//! loads never head-of-line block `"Give back"` (`release_control`), while still serializing
//! per-tab via `tab_op_lock`.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::screen_relay::{
    ScreenRelayTabId, ScreenRelayUrl, ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest,
};
use goat2_contracts::{LiveViewControlState, LiveViewController, PreviewFrameSurface, ThreadId};
use tokio::time::Instant;

use super::{
    CONTROL_OP_DEADLINE, ControlAlive, LiveControlTable, LiveViewControlError,
    PruneTabOpLocksOnDrop, TabControlKey, parse_viewport_dims,
};
use crate::screen::live_frames::BrowserLiveFramesHub;
use crate::screen::relay::TabSend;
use std::sync::atomic::Ordering;

const NAVIGATE_OP_DEADLINE: Duration = Duration::from_secs(20);

/// Validates a live-view browser navigation URL strictly fail-closed: only `http://` and
/// `https://` URLs with a non-empty host and no whitespace/control characters are accepted.
pub fn validate_live_navigation_url(raw: &str) -> Result<(), LiveViewControlError> {
    if raw.is_empty()
        || raw.len() > goat2_contracts::screen_relay::SCREEN_RELAY_URL_MAX_CHARS
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\u{feff}')
    {
        return Err(LiveViewControlError::new(
            "invalid_request",
            "Enter a valid http:// or https:// URL.",
        ));
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return Err(LiveViewControlError::new(
            "invalid_request",
            "Only http:// and https:// URLs can be opened in remote browser view.",
        ));
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(LiveViewControlError::new(
            "invalid_request",
            "Only http:// and https:// URLs can be opened in remote browser view.",
        ));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(after_open) = host_port.strip_prefix('[') {
        after_open.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err(LiveViewControlError::new(
            "invalid_request",
            "Enter a valid http:// or https:// URL with a host name.",
        ));
    }
    Ok(())
}

fn navigation_refusal_error(reason: &ScreenTabRefusalReason) -> LiveViewControlError {
    match reason {
        ScreenTabRefusalReason::ParamsNotAllowed => LiveViewControlError::new(
            "invalid_request",
            "That URL is not allowed by the remote browser.",
        ),
        ScreenTabRefusalReason::BlockedHost | ScreenTabRefusalReason::BlockedHostsUnsupported => {
            LiveViewControlError::new(
                "not_allowed",
                "That host is blocked by this machine's browser policy.",
            )
        }
        ScreenTabRefusalReason::NotAuthorized => LiveViewControlError::new(
            "not_allowed",
            "Browser access is turned off in Settings on this machine.",
        ),
        ScreenTabRefusalReason::TabLimit => LiveViewControlError::new(
            "not_available",
            "This machine has reached its open browser tab limit.",
        ),
        ScreenTabRefusalReason::UserInControl => LiveViewControlError::new(
            "not_in_control",
            "The person at the remote desktop currently has control of this tab.",
        ),
        ScreenTabRefusalReason::UnsupportedOp => LiveViewControlError::new(
            "not_available",
            "This remote browser backend does not support navigation here.",
        ),
        _ => LiveViewControlError::new(
            "not_available",
            format!("Remote browser refused navigation ({reason:?})."),
        ),
    }
}

pub(crate) struct LiveNavigateTabRequest<'a> {
    pub(crate) thread_id: &'a ThreadId,
    pub(crate) tab_id: Option<&'a str>,
    pub(crate) url: ScreenRelayUrl,
    pub(crate) open_new_tab: bool,
    /// A phone or another machine navigates: held to the remote pause gate.
    pub(crate) remote: bool,
}

impl LiveControlTable {
    /// Opens a new browser tab or navigates an existing tab for `thread_id` from an interactive
    /// live-view surface.
    pub(crate) async fn navigate_tab(
        &self,
        hub: &Arc<BrowserLiveFramesHub>,
        conn_id: u64,
        alive: ControlAlive,
        req: LiveNavigateTabRequest<'_>,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        let LiveNavigateTabRequest {
            thread_id,
            tab_id,
            url,
            open_new_tab,
            remote,
        } = req;
        validate_live_navigation_url(url.as_str())?;
        // Held until the navigation is dispatched, so a Pause returns only after it.
        let _gate = self.remote_gate(remote).await;
        if remote && self.remote_paused() {
            return Err(super::paused_error());
        }
        if !hub.port().enabled() {
            return Err(LiveViewControlError::new(
                "not_available",
                "Browser automation is not available on this host.",
            ));
        }
        if !alive.is_alive() {
            return Err(LiveViewControlError::new(
                "not_in_control",
                "Live-view session ended before navigation began.",
            ));
        }

        let existing_tab = if open_new_tab {
            None
        } else {
            hub.port().resolve_live_tab(thread_id, tab_id)
        };

        let mut replace_old_lease: Option<(TabControlKey, u64)> = None;

        if let Some(tab_ref) = existing_tab {
            let key = (
                thread_id.as_str().to_owned(),
                tab_ref.tab_id.as_str().to_owned(),
            );
            let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
            let tab_lock = self.tab_op_lock(&key);
            let _tab_guard = tab_lock.lock_owned().await;
            self.drain_pending_releases_locked(hub, &key).await;

            if !alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Live-view session ended before navigation began.",
                ));
            }

            let own_lease = {
                let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(existing) = leases.get(&key) {
                    if existing.owner_conn_id != conn_id {
                        return Err(LiveViewControlError::new(
                            "not_in_control",
                            "Another viewer currently controls this browser tab.",
                        ));
                    }
                    if existing.ready {
                        Some(existing.lease_id)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };

            let sent = hub
                .port()
                .send_live_frame(
                    thread_id,
                    ScreenTabRequest::HumanNavigate {
                        tab_ref: tab_ref.clone(),
                        url: url.clone(),
                    },
                    Instant::now() + NAVIGATE_OP_DEADLINE,
                )
                .await;

            match sent {
                TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                    let (viewport_width, viewport_height) =
                        parse_viewport_dims(value.as_ref().map(|v| v.as_value()));
                    hub.wake_viewers_for_thread(thread_id);
                    let controller = if own_lease.is_some()
                        && self
                            .leases
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&key)
                            .is_some_and(|l| l.owner_conn_id == conn_id && l.ready)
                    {
                        LiveViewController::You
                    } else {
                        LiveViewController::None
                    };
                    let generation = own_lease
                        .unwrap_or_else(|| self.next_lease_id.fetch_add(1, Ordering::AcqRel));
                    return Ok(LiveViewControlState {
                        thread_id: thread_id.clone(),
                        surface: PreviewFrameSurface::Browser,
                        tab_id: ScreenRelayTabId::new(tab_ref.tab_id.as_str()),
                        controller,
                        can_operate: true,
                        generation,
                        viewport_width,
                        viewport_height,
                    });
                }
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::UnsupportedOp,
                    ..
                }) => {
                    if own_lease.is_none() {
                        let nav_sent = hub
                            .port()
                            .send_live_frame(
                                thread_id,
                                ScreenTabRequest::Navigate {
                                    tab_ref: tab_ref.clone(),
                                    url: url.clone(),
                                },
                                Instant::now() + NAVIGATE_OP_DEADLINE,
                            )
                            .await;
                        match nav_sent {
                            TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
                                let (viewport_width, viewport_height) =
                                    parse_viewport_dims(value.as_ref().map(|v| v.as_value()));
                                hub.wake_viewers_for_thread(thread_id);
                                let generation = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
                                return Ok(LiveViewControlState {
                                    thread_id: thread_id.clone(),
                                    surface: PreviewFrameSurface::Browser,
                                    tab_id: ScreenRelayTabId::new(tab_ref.tab_id.as_str()),
                                    controller: LiveViewController::None,
                                    can_operate: true,
                                    generation,
                                    viewport_width,
                                    viewport_height,
                                });
                            }
                            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                                if matches!(
                                    reason,
                                    ScreenTabRefusalReason::TabClosed
                                        | ScreenTabRefusalReason::StaleGeneration
                                        | ScreenTabRefusalReason::NotOwner
                                ) {
                                    hub.port()
                                        .forget_live_tab(thread_id, tab_ref.tab_id.as_str());
                                }
                                if !matches!(
                                    reason,
                                    ScreenTabRefusalReason::UserInControl
                                        | ScreenTabRefusalReason::StaleGeneration
                                        | ScreenTabRefusalReason::TabClosed
                                        | ScreenTabRefusalReason::NotOwner
                                        | ScreenTabRefusalReason::Unavailable
                                ) {
                                    return Err(navigation_refusal_error(&reason));
                                }
                            }
                            TabSend::Unavailable => {}
                            TabSend::Answered(_) | TabSend::NotSent | TabSend::NoAnswer => {
                                return Err(LiveViewControlError::new(
                                    "not_available",
                                    "Remote browser tab did not respond to navigation.",
                                ));
                            }
                        }
                    } else if let Some(lease_id) = own_lease {
                        replace_old_lease = Some((key.clone(), lease_id));
                    }
                }
                TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                    if matches!(
                        reason,
                        ScreenTabRefusalReason::TabClosed
                            | ScreenTabRefusalReason::StaleGeneration
                            | ScreenTabRefusalReason::NotOwner
                    ) {
                        if let Some(lease_id) = own_lease
                            && let Some(removed) = self.remove_if_matching(&key, lease_id)
                        {
                            hub.set_human_takeover(thread_id, Some(tab_ref.tab_id.as_str()), false);
                            self.notify_revoked_leases(hub, vec![removed]);
                        }
                        hub.port()
                            .forget_live_tab(thread_id, tab_ref.tab_id.as_str());
                    } else {
                        return Err(navigation_refusal_error(&reason));
                    }
                }
                TabSend::Unavailable => {}
                TabSend::Answered(_) | TabSend::NotSent | TabSend::NoAnswer => {
                    return Err(LiveViewControlError::new(
                        "not_available",
                        "Remote browser tab did not respond to navigation.",
                    ));
                }
            }
        }

        if !alive.is_alive() {
            return Err(LiveViewControlError::new(
                "not_in_control",
                "Live-view session ended before opening the tab.",
            ));
        }

        let opened = hub
            .port()
            .send_live_frame(
                thread_id,
                ScreenTabRequest::Open { url },
                Instant::now() + NAVIGATE_OP_DEADLINE,
            )
            .await;

        match opened {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(opened_ref),
                value,
                ..
            }) => {
                if let Some((old_key, old_lease_id)) = replace_old_lease {
                    let _prune = PruneTabOpLocksOnDrop(&self.tab_op_locks);
                    let old_lock = self.tab_op_lock(&old_key);
                    let _old_guard = old_lock.lock_owned().await;
                    if let Some(removed) = self.remove_if_matching(&old_key, old_lease_id) {
                        let release_thread = removed.thread_id.clone();
                        let release_tab_ref = removed.tab_ref.clone();
                        self.notify_revoked_leases(hub, vec![removed]);
                        let _ = hub
                            .port()
                            .send_live_frame(
                                &release_thread,
                                ScreenTabRequest::HumanReleaseControl {
                                    tab_ref: release_tab_ref,
                                },
                                Instant::now() + CONTROL_OP_DEADLINE,
                            )
                            .await;
                    }
                }
                let (viewport_width, viewport_height) =
                    parse_viewport_dims(value.as_ref().map(|v| v.as_value()));
                hub.ensure_worker_started();
                hub.wake_viewers_for_thread(thread_id);
                let generation = self.next_lease_id.fetch_add(1, Ordering::AcqRel);
                Ok(LiveViewControlState {
                    thread_id: thread_id.clone(),
                    surface: PreviewFrameSurface::Browser,
                    tab_id: ScreenRelayTabId::new(opened_ref.tab_id.as_str()),
                    controller: LiveViewController::None,
                    can_operate: true,
                    generation,
                    viewport_width,
                    viewport_height,
                })
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                Err(navigation_refusal_error(&reason))
            }
            _ => Err(LiveViewControlError::new(
                "not_available",
                "Could not open a browser tab on this host.",
            )),
        }
    }
}
