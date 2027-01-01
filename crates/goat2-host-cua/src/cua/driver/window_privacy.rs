//! Whether a window is a private browser window, by what this driver last said of it. Every window read and window
//! list passes here, so a cached page, another handle, an old list or an earlier driver cannot vouch for a window.

use std::collections::HashMap;
use std::sync::Mutex;

use super::*;
use crate::cua::desktop::driver_replies::{driver_error, driver_value};
use crate::cua::private_mode::is_private_browsing_title;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    Ordinary,
    /// Stays until a read shows another title.
    Private,
}

#[derive(Default)]
pub(super) struct WindowPrivacy(Mutex<HashMap<u64, Seen>>);

impl WindowPrivacy {
    fn windows(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Seen>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A read that fails, is refused or is given up must not leave the verdict of the one before it.
    pub(super) fn read_starts(&self, args: &Value) {
        if let Some(window) = args.get("window_id").and_then(Value::as_u64) {
            self.windows()
                .retain(|id, seen| *id != window || *seen == Seen::Private);
        }
    }

    pub(super) fn note_read(&self, args: &Value, envelope: &Value) {
        if driver_error(envelope, Some("get_window_state"), Some(args)).is_some() {
            return;
        }
        let Some(state) = driver_value(envelope) else {
            return;
        };
        let Some(window) = [state, args]
            .iter()
            .find_map(|from| from.get("window_id").and_then(Value::as_u64))
        else {
            return;
        };
        let title = state
            .get("window_title")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut windows = self.windows();
        if is_private_browsing_title(title, None) {
            windows.insert(window, Seen::Private);
        } else if title.trim().is_empty() {
            windows.entry(window).or_insert(Seen::Ordinary);
        } else {
            windows.insert(window, Seen::Ordinary);
        }
    }

    /// A list can only add suspicion: its titles may lag behind the windows.
    pub(super) fn note_list(&self, envelope: &Value) {
        let listed = driver_value(envelope)
            .and_then(|value| value.get("windows"))
            .and_then(Value::as_array);
        for row in listed.into_iter().flatten() {
            let title = row.get("title").and_then(Value::as_str).unwrap_or("");
            if let Some(window) = row.get("window_id").and_then(Value::as_u64)
                && is_private_browsing_title(title, None)
            {
                self.windows().insert(window, Seen::Private);
            }
        }
    }

    pub(super) fn is_ordinary(&self, window: u64) -> bool {
        self.windows().get(&window) == Some(&Seen::Ordinary)
    }
}

impl CuaDriver {
    /// Whether the last read of this window succeeded and did not show a private browser window.
    pub fn read_as_ordinary(&self, window: u64) -> bool {
        self.window_privacy.is_ordinary(window)
    }
}
