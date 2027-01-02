//! What a privacy verdict refuses, and what a refused read leaves behind: nothing.

use super::*;

/// The refusal a privacy verdict calls for, with the overlay suppression reason it carries.
/// Screenshots and accessibility tree reads share it, so both refuse with the same codes.
pub(in crate::cua::engine) fn privacy_refusal(
    verdict: CapturePrivacyVerdict,
) -> Option<(&'static str, AppError)> {
    match verdict {
        CapturePrivacyVerdict::Allowed => None,
        CapturePrivacyVerdict::Refused {
            code: "appNotApproved",
            reason,
        } if reason == crate::cua::manifest::SCRIPT_RUNNER_EXCLUDED_DETAIL => {
            Some(("app_excluded", script_runner_excluded_error()))
        }
        CapturePrivacyVerdict::Refused {
            code: "appNotApproved",
            ..
        } => Some((
            "app_excluded",
            not_sent(
                "app_excluded",
                "This window is excluded from screen capture by privacy mask policy.",
                "Capture only approved, non-excluded application windows.",
            ),
        )),
        CapturePrivacyVerdict::Refused { .. } => Some(("secure_input", secure_refusal())),
    }
}

/// Stands for the title of a window the driver knows to be private, whatever its latest answer says.
pub(in crate::cua::engine) const PRIVATE_TITLE: &str = "private browsing";

/// The title a read is judged by: its own, or what the host knows when the answer names none.
pub(super) fn judged_title(
    inner: &Inner,
    read: &WindowRead<'_>,
    title: Option<&str>,
) -> Option<String> {
    let seen_as_private = inner.bound.get(&read.key).is_some_and(|bound| {
        inner
            .driver
            .as_ref()
            .is_some_and(|driver| driver.seen_as_private(bound.pid, bound.window_id))
    });
    if seen_as_private {
        return Some(PRIVATE_TITLE.to_owned());
    }
    title
        .filter(|title| !title.trim().is_empty())
        .or(read.known_title.as_deref())
        .map(str::to_owned)
}

impl CuaAppEngine {
    /// What a privacy refusal of the bound window does, before or after a driver read: every read
    /// the window keeps is forgotten (nothing may be paged, searched or acted on later), a window
    /// refused for what it is (private or excluded, apart from secure input) leaves live view so
    /// no stale title can admit its frames, and the overlay is hidden.
    pub(super) fn refuse_bound_window(
        &self,
        thread: &ThreadId,
        bound: &mut BoundWindow,
        observations: &mut crate::cua::desktop::observations::ScreenObservations,
        mask_policy: &DisplayMaskPolicy,
        window_title: Option<&str>,
        reason: &'static str,
    ) {
        forget_reads(bound, observations);
        bound.forget_last_screenshot();
        let window_refused = evaluate_capture_privacy(
            mask_policy,
            bound.pid,
            bound.bundle_id.as_deref(),
            window_title,
            false,
        ) != CapturePrivacyVerdict::Allowed;
        if window_refused && let Ok(pid32) = u32::try_from(bound.pid) {
            self.remove_live_target(thread, pid32, bound.window_id);
        }
        self.suppress_overlay_for_privacy(reason);
    }
}

impl Inner {
    /// Forgets every picture and text base kept of a window.
    pub(super) fn forget_window_reads(&mut self, thread: &ThreadId, pid: u64, window_id: u64) {
        self.snapshot_deltas
            .purge_window(thread.as_str(), pid, window_id);
        self.ephemeral_frames.purge_window(thread, window_id);
        self.forget_window_screenshots(thread, pid, window_id);
    }
}
