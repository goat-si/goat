//! The accessibility tree read, judged before any of it leaves.

use super::*;

impl CuaAppEngine {
    /// The arguments of a tree read while pictures are off, so that the driver never reads text from one.
    /// None when the call's own arguments stand.
    async fn text_only_args(
        &self,
        driver: &CuaDriver,
        read: &WindowRead<'_>,
    ) -> Result<Option<Map<String, Value>>, AppError> {
        if self.screen_capture_enabled() {
            return Ok(None);
        }
        let mut m = read.args.clone();
        // Reject invalid non-bool/non-null types via `read_extras`, while normalizing
        // omitted / `null` / `false` aliases so OCR is never enabled in text-only mode and
        // `"include_ocr": false` is only emitted when the running driver advertises it.
        let bad_ocr_type = [m.get("include_ocr"), m.get("includeOcr")]
            .into_iter()
            .flatten()
            .any(|v| !v.is_null() && !v.is_boolean());
        if !bad_ocr_type {
            m.remove("include_ocr");
            m.remove("includeOcr");
            match driver.tree_read_without_ocr().await {
                crate::cua::driver::TreeReadOcr::TurnOff => {
                    m.insert("include_ocr".into(), json!(false));
                }
                crate::cua::driver::TreeReadOcr::HasNone => {}
                crate::cua::driver::TreeReadOcr::Unproven => {
                    return Err(Self::unproven_text_only_read_error());
                }
            }
        }
        Ok(Some(m))
    }

    pub(super) async fn read_tree(
        &self,
        inner: &mut Inner,
        read: &WindowRead<'_>,
    ) -> Result<ObserveOutcome, AppError> {
        let ctx = read.ctx;
        let Some((driver, bound, mut deps)) = read.parts(inner) else {
            return Err(Self::driver_unavailable_error());
        };
        let text_only = self.text_only_args(driver, read).await?;
        let args = text_only.as_ref().unwrap_or(read.args);
        let target_id =
            self.bind_overlay_target(ctx, read.window_id, read.pid, &read.app, Some(&*bound));
        self.show_thinking_overlay(driver, read);
        let session = host_cursor_session_for_generation(read.generation);
        let via = ObserveVia::new(self, driver, session);
        let result = run_observe(&via, &mut deps, bound, &read.call, args).await;
        let (timed_out, settled, session_revived, session_dead_unrevived) = via.snapshot();
        ObserveVia::apply_stats(inner, timed_out, settled);
        if session_revived {
            inner.session_recycle_pending = false;
            inner.cursor_synced = None;
        }
        if session_dead_unrevived {
            let _ = self
                .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                .await;
        }
        if result.as_ref().is_err_and(|error| error.evict_target) {
            self.drop_evicted_window(inner, read);
            self.hide_cursor_target_by_key(&read.key, CursorHideReason::Ended);
            self.unbind_evicted_overlay(read, &target_id);
        }
        if let Some(live_driver) = inner.driver.as_ref() {
            self.flush_daemon_cursor_forgets(live_driver).await;
        }
        match result {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                if connection_lost(inner) {
                    self.handle_driver_drop_locked(inner).await;
                }
                Err(app_error(&error.error))
            }
        }
    }

    pub(super) async fn admit_tree(
        &self,
        inner: &mut Inner,
        read: &WindowRead<'_>,
        outcome: ObserveOutcome,
        watch: SecureWatch,
    ) -> Result<AppReply, AppError> {
        let ctx = read.ctx;
        let title = observed_title(&outcome);
        let mut value = outcome.value;
        // The tree is back: judge it before any of it leaves or is kept. Refuse when
        // secure input was on at any point of the read, or the window it came from is
        // private/excluded by the title it was read under.
        let saw_secure = watch.finish(|| self.is_secure_input_active());
        let tree_title = title.as_deref().or(read.known_title.as_deref());
        if let Some((reason, error)) = privacy_refusal(evaluate_capture_privacy(
            &read.mask_policy,
            read.pid,
            read.bundle_id.as_deref(),
            tree_title,
            saw_secure,
        )) {
            // Nothing the refused read produced stays, and its title is never
            // recorded.
            if let Some(b) = inner.bound.get_mut(&read.key) {
                let (b_pid, b_wid) = (b.pid, b.window_id);
                self.refuse_bound_window(
                    &ctx.thread,
                    b,
                    inner.observations.entry(ctx.thread.clone()).or_default(),
                    &read.mask_policy,
                    tree_title,
                    reason,
                );
                inner.forget_window_reads(&ctx.thread, b_pid, b_wid);
            } else {
                self.suppress_overlay_for_privacy(reason);
            }
            return Err(error);
        }
        // Admitted: a window a refusal took out of live view comes back.
        if let Some(b) = inner.bound.get_mut(&read.key) {
            b.admitted_window = Some(b.window_id);
            self.restore_live_target_if_missing(&ctx.thread, b, title.as_deref());
        }
        let (_, basis) = self.note_read_window(inner, read, title.as_deref());
        if let Some(map) = value.as_object_mut() {
            let _ = scrub_secure_elements_in_tree(map);
            let mut rects = extract_secure_redact_rects(map);
            for existing in extract_existing_redact_rects(map) {
                push_unique_redact_rect(&mut rects, existing);
            }
            if !rects.is_empty() {
                map.insert("redactRects".into(), json!(rects));
            }
        }
        self.refresh_menubar_shortcuts_if_needed(inner, &read.key, read.pid)
            .await;
        Self::apply_snapshot_delta_after_observe(
            inner,
            &ctx.thread,
            &read.key,
            read.args,
            &mut value,
        );
        self.apply_display_layout_guard(read.args, basis, &mut value)?;
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image: None,
        })
    }
}
