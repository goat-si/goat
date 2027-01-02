//! [`TabPort`] implementation for [`TabRelay`].
use super::*;

#[async_trait]
impl TabPort for TabRelay {
    fn enabled(&self) -> bool {
        self.serves()
    }

    fn desktop_attached(&self) -> bool {
        self.is_attached()
    }

    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        let environment = self.environment.get()?;
        ScreenRelayThreadKey::new(format!("{environment}:{}", thread.as_str()))
    }

    fn favicon_hash_for_tab(&self, thread: &ThreadId, tab_id: &str, url: &str) -> Option<String> {
        let origin = super::super::supervisor::safe_http_origin(url)?;
        let thread_key = self.thread_key(thread)?;
        let map = self.tab_favicons.lock().unwrap_or_else(|e| e.into_inner());
        let (stored_origin, hash) =
            map.get(&(thread_key.as_str().to_owned(), tab_id.to_owned()))?;
        (stored_origin == &origin).then(|| hash.clone())
    }

    fn cobrowsing(&self) -> Option<&crate::screen::cobrowsing::CobrowsingHub> {
        Some(&self.cobrowsing)
    }

    fn finish_run(&self, thread: &ThreadId, run_id: &str) -> Option<ScreenRelayRequestId> {
        let thread_key = self.thread_key(thread)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.claims.finish(thread_key.as_str(), run_id) {
            return None;
        }
        // Without an attachment there is nothing to release: a desktop ends its claims with its connection.
        let current = state.current.as_ref()?;
        self.request_id(current, current.next_request)
    }

    async fn release_claims(&self, thread: &ThreadId, through: ScreenRelayRequestId) {
        // The answer counts: until the desktop says so the tabs may still be borrowed. Repeating it is harmless,
        // and a desktop that attached since ignores it (it holds no claim of the earlier attachment).
        for _ in 0..RELEASE_ATTEMPTS {
            let request = ScreenTabRequest::ReleaseClaimedTabs {
                through: through.clone(),
            };
            match self
                .send(thread, request, Instant::now() + RELEASE_DEADLINE)
                .await
            {
                TabSend::NoAnswer | TabSend::NotSent => {}
                // An older desktop cannot claim either.
                TabSend::Answered(
                    ScreenTabOutcome::Ok { .. }
                    | ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::UnsupportedOp,
                        ..
                    },
                ) => return,
                TabSend::Answered(_) | TabSend::Unavailable => break,
            }
        }
        // Not confirmed: the end of the thread's next run releases again, up to its own last request.
        if let Some(thread_key) = self.thread_key(thread) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.claims.threads.insert(thread_key.as_str().to_owned());
        }
    }

    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        let Some(thread_key) = self.thread_key(thread) else {
            return TabSend::Unavailable;
        };
        let refused = |reason| {
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason,
                receipt: None,
                diagnostic: None,
            })
        };
        // A tab of another thread never leaves the host.
        let tab = request_tab(&request).cloned();
        if tab
            .as_ref()
            .is_some_and(|t| t.thread_id.as_str() != thread_key.as_str())
        {
            return refused(ScreenTabRefusalReason::NotOwner);
        }
        let receipt_for = match &request {
            ScreenTabRequest::Receipt { request_id } => Some(request_id.as_str().to_owned()),
            _ => None,
        };
        // Track 6A-2: the policy this frame carries; a restrictive one never goes to a desktop that cannot enforce
        // it (closing a tab stays allowed, so an old desktop's agent tabs can still be torn down).
        let policy = self.browser_policy();
        let unsupported = policy.is_restrictive()
            && !matches!(
                request,
                ScreenTabRequest::Close { .. } | ScreenTabRequest::ReleaseClaimedTabs { .. }
            );
        let writes_field = matches!(
            request,
            ScreenTabRequest::Paste(_)
                | ScreenTabRequest::Select { index: Some(_), .. }
                // An older desktop could press the key wherever the focus is.
                | ScreenTabRequest::PressKey {
                    target: Some(_),
                    ..
                }
                | ScreenTabRequest::TypeText {
                    replace: Some(true),
                    ..
                }
        );
        let holds = matches!(
            request,
            ScreenTabRequest::Click {
                hold_ms: Some(_),
                ..
            } | ScreenTabRequest::PressKey {
                hold_ms: Some(_),
                ..
            }
        );
        let claims = matches!(request, ScreenTabRequest::ClaimExternalTab { .. });
        let claim_run = claims.then(super::super::claim_run::current).flatten();
        let claim_thread = thread_key.as_str().to_owned();
        // Set under the lock that also queues the frame, so it is about the desktop that gets it.
        let reads_capture_redaction = std::sync::atomic::AtomicBool::new(false);
        let queued = self
            .queue_and_wait(
                deadline,
                tab.clone(),
                receipt_for,
                Kind::Tab,
                // Checked under the lock that admits the send: an event that lands meanwhile is
                // seen either here or not at all before this request is queued.
                |state| {
                    let current = state.current.as_ref();
                    if current.is_some_and(|a| !a.caps.tabs_available) {
                        return Some(TabSend::Unavailable);
                    }
                    reads_capture_redaction.store(
                        current.is_some_and(|a| a.caps.capture_redaction),
                        Ordering::Relaxed,
                    );
                    if unsupported && current.is_some_and(|a| !a.caps.blocked_hosts) {
                        return Some(refused(ScreenTabRefusalReason::BlockedHostsUnsupported));
                    }
                    if current.is_some_and(|a| {
                        (writes_field && !a.caps.field_writes) || (holds && !a.caps.holds)
                    }) {
                        return Some(refused(ScreenTabRefusalReason::UnsupportedOp));
                    }
                    if claims && !state.claims.admit(&claim_thread, claim_run.as_deref()) {
                        return Some(refused(ScreenTabRefusalReason::Expired));
                    }
                    tab.as_ref().and_then(|t| state.refusal(t)).map(refused)
                },
                |id, _| HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    // Stamped by the gate when the writer admits the frame.
                    budget_ms: 0,
                    deadline_at_ms: 0,
                    request,
                    browser_policy: goat2_contracts::screen_relay::ScreenBrowserPolicy {
                        capture_redaction: policy
                            .capture_redaction
                            .filter(|_| reads_capture_redaction.load(Ordering::Relaxed)),
                        ..policy
                    },
                },
            )
            .await;
        match queued {
            Err(refused) => refused,
            Ok(Queued::Answer(Answer::Outcome(outcome))) => TabSend::Answered(outcome),
            Ok(Queued::Answer(Answer::NotSent) | Queued::NotSent) => TabSend::NotSent,
            Ok(Queued::Unavailable) => TabSend::Unavailable,
            // A guide answer never settles a tab request (reply checks the kind).
            Ok(Queued::NoAnswer | Queued::Answer(Answer::Guide(_))) => TabSend::NoAnswer,
        }
    }
}
