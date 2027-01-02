//! Per-connection bookkeeping: connection ids, the UI connection guard, preview pruning and the desktop screen relay attach.

use super::*;

pub(super) static NEXT_UI_CONN_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_live_view_conn_id() -> u64 {
    NEXT_UI_CONN_ID.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct UiConnGuard {
    pub(super) host: Arc<dyn WsHost>,
    pub(super) conn_id: u64,
    pub(super) alive: Arc<AtomicBool>,
    pub(super) provider_oauth_relay: Arc<crate::provider_oauth_relay::ProviderOAuthRelay>,
}

impl Drop for UiConnGuard {
    fn drop(&mut self) {
        // Mark dead BEFORE calling disconnect_ui so any detached command task racing into
        // InterestState either sees alive==false or runs before disconnect_ui removes conn_id.
        self.alive.store(false, Ordering::SeqCst);
        self.provider_oauth_relay.release_connection(self.conn_id);
        if let Some(hub) = self.host.browser_preview_frames() {
            hub.release_all_for_connection(self.conn_id);
        }
        if let Some(hub) = self.host.preview_frames() {
            hub.release_all_for_connection(self.conn_id);
        }
        self.host.disconnect_ui(self.conn_id);
        warm_thread::release_conn(self.conn_id);
    }
}

/// The running in-thread searches of a connection, by thread. They stop with it, however it ends.
#[derive(Default)]
pub(super) struct FindCancels(pub(super) HashMap<ThreadId, Arc<AtomicBool>>);

impl Drop for FindCancels {
    fn drop(&mut self) {
        for cancel in self.0.values() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// Ends a paired phone's previews of surfaces this host's remote live access no longer lets it watch.
pub(super) fn drop_unwatchable_previews(
    subs: &mut HashMap<String, Sub>,
    tx: &Tx,
    state: &goat2_host_kit::live_access::LiveAccessState,
) {
    let gone = live_access::unwatchable(state);
    let ended: Vec<String> = subs
        .iter()
        .filter(|(_, sub)| sub.preview_surface().is_some_and(|s| gone.contains(&s)))
        .map(|(id, _)| id.clone())
        .collect();
    for id in ended {
        subs.remove(&id);
        error(
            tx,
            Some(id),
            None,
            "live_access_off",
            "This machine no longer shares this live view with other devices.",
        );
    }
}

/// desktop_screen_attach: credential, then version, then the whole frame; on success this
/// connection becomes the host's one desktop tab relay (replacing an older one). The answer is a
/// command_result for reqId; the frame itself is never echoed, logged or cached.
pub(super) fn relay_attach(app: &App, tx: &Tx, value: &Value, relay_seq: &mut Option<u64>) {
    let Some(req_id) = value
        .get("reqId")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty() && r.encode_utf16().count() <= 256)
        .map(str::to_owned)
    else {
        error(
            tx,
            None,
            None,
            "bad_frame",
            "not a valid desktop_screen_attach frame",
        );
        return;
    };
    let refuse = |code, reason: &str, message: &str| {
        send(
            tx,
            HostFrame::command_err(
                req_id.clone(),
                goat2_contracts::CommandError {
                    code,
                    reason: reason.into(),
                    message: message.into(),
                    retryable: false,
                    details: None,
                },
            ),
        )
    };
    let Some(relay) = app.host.screen_relay() else {
        refuse(
            goat2_contracts::AgentSurfaceErrorCode::Unavailable,
            "not_available",
            "this host takes no desktop screen relay",
        );
        return;
    };
    if let Err(refusal) = relay.check_attach(value) {
        let (code, message) = match refusal {
            crate::screen::relay::AttachRefusal::Disabled => (
                goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                "the desktop screen relay is not switched on for this host",
            ),
            crate::screen::relay::AttachRefusal::NotAuthorized => (
                goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
                "the relay credential is missing or wrong",
            ),
            crate::screen::relay::AttachRefusal::VersionUnsupported => (
                goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition,
                "this host speaks screen relay version 2 only",
            ),
        };
        refuse(code, refusal.reason(), message);
        return;
    }
    let Ok(ClientFrame::DesktopScreenAttach {
        epoch,
        capabilities,
        ..
    }) = serde_json::from_value::<ClientFrame>(value.clone())
    else {
        error(
            tx,
            None,
            Some(req_id),
            "bad_frame",
            "not a valid desktop_screen_attach frame",
        );
        return;
    };
    let sink_tx = tx.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        if sink_tx.inner.is_closed() {
            return false;
        }
        let Ok(text) = serde_json::to_string(&frame) else {
            return false;
        };
        // Request frames are small (url <= 8192); one over the cap is not queued at all.
        if text.len() > limits::HOST_FRAME_MAX_BYTES {
            return false;
        }
        enqueue(
            &sink_tx,
            Outgoing {
                // budgetMs is stamped at write time (up to 10 digits).
                body: Body::Relay {
                    frame: Box::new(frame),
                    len: text.len() + 10,
                    gate,
                },
                live: None,
            },
        );
        !sink_tx.inner.is_closed()
    });
    // C5-44: a guide is only ever sent to an attachment that listed "permission_guide".
    let listed = |name: &str| {
        capabilities
            .as_ref()
            .is_some_and(|c| c.as_slice().iter().any(|cap| cap == name))
    };
    let guide = listed(crate::screen::relay::PERMISSION_GUIDE_CAPABILITY);
    // Track 6A-2: only a desktop that enforces the blocked browser hosts gets requests while the list is non-empty.
    let blocked_hosts = listed(crate::screen::relay::BLOCKED_HOSTS_CAPABILITY);
    let caps = crate::screen::relay::DesktopCaps {
        guide,
        blocked_hosts,
        // #7090: desktop advertises "tabs_unavailable" when it cannot host or bootstrap browser tabs.
        tabs_available: !listed(crate::screen::relay::TABS_UNAVAILABLE_CAPABILITY),
        // The desktop names its open agent tabs after this attach, and "tabs_listed" ends that list.
        tab_list: listed(crate::screen::relay::TAB_LIST_CAPABILITY),
        tabs_listed: listed(crate::screen::relay::TABS_LISTED_CAPABILITY),
        capture_redaction: listed(crate::screen::relay::CAPTURE_REDACTION_CAPABILITY),
        field_writes: listed(crate::screen::relay::FIELD_WRITES_CAPABILITY),
        holds: listed(crate::screen::relay::HOLDS_CAPABILITY),
    };
    // Same connection + same desktop epoch: update capabilities in place so live tab owners, pending
    // requests and open permission guides are never dropped or poisoned (#7090).
    if let Some(existing_seq) = *relay_seq
        && relay.update_desktop(existing_seq, &epoch, caps)
    {
        send(tx, HostFrame::command_ok(req_id, Default::default()));
        return;
    }
    if let Some(old) = relay_seq.take() {
        relay.detach(old);
    }
    // The answer is queued before the attachment is published, so the desktop always reads it
    // before any request (review r1 P2 on df50d014).
    send(tx, HostFrame::command_ok(req_id, Default::default()));
    *relay_seq = Some(relay.attach_desktop(epoch, sink, caps));
}
